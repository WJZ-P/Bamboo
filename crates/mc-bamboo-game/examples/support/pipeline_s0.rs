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
    let Schedule {
        mode,
        s4,
        tick_load,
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
    // `settle` 返回时 `full` 里每个区块都已加载、池已排空。S4 开着时有些交付
    // 可能发生在整刻计数之外，因此用 `full.len()`；关着时额外校验逐刻计数。
    // `settle` returns only when every position in `full` is loaded and the pool
    // is drained. Some S4 deliveries may fall outside the tick counters, so
    // use `full.len()`; also check the tick counters with S4 off.
    if !s4 {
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
        "{label},mode={mode:?},s4={},threads={threads},requested={},delivered={},ticks={},\
         no_reply_waits={},subtick_rounds={},subtick_wait_ms={:.4},wall_s={:.6},\
         delivered_per_s={:.3},world_work_ms={:.4},world_other_ms={:.4},\
         world_cpu_per_delivered_ms={:.4},world_wait_ms={:.4}",
        s4 as u8,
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
    stats.paced_ticks.print_fields();
    println!();
}
