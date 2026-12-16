//! 自然刷怪阶段的手工计时（`#[ignore]`，只在 `cfg(test)` 下编译）。
//!
//! 真噪声主世界：按种子生成一片区块（到 CARVERS 的地形和群系），光照算完，一名玩家
//! 站在中间，反复跑 [`super::tick`]。每一轮结束把刷出来的生物全部删掉，让每一刻都在
//! 刷怪上限以下，量到的是「真的在找位置、问群系、抽表」的刷怪阶段。
//!
//! ```text
//! cargo test -p mc-bamboo-game --release --lib natural_spawn_stage_timing -- --ignored --nocapture
//! ```
//!
//! 环境变量：`STAGE_BENCH_SEED`（种子）、`STAGE_BENCH_CENTER`（中心区块 `x,z`）、
//! `STAGE_BENCH_ROUNDS`（轮数）、`STAGE_BENCH_TICKS`（每轮测量刻数）。
//!
//! Manual timing of the natural-spawn stage (`#[ignore]`, `cfg(test)` only). A real
//! noise overworld: generate a patch of chunks (CARVERS terrain plus biomes), settle
//! the light, stand one player in the middle and run [`super::tick`] repeatedly.
//! Every spawned mob is removed after each tick so each tick stays below the cap and
//! measures the stage actually searching positions, asking biomes and drawing tables.

use std::{
    hash::{DefaultHasher, Hash, Hasher},
    time::{Duration, Instant},
};

use mc_bamboo_core::{ChunkPos, Vec3};
use mc_bamboo_protocol::packet::play::{ClientInformation, GameMode};
use uuid::Uuid;

use crate::{
    inbound::PlayerId,
    player::Player,
    region::Region,
    world_options::{LevelType, WorldGenConfig},
};

/// 加载半径：刷怪方形是 8，再留一圈给刷怪时往外走的那几步。
/// The loaded radius: the spawn square is 8, plus one ring for the group walk.
const RADIUS: i32 = 9;

fn env_or<T: std::str::FromStr>(name: &str, default: T) -> T {
    std::env::var(name)
        .ok()
        .and_then(|raw| raw.parse().ok())
        .unwrap_or(default)
}

fn center() -> ChunkPos {
    std::env::var("STAGE_BENCH_CENTER")
        .ok()
        .and_then(|raw| {
            let (x, z) = raw.split_once(',')?;
            Some(ChunkPos::new(
                x.trim().parse().ok()?,
                z.trim().parse().ok()?,
            ))
        })
        .unwrap_or(ChunkPos::new(0, 0))
}

/// 按 `config` 生成 `center` 周围 `RADIUS` 的区块，交付进一个已加载模式的岛，算完光照。
/// 区块等级关掉（所有已加载区块都算能跑实体），只靠「有没有加载」挡住外面。
///
/// Generate the chunks within `RADIUS` of `center`, deliver them into a loaded-mode
/// island and settle the light. Chunk levels are off (every loaded chunk ticks); only
/// the loaded set bounds the area.
pub(crate) fn noise_region(config: &WorldGenConfig, center: ChunkPos, radius: i32) -> Region {
    let keys = crate::secure_chat::empty_keys();
    let mut region = Region::with_keys(10, 20, false, false, keys);
    region.global.world_gen = config.clone();
    region.global.seed = config.seed;
    region.tick_levels.disable();
    for dx in -radius..=radius {
        for dz in -radius..=radius {
            let pos = ChunkPos::new(center.x + dx, center.z + dz);
            let chunk = crate::worldgen::generate_chunk(config, pos.x, pos.z)
                .unwrap_or_else(|error| panic!("generate {pos:?}: {error}"));
            let column = crate::worldgen::build_region_column(&chunk)
                .unwrap_or_else(|error| panic!("column {pos:?}: {error}"));
            if region.deliver_column(pos, column).is_err() {
                panic!("a fresh region accepts deliveries");
            }
        }
    }
    region.chunks.finish_light_updates();
    let _ = region.chunks.take_light_changes();
    region
}

