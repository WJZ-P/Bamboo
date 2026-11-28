use super::{Duration, Instant, World, process_cpu_ms, request_chunks, thread_cpu_ms};
use mc_bamboo_core::ChunkPos;
use mc_bamboo_game::pipeline_bench::{self, BlockedWait};
use mc_bamboo_world::director::DriveStats;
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
    wait: Duration,
}

fn settle(world: &mut World, positions: &[ChunkPos], mode: Mode) -> Settle {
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
            }
            Mode::Paced => {
                std::thread::sleep(next_tick.saturating_duration_since(before_wait));
                next_tick += Duration::from_millis(50);
            }
        }
        stats.wait += before_wait.elapsed();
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
    assert_eq!(settle(world, &full, Mode::Reply).delivered, full.len());
}

pub(super) fn run(
    world: &mut World,
    positions: &[ChunkPos],
    threads: usize,
    label: &str,
    mode: Mode,
    full_only: bool,
) {
    let full = full_frontier(positions, full_only);
    let process_before = process_cpu_ms();
    let cpu_before = thread_cpu_ms();
    let (empty_before, job_before) = world.pipeline_bench_pool_stats();
    let exclusion_before = world.pipeline_bench_drive_stats();
    let started = Instant::now();
    pipeline_bench::start();
    request_chunks(world, positions, full_only);
    let stats = settle(world, &full, mode);
    assert_eq!(stats.delivered, full.len());
    let wall = started.elapsed();
    let (empty, job) = world.pipeline_bench_pool_stats();
    let fields = pipeline_bench::stop().fields();
    let world_cpu_ms = thread_cpu_ms() - cpu_before;
    let pool_cpu_ms = (process_cpu_ms() - process_before - world_cpu_ms).max(0.0);
    let work = wall - stats.wait;
    let other = work - fields.iter().map(|(_, time)| *time).sum::<Duration>();
    let worker_capacity = wall * u32::try_from(threads).expect("worker count");
    let empty = empty - empty_before;
    let job = job - job_before;
    let residual = worker_capacity.saturating_sub(empty + job);
    let n = stats.delivered as f64;
    let per_chunk = |d: Duration| 1000.0 * d.as_secs_f64() / n;
    print!(
        "{label},mode={mode:?},threads={threads},requested={},delivered={},ticks={},\
         no_reply_waits={},wall_s={:.6},delivered_per_s={:.3},world_work_ms={:.4},\
         world_other_ms={:.4},world_cpu_per_delivered_ms={:.4},world_wait_ms={:.4}",
        positions.len(),
        stats.delivered,
        stats.ticks,
        stats.no_reply_waits,
        wall.as_secs_f64(),
        n / wall.as_secs_f64(),
        per_chunk(work),
        per_chunk(other),
        world_cpu_ms / n,
        per_chunk(stats.wait),
    );
    for (label, time) in fields {
        print!(",{label}_ms={:.4}", per_chunk(time));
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
    print_exclusion(
        exclusion_before,
        world.pipeline_bench_drive_stats(),
        n,
        worker_capacity,
    );
}

type Exclusion = (DriveStats, BlockedWait);

/// 写范围互斥的计数：次数是测量窗内的增量，两个峰值含预热那一片。空等三段见
/// `pipeline_bench::BlockedWait`，百分比按池线程数 × 墙钟归一。
///
/// Write-range exclusion counters: counts are deltas over the measured window and
/// the two peaks include the warm-up square. See `pipeline_bench::BlockedWait`
/// for the three idle parts; percentages are of pool threads × wall clock.
fn print_exclusion(before: Exclusion, after: Exclusion, delivered: f64, capacity: Duration) {
    let (drive0, idle0) = before;
    let (drive, idle) = after;
    let intervals = drive.write_blocked_intervals - drive0.write_blocked_intervals;
    let waited = drive.write_blocked_wait - drive0.write_blocked_wait;
    let parts = [
        idle.settled - idle0.settled,
        idle.stale - idle0.stale,
        idle.unprocessed - idle0.unprocessed,
    ];
    print!(
        ",drives={},write_deferrals={},quota_deferrals={},skip_limit_hits={},\
         drives_left_blocked={},write_blocked_intervals={intervals},\
         write_blocked_mean_ms={:.3},write_blocked_peak={},features_in_flight_peak={}",
        drive.drives - drive0.drives,
        drive.write_deferrals - drive0.write_deferrals,
        drive.quota_deferrals - drive0.quota_deferrals,
        drive.skip_limit_hits - drive0.skip_limit_hits,
        drive.drives_left_blocked - drive0.drives_left_blocked,
        1000.0 * waited.as_secs_f64() / intervals.max(1) as f64,
        drive.write_blocked_peak,
        drive.features_in_flight_peak,
    );
    for (label, part) in ["excl_idle_settled", "excl_idle_stale", "unprocessed_idle"]
        .into_iter()
        .zip(parts)
    {
        print!(
            ",{label}_ms={:.4},{label}_pct={:.3}",
            1000.0 * part.as_secs_f64() / delivered,
            part.as_secs_f64() / capacity.as_secs_f64() * 100.0,
        );
    }
    println!();
}
