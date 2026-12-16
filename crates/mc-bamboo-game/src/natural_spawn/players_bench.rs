//! 自然刷怪阶段随玩家数增长的手工计时（`#[ignore]`，只在 `cfg(test)` 下编译）。
//!
//! 超平坦模板区块铺一大片（区块等级关着，全部能跑），`BENCH_PLAYERS` 名生存模式玩家按
//! 6 个区块的间距排成方阵，`BENCH_MOBS` 头牛散在玩家中间。每刻跑一次 [`super::tick`]
//! 和随机刻要的 [`super::inhabited_time_chunks`]，刷出来的新生物马上删掉，生物数不变。
//!
//! ```text
//! BENCH_PLAYERS=1,20,100 cargo test -p mc-bamboo-game --release --lib natural_spawn_against_players -- --ignored --nocapture
//! ```
//!
//! Manual timing of the natural-spawn stage against the player count
//! (`#[ignore]`, `cfg(test)` only): a large patch of superflat template chunks
//! (levels off, all ticking), `BENCH_PLAYERS` survival players on a grid six
//! chunks apart and `BENCH_MOBS` cows among them. Each tick runs [`super::tick`]
//! and the [`super::inhabited_time_chunks`] the random ticks need; newly spawned
//! mobs are removed at once so the mob count stays put.

use std::{
    collections::BTreeSet,
    hash::{DefaultHasher, Hash, Hasher},
    time::Instant,
};

use mc_bamboo_core::{ChunkPos, Vec3};
use mc_bamboo_protocol::packet::play::{ClientInformation, GameMode};
use mc_bamboo_world::{column::ChunkColumn, store::ChunkStore};
use uuid::Uuid;

use crate::{inbound::PlayerId, player::Player, region::Region};

/// 玩家之间隔几个区块。
const SPACING: i32 = 6;

fn list_from_env(name: &str, default: &[usize]) -> Vec<usize> {
    std::env::var(name)
        .ok()
        .map(|raw| {
            raw.split(',')
                .filter_map(|v| v.trim().parse().ok())
                .collect()
        })
        .unwrap_or_else(|| default.to_vec())
}

fn number_from_env(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|raw| raw.parse().ok())
        .unwrap_or(default)
}

/// `players` 名玩家排成方阵，周围留 9 个区块。
fn scene(players: usize, mobs: usize) -> Region {
    let side = (players as f64).sqrt().ceil() as i32;
    let extent = (side - 1) * SPACING + 2 * 9 + 1;
    let mut store = ChunkStore::loaded();
    let template = ChunkColumn::from_template();
    for x in 0..extent {
        for z in 0..extent {
            store.load(ChunkPos::new(x - 9, z - 9), Box::new(template.clone()));
        }
    }
    let mut region = Region::new(2, 20, false);
    region.chunks = store;
    region.chunks.finish_light_updates();
    region.tick_levels.disable();
    region.random = mc_bamboo_blocks::LevelRandom::new(20_261_201);
    for index in 0..players {
        let (gx, gz) = (index as i32 % side, index as i32 / side);
        let x = f64::from(gx * SPACING * 16 + 8);
        let z = f64::from(gz * SPACING * 16 + 8);
        let id = PlayerId(index as i32 + 1);
        let player = Player::new(
            id,
            Uuid::from_u128(index as u128 + 1),
            format!("Bench{index}"),
            GameMode::Survival,
            ClientInformation::default(),
            Vec3::new(x, -60.0, z),
        );
        region.players.insert(id, Box::new(player));
    }
    let span = f64::from((side - 1) * SPACING * 16 + 16);
    let mut state = 7_u64;
    for _ in 0..mobs {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        let x = (state >> 33) as f64 % span;
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        let z = (state >> 33) as f64 % span;
        region
            .entities
            .spawn(mc_bamboo_blocks::entity::Entity::cow(Vec3::new(
                x, -60.0, z,
            )));
    }
    region
}

#[test]
#[ignore = "基准，用 release 手动跑"]
fn natural_spawn_against_players() {
    let players = list_from_env("BENCH_PLAYERS", &[1, 20, 100]);
    let mobs = number_from_env("BENCH_MOBS", 1000);
    let ticks = number_from_env("BENCH_TICKS", 200).max(1);
    for &count in &players {
        let mut region = scene(count, mobs);
        let keep: BTreeSet<_> = region.entities.iter_public().map(|e| e.uid).collect();
        let mut samples = Vec::with_capacity(ticks);
        let mut spawned = 0_usize;
        let mut signature = DefaultHasher::new();
        // 进程退休指令数，含每刻计时段外的签名和删生物（改前改后同样的活）。
        // Retired instructions of the process, including the signature and the
        // removals outside the timed part (the same work before and after a change).
        let counters = crate::world::entity_phase_bench::process_counters();
        for tick in 0..ticks + 20 {
            region.tick = region.tick.plus(1);
            let started = Instant::now();
            let chunks =
                super::tick(&mut region).unwrap_or_else(|| super::inhabited_time_chunks(&region));
            let elapsed = started.elapsed();
            std::hint::black_box(chunks);
            // 在计时段外，按每刻的生成顺序核对实体和世界随机源。
            // Outside the timed interval, fingerprint spawns in order and the world RNG.
            region.random.source().seed().hash(&mut signature);
            let fresh: Vec<_> = region
                .entities
                .iter_public()
                .filter(|e| !keep.contains(&e.uid))
                .map(|e| {
                    let pos = e.position;
                    (
                        e.uid,
                        e.kind.entity_type(),
                        pos.x.to_bits(),
                        pos.y.to_bits(),
                        pos.z.to_bits(),
                    )
                        .hash(&mut signature);
                    e.uid
                })
                .collect();
            spawned += fresh.len();
            for uid in fresh {
                region.entities.remove(uid);
            }
            if tick >= 20 {
                samples.push(elapsed.as_nanos() as u64);
            }
        }
        let instructions = counters
            .zip(crate::world::entity_phase_bench::process_counters())
            .map_or(0, |(before, after)| after.0 - before.0);
        samples.sort_unstable();
        let mean = samples.iter().sum::<u64>() as f64 / samples.len() as f64 / 1e6;
        println!(
            "players={count} mobs={mobs} chunks={}: median {:.3} ms mean {mean:.3} ms p90 {:.3} ms p99 {:.3} ms, spawned {spawned} signature={:016x} instructions={instructions}",
            region.chunks.loaded_positions().len(),
            samples[samples.len() / 2] as f64 / 1e6,
            samples[samples.len() * 9 / 10] as f64 / 1e6,
            samples[(samples.len() * 99).div_ceil(100) - 1] as f64 / 1e6,
            signature.finish(),
        );
    }
}