/// 在中心区块中间、地表上面一格放一名生存模式玩家。
/// Put one survival player one block above the surface at the centre chunk's middle.
pub(super) fn add_player(region: &mut Region, center: ChunkPos) {
    let x = center.x * 16 + 8;
    let z = center.z * 16 + 8;
    let surface = region
        .chunks
        .world_surface_y(mc_bamboo_core::BlockPos::new(x, 0, z))
        .unwrap_or(64);
    let id = PlayerId(1);
    let player = Player::new(
        id,
        Uuid::nil(),
        "Bench".to_owned(),
        GameMode::Survival,
        ClientInformation::default(),
        Vec3::new(f64::from(x) + 0.5, f64::from(surface), f64::from(z) + 0.5),
    );
    region.players.insert(id, Box::new(player));
}

fn clear_entities(region: &mut Region) -> usize {
    let uids: Vec<_> = region
        .entities
        .iter_public()
        .map(|entity| entity.uid)
        .collect();
    for &uid in &uids {
        region.entities.remove(uid);
    }
    uids.len()
}

fn percentile(sorted: &[Duration], fraction: f64) -> Duration {
    let index = ((sorted.len() as f64 - 1.0) * fraction).round() as usize;
    sorted[index.min(sorted.len() - 1)]
}

#[test]
#[ignore = "手工基准：cargo test -p mc-bamboo-game --release --lib natural_spawn_stage_timing -- --ignored --nocapture"]
fn natural_spawn_stage_timing() {
    let seed = env_or("STAGE_BENCH_SEED", 20_261_130_i64);
    let rounds = env_or("STAGE_BENCH_ROUNDS", 5_usize).max(1);
    let ticks = env_or("STAGE_BENCH_TICKS", 400_usize).max(1);
    let center = center();
    let config = WorldGenConfig {
        seed,
        level_type: LevelType::Normal,
        ..WorldGenConfig::default()
    };
    let started = Instant::now();
    let mut region = noise_region(&config, center, RADIUS);
    // 地形种子不会设置岛的随机源。固定两者才能逐刻对照生成结果。
    // The terrain seed does not seed the island RNG. Fix both for reproducible spawns.
    region.random = mc_bamboo_blocks::LevelRandom::new(seed);
    add_player(&mut region, center);
    println!(
        "seed {seed} centre {center:?}: {} chunks in {:.1?}",
        (2 * RADIUS + 1).pow(2),
        started.elapsed()
    );
    let mut histogram = std::collections::BTreeMap::<u32, usize>::new();
    for dx in -8..=8 {
        for dz in -8..=8 {
            let pos = mc_bamboo_core::BlockPos::new(
                (center.x + dx) * 16 + 8,
                63,
                (center.z + dz) * 16 + 8,
            );
            if let Some(id) = region.chunks.biome_at(pos) {
                *histogram.entry(id).or_default() += 1;
            }
        }
    }
    let names: Vec<String> = histogram
        .iter()
        .map(|(id, count)| {
            let name = mc_bamboo_data::registries::biome::NAMES
                .get(*id as usize)
                .copied()
                .unwrap_or("?");
            format!("{name}={count}")
        })
        .collect();
    println!("biomes at y=63 (chunk centres): {}", names.join(" "));

    let mut medians = Vec::new();
    let mut p90s = Vec::new();
    let mut spawned_total = 0_usize;
    for round in 0..rounds {
        let mut samples = Vec::with_capacity(ticks);
        let mut spawned = 0_usize;
        let mut signature = DefaultHasher::new();
        // 进程退休指令数，含签名和删生物（改前改后同样的活）。
        // Retired instructions of the process, signature and removals included.
        let counters = crate::world::entity_phase_bench::process_counters();
        for tick in 0..ticks + 20 {
            region.tick = region.tick.plus(1);
            let before = Instant::now();
            super::tick(&mut region);
            let elapsed = before.elapsed();
            region.random.source().seed().hash(&mut signature);
            for entity in region.entities.iter_public() {
                let pos = entity.position;
                (
                    entity.uid,
                    entity.kind.entity_type(),
                    pos.x.to_bits(),
                    pos.y.to_bits(),
                    pos.z.to_bits(),
                )
                    .hash(&mut signature);
            }
            spawned += clear_entities(&mut region);
            if tick >= 20 {
                samples.push(elapsed);
            }
        }
        let instructions = counters
            .zip(crate::world::entity_phase_bench::process_counters())
            .map_or(0, |(before, after)| after.0 - before.0);
        samples.sort();
        let median = percentile(&samples, 0.5);
        let p90 = percentile(&samples, 0.9);
        let p99 = percentile(&samples, 0.99);
        println!(
            "round {round}: median {median:.1?} p90 {p90:.1?} p99 {p99:.1?} spawned {spawned} over {} ticks signature={:016x} instructions={instructions}",
            ticks + 20,
            signature.finish()
        );
        medians.push(median);
        p90s.push(p90);
        spawned_total += spawned;
    }
    medians.sort();
    p90s.sort();
    println!(
        "natural spawn stage: median of medians {:.1?}, median p90 {:.1?}, {spawned_total} mobs spawned",
        percentile(&medians, 0.5),
        percentile(&p90s, 0.5),
    );
    lookup_timing(&mut region, center);
}

