use super::{Guest, Host, Mode, ProbePre};
use std::hint::black_box;
use std::sync::{Barrier, Mutex, MutexGuard};
use std::thread;
use std::time::Instant;

#[derive(Clone, Copy)]
enum Sharing {
    Locked,
    Local,
    Pool(usize),
}

#[derive(Clone, Copy)]
enum Work {
    Hurt,
    Reads,
}

impl Work {
    fn call(self, guest: &mut Guest) {
        match self {
            Self::Hurt => {
                black_box(guest.hurt());
            }
            Self::Reads => {
                black_box(guest.reads(16));
            }
        }
    }
}

// 每个线程优先取固定槽。其余槽也全忙时才在首选槽排队。
// Prefer a stable slot and park there only after trying every other slot.
fn acquire(slots: &[Mutex<Guest>], worker: usize) -> MutexGuard<'_, Guest> {
    if slots.len() == 1 {
        return slots[0].lock().unwrap();
    }
    let preferred = worker % slots.len();
    for slot in slots[preferred..].iter().chain(&slots[..preferred]) {
        if let Ok(guest) = slot.try_lock() {
            return guest;
        }
    }
    slots[preferred].lock().unwrap()
}

struct Samples {
    start: Instant,
    end: Instant,
    waits: Vec<u64>,
}

fn trial(pre: &ProbePre<Host>, threads: usize, sharing: Sharing, work: Work) {
    let (kind, count) = match work {
        Work::Hurt => ("hurt", 65_536),
        Work::Reads => ("reads16", 16_384),
    };
    let (label, capacity) = match sharing {
        Sharing::Locked => ("lock".to_owned(), 1),
        Sharing::Local => ("local".to_owned(), 0),
        Sharing::Pool(n) => (format!("pool{n}"), n),
    };
    let slots: Vec<_> = (0..capacity)
        .map(|_| Mutex::new(Guest::new(pre, Mode::Epoch)))
        .collect();
    let barrier = Barrier::new(threads);
    let run = |worker: usize| {
        let mut local = slots.is_empty().then(|| Guest::new(pre, Mode::Epoch));
        let mut call = || {
            if let Some(guest) = &mut local {
                work.call(guest);
            } else {
                work.call(&mut acquire(&slots, worker));
            }
        };
        for _ in 0..512 {
            call();
        }
        barrier.wait();
        let start = Instant::now();
        for _ in 0..count {
            call();
        }
        let end = Instant::now();
        // 另跑一遍量取锁，避免把每次读时钟的成本算进吞吐。
        // Use a separate pass for acquisition times to keep clocks out of throughput.
        let mut waits = Vec::with_capacity(count / 4);
        if !slots.is_empty() {
            barrier.wait();
            for _ in 0..count / 4 {
                let before = Instant::now();
                let mut guest = acquire(&slots, worker);
                let elapsed = before.elapsed();
                work.call(&mut guest);
                drop(guest);
                waits.push(elapsed.as_nanos() as u64);
            }
        }
        Samples { start, end, waits }
    };
    let results = thread::scope(|scope| {
        let handles: Vec<_> = (0..threads).map(|i| scope.spawn(move || run(i))).collect();
        handles
            .into_iter()
            .map(|h| h.join().unwrap())
            .collect::<Vec<_>>()
    });
    let start = results.iter().map(|s| s.start).min().unwrap();
    let end = results.iter().map(|s| s.end).max().unwrap();
    let rate = (threads * count) as f64 / (end - start).as_secs_f64() / 1e6;
    let key = format!("{kind}_{threads}t_{label}");
    println!("{key}_mps {rate:.4}");
    let mut waits: Vec<_> = results.into_iter().flat_map(|s| s.waits).collect();
    if !waits.is_empty() {
        waits.sort_unstable();
        let mean = waits.iter().sum::<u64>() as f64 / waits.len() as f64;
        let p99 = waits[(waits.len() * 99).div_ceil(100) - 1];
        println!("{key}_mean_ns {mean:.2}");
        println!("{key}_p99_ns {p99}");
        println!("{key}_max_ns {}", waits.last().unwrap());
    }
}

pub(super) fn measure(pre: &ProbePre<Host>, round: usize) {
    use Sharing::*;
    for work in [Work::Hurt, Work::Reads] {
        for threads in [1, 4, 8] {
            let mut cases = vec![Locked, Local, Pool(4)];
            if threads == 8 {
                cases.push(Pool(8));
            }
            let offset = round % cases.len();
            cases.rotate_left(offset);
            for sharing in cases {
                trial(pre, threads, sharing, work);
            }
        }
    }
}
