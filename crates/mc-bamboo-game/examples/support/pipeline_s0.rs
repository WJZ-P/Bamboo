use super::{Duration, Instant, World, process_cpu_ms, request_chunks, thread_cpu_ms};
use mc_bamboo_core::ChunkPos;
use mc_bamboo_game::pipeline_bench;
use mc_bamboo_world::director::DriveStats;
use mc_bamboo_world::ticket::{FULL_CHUNK_LEVEL, PLAYER_TICKET_LEVEL};

#[path = "pipeline_s0/pacing.rs"]
mod pacing;
use pacing::{PacedTicks, TICK_PERIOD};

#[derive(Clone, Copy, Debug)]
pub(super) enum Mode {
    Reply,
    Paced,
}

#[derive(Clone, Copy)]
pub(super) struct Schedule {
    pub(super) mode: Mode,
    /// Director 线程模式：等待窗口里把宿主借给 Director 线程。
    /// Director-thread mode: lend the host during wait windows.
    pub(super) director_thread: bool,
    pub(super) tick_load: Duration,
}

#[derive(Default)]
struct Settle {
    delivered: usize,
    ticks: usize,
    no_reply_waits: usize,
    /// 被动等待：整刻的 sleep / 等回执。
    ///
    /// Passive waits: whole-tick sleeps / reply waits.
    wait: Duration,
    paced_ticks: PacedTicks,
}

fn settle(world: &mut World, positions: &[ChunkPos], schedule: Schedule) -> Settle {
    if schedule.director_thread {
        return settle_director(world, positions, schedule);
    }
    let Schedule {
        mode, tick_load, ..
    } = schedule;
    let mut stats = Settle::default();
    let mut next_tick = Instant::now();
    let deadline = next_tick + Duration::from_secs(1800);
    loop {
        let before_wait = Instant::now();
        match mode {
            Mode::Reply => {
                if !world.pipeline_bench_wait(Duration::from_millis(100)) {
                    stats.no_reply_waits += 1;
                }
                stats.wait += before_wait.elapsed();
            }
            Mode::Paced => {
                let idle = next_tick.saturating_duration_since(before_wait);
                std::thread::sleep(idle);
                stats.wait += before_wait.elapsed();
            }
        }
        let tick_start = Instant::now();
        stats.delivered += world.tick_unpaced();
        if matches!(mode, Mode::Paced) {
            run_tick_load(tick_load);
            stats
                .paced_ticks
                .record(next_tick, tick_start, Instant::now());
            next_tick += TICK_PERIOD;
        }
        stats.ticks += 1;
        if positions.iter().all(|&pos| world.is_chunk_loaded(pos)) && world.compute_in_flight() == 0
        {
            return stats;
        }
        assert!(Instant::now() < deadline, "pipeline did not settle");
    }
}

/// Director 线程模式的 settle：等待窗口（以及 `--paced-load-us` 合成忙等）里
/// 把宿主借给 Director 线程，整刻 `tick_unpaced` 之前收回。回执由 Director 线程
/// 收，世界线程在这个窗口里只睡，不调 `pipeline_bench_wait`
/// （它要用真宿主）。收尾的排空判定在两个收回之后做，看到的是真宿主。
///
/// Settle for Director-thread mode: lend the host during the wait window (and
/// the `--paced-load-us` synthetic busy wait), recall before each whole
/// `tick_unpaced`. The Director thread collects replies, so the world thread
/// only sleeps here and never calls `pipeline_bench_wait`
/// (it needs the real host). The settle check runs after both recalls, on the
/// real host.
fn settle_director(world: &mut World, positions: &[ChunkPos], schedule: Schedule) -> Settle {
    let Schedule {
        mode, tick_load, ..
    } = schedule;
    let mut stats = Settle::default();
    let mut next_tick = Instant::now();
    let deadline = next_tick + Duration::from_secs(1800);
    loop {
        // 等待窗口：宿主借出，Director 线程在窗口里收回执 / 续派。
        // Wait window: host lent; the Director thread pumps replies.
        world.lend_director();
        let before_wait = Instant::now();
        match mode {
            Mode::Reply => {
                // 回执驱动的基线里这里阻塞等一份回执；Director 线程模式下世界
                // 线程只给它一小段窗口，回执由它自己收。
                // The reply baseline blocks for a reply here; in Director mode
                // the world thread only gives it a short window.
                std::thread::sleep(Duration::from_millis(1));
            }
            Mode::Paced => {
                let idle = next_tick.saturating_duration_since(before_wait);
                std::thread::sleep(idle);
            }
        }
        stats.wait += before_wait.elapsed();
        // 整刻之前收回：外发簿在 `tick_unpaced` 的宿主入口里按序重放。
        // Recall before the whole tick: the ledger is replayed at the host
        // entry point inside `tick_unpaced`.
        world.recall_director();

        let tick_start = Instant::now();
        stats.delivered += world.tick_unpaced();
        if matches!(mode, Mode::Paced) {
            // 合成忙等模拟「模拟在 tick 线程上跑、主控在等」：也借出宿主。
            // The synthetic busy wait models "simulation on the tick thread,
            // master waiting": lend the host during it too.
            if !tick_load.is_zero() {
                world.lend_director();
                run_tick_load(tick_load);
                world.recall_director();
            }
            stats
                .paced_ticks
                .record(next_tick, tick_start, Instant::now());
            next_tick += TICK_PERIOD;
        }
        stats.ticks += 1;
        // 两次收回之后宿主是真宿主，排空判定看到的是它的在途任务数。
        // After both recalls the real host is back, so the drain check sees
        // its real in-flight count.
        if positions.iter().all(|&pos| world.is_chunk_loaded(pos)) && world.compute_in_flight() == 0
        {
            return stats;
        }
        assert!(Instant::now() < deadline, "pipeline did not settle");
    }
}

