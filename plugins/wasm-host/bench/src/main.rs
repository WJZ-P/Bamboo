use std::hint::black_box;
use std::process::Command;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};
use wasmtime::component::{Component, HasSelf, Linker};
use wasmtime::{Config, Engine, Store, Trap};

mod contention;
wasmtime::component::bindgen!({ path: "wit" });

const CHAT: &str = "hello, 竹林里的朋友！🌿";
const HURT: Hurt = Hurt {
    header: Header {
        size: 112,
        kind: 29,
        flags: 0,
    },
    payload: Damage {
        player: 1,
        subject: Subject {
            entity: 2,
            id: Uuid { high: 3, low: 4 },
            entity_type: 5,
            position: Location {
                dimension: 0,
                x: 6.5,
                y: 64.0,
                z: 7.5,
            },
        },
        damage_type: 8,
        amount: 3.5,
        attacker: 9,
        attacker_id: Uuid { high: 10, low: 11 },
    },
};

struct Host([f32; 2]);

impl ProbeImports for Host {
    fn health(&mut self, player: u64) -> Result<f32, i32> {
        self.0.get(player as usize).copied().ok_or(4)
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Plain,
    Epoch,
    Fuel,
}

struct Guest {
    store: Store<Host>,
    api: Probe,
}

impl Guest {
    fn new(pre: &ProbePre<Host>, mode: Mode) -> Self {
        let mut store = Store::new(pre.engine(), Host([19.0, 20.0]));
        match mode {
            Mode::Epoch => store.set_epoch_deadline(60_000),
            Mode::Fuel => store.set_fuel(1 << 50).unwrap(),
            Mode::Plain => {}
        }
        let api = pre.instantiate(&mut store).unwrap();
        Self { store, api }
    }

    fn hurt(&mut self) -> u16 {
        self.api
            .call_on_hurt(&mut self.store, black_box(HURT))
            .unwrap()
    }

    fn typed_hurt(&mut self) -> u16 {
        self.api
            .call_typed_hurt(
                &mut self.store,
                HURT.header.flags,
                0,
                black_box(HURT.payload),
            )
            .unwrap()
    }

    fn chat(&mut self) -> u32 {
        self.api
            .call_chat(&mut self.store, 1, black_box(CHAT))
            .unwrap()
    }

