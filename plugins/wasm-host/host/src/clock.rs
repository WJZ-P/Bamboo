//! 打断用的时钟：每毫秒推进一次引擎的 epoch，没有 guest 在跑时睡下去。
//! The interruption clock: advances the engine epoch every millisecond and parks while no
//! guest runs.
use std::{
    sync::{
        OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread::{self, Thread},
    time::Duration,
};

/// 时钟周期。 / The clock period.
pub(crate) const TICK: Duration = Duration::from_millis(1);
/// 连续这么多个周期没有任何 guest 调用就睡下去。 / Idle ticks before the clock parks.
const IDLE_TICKS: u32 = 2000;
/// 每隔这么多个周期看一次有没有调用。 / Ticks between activity checks.
const SCAN: u32 = 16;

static TICKS: AtomicU64 = AtomicU64::new(0);
static PARKED: AtomicBool = AtomicBool::new(false);
static CLOCK: OnceLock<Thread> = OnceLock::new();
static WAKEUPS: AtomicU64 = AtomicU64::new(0);

/// 时钟走过的周期数。 / Ticks elapsed.
pub(crate) fn ticks() -> u64 {
    TICKS.load(Ordering::Relaxed)
}

/// 时钟被唤醒的次数。 / How often the clock was woken.
pub(crate) fn wakeups() -> u64 {
    WAKEUPS.load(Ordering::Relaxed)
}

/// 进入 guest 之前调用，调用方已经先把自己的「正在运行」标志置位。时钟睡着时叫醒它。
/// Called before entering a guest, after the caller raised its running flag; wakes a
/// parked clock.
#[inline]
pub(crate) fn entering() {
    if PARKED.load(Ordering::SeqCst)
        && let Some(clock) = CLOCK.get()
    {
        clock.unpark();
    }
}

/// 启动时钟线程，只启动一次。`activity` 返回（累计调用数，是否有 guest 正在运行）。
/// Start the clock thread once. `activity` returns the total call count and whether any
/// guest is running.
pub(crate) fn start(engine: wasmtime::Engine, activity: fn() -> (u64, bool)) {
    CLOCK.get_or_init(|| {
        #[cfg(windows)]
        windows::calibrate();
        thread::Builder::new()
            .name("wasm_host clock".into())
            .spawn(move || run(&engine, activity))
            .expect("spawn the clock thread")
            .thread()
            .clone()
    });
}

fn run(engine: &wasmtime::Engine, activity: fn() -> (u64, bool)) {
    let (mut seen, mut idle, mut since_scan) = (0, 0u32, 0u32);
    loop {
        thread::sleep(TICK);
        TICKS.fetch_add(1, Ordering::Relaxed);
        engine.increment_epoch();
        since_scan += 1;
        if since_scan < SCAN {
            continue;
        }
        since_scan = 0;
        let (calls, running) = activity();
        if running || calls != seen {
            seen = calls;
            idle = 0;
            continue;
        }
        idle += SCAN;
        if idle < IDLE_TICKS {
            continue;
        }
        // 先声明要睡，再看一遍标志：进入 guest 的线程先置位再读 PARKED，两边至少有一个
        // 能看到对方。
        // Announce the park, then look again: an entering thread raises its flag before
        // reading PARKED, so at least one side sees the other.
        PARKED.store(true, Ordering::SeqCst);
        if !activity().1 {
            thread::park();
            WAKEUPS.fetch_add(1, Ordering::Relaxed);
        }
        PARKED.store(false, Ordering::SeqCst);
        idle = 0;
    }
}

/// 当前线程用掉的 CPU 时间，纳秒。被别的线程抢走的时间不算在内。
/// CPU time used by this thread in nanoseconds; time lost to preemption is excluded.
#[cfg(unix)]
pub(crate) fn thread_cpu_nanos() -> u64 {
    let mut time = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // 这个时钟在支持的平台上一定存在。 / This clock always exists on supported platforms.
    if unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut time) } != 0 {
        return ticks() * TICK.as_nanos() as u64;
    }
    (time.tv_sec as u64).saturating_mul(1_000_000_000) + time.tv_nsec as u64
}

/// Windows 上按线程用掉的 CPU 周期数算。`GetThreadTimes` 一格约 15.6 毫秒，几毫秒的预算没法用。
/// 见 [`windows`]。
/// On Windows this comes from the cycles the thread used. `GetThreadTimes` advances in steps of
/// about 15.6 ms, too coarse for a budget of a few. See [`windows`].
#[cfg(windows)]
pub(crate) fn thread_cpu_nanos() -> u64 {
    windows::thread_cpu_nanos()
}

/// 没有线程 CPU 时钟的平台退回到墙上时间。 / Wall time where no thread CPU clock exists.
#[cfg(not(any(unix, windows)))]
pub(crate) fn thread_cpu_nanos() -> u64 {
    ticks() * TICK.as_nanos() as u64
}

