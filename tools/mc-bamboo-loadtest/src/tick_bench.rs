//! `bamboo-loadtest tick-bench`：不连网、不睡节拍，在本进程里把一个机器场景推进固定的刻数，
//! 量每刻的墙钟、各阶段耗时和世界线程的分配次数。
//!
//! 世界只有一个岛、在主线程上跑（`islands = false`、`island_threads = 0`、Director 按刻推进、
//! 区块内联生成），没有玩家，所以同样的刻数每次做的事完全相同，前后两个版本可以交替对照。
//! 场景的周期输入按世界时间翻转，和 `serve` 相同。
//!
//! `bamboo-loadtest tick-bench`: no network and no pacing; advance a machine
//! scene a fixed number of ticks in-process and report wall time per tick,
//! per-phase times and world-thread allocations. One island on the main
//! thread, no players, so the same tick count does the same work every run
//! and two builds can be compared in alternation.

use std::{
    alloc::{GlobalAlloc, Layout, System},
    error::Error,
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
    time::Instant,
};

use mc_bamboo_game::{DirectorMode, World, WorldConfig};

use crate::{number_option, scenario, scenario_option};

/// 只在计时窗口里数分配；平时只多一次原子读。
///
/// Counts allocations only inside the timed window; otherwise one atomic load.
pub struct Counting;

static COUNTING: AtomicBool = AtomicBool::new(false);
static ALLOCATIONS: AtomicU64 = AtomicU64::new(0);

fn note() {
    if COUNTING.load(Ordering::Relaxed) {
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
    }
}

// SAFETY: 每个方法都把参数原样交给 `System`，只是先记一次数；`note` 不分配。
// SAFETY: every method forwards its arguments to `System` after counting once;
// `note` does not allocate.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        note();
        // SAFETY: 调用方保证了 `GlobalAlloc::alloc` 的前提。
        // SAFETY: the caller upholds the contract of `GlobalAlloc::alloc`.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        // SAFETY: `pointer` 来自上面这几个方法，也就是来自 `System`。
        // SAFETY: `pointer` came from the methods here, that is, from `System`.
        unsafe { System.dealloc(pointer, layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        note();
        // SAFETY: 同 `alloc`。
        // SAFETY: as for `alloc`.
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        note();
        // SAFETY: 同 `dealloc`，新大小由调用方保证合法。
        // SAFETY: as for `dealloc`; the caller guarantees the new size is valid.
        unsafe { System.realloc(pointer, layout, size) }
    }
}

/// 本线程用掉的 CPU 毫秒数；读不到时是 `None`。机器很忙时它比墙钟少受抢占的影响。
///
/// CPU milliseconds used by this thread, `None` where unavailable. Less
/// affected by preemption than wall time on a busy machine.
#[cfg(unix)]
fn thread_cpu_ms() -> Option<f64> {
    // SAFETY: `timespec` 全零是合法值；`clock_gettime` 只写这个结构。
    // SAFETY: an all-zero `timespec` is valid; `clock_gettime` only writes it.
    let mut time: libc::timespec = unsafe { std::mem::zeroed() };
    // SAFETY: 指针指向上面这个活着的结构。
    // SAFETY: the pointer is to the live struct above.
    if unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &raw mut time) } != 0 {
        return None;
    }
    Some(time.tv_sec as f64 * 1000.0 + time.tv_nsec as f64 / 1_000_000.0)
}

#[cfg(not(unix))]
fn thread_cpu_ms() -> Option<f64> {
    None
}

/// 整个进程到现在退休的指令数和用掉的周期数。指令数不受机器忙闲和大小核的影响，
/// 对照两个版本做了多少事最稳；读不到时是 `None`。
///
/// Instructions retired and cycles used by the whole process so far. The
/// instruction count does not depend on machine load or core type, so it is
/// the steadiest way to compare how much work two builds do.
#[cfg(target_os = "macos")]
fn process_counters() -> Option<(u64, u64)> {
    // SAFETY: `rusage_info_v4` 全是整数，全零合法；内核只写这个结构。
    // SAFETY: `rusage_info_v4` is all integers, so all-zero is valid; the kernel only writes it.
    let mut info: libc::rusage_info_v4 = unsafe { std::mem::zeroed() };
    // SAFETY: 指针指向上面这个活着的结构，大小和 `RUSAGE_INFO_V4` 对应。
    // SAFETY: the pointer is to the live struct above, sized for `RUSAGE_INFO_V4`.
    let status = unsafe {
        libc::proc_pid_rusage(
            std::process::id() as libc::c_int,
            libc::RUSAGE_INFO_V4,
            (&raw mut info).cast(),
        )
    };
    (status == 0).then_some((info.ri_instructions, info.ri_cycles))
}