    fn reads(&mut self, n: u32) -> f32 {
        self.api.call_reads(&mut self.store, n).unwrap()
    }
}

fn load(bytes: &[u8], mode: Mode) -> ProbePre<Host> {
    let mut config = Config::new();
    config
        .wasm_component_model(true)
        .epoch_interruption(mode == Mode::Epoch)
        .consume_fuel(mode == Mode::Fuel)
        .memory_reservation(32 << 20)
        .memory_reservation_for_growth(0);
    let engine = Engine::new(&config).unwrap();
    let start = Instant::now();
    let component = Component::new(&engine, bytes).unwrap();
    if mode == Mode::Epoch {
        println!("compile_us {:.3}", start.elapsed().as_secs_f64() * 1e6);
    }
    let mut linker = Linker::new(&engine);
    Probe::add_to_linker::<_, HasSelf<_>>(&mut linker, |s| s).unwrap();
    ProbePre::new(linker.instantiate_pre(&component).unwrap()).unwrap()
}

fn memory_kib() -> (i64, i64) {
    let output = Command::new("ps")
        .args(["-o", "rss=,vsz=", "-p", &std::process::id().to_string()])
        .output()
        .unwrap();
    assert!(output.status.success());
    let text = std::str::from_utf8(&output.stdout).unwrap();
    let mut fields = text.split_whitespace().map(|v| v.parse().unwrap());
    (fields.next().unwrap(), fields.next().unwrap())
}

// 每轮独立进程，保留整批实例，区分地址空间、驻留内存和线性内存。
// Retain one batch per fresh process, separating virtual, resident and linear memory.
fn instances(pre: &ProbePre<Host>) {
    const COUNT: usize = 256;
    drop(Guest::new(pre, Mode::Epoch));
    let mut batch = Vec::with_capacity(COUNT);
    let (rss, vsz) = memory_kib();
    let start = Instant::now();
    for _ in 0..COUNT {
        batch.push(Guest::new(pre, Mode::Epoch));
    }
    let elapsed = start.elapsed();
    let (cold, reserved) = memory_kib();
    let mut pages = 0;
    for guest in &mut batch {
        assert_eq!(guest.hurt(), 1);
        assert_eq!(guest.typed_hurt(), 1);
        assert_eq!(guest.chat(), CHAT.len() as u32 ^ 1);
        assert_eq!(guest.reads(16), 312.0);
        pages += guest.api.call_pages(&mut guest.store).unwrap();
    }
    let (hot, _) = memory_kib();
    println!(
        "instantiate_us {:.3}",
        elapsed.as_secs_f64() * 1e6 / COUNT as f64
    );
    println!("rss_kib {:.3}", (cold - rss) as f64 / COUNT as f64);
    println!("used_rss_kib {:.3}", (hot - rss) as f64 / COUNT as f64);
    println!("virtual_kib {:.3}", (reserved - vsz) as f64 / COUNT as f64);
    println!("linear_kib {:.3}", f64::from(pages) * 64.0 / COUNT as f64);
    black_box(batch);
}

fn time<T>(n: u32, mut f: impl FnMut() -> T) -> f64 {
    for _ in 0..n / 16 {
        black_box(f());
    }
    let start = Instant::now();
    for _ in 0..n {
        black_box(f());
    }
    start.elapsed().as_secs_f64() * 1e9 / f64::from(n)
}

fn serial(pre: &ProbePre<Host>, mode: Mode) {
    let mut g = Guest::new(pre, mode);
    let name = match mode {
        Mode::Plain => "plain",
        Mode::Epoch => "epoch",
        Mode::Fuel => "fuel",
    };
    const N: u32 = 524_288;
    const READS: u32 = 256;
    let empty = time(N, || g.api.call_empty(&mut g.store).unwrap());
    let hurt = time(N, || g.hurt());
    let typed_hurt = time(N, || g.typed_hurt());
    let chat = time(N, || g.chat());
    let compute = time(2048, || g.api.call_compute(&mut g.store, 8192, 7).unwrap());
    let local = time(N / READS, || {
        g.api.call_local_reads(&mut g.store, READS).unwrap()
    });
    let reads = time(N / READS, || g.reads(READS));
    assert_eq!(
        g.reads(READS),
        g.api.call_local_reads(&mut g.store, READS).unwrap()
    );
    let import = (reads - local) / f64::from(READS);
    for (metric, ns) in [
        ("empty", empty),
        ("hurt", hurt),
        ("typed_hurt", typed_hurt),
        ("chat", chat),
        ("compute8192", compute),
        ("reads256", reads),
        ("local256", local),
        ("import", import),
    ] {
        println!("{name}_{metric}_ns {ns:.4}");
    }
}

fn with_clock(pre: &ProbePre<Host>, measure: impl FnOnce()) {
    thread::scope(|scope| {
        let (stop, wait) = mpsc::channel::<()>();
        scope.spawn(move || {
            while let Err(mpsc::RecvTimeoutError::Timeout) =
                wait.recv_timeout(Duration::from_millis(1))
            {
                pre.engine().increment_epoch();
            }
        });
        measure();
        drop(stop);
    });
}

fn interrupt(pre: &ProbePre<Host>) {
    let mut g = Guest::new(pre, Mode::Epoch);
    g.store.set_epoch_deadline(5);
    let start = Instant::now();
    let error = g.api.call_spin(&mut g.store).unwrap_err();
    println!("interrupt_ms {:.3}", start.elapsed().as_secs_f64() * 1e3);
    assert_eq!(error.downcast_ref::<Trap>(), Some(&Trap::Interrupt));
}

fn main() {
    let round = std::env::args().nth(1).unwrap().parse::<usize>().unwrap();
    let bytes = std::fs::read("target/wasm32-wasip2/release/bamboo_bench_guest.wasm").unwrap();
    let epoch = load(&bytes, Mode::Epoch);
    instances(&epoch);
    let mut modes = [Mode::Plain, Mode::Epoch, Mode::Fuel];
    modes.rotate_left(round % 3);
    for mode in modes {
        if mode == Mode::Epoch {
            with_clock(&epoch, || serial(&epoch, mode));
        } else {
            serial(&load(&bytes, mode), mode);
        }
    }
    with_clock(&epoch, || {
        contention::measure(&epoch, round);
        interrupt(&epoch);
    });
}
