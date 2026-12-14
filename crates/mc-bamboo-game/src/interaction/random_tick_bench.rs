//! 随机刻阶段的手工计时（`#[ignore]`，只在 `cfg(test)` 下编译）。
//!
//! 一个岛里放 `BENCH_SIDE²` 个超平坦模板区块（草方块那一段会随机刻），同一份二进制里
//! 交替跑「逐区块各建一次方块世界」的老写法和现在 [`super::run_random_ticks`] 的写法
//! （整个阶段一个方块世界），报每区块的纳秒数。两边取数顺序相同。
//!
//! ```text
//! cargo test -p mc-bamboo-game --release --lib random_tick_phase_cost -- --ignored --nocapture
//! ```
//!
//! Manual timing of the random-tick phase (`#[ignore]`, `cfg(test)` only): an
//! island with `BENCH_SIDE²` superflat template chunks (the grass section ticks
//! randomly); the old per-chunk block world and the way
//! [`super::run_random_ticks`] does it now (one block world for the phase)
//! alternate in one binary, reporting nanoseconds per chunk. Both draw the
//! same numbers.

use std::time::Instant;

use mc_bamboo_core::ChunkPos;
use mc_bamboo_world::{column::ChunkColumn, store::ChunkStore};

use crate::region::Region;

fn number_from_env(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|raw| raw.parse().ok())
        .unwrap_or(default)
}

/// `side × side` 个已加载的模板区块，区块等级关着（全部能跑方块逻辑）。
fn region_with_chunks(side: i32) -> (Region, Vec<ChunkPos>) {
    let mut store = ChunkStore::loaded();
    let template = ChunkColumn::from_template();
    let mut chunks = Vec::new();
    for x in 0..side {
        for z in 0..side {
            let pos = ChunkPos::new(x - side / 2, z - side / 2);
            store.load(pos, Box::new(template.clone()));
            chunks.push(pos);
        }
    }
    let mut region = Region::new(2, 20, false);
    region.chunks = store;
    region.random = mc_bamboo_blocks::LevelRandom::new(20_261_201);
    region.chunks.finish_light_updates();
    (region, chunks)
}

/// 老写法：每个区块各建一次 `RegionLevel` / `World`，各发一次效果。
fn legacy_phase(region: &mut Region, chunks: &[ChunkPos]) {
    for &chunk in chunks {
        let speed = region.global.block_rules.random_tick_speed;
        let (mut level, ticks) = region.block_level();
        let outcome = mc_bamboo_blocks::tick_chunk(&mut level, ticks, chunk, speed);
        super::send_effects(region, None, &outcome.effects);
    }
}

/// 现在的写法（[`super::run_random_ticks`] 的后半段）：整个阶段一个方块世界。
fn batched_phase(region: &mut Region, chunks: &[ChunkPos]) {
    let speed = region.global.block_rules.random_tick_speed;
    let (mut level, ticks) = region.block_level();
    let outcome = mc_bamboo_blocks::tick_chunks(&mut level, ticks, chunks, speed);
    super::send_effects(region, None, &outcome.effects);
}

/// 两种写法取数逐位相同：同一个起点各跑几刻，世界随机源和方块都一样。
/// Both ways draw exactly the same numbers: the same start, a few ticks each,
/// the same world random and blocks afterwards.
#[test]
fn batched_random_ticks_draw_like_the_per_chunk_loop() {
    let (mut legacy, chunks) = region_with_chunks(12);
    let (mut batched, _) = region_with_chunks(12);
    // 速度调大，让草和雪真的发生点什么。
    legacy.global.block_rules.random_tick_speed = 200;
    batched.global.block_rules.random_tick_speed = 200;
    let seed = |region: &mut Region| {
        let (level, _) = region.block_level();
        mc_bamboo_blocks::Level::random(&level).source().seed()
    };
    assert_eq!(seed(&mut legacy), seed(&mut batched), "起点相同");
    for _ in 0..5 {
        legacy_phase(&mut legacy, &chunks);
        batched_phase(&mut batched, &chunks);
    }
    assert_eq!(seed(&mut legacy), seed(&mut batched));
    for &chunk in &chunks {
        for y in -64..-56 {
            for x in 0..16 {
                for z in 0..16 {
                    let pos = mc_bamboo_core::BlockPos::new(chunk.x * 16 + x, y, chunk.z * 16 + z);
                    assert_eq!(
                        legacy.chunks.block(pos),
                        batched.chunks.block(pos),
                        "{pos:?}"
                    );
                }
            }
        }
    }
}

#[test]
#[ignore = "基准，用 release 手动跑"]
fn random_tick_phase_cost() {
    let side = number_from_env("BENCH_SIDE", 94) as i32;
    let rounds = number_from_env("BENCH_ROUNDS", 5);
    let ticks = number_from_env("BENCH_TICKS", 100);
    let (mut region, chunks) = region_with_chunks(side);
    let mut legacy = Vec::new();
    let mut batched = Vec::new();
    let mut samples = Vec::new();
    for _ in 0..rounds {
        let started = Instant::now();
        for _ in 0..ticks {
            legacy_phase(&mut region, &chunks);
        }
        legacy.push(started.elapsed().as_nanos() as f64 / (ticks * chunks.len()) as f64);
        let started = Instant::now();
        for _ in 0..ticks {
            let tick_start = Instant::now();
            batched_phase(&mut region, &chunks);
            samples.push(tick_start.elapsed());
        }
        batched.push(started.elapsed().as_nanos() as f64 / (ticks * chunks.len()) as f64);
    }
    let median = |mut values: Vec<f64>| {
        values.sort_by(f64::total_cmp);
        values[values.len() / 2]
    };
    println!(
        "chunks={} legacy={legacy:?} batched={batched:?}",
        chunks.len()
    );
    println!(
        "median ns/chunk: legacy {:.1} batched {:.1}",
        median(legacy),
        median(batched)
    );
    samples.sort_unstable();
    let p99 = samples[(samples.len() * 99).div_ceil(100) - 1];
    println!(
        "batched p99 {:.3} ms, seed={}",
        p99.as_secs_f64() * 1000.0,
        region.random.source().seed()
    );
}