fn run_tick_load(load: Duration) {
    if !load.is_zero() {
        // 只占用世界线程，不触碰任何世界状态；抢占时间也会消耗墙钟预算。
        // Occupy only the world thread without touching world state; preemption
        // also consumes the wall-clock budget.
        let started = Instant::now();
        while started.elapsed() < load {
            std::hint::spin_loop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn synthetic_load_consumes_its_wall_clock_budget() {
        let budget = Duration::from_millis(1);
        let start = Instant::now();
        run_tick_load(budget);
        assert!(start.elapsed() >= budget);
    }
}

fn full_frontier(positions: &[ChunkPos], full_only: bool) -> Vec<ChunkPos> {
    // 强加载票按八邻传播；也等外围达到 FULL 的区块，不只等请求的中心格。
    // Forced tickets spread in eight directions; include the surrounding FULL columns.
    let radius = if full_only {
        0
    } else {
        FULL_CHUNK_LEVEL - PLAYER_TICKET_LEVEL
    };
    let low = positions.first().expect("nonempty square");
    let high = positions.last().expect("nonempty square");
    (low.x - radius..=high.x + radius)
        .flat_map(|x| (low.z - radius..=high.z + radius).map(move |z| ChunkPos::new(x, z)))
        .collect()
}

pub(super) fn warm(world: &mut World, positions: &[ChunkPos], full_only: bool) {
    let full = full_frontier(positions, full_only);
    // 暖机始终用 S0 的回执驱动基线，保证 on/off 两次测量起于同样的池状态。
    // Warm up with the S0 reply-driven baseline so on/off runs start from the
    // same pool state.
    assert_eq!(
        settle(
            world,
            &full,
            Schedule {
                mode: Mode::Reply,
                director_thread: false,
                tick_load: Duration::ZERO,
            },
        )
        .delivered,
        full.len()
    );
}

pub(super) fn run(
    world: &mut World,
    positions: &[ChunkPos],
    threads: usize,
    label: &str,
    full_only: bool,
    schedule: Schedule,
) {
    let Schedule {
        mode,
        director_thread,
        tick_load,
    } = schedule;
    let full = full_frontier(positions, full_only);
    let process_before = process_cpu_ms();
    let cpu_before = thread_cpu_ms();
    let (empty_before, job_before) = world.pipeline_bench_pool_stats();
    let dispatch_before = world.pipeline_bench_drive_stats();
    let started = Instant::now();
    pipeline_bench::start();
    request_chunks(world, positions, full_only);
    let stats = settle(world, &full, schedule);
    // `settle` 返回时 `full` 里每个区块都已加载、池已排空。Director 线程开着时
    // 有些交付可能发生在整刻计数之外，因此用 `full.len()`；关着时额外校验逐刻计数。
    // `settle` returns only when every position in `full` is loaded and the pool
    // is drained. Director-thread deliveries may fall outside the tick counters,
    // so use `full.len()`; with it off also check the tick count.
    if !director_thread {
        assert_eq!(stats.delivered, full.len());
    }
    let n = full.len() as f64;
    let wall = started.elapsed();
    let (empty, job) = world.pipeline_bench_pool_stats();
    let fields = pipeline_bench::stop().fields();
    let world_cpu_ms = thread_cpu_ms() - cpu_before;
    let pool_cpu_ms = (process_cpu_ms() - process_before - world_cpu_ms).max(0.0);
    let phase_sum = fields.iter().map(|(_, t)| *t).sum::<Duration>();
    let work = wall - stats.wait;
    let other = work.saturating_sub(phase_sum);
    let worker_capacity = wall * u32::try_from(threads).expect("worker count");
    let empty = empty - empty_before;
    let job = job - job_before;
    let residual = worker_capacity.saturating_sub(empty + job);
    let per_chunk = |d: Duration| 1000.0 * d.as_secs_f64() / n;
    print!(
        "{label},mode={mode:?},director_thread={},threads={threads},requested={},\
         delivered={},ticks={},no_reply_waits={},\
         wall_s={:.6},delivered_per_s={:.3},world_work_ms={:.4},world_other_ms={:.4},\
         world_cpu_per_delivered_ms={:.4},world_wait_ms={:.4}",
        director_thread as u8,
        positions.len(),
        n as usize,
        stats.ticks,
        stats.no_reply_waits,
        wall.as_secs_f64(),
        n / wall.as_secs_f64(),
        per_chunk(work),
        per_chunk(other),
        world_cpu_ms / n,
        per_chunk(stats.wait),
    );
    for (label, time) in &fields {
        print!(",{label}_ms={:.4}", per_chunk(*time));
    }
    print!(
        ",pool_cpu_per_delivered_ms={:.4},pool_job_ms={:.4},pool_empty_ms={:.4},pool_residual_ms={:.4},\
         pool_job_pct={:.3},pool_empty_pct={:.3}",
        pool_cpu_ms / n,
        per_chunk(job),
        per_chunk(empty),
        per_chunk(residual),
        job.as_secs_f64() / worker_capacity.as_secs_f64() * 100.0,
        empty.as_secs_f64() / worker_capacity.as_secs_f64() * 100.0,
    );
    if matches!(mode, Mode::Paced) {
        print!(",paced_load_us={}", tick_load.as_micros());
    }
    // 收回等待的剖析器直方图（微秒）：p50 / p95 / p99 / max，关开关时恒为 0。
    // Profiler histogram of recall waits (microseconds): p50 / p95 / p99 / max,
    // all zero with the switch off.
    let (p50, p95, p99, max) = world.director_recall_wait_us();
    print!(
        ",recall_wait_p50_us={p50},recall_wait_p95_us={p95},\
         recall_wait_p99_us={p99},recall_wait_max_us={max}"
    );
    stats.paced_ticks.print_fields();
    print_dispatch(
        dispatch_before,
        world.pipeline_bench_drive_stats(),
        n,
        worker_capacity,
    );
}

type Dispatch = (DriveStats, Duration);

/// Director 的派单计数：次数是测量窗内的增量，`features` 在途峰值含预热那一片。
/// 最后一项是有回执还没被世界线程收走时的空队列等活，百分比按池线程数 × 墙钟归一。
///
/// The Director's dispatch counters: counts are deltas over the measured window
/// and the `features` in-flight peak includes the warm-up square. The last item
/// is the empty-queue wait while a reply is not collected by the world thread
/// yet; its percentage is of pool threads × wall clock.
fn print_dispatch(before: Dispatch, after: Dispatch, delivered: f64, capacity: Duration) {
    let (drive0, idle0) = before;
    let (drive, idle) = after;
    let unprocessed = idle - idle0;
    println!(
        ",drives={},quota_deferrals={},skip_limit_hits={},features_in_flight_peak={},\
         unprocessed_idle_ms={:.4},unprocessed_idle_pct={:.3}",
        drive.drives - drive0.drives,
        drive.quota_deferrals - drive0.quota_deferrals,
        drive.skip_limit_hits - drive0.skip_limit_hits,
        drive.features_in_flight_peak,
        1000.0 * unprocessed.as_secs_f64() / delivered,
        unprocessed.as_secs_f64() / capacity.as_secs_f64() * 100.0,
    );
}