/// 周期数换成时间。
///
/// `QueryThreadCycleTime` 在每次线程切换时累计，被抢走的时间不算，读一次几十纳秒。x86 上它数的是
/// 恒定频率的时间戳计数器，换算是准的。ARM 上它数核心真正走的周期，频率随节能和大小核变：换算按量到
/// 的最快速度来，核心慢下来时算出的时间偏少，预算相应放宽；调用方另外保证不超过墙上时间，所以校准时
/// 恰好在慢核上也不会把正常的回调算超。空转的组件总有 [`crate::limits::WALL_CAP_MS`] 兜底。
///
/// Cycles turned into time.
///
/// `QueryThreadCycleTime` adds up at every thread switch, so time lost to preemption is excluded,
/// and one read takes tens of nanoseconds. On x86 it counts the constant-rate time stamp counter
/// and the conversion is exact. On ARM it counts the core's own cycles, whose rate moves with
/// power saving and between big and little cores: the conversion uses the fastest rate seen, so a
/// core running slower yields less time than really passed and the budget stretches accordingly.
/// The caller also never charges more than the wall time, so calibrating on a slow core cannot
/// push a well-behaved callback over. [`crate::limits::WALL_CAP_MS`] always stops a spinning guest.
#[cfg(windows)]
mod windows {
    use std::{
        ffi::c_void,
        hint::black_box,
        sync::OnceLock,
        time::{Duration, Instant},
    };

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentThread() -> *mut c_void;
        fn QueryThreadCycleTime(thread: *mut c_void, cycles: *mut u64) -> i32;
    }

    fn cycles() -> Option<u64> {
        let mut cycles = 0;
        // 当前线程的伪句柄不用关；这个函数从 Windows 7 起就有。
        // The pseudo handle needs no closing; the function exists since Windows 7.
        (unsafe { QueryThreadCycleTime(GetCurrentThread(), &mut cycles) } != 0).then_some(cycles)
    }

    /// 每纳秒多少周期。空转几小段取最快的：某一段中途被抢走，那一段只会显得慢。
    /// Cycles per nanosecond: the fastest of a few short spins, since a spin that was preempted
    /// only looks slower.
    fn rate() -> f64 {
        static RATE: OnceLock<f64> = OnceLock::new();
        *RATE.get_or_init(|| {
            let mut best = 0f64;
            for _ in 0..8 {
                let (Some(from), started) = (cycles(), Instant::now()) else {
                    break;
                };
                while started.elapsed() < Duration::from_micros(250) {
                    black_box(0);
                }
                let nanos = started.elapsed().as_nanos() as f64;
                if let Some(to) = cycles() {
                    best = best.max((to - from) as f64 / nanos);
                }
            }
            best
        })
    }

    /// 装载组件之前先量好，免得第一个回调替它花这 2 毫秒。
    /// Calibrate before any component loads, so no callback pays for these 2 ms.
    pub(super) fn calibrate() {
        rate();
    }

    pub(super) fn thread_cpu_nanos() -> u64 {
        match (cycles(), rate()) {
            (Some(cycles), rate) if rate > 0. => (cycles as f64 / rate) as u64,
            _ => super::ticks() * super::TICK.as_nanos() as u64,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{hint::black_box, time::Instant};

    fn spin(time: Duration) {
        let started = Instant::now();
        while started.elapsed() < time {
            black_box(0);
        }
    }

    /// 睡着的时间不算，空转的时间算。 / Sleeping is free and spinning is not.
    #[test]
    fn only_time_on_a_cpu_counts() {
        let before = thread_cpu_nanos();
        thread::sleep(Duration::from_millis(60));
        let slept = thread_cpu_nanos() - before;
        assert!(slept < 10_000_000, "60 ms asleep counted as {slept} ns");

        // 机器忙时空转也会被抢走一部分，重试到有一次几乎没被打断。
        // A busy machine takes part of the spin away; retry until one ran nearly undisturbed.
        let mut most = 0;
        for _ in 0..50 {
            let before = thread_cpu_nanos();
            spin(Duration::from_millis(20));
            let spun = thread_cpu_nanos() - before;
            assert!(spun < 40_000_000, "20 ms of spinning counted as {spun} ns");
            most = most.max(spun);
            if most > 14_000_000 {
                return;
            }
        }
        panic!("20 ms of spinning counted as at most {most} ns");
    }

    /// 几毫秒的预算要看得出一毫秒的差别。 / A budget of a few milliseconds needs steps well below one.
    #[test]
    fn the_clock_moves_in_small_steps() {
        let mut smallest = u64::MAX;
        for _ in 0..200 {
            let before = thread_cpu_nanos();
            let mut after = before;
            while after == before {
                after = thread_cpu_nanos();
            }
            smallest = smallest.min(after - before);
        }
        assert!(smallest < 500_000, "the smallest step is {smallest} ns");
    }
}
