//! 打断用的时钟：每毫秒推进一次引擎的 epoch，没有 guest 在跑时睡下去。
//! The interruption clock: advances the engine epoch every millisecond and parks while no
//! guest runs.
use std::{
    sync::{
        OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread::{self, Thread},
    time::{Duration, Instant},
};

/// 时钟周期。 / The clock period.
pub(crate) const TICK: Duration = Duration::from_millis(1);
/// 连续这么多个周期没有任何 guest 调用就睡下去。 / Idle ticks before the clock parks.
const IDLE_TICKS: u32 = 2000;
/// 每隔这么多个周期看一次有没有调用。 / Ticks between activity checks.
const SCAN: u32 = 16;

static TICKS: AtomicU64 = AtomicU64::new(0);
static NANOS: AtomicU64 = AtomicU64::new(0);
static PARKED: AtomicBool = AtomicBool::new(false);
static CLOCK: OnceLock<Thread> = OnceLock::new();
static WAKEUPS: AtomicU64 = AtomicU64::new(0);

/// 时钟走过的周期数。 / Ticks elapsed.
pub(crate) fn ticks() -> u64 {
    TICKS.load(Ordering::Relaxed)
}

/// 上一个周期走到的时刻，纳秒。读它只是一次内存读取。一个周期实际睡多久由系统定，常常比
/// [`TICK`] 长，拿周期数当毫秒会少算。
/// When the last tick happened, in nanoseconds, for the price of one memory read. The system decides
/// how long a tick really sleeps, often longer than [`TICK`], so tick counts taken as milliseconds
/// fall short.
pub(crate) fn nanos() -> u64 {
    NANOS.load(Ordering::Relaxed)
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
        calibrate();
        thread::Builder::new()
            .name("wasm_host clock".into())
            .spawn(move || run(&engine, activity))
            .expect("spawn the clock thread")
            .thread()
            .clone()
    });
}

