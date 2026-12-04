//! 刷怪候选收集的手工微基准（`#[ignore]`，只在 `cfg(test)` 下编译）：按列区间合并的写法
//! 和逐格扫方形的老写法（[`super::reference`]）交替跑（A/B/A/B），先比完整的有序向量。
//!
//! 37×37 已加载、区块等级全开的区块图（正式运行的口径），`RUNS_BENCH_PLAYERS` 名玩家
//! （含旁观者、非整数坐标；一两个人时全是生存模式）散在原点附近 `RUNS_BENCH_SPREADS`
//! 格见方里，每种写法每轮
//! `RUNS_BENCH_CALLS` 次。报两个数：单次收集，以及一刻的总账（老写法刷怪和居住时间
//! 各收集一次，现在只收集一次、随机刻阶段复用）。
//!
//! ```text
//! cargo test -p mc-bamboo-game --release --lib spawning_runs_against_layouts -- --ignored --nocapture
//! ```
//!
//! Manual micro benchmark of the spawning-candidate collection (`#[ignore]`,
//! `cfg(test)` only): the per-column runs against the old cell-by-cell scan
//! ([`super::reference`]), alternating A/B/A/B after comparing whole ordered vectors.
//! A 37×37 loaded patch with all chunk levels on (as in production), players
//! (spectators and fractional coordinates included) spread around the origin. Two
//! numbers: one collection, and a tick's total (the old code collected for spawning
//! and for inhabited time; now once, reused by the random-tick stage).

use std::time::Instant;

use mc_bamboo_core::ChunkPos;
use mc_bamboo_world::director::Desired;

use super::tests::{lcg, scatter_players};
use crate::region::Region;

fn list_from_env(name: &str, default: &[u64]) -> Vec<u64> {
    std::env::var(name)
        .ok()
        .map(|raw| {
            raw.split(',')
                .filter_map(|v| v.trim().parse().ok())
                .collect()
        })
        .unwrap_or_else(|| default.to_vec())
}

/// 37×37 全部加载、全部交付到能跑实体的等级。
/// 37×37 chunks, all loaded and delivered at entity-ticking levels.
fn full_island() -> Region {
    let template = mc_bamboo_world::column::ChunkColumn::from_template();
    let mut store = mc_bamboo_world::store::ChunkStore::loaded();
    let mut delivered = Vec::new();
    for x in -18..=18 {
        for z in -18..=18 {
            let pos = ChunkPos::new(x, z);
            store.load(pos, Box::new(template.clone()));
            delivered.push((pos, Desired::new(31, 31)));
        }
    }
    let mut region = Region::new(10, 200, false);
    region.chunks = store;
    region.tick_levels = crate::tick_levels::TickLevels::new(true);
    region.tick_levels.deliver(delivered);
    region
}

fn time(calls: u64, mut f: impl FnMut() -> usize) -> f64 {
    let mut sink = 0;
    let started = Instant::now();
    for _ in 0..calls {
        sink += f();
    }
    std::hint::black_box(sink);
    started.elapsed().as_secs_f64() * 1e6 / calls as f64
}

#[test]
#[ignore = "基准，用 release 手动跑"]
fn spawning_runs_against_layouts() {
    let players = list_from_env("RUNS_BENCH_PLAYERS", &[1, 2, 80]);
    let spreads = list_from_env("RUNS_BENCH_SPREADS", &[24, 200, 800]);
    let calls = list_from_env("RUNS_BENCH_CALLS", &[250])[0];
    let mut region = full_island();
    for &count in &players {
        for &spread in &spreads {
            let mut next = lcg(20_261_203 + spread);
            scatter_players(
                &mut region,
                ChunkPos::new(0, 0),
                count as usize,
                spread,
                &mut next,
            );
            if count <= 2 {
                // 一两个人的场景量的是有人在刷怪时的开销，不让旁观者把它变成空跑。
                // With one or two players measure real collection, not an all-spectator
                // no-op.
                for player in region.players.values_mut() {
                    player.game_mode = mc_bamboo_protocol::packet::play::GameMode::Survival;
                }
            }
            let new = super::spawning_chunks(&region);
            assert_eq!(new, super::reference::spawning_chunks(&region));
            assert_eq!(new, super::inhabited_time_chunks(&region));
            assert_eq!(new, super::reference::inhabited_time_chunks(&region));
            // 预热。
            // Warm up.
            for _ in 0..20 {
                std::hint::black_box(super::reference::spawning_chunks(&region));
                std::hint::black_box(super::spawning_chunks(&region));
            }
            let mut once = Vec::new();
            let mut tick = Vec::new();
            for _ in 0..2 {
                let a = time(calls, || super::reference::spawning_chunks(&region).len());
                let b = time(calls, || super::spawning_chunks(&region).len());
                once.push((a, b));
                let a = time(calls, || {
                    super::reference::spawning_chunks(&region).len()
                        + super::reference::inhabited_time_chunks(&region).len()
                });
                let b = time(calls, || super::spawning_chunks(&region).len());
                tick.push((a, b));
            }
            println!(
                "players={count} spread={spread} unique={}: one collection A1 {:.3} -> B1 {:.3}, A2 {:.3} -> B2 {:.3} µs; per tick A1 {:.3} -> B1 {:.3}, A2 {:.3} -> B2 {:.3} µs",
                new.len(),
                once[0].0,
                once[0].1,
                once[1].0,
                once[1].1,
                tick[0].0,
                tick[0].1,
                tick[1].0,
                tick[1].1,
            );
        }
    }
}