#[cfg(not(target_os = "macos"))]
fn process_counters() -> Option<(u64, u64)> {
    None
}

/// 场景摆好以前最多推进这么多刻（平坦世界内联生成，一般几十刻就够）。
const MAX_SETUP_TICKS: usize = 20_000;

pub fn run(args: &[String]) -> Result<(), Box<dyn Error>> {
    let kind = scenario_option(args)?.ok_or("tick-bench needs --scenario <name>")?;
    let warm = number_option::<usize>(args, "--warm")?.unwrap_or(400);
    let ticks = number_option::<usize>(args, "--ticks")?
        .unwrap_or(2400)
        .max(1);
    let redstone_cache = args.iter().any(|arg| arg == "--redstone-cache");
    mc_bamboo_game::bench::install(scenario::configure(kind));
    let (_inbox, receiver) = mc_bamboo_game::inbound_channel();
    // 没有玩家：关掉「空服暂停」，不然 60 秒（1200 刻）以后世界就不走了。
    // No players: turn off pause-when-empty, or the world stops after 1200 ticks.
    let properties = mc_bamboo_game::server_properties::ServerProperties {
        pause_when_empty_seconds: 0,
        ..Default::default()
    };
    let config = WorldConfig {
        properties,
        islands: false,
        island_threads: 0,
        director_mode: DirectorMode::Tick,
        chunk_worker_threads: 0,
        redstone_cache,
        bench: mc_bamboo_game::bench::installed(),
        ..WorldConfig::default()
    };
    let mut world = World::new(config, receiver);
    let mut setup = 0;
    while !scenario::installed() {
        world.tick_unpaced();
        setup += 1;
        if setup >= MAX_SETUP_TICKS {
            return Err(format!("scenario not installed after {setup} ticks").into());
        }
    }
    for _ in 0..warm {
        world.tick_unpaced();
    }
    world.reset_phase_totals_unpaced();
    let mut per_tick = Vec::with_capacity(ticks);
    ALLOCATIONS.store(0, Ordering::Relaxed);
    COUNTING.store(true, Ordering::Relaxed);
    let cpu_started = thread_cpu_ms();
    let counters_started = process_counters();
    let started = Instant::now();
    for _ in 0..ticks {
        let tick_started = Instant::now();
        world.tick_unpaced();
        per_tick.push(tick_started.elapsed().as_nanos() as u64);
    }
    let wall = started.elapsed();
    let cpu = cpu_started.zip(thread_cpu_ms()).map(|(a, b)| b - a);
    let counters = counters_started.zip(process_counters()).map(
        |((instructions, cycles), (instructions_now, cycles_now))| {
            (instructions_now - instructions, cycles_now - cycles)
        },
    );
    COUNTING.store(false, Ordering::Relaxed);
    let allocations = ALLOCATIONS.load(Ordering::Relaxed);
    per_tick.sort_unstable();
    let quantile = |q: f64| {
        let index = ((per_tick.len() as f64 - 1.0) * q).round() as usize;
        per_tick[index] as f64 / 1e6
    };
    println!(
        "tick-bench scenario={} setup_ticks={setup} warm={warm} ticks={ticks} cache={redstone_cache}",
        kind.name()
    );
    println!(
        "tick ms: mean={:.4} p50={:.4} p95={:.4} p99={:.4} max={:.4}",
        wall.as_secs_f64() * 1e3 / ticks as f64,
        quantile(0.5),
        quantile(0.95),
        quantile(0.99),
        quantile(1.0),
    );
    if let Some(cpu) = cpu {
        println!("world thread cpu ms per tick: {:.4}", cpu / ticks as f64);
    }
    if let Some((instructions, cycles)) = counters {
        println!(
            "process counters per tick: instructions={:.0} cycles={:.0}",
            instructions as f64 / ticks as f64,
            cycles as f64 / ticks as f64
        );
    }
    println!(
        "allocations: total={allocations} per_tick={:.1}",
        allocations as f64 / ticks as f64
    );
    let mut phases = world.phase_totals_unpaced();
    phases.sort_by_key(|&(_, _, sum)| std::cmp::Reverse(sum));
    for (name, count, sum) in phases {
        if sum == 0 {
            continue;
        }
        println!(
            "phase {name:<26} ms_per_tick={:.4} samples={count}",
            sum as f64 / 1e6 / ticks as f64
        );
    }
    Ok(())
}