/// 单次查询的耗时：先录 20 刻自然刷怪真实问到的位置，再把这串位置反复重放，分别量
/// 八角插值（原版本 / 起点 quart 缓存）、整条 `RegionLevel::biome_id` 和改前直接读 quart
/// 格的 `ChunkStore::biome_at`。每项跑 9 次取最小。
///
/// Per-query cost: record the positions 20 ticks of natural spawning really ask, replay
/// them repeatedly and time the octant interpolation (plain / base-quart cache), the whole
/// `RegionLevel::biome_id` and the pre-change direct quart read. Minimum of 9 runs each.
fn lookup_timing(region: &mut Region, center: ChunkPos) {
    use mc_bamboo_blocks::Level;
    use mc_bamboo_worldgen::biome_manager::{CornerCache, fiddled_corner};
    let _ = center;
    crate::biome_lookup::BIOME_TRACE.with(|trace| *trace.borrow_mut() = Some(Vec::new()));
    for _ in 0..20 {
        region.tick = region.tick.plus(1);
        super::tick(region);
        clear_entities(region);
    }
    let trace = crate::biome_lookup::BIOME_TRACE
        .with(|trace| trace.borrow_mut().take())
        .unwrap_or_default();
    let zoom = crate::biome_lookup::zoom_seed(region.global.world_gen.seed);
    let reps = 200;
    let time = |f: &mut dyn FnMut() -> i64| {
        let mut best = Duration::MAX;
        let mut sum = 0;
        for _ in 0..9 {
            let started = Instant::now();
            for _ in 0..reps {
                sum += f();
            }
            best = best.min(started.elapsed());
        }
        (best.as_nanos() as f64 / (reps * trace.len()) as f64, sum)
    };
    let (plain, a) = time(&mut || {
        trace
            .iter()
            .map(|pos| i64::from(fiddled_corner(zoom, pos.x, pos.y, pos.z).0))
            .sum()
    });
    let mut cache = CornerCache::new();
    let (cached, b) = time(&mut || {
        trace
            .iter()
            .map(|pos| i64::from(cache.fiddled_corner(zoom, pos.x, pos.y, pos.z).0))
            .sum()
    });
    assert_eq!(a, b, "the cache changed an answer");
    let (level, _) = region.block_level();
    let (full, _) = time(&mut || {
        trace
            .iter()
            .map(|&pos| i64::from(level.biome_id(pos)))
            .sum()
    });
    let (plain_full, _) = time(&mut || {
        trace
            .iter()
            .map(|pos| {
                let (x, y, z) = fiddled_corner(zoom, pos.x, pos.y, pos.z);
                i64::from(level.chunks.noise_biome(x, y, z).unwrap_or(0))
            })
            .sum()
    });
    let (quart, _) = time(&mut || {
        trace
            .iter()
            .map(|&pos| i64::from(level.chunks.biome_at(pos).unwrap_or(0)))
            .sum()
    });
    // 测试构建里 `LevelBiomes::biome` 每次还要看一眼录制开关（正式构建没有这一步），单独量出来。
    // Test builds also check the recording switch on every `biome` call (production does
    // not); time it on its own.
    let (switch, _) = time(&mut || {
        trace
            .iter()
            .map(|_| {
                i64::from(
                    crate::biome_lookup::BIOME_TRACE
                        .with(|trace| trace.try_borrow().is_ok_and(|t| t.is_some())),
                )
            })
            .sum()
    });
    println!(
        "per query over {} recorded lookups ({:.0} per tick): fiddled_corner {plain:.1} ns, \
         cached {cached:.1} ns, RegionLevel::biome_id {full:.1} ns (test-only switch {switch:.1} ns, \
         uncached interpolation + palette {plain_full:.1} ns), \
         direct quart read {quart:.1} ns",
        trace.len(),
        trace.len() as f64 / 20.0
    );
}
