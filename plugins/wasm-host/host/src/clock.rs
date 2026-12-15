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

/// 没有线程 CPU 时钟的平台退回到墙上时间。 / Wall time where no thread CPU clock exists.
#[cfg(not(unix))]
pub(crate) fn thread_cpu_nanos() -> u64 {
    ticks() * TICK.as_nanos() as u64
}
