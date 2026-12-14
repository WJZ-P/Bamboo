//! 种子 0，六人从 (-2, 0) 柱按六个方向飞行。取第 3401–3784 个完成光照的柱。
//! Seed zero, six players departing chunk (-2, 0) in six directions. Lighting completions 3401–3784.

use std::time::Instant;

use mc_bamboo_core::ChunkPos;
use mc_bamboo_game::{WorldGenConfig, pipeline_bench::FlightReplay};
use mc_bamboo_world::ticket::ChunkStatus;

const STAGES: [ChunkStatus; 3] = [
    ChunkStatus::Terrain,
    ChunkStatus::Features,
    ChunkStatus::Light,
];

// 每行是 x、z 和三个任务在样本内的完成序号。回放不模拟线程等待。
// Each row lists x, z and three completion ranks in the sample. Replay excludes worker waits.
fn jobs() -> Vec<(usize, ChunkPos, usize)> {
    let mut jobs = Vec::new();
    for line in include_str!("flight.txt").lines() {
        let mut fields = line
            .split_ascii_whitespace()
            .map(|v| v.parse::<i32>().unwrap());
        let pos = ChunkPos::new(fields.next().unwrap(), fields.next().unwrap());
        for (index, rank) in fields.enumerate() {
            jobs.push((rank as usize, pos, index));
        }
    }
    jobs.sort_unstable_by_key(|job| job.0);
    jobs
}

#[cfg(unix)]
fn cpu_nanos() -> u64 {
    // SAFETY: 系统只写入本次调用提供的时间结构。
    // SAFETY: The system writes only the supplied time structure.
    let mut time: libc::timespec = unsafe { std::mem::zeroed() };
    assert_eq!(
        unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &raw mut time) },
        0
    );
    time.tv_sec as u64 * 1_000_000_000 + time.tv_nsec as u64
}

#[cfg(not(unix))]
fn cpu_nanos() -> u64 {
    0
}

pub(super) fn replay(config: &WorldGenConfig, timed: bool) -> Result<(), String> {
    let mut replay = FlightReplay::default();
    let mut totals = [[0u64; 4]; 3];
    for (_, pos, index) in jobs() {
        if !timed {
            replay.run(config, pos, STAGES[index])?;
            continue;
        }
        let start = Instant::now();
        let cpu = cpu_nanos();
        #[cfg(target_os = "macos")]
        let before = super::instructions();
        replay.run(config, pos, STAGES[index])?;
        let sum = &mut totals[index];
        #[cfg(target_os = "macos")]
        {
            sum[1] += super::instructions() - before;
        }
        sum[2] += cpu_nanos() - cpu;
        sum[3] += start.elapsed().as_nanos() as u64;
        sum[0] += 1;
    }
    if timed {
        println!("job,calls,instructions,cpu_ns,wall_ns");
        for (stage, [count, instructions, cpu, wall]) in STAGES.into_iter().zip(totals) {
            let value = |n: u64| {
                if n == 0 {
                    "NA".to_owned()
                } else {
                    n.to_string()
                }
            };
            println!(
                "{stage:?},{count},{},{},{wall}",
                value(instructions),
                value(cpu)
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    #[test]
    fn captured_flight_visits_every_stage_once_in_order() {
        let jobs = super::jobs();
        assert_eq!(jobs.len(), 384 * 3);
        let mut next = HashMap::new();
        for (expected, (rank, pos, stage)) in jobs.into_iter().enumerate() {
            assert_eq!(rank, expected);
            let index = next.entry(pos).or_insert(0);
            assert_eq!(*index, stage);
            *index += 1;
        }
        assert_eq!(next.len(), 384);
        assert!(next.values().all(|&n| n == 3));
        let signature = include_str!("flight.txt")
            .split_ascii_whitespace()
            .fold(0_u64, |v, x| {
                v.wrapping_mul(31).wrapping_add_signed(x.parse().unwrap())
            });
        assert_eq!(signature, 17_565_230_777_301_917_300);
    }
}