fn run(engine: &wasmtime::Engine, activity: fn() -> (u64, bool)) {
    let started = Instant::now();
    let (mut seen, mut idle, mut since_scan) = (0, 0u32, 0u32);
    loop {
        thread::sleep(TICK);
        NANOS.store(started.elapsed().as_nanos() as u64, Ordering::Relaxed);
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

/// 从某一刻起，当前线程用掉的 CPU 时间。被别的线程抢走的时间不算在内。
/// CPU time used by this thread since some moment; time lost to preemption is excluded.
pub(crate) struct CpuTime {
    /// 单位由平台定，见 [`thread_cpu`]。 / In the platform's unit, see [`thread_cpu`].
    used: u64,
    since: Instant,
}

impl CpuTime {
    pub(crate) fn start() -> Self {
        Self {
            used: thread_cpu(),
            since: Instant::now(),
        }
    }

    /// 用掉多少纳秒。一条线程用掉的不会比过去的时间多，换算偏大时由这里压住。
    /// Nanoseconds used. A thread cannot use more than has passed, which bounds an overestimate.
    pub(crate) fn nanos(&self) -> u64 {
        let used = thread_cpu().saturating_sub(self.used);
        let wall = self.since.elapsed().as_nanos() as u64;
        #[cfg(windows)]
        let used = cycles::nanos(used, wall);
        used.min(wall)
    }
}

/// 纳秒。 / Nanoseconds.
#[cfg(unix)]
fn thread_cpu() -> u64 {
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

/// 周期数。`GetThreadTimes` 一格约 15.6 毫秒，几毫秒的预算没法用。读不到就一直是 0，只剩墙上时间的
/// 硬上限。
/// Cycles. `GetThreadTimes` advances in steps of about 15.6 ms, too coarse for a budget of a few.
/// Always 0 when it cannot be read, which leaves the hard wall-clock cap.
#[cfg(windows)]
fn thread_cpu() -> u64 {
    use std::ffi::c_void;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentThread() -> *mut c_void;
        fn QueryThreadCycleTime(thread: *mut c_void, cycles: *mut u64) -> i32;
    }
    let mut cycles = 0;
    // 当前线程的伪句柄不用关；这个函数从 Windows 7 起就有。
    // The pseudo handle needs no closing; the function exists since Windows 7.
    if unsafe { QueryThreadCycleTime(GetCurrentThread(), &mut cycles) } == 0 {
        return 0;
    }
    cycles
}

/// 没有线程 CPU 时钟的平台退回到墙上时间。 / Wall time where no thread CPU clock exists.
#[cfg(not(any(unix, windows)))]
fn thread_cpu() -> u64 {
    ticks() * TICK.as_nanos() as u64
}

/// 周期数换成时间。
///
/// `QueryThreadCycleTime` 在每次线程切换时累计，被抢走的时间不算，读一次几十纳秒。x86 上它数的是
/// 恒定频率的时间戳计数器，换算是准的。ARM 上它数核心真正走的周期，频率随节能和大小核变：换算按见过
/// 的最快速度来，核心慢下来时算出的时间偏少，预算相应放宽。开服那一刻核心可能还没提速，所以以后每次
/// 计时见到更快的都改用它。空转的组件总有 [`crate::limits::WALL_CAP_MS`] 兜底。
///
/// Cycles turned into time.
///
/// `QueryThreadCycleTime` adds up at every thread switch, so time lost to preemption is excluded,
/// and one read takes tens of nanoseconds. On x86 it counts the constant-rate time stamp counter
/// and the conversion is exact. On ARM it counts the core's own cycles, whose rate moves with
/// power saving and between big and little cores: the conversion uses the fastest rate seen, so a
/// core running slower yields less time than really passed and the budget stretches accordingly.
/// The core may not have sped up yet while the server starts, so every later measurement that sees
/// a faster rate raises it. [`crate::limits::WALL_CAP_MS`] always stops a spinning guest.
#[cfg(any(windows, test))]
mod cycles {
    use std::sync::atomic::{AtomicU64, Ordering};

    /// 见过的最快速度：每纳秒多少周期，`f64` 的位。正数的位和值同序，能直接取大的。
    /// The fastest rate seen in cycles per nanosecond, as the bits of an `f64`. Bits of positive
    /// numbers sort like the numbers.
    #[cfg(windows)]
    static RATE: AtomicU64 = AtomicU64::new(0);
    /// 比这还快的核心没有，是计数器跳了，不作数。 / No core is faster; the counter jumped, so ignore it.
    const FASTEST: f64 = 10.;
    /// 太短的一段量不准。 / Shorter spans measure badly.
    const SHORTEST: u64 = 200_000;

    #[cfg(windows)]
    pub(super) fn nanos(cycles: u64, wall: u64) -> u64 {
        convert(&RATE, cycles, wall)
    }

    pub(super) fn convert(rate: &AtomicU64, cycles: u64, wall: u64) -> u64 {
        let seen = cycles as f64 / wall.max(1) as f64;
        if wall >= SHORTEST && seen <= FASTEST {
            rate.fetch_max(seen.to_bits(), Ordering::Relaxed);
        }
        let rate = f64::from_bits(rate.load(Ordering::Relaxed));
        // 还没量过就不算它用了，只会放宽。 / Not measured yet counts as nothing used, which only stretches.
        if rate > 0. {
            (cycles as f64 / rate) as u64
        } else {
            0
        }
    }
}

/// 装载组件之前先量好，免得第一个回调替它花这 2 毫秒。空转几小段，取最快的：某一段中途被抢走，那
/// 一段只会显得慢。
/// Calibrate before any component loads, so no callback pays for these 2 ms. The fastest of a few
/// short spins counts, since one that was preempted only looks slower.
#[cfg(windows)]
fn calibrate() {
    for _ in 0..8 {
        let time = CpuTime::start();
        while time.since.elapsed() < Duration::from_micros(250) {
            std::hint::black_box(0);
        }
        time.nanos();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::hint::black_box;

    fn spin(time: Duration) {
        let started = Instant::now();
        while started.elapsed() < time {
            black_box(0);
        }
    }

    /// 睡着的时间不算，空转的时间算。 / Sleeping is free and spinning is not.
    #[test]
    fn only_time_on_a_cpu_counts() {
        #[cfg(windows)]
        calibrate();
        let time = CpuTime::start();
        thread::sleep(Duration::from_millis(60));
        let slept = time.nanos();
        assert!(slept < 10_000_000, "60 ms asleep counted as {slept} ns");

        // 机器忙时空转也会被抢走一部分，重试到有一次几乎没被打断。
        // A busy machine takes part of the spin away; retry until one ran nearly undisturbed.
        let mut most = 0;
        for _ in 0..50 {
            let time = CpuTime::start();
            spin(Duration::from_millis(20));
            let spun = time.nanos();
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
            let time = CpuTime::start();
            let mut used = 0;
            while used == 0 {
                used = time.nanos();
            }
            smallest = smallest.min(used);
        }
        assert!(smallest < 500_000, "the smallest step is {smallest} ns");
    }

    /// 换算偏了只许放宽。 / A wrong conversion may only stretch the budget.
    #[test]
    fn cycles_are_converted_at_the_fastest_rate_seen() {
        const MS: u64 = 1_000_000;
        let rate = AtomicU64::new(0);
        let nanos = |cycles, wall| cycles::convert(&rate, cycles, wall);
        // 太短，量不出来，算没用。 / Too short to measure counts as nothing.
        assert_eq!(nanos(1000, 1000), 0);
        // 在 1 GHz 的核上校准。 / Calibrated on a core at 1 GHz.
        assert_eq!(nanos(MS, MS), MS);
        // 换到 4 GHz：第一次没被打断的就把速度改过来，之后 5 毫秒里只跑了 1 毫秒的不会算成 4 毫秒。
        // Now at 4 GHz: one undisturbed span corrects the rate, after which 1 ms of work within
        // 5 ms does not count as 4.
        assert_eq!(nanos(4 * MS, MS), MS);
        assert_eq!(nanos(4 * MS, 5 * MS), MS);
        // 又慢下来只会少算。 / Slowing down again only counts less.
        assert_eq!(nanos(MS, MS), MS / 4);
        // 休眠醒来计数器跳一大截，不能从此都算成没用。
        // A counter that jumps after hibernation must not make everything count as nothing.
        nanos(1 << 60, MS);
        assert_eq!(nanos(4 * MS, MS), MS);
    }
}
