use super::{Duration, Instant, World, process_cpu_ms, request_chunks, thread_cpu_ms};
use mc_bamboo_core::ChunkPos;
use mc_bamboo_game::pipeline_bench;
use mc_bamboo_world::ticket::{FULL_CHUNK_LEVEL, PLAYER_TICKET_LEVEL};

#[derive(Clone, Copy, Debug)]
pub(super) enum Mode {
    Reply,
    Paced,
}

#[derive(Default)]
struct Settle {
    delivered: usize,
    ticks: usize,
    no_reply_waits: usize,
    /// 被动等待：整刻的 sleep / 等回执，以及子刻续派里阻塞在池回执上的时间。
    /// Passive waits: whole-tick sleeps / reply waits plus the time subtick
    /// dispatch spends blocked on pool replies.
    wait: Duration,
    /// S4 子刻续派的轮数与其中被动阻塞的时间（后者已计入 `wait`）。
    /// S4 subtick dispatch rounds and their passive blocked time (already in `wait`).
    subtick_rounds: usize,
    subtick_blocked: Duration,
}

fn settle(world: &mut World, positions: &[ChunkPos], mode: Mode, s4: bool) -> Settle {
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
                next_tick += Duration::from_millis(50);
            }
        }
        stats.delivered += world.tick_unpaced();
        stats.ticks += 1;
        if positions.iter().all(|&pos| world.is_chunk_loaded(pos)) && world.compute_in_flight() == 0
        {
            return stats;
        }
        assert!(Instant::now() < deadline, "pipeline did not settle");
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
        settle(world, &full, Mode::Reply, false).delivered,
        full.len()
    );
}

pub(super) fn run(
    world: &mut World,
    positions: &[ChunkPos],
    threads: usize,
    label: &str,
    mode: Mode,
    full_only: bool,
    s4: bool,
) {
    let full = full_frontier(positions, full_only);
    let process_before = process_cpu_ms();
    let cpu_before = thread_cpu_ms();
    let (empty_before, job_before) = world.pipeline_bench_pool_stats();
    let started = Instant::now();
    pipeline_bench::start();
    request_chunks(world, positions, full_only);
    let stats = settle(world, &full, mode, s4);
    // `settle` 返回时 `full` 里每个区块都已加载、池已排空。S4 开着时交付发生在子刻
    // `pump` 里，整刻的每刻交付计数器是 0，所以交付数一律用 `full.len()`；S0 关着时
    // 顺手校验原来的逐刻计数也等于它。
    // `settle` returns only when every position in `full` is loaded and the pool
    // is drained. With S4 on, deliveries happen in subtick `pump`s, so the
    // per-tick counter is 0; use `full.len()` as the delivery count in both
    // cases, and check the S0 per-tick count still matches when S4 is off.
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
    println!(
        ",pool_cpu_per_delivered_ms={:.4},pool_job_ms={:.4},pool_empty_ms={:.4},pool_residual_ms={:.4},\
         pool_job_pct={:.3},pool_empty_pct={:.3}",
        pool_cpu_ms / n,
        per_chunk(job),
        per_chunk(empty),
        per_chunk(residual),
        job.as_secs_f64() / worker_capacity.as_secs_f64() * 100.0,
        empty.as_secs_f64() / worker_capacity.as_secs_f64() * 100.0,
    );
}
