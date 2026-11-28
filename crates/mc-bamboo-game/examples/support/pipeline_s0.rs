use super::{Duration, Instant, World, process_cpu_ms, request_chunks, thread_cpu_ms};
use mc_bamboo_core::ChunkPos;
use mc_bamboo_game::pipeline_bench;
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
    pub(super) s4: bool,
    /// Director 线程模式：等待窗口里把宿主借给 Director 线程，代替 `--s4`。
    /// Director-thread mode: lend the host during wait windows, replacing `--s4`.
    pub(super) director_thread: bool,
    pub(super) tick_load: Duration,
}

#[derive(Default)]
struct Settle {
    delivered: usize,
    ticks: usize,
    no_reply_waits: usize,
    /// 被动等待：整刻的 sleep / 等回执，以及子刻续派里阻塞在池回执上的时间。
    ///
    /// Passive waits: whole-tick sleeps / reply waits plus the time subtick
    /// dispatch spends blocked on pool replies.
    wait: Duration,
    /// S4 子刻续派的轮数与其中被动阻塞的时间（后者已计入 `wait`）。
    ///
    /// S4 subtick dispatch rounds and their passive blocked time (already in `wait`).
    subtick_rounds: usize,
    subtick_blocked: Duration,
    paced_ticks: PacedTicks,
}

fn settle(world: &mut World, positions: &[ChunkPos], schedule: Schedule) -> Settle {
    if schedule.director_thread {
        return settle_director(world, positions, schedule);
    }
    let Schedule {
        mode,
        s4,
        tick_load,
        ..
    } = schedule;
    let mut stats = Settle::default();
    let mut next_tick = Instant::now();
    let deadline = next_tick + Duration::from_secs(1800);
    loop {
        let before_wait = Instant::now();
        match mode {
            Mode::Reply => {
                if s4 {
                    // S4：在等待窗口里回执即派，跑完整刻前先把能派的依赖波次派出去。
                    // S4: dispatch on reply inside the wait window before the full tick.
                    let (rounds, blocked) = world.s4_subtick_dispatch(Duration::from_millis(100));
                    stats.subtick_rounds += rounds;
                    stats.subtick_blocked += blocked;
                    // 只有被动阻塞算等待，窗口里的续派是做事。
                    // Only the passive block counts as waiting; dispatch is work.
                    stats.wait += blocked;
                } else {
                    if !world.pipeline_bench_wait(Duration::from_millis(100)) {
                        stats.no_reply_waits += 1;
                    }
                    stats.wait += before_wait.elapsed();
                }
            }
            Mode::Paced => {
                let idle = next_tick.saturating_duration_since(before_wait);
                if s4 {
                    // S4：把 50 ms 空闲窗口用来续派，而不是空睡；正式整刻仍落在节拍点上。
                    // S4: fill the 50 ms idle window with dispatch instead of
                    // sleeping; the formal full tick still lands on the beat.
                    let (rounds, blocked) = world.s4_subtick_dispatch(idle);
                    stats.subtick_rounds += rounds;
                    stats.subtick_blocked += blocked;
                    stats.wait += blocked;
                    // 池子提前排空时，仍等到刻边界；不要把空闲窗口借给模拟。
                    // If the pool drains early, still wait for the tick boundary.
                    let before_sleep = Instant::now();
                    let remaining = next_tick.saturating_duration_since(before_sleep);
                    if !remaining.is_zero() {
                        std::thread::sleep(remaining);
                        stats.wait += before_sleep.elapsed();
                    }
                } else {
                    std::thread::sleep(idle);
                    stats.wait += before_wait.elapsed();
                }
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
/// 收，世界线程在这个窗口里只睡，不调 `pipeline_bench_wait` / `s4_subtick_dispatch`
/// （那两个要用真宿主）。收尾的排空判定在两个收回之后做，看到的是真宿主。
///
/// Settle for Director-thread mode: lend the host during the wait window (and
/// the `--paced-load-us` synthetic busy wait), recall before each whole
/// `tick_unpaced`. The Director thread collects replies, so the world thread
/// only sleeps here and never calls `pipeline_bench_wait` / `s4_subtick_dispatch`
/// (both need the real host). The settle check runs after both recalls, on the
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
                s4: false,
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
        s4,
        director_thread,
        tick_load,
    } = schedule;
    let full = full_frontier(positions, full_only);
    let process_before = process_cpu_ms();
    let cpu_before = thread_cpu_ms();
    let (empty_before, job_before) = world.pipeline_bench_pool_stats();
    let started = Instant::now();
    pipeline_bench::start();
    request_chunks(world, positions, full_only);
    let stats = settle(world, &full, schedule);
    // `settle` 返回时 `full` 里每个区块都已加载、池已排空。S4 / Director 线程
    // 开着时有些交付可能发生在整刻计数之外，因此用 `full.len()`；都关着时
    // 额外校验逐刻计数。
    // `settle` returns only when every position in `full` is loaded and the pool
    // is drained. S4 / Director-thread deliveries may fall outside the tick
    // counters, so use `full.len()`; with both off also check the tick count.
    if !s4 && !director_thread {
        assert_eq!(stats.delivered, full.len());
    }
    let n = full.len() as f64;
    let wall = started.elapsed();
    let (empty, job) = world.pipeline_bench_pool_stats();
    let fields = pipeline_bench::stop().fields();
    let world_cpu_ms = thread_cpu_ms() - cpu_before;
    let pool_cpu_ms = (process_cpu_ms() - process_before - world_cpu_ms).max(0.0);
    // `wait` 已含子刻续派的被动阻塞；把它从 dispatch 段里扣掉，让 `work` 与阶段和
    // 用同一套口径（否则那段阻塞会被重复算进做事时间）。`collect_compute` 的排序 /
    // 造事件那一小段也算进了 blocked，是保守近似。
    // `wait` already includes the subtick passive block; subtract it from the
    // dispatch phase so `work` and the phase sum share one accounting (otherwise
    // that block would be double-counted as work). The small active part of
    // `collect_compute` (sorting / event building) is also in `blocked`: a
    // conservative approximation.
    let adjusted: Vec<(&str, Duration)> = fields
        .iter()
        .map(|(name, time)| {
            let t = if *name == "dispatch" {
                time.saturating_sub(stats.subtick_blocked)
            } else {
                *time
            };
            (*name, t)
        })
        .collect();
    let phase_sum = adjusted.iter().map(|(_, t)| *t).sum::<Duration>();
    let work = wall - stats.wait;
    let other = work.saturating_sub(phase_sum);
    let worker_capacity = wall * u32::try_from(threads).expect("worker count");
    let empty = empty - empty_before;
    let job = job - job_before;
    let residual = worker_capacity.saturating_sub(empty + job);
    let per_chunk = |d: Duration| 1000.0 * d.as_secs_f64() / n;
    print!(
        "{label},mode={mode:?},s4={},director_thread={},threads={threads},requested={},\
         delivered={},ticks={},no_reply_waits={},subtick_rounds={},subtick_wait_ms={:.4},\
         wall_s={:.6},delivered_per_s={:.3},world_work_ms={:.4},world_other_ms={:.4},\
         world_cpu_per_delivered_ms={:.4},world_wait_ms={:.4}",
        s4 as u8,
        director_thread as u8,
        positions.len(),
        n as usize,
        stats.ticks,
        stats.no_reply_waits,
        stats.subtick_rounds,
        per_chunk(stats.subtick_blocked),
        wall.as_secs_f64(),
        n / wall.as_secs_f64(),
        per_chunk(work),
        per_chunk(other),
        world_cpu_ms / n,
        per_chunk(stats.wait),
    );
    for (label, time) in &adjusted {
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
    println!();
}
