//! 岛的一刻里的自然生成阶段（官方 `ServerChunkCache.tickChunks` 的刷怪部分）。
//!
//! 官方在 `chunkSource.tick` 里先重算计数、再打乱刷怪区块列表、逐区块刷怪，最后才跑随机刻；
//! 这里插在随机刻之前，位置和官方一致。打乱用的是岛自己的世界随机源（`Region.random`），
//! 和官方用 `level.getRandom()` 打乱 `spawningChunks` 一样。官方按
//! `Long2ByteOpenHashMap` 的哈希顺序遍历区块，Bamboo 按坐标顺序收集，所以只有列表内容和
//! 计数可比较，打乱后的具体顺序不同（`docs/multi-region-tick-design.md:58`）。
//!
//! The natural-spawn stage of an island's tick (the spawn part of vanilla
//! `ServerChunkCache.tickChunks`). Vanilla rebuilds the counts, shuffles the spawning
//! chunk list, spawns per chunk and only then runs random ticks; this stage sits right
//! before the random ticks. The list is shuffled with the island's own world random, as
//! vanilla shuffles `spawningChunks` with `level.getRandom()`. Vanilla collects chunks in
//! `Long2ByteOpenHashMap` hash order and Bamboo in coordinate order, so only the list's
//! contents and the counts compare; the shuffled order differs.

use mc_bamboo_blocks::World;
use mc_bamboo_blocks::entity::mob::natural::{self, SpawnParams, SpawnState};
use mc_bamboo_core::{ChunkPos, Vec3};
use mc_bamboo_data::gamerules::SPECTATORS_GENERATE_CHUNKS;
use mc_bamboo_protocol::packet::play::GameMode;

use crate::region::Region;

#[cfg(feature = "oracle-samples")]
pub(crate) mod replay;

/// `NaturalSpawner.SPAWN_DISTANCE_CHUNK`：`getNaturalSpawnChunkCount` 只算玩家周围 8 个
/// 区块内的区块（切比雪夫距离）。
///
/// `NaturalSpawner.SPAWN_DISTANCE_CHUNK`: `getNaturalSpawnChunkCount` only counts chunks
/// within 8 chunks (Chebyshev) of a player.
const SPAWN_CHUNK_RADIUS: i32 = 8;

/// `ServerChunkCache.tickSpawningChunk` 第一句的候选集合：官方 `ChunkMap.collectSpawningChunks`
/// 逐刻给这批区块的 `InhabitedTime` 加一（在打乱和自然刷怪之前）。
///
/// 三个条件照字节码：候选区块来自 `naturalSpawnChunkCounter`（最大距离 8 的玩家区块方形）、
/// 有 ticking 区块（`getTickingChunk() != null`）、有非旁观玩家离区块中心水平距离平方小于
/// 16384。第三条里那名玩家所在的区块必然在前 8 格的方形内，所以纯计算只需
/// 「ticks_blocks」和玩家（位置、是否旁观）两张表。按坐标升序返回；官方按哈希顺序，
/// 但 `InhabitedTime` 的累加和顺序无关。
///
/// The candidate chunks of vanilla `ServerChunkCache.tickSpawningChunk`, whose first
/// statement increments `InhabitedTime` for each one. Game and oracle share this.
pub fn spawning_chunk_candidates(
    players: impl IntoIterator<Item = (Vec3, bool)>,
    ticks_blocks: impl Fn(ChunkPos) -> bool,
) -> Vec<ChunkPos> {
    chunks_in_runs(&close_runs(players, None), ticks_blocks)
}

/// 这一刻用于 `InhabitedTime` 累加的刷怪候选区块（按坐标升序）。
/// 无限超平坦模式没有区块等级，照下面自然刷怪的视距门槛补齐；已加载模式由
/// `tick_levels` 决定哪些区块能跑方块逻辑，这时和 [`spawning_chunks`] 是同一份。
///
/// This tick's spawning-chunk candidates for the `InhabitedTime` increment. In loaded
/// mode it is the same list as [`spawning_chunks`].
pub(crate) fn inhabited_time_chunks(region: &Region) -> Vec<ChunkPos> {
    let radius = region.simulation_radius();
    spawning_chunk_candidates(player_positions(region), |chunk| {
        if !region.chunks.is_loaded(chunk) || !region.tick_levels.chunk_ticks_blocks(chunk) {
            return false;
        }
        // 无限模式没有等级，照 `spawning_chunks` 的老口径按玩家视距收窄。
        region.tick_levels.enabled()
            || region.players.values().any(|player| {
                player.game_mode != GameMode::Spectator
                    && in_chunk_square(player.chunk_pos(), chunk, radius)
            })
    })
}

/// 刷怪候选要看的玩家：位置和是否旁观。
///
/// The players spawning candidates look at: position and whether spectating.
fn player_positions(region: &Region) -> impl Iterator<Item = (Vec3, bool)> + '_ {
    region
        .players
        .values()
        .map(|player| (player.position(), player.game_mode == GameMode::Spectator))
}

/// 随机刻之外的自然生成。`spawn_mobs` 关掉时官方 `tickChunks` 只是把类别换成空表，
/// 刷怪区块照样收集、用世界随机源打乱，这里也一样，只是不再统计生物数量。
///
/// 已加载模式下返回这一刻收集到的刷怪区块（已打乱），随机刻阶段直接拿它累加
/// `InhabitedTime`，不再收集第二遍：官方 `tickChunks` 偏移 159 只收集一次，同一份列表
/// 打乱后逐个进 `tickSpawningChunk`，它偏移 7 先加居住时间。两次之间这里只刷了怪，
/// 刷怪只往世界里加实体，不改区块加载、区块等级、玩家和游戏规则，所以和随机刻阶段
/// 重新收集的集合相同（debug 构建在那边逐刻核对）；累加和顺序无关。无限模式下两处
/// 口径不同，返回 `None`，由随机刻阶段自己求。
///
/// Natural spawning beside the random ticks. With `spawn_mobs` off vanilla `tickChunks`
/// only swaps in an empty category list: the spawning chunks are still collected and
/// shuffled with the world random, and so they are here, without counting mobs.
///
/// In loaded mode the collected (shuffled) spawning chunks are returned and the random
/// tick stage increments `InhabitedTime` from them instead of collecting again: vanilla
/// `tickChunks` collects once at offset 159 and its `tickSpawningChunk` increments the
/// inhabited time first. Only spawning runs in between, which adds entities and leaves
/// loading, chunk levels, players and game rules alone, so the set equals a fresh
/// collection (debug builds check it every tick); the increments do not depend on order.
/// The infinite mode uses different rules for the two and returns `None`.
pub(crate) fn tick(region: &mut Region) -> Option<Vec<ChunkPos>> {
    if !region.global.block_rules.spawn_mobs {
        let mut chunks = spawning_chunks(region);
        {
            let (mut level, ticks) = region.block_level();
            let world = World::new(&mut level, ticks);
            mc_bamboo_blocks::shuffle(world.random(), &mut chunks);
        }
        return region.tick_levels.enabled().then_some(chunks);
    }
    let spawnable_chunk_count = spawn_candidate_count(region) as i32;
    if spawnable_chunk_count == 0 {
        return None;
    }
    let params = spawn_params(region, spawnable_chunk_count);
    let mut state = {
        let (mut level, ticks) = region.block_level();
        let world = World::new(&mut level, ticks);
        SpawnState::create(&world, spawnable_chunk_count)
    };
    let spawn_persistent = region.tick.game_time() % 400 == 0;
    let categories = state.filtered_categories(params.spawn_enemies, spawn_persistent);
    let mut chunks = spawning_chunks(region);
    // 官方即使没有可刷的类别也照样收集并打乱刷怪区块列表（`tickChunks` 里打乱在
    // 类别判断之外），所以这里也每刻取这一串随机数。
    //
    // Vanilla collects and shuffles the spawning chunks even when no category can
    // spawn (the shuffle sits outside the category check), so the draws happen
    // every tick here too.
    {
        let (mut level, ticks) = region.block_level();
        let world = World::new(&mut level, ticks);
        mc_bamboo_blocks::shuffle(world.random(), &mut chunks);
    }
    let reuse = region.tick_levels.enabled();
    if categories.is_empty() || chunks.is_empty() {
        return reuse.then_some(chunks);
    }
    let effects = {
        let (mut level, ticks) = region.block_level();
        let mut world = World::new(&mut level, ticks);
        for &chunk in &chunks {
            if !world.level().chunk_ticks_entities(chunk) {
                continue;
            }
            natural::spawn_for_chunk(&mut world, chunk, &mut state, &params, &categories);
        }
        world.into_effects()
    };
    crate::interaction::send_effects(region, None, &effects);
    reuse.then_some(chunks)
}

fn spawn_params(region: &Region, spawnable_chunk_count: i32) -> SpawnParams {
    SpawnParams {
        spawnable_chunk_count,
        spawn_enemies: region.global.block_rules.spawn_monsters,
        per_player_cap: region.spawn_per_player_cap,
        respawn_pos: (region.global.spawn.dim == region.facts.dim)
            .then(|| region.effective_spawn().pos),
        sea_level: sea_level_of(&region.global),
    }
}

/// `ChunkGenerator.getSeaLevel()`：超平坦是 `FlatLevelSource` 的 -63，噪声世界读设置。
/// 设置要解析整份世界生成数据，所以只算一次；三个噪声预设的值相同（63）。
///
/// `ChunkGenerator.getSeaLevel()`: -63 for `FlatLevelSource`, the settings value for noise
/// worlds. Reading the settings parses the worldgen data, so it is computed once; the
/// three noise presets share the value (63).
pub(crate) fn sea_level_of(global: &crate::global::GlobalView) -> i32 {
    global.world_gen.sea_level()
}

/// 噪声世界的海平面，只算一次（三个噪声预设的值相同）。生成期刷怪也读它。
///
/// The sea level of a noise world, computed once (the three noise presets share the
/// value). World-generation spawning reads it too.
pub(crate) fn noise_sea_level(level_type: crate::world_options::LevelType) -> i32 {
    static NOISE: std::sync::OnceLock<i32> = std::sync::OnceLock::new();
    *NOISE.get_or_init(|| crate::spawn_landing::noise_sea_level(level_type))
}

/// `ChunkMap.collectSpawningChunks`：从候选区块中收集已达方块 tick 等级、且区块中心距
/// 非旁观玩家不到 128 格的区块。实体 tick 的门槛在打乱之后检查。按坐标升序。
///
/// 离区块中心不到 128 格的区块一定在那名玩家的 8 格方形里，而非旁观玩家的方形都在候选
/// 集合里，所以只看每名玩家自己的方形，结果和「候选区块 × 全部玩家」逐个查相同。方形里
/// 满足距离条件的区块每列连成一段（[`close_runs`]），多名玩家同一列的区间先合并，
/// 每个位置只查一次加载和等级。
///
/// `ChunkMap.collectSpawningChunks`: collect block-ticking candidates whose centres
/// are less than 128 blocks from a non-spectator. Check entity ticking after
/// shuffling. Ascending order. A chunk whose centre is that close lies in the
/// player's 8-chunk square, and every non-spectator's square is a candidate, so
/// looking at each player's own square gives the same set as checking every
/// candidate against every player. The close chunks of a square form one run per
/// column ([`close_runs`]); the players' runs are merged per column so each
/// position is looked up once.
fn spawning_chunks(region: &Region) -> Vec<ChunkPos> {
    // 无限模式没有等级：同一名玩家还得在自己的模拟距离方形里。
    // The infinite mode has no levels: the same player must also have the chunk
    // within their simulation-distance square.
    let clip = (!region.tick_levels.enabled()).then(|| region.simulation_radius());
    chunks_in_runs(&close_runs(player_positions(region), clip), |chunk| {
        region.chunks.is_loaded(chunk) && region.tick_levels.chunk_ticks_blocks(chunk)
    })
}

/// 一列里连成一段的区块：`(x, 起点 z, 终点 z)`，两端都含。
/// One run of chunks in a column: `(x, first z, last z)`, both ends included.
type Run = (i32, i32, i32);

/// 每名非旁观玩家 17×17 方形里离区块中心水平距离平方小于 16384 的区块，按列合并成互不
/// 相交的区间，按 `(x, z)` 升序。`clip` 给出时每名玩家只留自己的模拟距离方形（切比雪夫
/// 半径）里的部分。
///
/// 固定 x 时，区块中心到玩家的距离平方随 z 远离玩家单调不减（浮点舍入保持单调），所以
/// 满足条件的 z 连成一段：从方形两头往里走到第一个满足的就是两个端点。判定仍逐格调
/// [`natural::is_close_to_spawn_chunk`]，和逐格扫整个方形结果逐位相同；聚在一起的玩家
/// 同一列的区间合并以后，每个位置只出现一次，不用再排序去重整批区块。
///
/// The chunks of each non-spectator's 17×17 square whose centre is less than 128
/// blocks away horizontally, merged per column into disjoint runs in `(x, z)` order.
/// With `clip` each player keeps only the part within their own simulation-distance
/// square (Chebyshev radius). For a fixed x the squared distance never decreases as z
/// moves away from the player (rounding keeps it monotonic), so the close z form one
/// run whose ends are found by walking in from both edges of the square. The test is
/// still [`natural::is_close_to_spawn_chunk`] per cell, so the result is bit for bit
/// what scanning the whole square gives; merged runs list each position once, so the
/// chunks need no sort and dedup.
fn close_runs(players: impl IntoIterator<Item = (Vec3, bool)>, clip: Option<i32>) -> Vec<Run> {
    let reach = clip.map_or(SPAWN_CHUNK_RADIUS, |radius| radius.min(SPAWN_CHUNK_RADIUS));
    let mut runs = Vec::new();
    for (position, spectator) in players {
        if spectator {
            continue;
        }
        let center = ChunkPos::containing(position.x, position.z);
        for x in center.x - reach..=center.x + reach {
            let close = |z| natural::is_close_to_spawn_chunk(position, ChunkPos::new(x, z));
            let mut lo = center.z - reach;
            let mut hi = center.z + reach;
            while lo <= hi && !close(lo) {
                lo += 1;
            }
            if lo > hi {
                continue;
            }
            // `lo` 满足，往下走最多停在它上面。
            // `lo` is close, so this stops at it at the latest.
            while !close(hi) {
                hi -= 1;
            }
            runs.push((x, lo, hi));
        }
    }
    runs.sort_unstable();
    // 同一列里重叠或相接的区间就地合并。
    // Merge overlapping or touching runs of a column in place.
    let mut kept = 0;
    for index in 0..runs.len() {
        let (x, lo, hi) = runs[index];
        if kept > 0 {
            let last = &mut runs[kept - 1];
            if last.0 == x && lo <= last.2.saturating_add(1) {
                last.2 = last.2.max(hi);
                continue;
            }
        }
        runs[kept] = (x, lo, hi);
        kept += 1;
    }
    runs.truncate(kept);
    runs
}

/// 按顺序列出 `runs` 里满足 `keep` 的区块。
/// The chunks of `runs` that pass `keep`, in order.
fn chunks_in_runs(runs: &[Run], keep: impl Fn(ChunkPos) -> bool) -> Vec<ChunkPos> {
    let cells: usize = runs
        .iter()
        .map(|&(_, lo, hi)| hi.abs_diff(lo) as usize + 1)
        .sum();
    let mut found = Vec::with_capacity(cells);
    for &(x, lo, hi) in runs {
        for z in lo..=hi {
            let chunk = ChunkPos::new(x, z);
            if keep(chunk) {
                found.push(chunk);
            }
        }
    }
    found
}

/// `DistanceManager.getNaturalSpawnChunkCount()`：玩家周围 8 个区块（切比雪夫距离，
/// 也就是 17×17 的方形）里的区块个数，按区块去重。官方的追踪器从玩家所在区块出发、
/// 每跨一格（含对角）加一，所以是方形而不是菱形；它也只看玩家票，不看区块是否加载，
/// 旁观者仅在 `spectators_generate_chunks` 开启时贡献玩家票。
///
/// `DistanceManager.getNaturalSpawnChunkCount()`: the number of chunks within 8
/// chunks of a player, counted once per chunk. The vanilla tracker grows by one per
/// step in all eight directions, so the shape is a square, not a diamond. It counts
/// player tickets only, includes spectators only when they generate chunks, and
/// does not look at load state.
///
/// 只要个数：按列把每名玩家的方形记成一段 z 区间，排序后逐列合并区间数格子，
/// 不把 289 × 玩家数个区块插进集合。
/// Only the count is needed: each player's square becomes one z interval per
/// column; sorted, the intervals are merged per column and counted, without
/// putting 289 × players chunks into a set.
fn spawn_candidate_count(region: &Region) -> usize {
    let spectators_generate = region.global.rules.bool(SPECTATORS_GENERATE_CHUNKS);
    let mut columns: Vec<(i32, i32)> = Vec::new();
    for player in region.players.values() {
        if !spectators_generate && player.game_mode == GameMode::Spectator {
            continue;
        }
        let center = player.chunk_pos();
        for dx in -SPAWN_CHUNK_RADIUS..=SPAWN_CHUNK_RADIUS {
            columns.push((center.x + dx, center.z - SPAWN_CHUNK_RADIUS));
        }
    }
    union_count(columns, 2 * SPAWN_CHUNK_RADIUS + 1)
}

/// `(x, 起点 z)` 表示 x 那一列 `[起点, 起点 + 长度)` 的格子；返回并集的格子数。
/// Each `(x, start z)` covers `[start, start + length)` in column x; returns
/// the number of cells in the union.
fn union_count(mut columns: Vec<(i32, i32)>, length: i32) -> usize {
    columns.sort_unstable();
    let mut total = 0_usize;
    let mut current: Option<(i32, i32, i32)> = None;
    for (x, start) in columns {
        let end = start + length;
        match current {
            Some((cx, lo, hi)) if cx == x && start <= hi => {
                current = Some((cx, lo, hi.max(end)));
            }
            _ => {
                if let Some((_, lo, hi)) = current {
                    total += (hi - lo) as usize;
                }
                current = Some((x, start, end));
            }
        }
    }
    if let Some((_, lo, hi)) = current {
        total += (hi - lo) as usize;
    }
    total
}

fn in_chunk_square(center: ChunkPos, chunk: ChunkPos, radius: i32) -> bool {
    (center.x - chunk.x).abs().max((center.z - chunk.z).abs()) <= radius
}

#[cfg(test)]
mod biome_tests;
#[cfg(test)]
mod players_bench;
#[cfg(test)]
mod reference;
#[cfg(test)]
mod runs_bench;
#[cfg(test)]
mod stage_bench;

#[cfg(test)]
mod tests {
    use mc_bamboo_core::Vec3;
    use mc_bamboo_protocol::packet::play::{ClientInformation, GameMode};
    use uuid::Uuid;

    use super::*;
    use crate::{inbound::PlayerId, player::Player};

    fn region_with(mode: GameMode, at: Vec3) -> Region {
        let mut region = Region::new(2, 20, false);
        let id = PlayerId(1);
        let player = Player::new(
            id,
            Uuid::nil(),
            "Test".to_owned(),
            mode,
            ClientInformation::default(),
            at,
        );
        region.players.insert(id, player);
        region
    }

    #[test]
    fn candidates_are_the_chunks_whose_centre_is_within_128_blocks() {
        let chunks = spawning_chunk_candidates([(Vec3::new(8.0, -60.0, 8.0), false)], |_| true);
        // 中心 (8, 8) 到 (8 + 16 * 8, 8) 正好 128 格，不算；7 个区块远的算。
        assert!(chunks.contains(&ChunkPos::new(7, 0)));
        assert!(!chunks.contains(&ChunkPos::new(8, 0)));
        assert!(chunks.contains(&ChunkPos::new(5, 5)));
        assert!(!chunks.contains(&ChunkPos::new(6, 6)));
        assert!(chunks.contains(&ChunkPos::new(0, 0)));
        assert!(!chunks.contains(&ChunkPos::new(9, 0)), "8 格方形以外不算");
    }

    #[test]
    fn spectators_and_non_ticking_chunks_add_no_candidates() {
        assert!(
            spawning_chunk_candidates([(Vec3::new(8.0, -60.0, 8.0), true)], |_| true).is_empty()
        );
        assert!(
            spawning_chunk_candidates([(Vec3::new(8.0, -60.0, 8.0), false)], |_| false).is_empty()
        );
    }

    /// 累加只记在单独的表里：区块版本号不变（区块包缓存不失效），模板区块不被物化，
    /// 也不进存盘集合。
    #[test]
    fn incrementing_inhabited_time_leaves_the_chunk_untouched() {
        let mut region = region_with(GameMode::Survival, Vec3::new(8.0, -60.0, 8.0));
        let chunk = ChunkPos::new(0, 0);
        let revision = region.chunks.revision(chunk);
        let _ = region.chunks.take_changed_chunks();
        for _ in 0..2 {
            for pos in inhabited_time_chunks(&region) {
                region.chunks.increment_inhabited_time(pos);
            }
        }
        assert_eq!(region.chunks.inhabited_time(chunk), 2);
        assert_eq!(region.chunks.revision(chunk), revision);
        assert!(region.chunks.is_template(chunk));
        assert!(region.chunks.take_changed_chunks().is_empty());
    }

    /// 按玩家扫方形、按列数区间的写法，和「17×17 方形插进有序集合、候选 × 全部玩家逐个查」
    /// 的老写法结果逐个相同：玩家扎堆、分散、旁观、区块等级开关、旁观者生成区块各种组合。
    ///
    /// Scanning each player's square and counting column intervals give exactly
    /// what the old set of 17×17 squares checked against every player gives, for
    /// clustered, spread and spectating players, levels on and off, and
    /// spectators generating chunks or not.
    #[test]
    fn per_player_scans_match_the_candidate_set() {
        use std::collections::BTreeSet;
        let old_candidates = |region: &Region| -> BTreeSet<ChunkPos> {
            let spectators_generate = region.global.rules.bool(SPECTATORS_GENERATE_CHUNKS);
            region
                .players
                .values()
                .filter(|player| spectators_generate || player.game_mode != GameMode::Spectator)
                .flat_map(|player| reference::chunk_square(player.chunk_pos(), SPAWN_CHUNK_RADIUS))
                .collect()
        };
        let old_spawning = |region: &Region, candidates: &BTreeSet<ChunkPos>| -> Vec<ChunkPos> {
            let radius = region.simulation_radius();
            candidates
                .iter()
                .copied()
                .filter(|&chunk| {
                    region.chunks.is_loaded(chunk)
                        && region.tick_levels.chunk_ticks_blocks(chunk)
                        && region.players.values().any(|player| {
                            player.game_mode != GameMode::Spectator
                                && (region.tick_levels.enabled()
                                    || in_chunk_square(player.chunk_pos(), chunk, radius))
                                && natural::is_close_to_spawn_chunk(player.position(), chunk)
                        })
                })
                .collect()
        };
        let mut state = 99_u64;
        let mut next = |bound: u64| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (state >> 33) % bound
        };
        // 一片 31×31 的已加载区块；分散到 4000 格的几组只比候选个数。
        // A 31×31 loaded patch; the cases spread over 4000 blocks only compare counts.
        let template = mc_bamboo_world::column::ChunkColumn::from_template();
        let mut nonempty = 0;
        for case in 0..36 {
            let mut region = Region::new(2, 20, false);
            let spread = [40, 300, 4000][case % 3];
            if spread < 4000 {
                let mut store = mc_bamboo_world::store::ChunkStore::loaded();
                for x in -15..=15 {
                    for z in -15..=15 {
                        store.load(ChunkPos::new(x, z), Box::new(template.clone()));
                    }
                }
                region.chunks = store;
                region.tick_levels.disable();
            }
            for index in 0..(1 + next(12)) {
                let mode = if next(4) == 0 {
                    GameMode::Spectator
                } else {
                    GameMode::Survival
                };
                let at = Vec3::new(
                    next(spread) as f64 - spread as f64 / 2.0 + next(1000) as f64 / 1000.0,
                    -60.0,
                    next(spread) as f64 - spread as f64 / 2.0,
                );
                let id = PlayerId(index as i32 + 1);
                let player = Player::new(
                    id,
                    Uuid::from_u128(u128::from(index) + 1),
                    format!("P{index}"),
                    mode,
                    ClientInformation::default(),
                    at,
                );
                region.players.insert(id, player);
            }
            if case % 5 == 0 {
                let mut rules = (*region.global.rules).clone();
                let _ = rules.assign(SPECTATORS_GENERATE_CHUNKS, "false");
                region.global.rules = std::sync::Arc::new(rules);
                assert!(!region.global.rules.bool(SPECTATORS_GENERATE_CHUNKS));
            }
            let candidates = old_candidates(&region);
            assert_eq!(
                spawn_candidate_count(&region),
                candidates.len(),
                "case {case}"
            );
            let spawning = spawning_chunks(&region);
            assert_eq!(spawning, old_spawning(&region, &candidates), "case {case}");
            nonempty += usize::from(!spawning.is_empty());
        }
        assert!(nonempty >= 12, "{nonempty} 组有刷怪区块");
    }

    /// 一个已加载模式的岛：以 `center` 为中心 37×37 的区块，`holes` 里的不加载。
    /// `levels` 时区块等级照开（正式运行的口径），交付时随机留空洞、让一些只到加载档或
    /// 模拟等级不够，边上一圈因为邻居没交付也不跑方块逻辑。
    ///
    /// A loaded-mode island: 37×37 chunks around `center` minus a few holes. With
    /// `levels` the chunk levels are on (as in production): delivery leaves random
    /// gaps, some chunks only reach the loaded tier or lack the simulation level, and
    /// the outer ring has undelivered neighbours, so it runs no block logic either.
    pub(super) fn loaded_island(
        center: ChunkPos,
        levels: bool,
        next: &mut impl FnMut(u64) -> u64,
    ) -> Region {
        use mc_bamboo_world::director::Desired;
        let template = mc_bamboo_world::column::ChunkColumn::from_template();
        let mut store = mc_bamboo_world::store::ChunkStore::loaded();
        let mut delivered = Vec::new();
        for x in center.x - 18..=center.x + 18 {
            for z in center.z - 18..=center.z + 18 {
                let pos = ChunkPos::new(x, z);
                if next(40) != 0 {
                    store.load(pos, Box::new(template.clone()));
                }
                let desired = match next(20) {
                    0 => continue,
                    1 => Desired::new(33, 33),
                    2 => Desired::new(31, 33),
                    3 => Desired::new(32, 32),
                    _ => Desired::new(31, 31),
                };
                delivered.push((pos, desired));
            }
        }
        let mut region = Region::new(10, 100, false);
        region.chunks = store;
        if levels {
            region.tick_levels = crate::tick_levels::TickLevels::new(true);
            region.tick_levels.deliver(delivered);
        } else {
            region.tick_levels.disable();
        }
        region
    }

    /// `count` 名玩家放到 `center` 附近 `spread` 格见方里：坐标带小数，约四分之一旁观，
    /// 另有几名正好站在离某个区块中心 128 格的半径边沿上（含负坐标）。
    ///
    /// `count` players within `spread` blocks of `center`, with fractional
    /// coordinates, about a quarter spectating, and a few standing exactly 128
    /// blocks from a chunk centre (negative coordinates included).
    pub(super) fn scatter_players(
        region: &mut Region,
        center: ChunkPos,
        count: usize,
        spread: u64,
        next: &mut impl FnMut(u64) -> u64,
    ) {
        region.players.clear();
        let base_x = f64::from(center.x) * 16.0;
        let base_z = f64::from(center.z) * 16.0;
        for index in 0..count {
            let mode = if next(4) == 0 {
                GameMode::Spectator
            } else {
                GameMode::Survival
            };
            let half = spread as f64 / 2.0;
            let mut at = Vec3::new(
                base_x + next(spread.max(1)) as f64 - half + next(1000) as f64 / 1000.0,
                -60.0,
                base_z + next(spread.max(1)) as f64 - half + next(1000) as f64 / 1000.0,
            );
            if next(6) == 0 {
                // 某个区块中心正好在正东 / 正西 / 正南 / 正北 128 格（不算），或者差一点点（算）。
                // A chunk centre exactly 128 blocks due east / west / south / north
                // (excluded), or a hair closer (included).
                let chunk = ChunkPos::containing(at.x, at.z);
                let cx = f64::from(chunk.x * 16 + 8);
                let cz = f64::from(chunk.z * 16 + 8);
                let nudge = if next(2) == 0 { 0.0 } else { 1e-9 };
                at = match next(4) {
                    0 => Vec3::new(cx - 128.0 + nudge, -60.0, cz),
                    1 => Vec3::new(cx + 128.0 - nudge, -60.0, cz),
                    2 => Vec3::new(cx, -60.0, cz - 128.0 + nudge),
                    _ => Vec3::new(cx, -60.0, cz + 128.0 - nudge),
                };
            }
            let id = PlayerId(index as i32 + 1);
            let player = Player::new(
                id,
                Uuid::from_u128(index as u128 + 1),
                format!("P{index}"),
                mode,
                ClientInformation::default(),
                at,
            );
            region.players.insert(id, player);
        }
    }

    pub(super) fn lcg(seed: u64) -> impl FnMut(u64) -> u64 {
        let mut state = seed;
        move |bound: u64| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (state >> 33) % bound
        }
    }

    /// 按列区间合并的写法和逐格扫方形再排序去重的老写法（`reference`）比完整的有序向量：
    /// 区块等级开（正式口径）和关（无限模式，两处口径不同）、37×37 的已加载区块带空洞和
    /// 只到加载档的区块、原点附近和世界边界两侧、1 到 80 名玩家（含旁观者、非整数坐标、
    /// 负坐标正好在半径边沿）、不同的模拟距离、旁观者生成区块的规则开关。
    ///
    /// The per-column runs against the old cell-by-cell scan with sort and dedup
    /// (`reference`), comparing whole ordered vectors: levels on (production) and off
    /// (the infinite mode, where the two collections differ), a 37×37 loaded patch
    /// with holes and loaded-tier-only chunks, near the origin and on both sides of the
    /// world border, 1 to 80 players (spectators, fractional coordinates, negative
    /// coordinates exactly on the radius edge), several simulation distances and the
    /// spectators-generate-chunks rule toggled.
    #[test]
    fn runs_match_the_cell_by_cell_reference() {
        let mut next = lcg(20_261_204);
        let border = 29_999_984 / 16;
        let mut compared = 0;
        let mut nonempty = 0;
        for center in [
            ChunkPos::new(0, 0),
            ChunkPos::new(-3, 5),
            ChunkPos::new(border - 18, -border + 18),
            ChunkPos::new(-border + 18, border - 18),
        ] {
            for levels in [true, false] {
                let mut region = loaded_island(center, levels, &mut next);
                for case in 0..12 {
                    let count = match case {
                        0 => 1,
                        1 => 2,
                        2 | 3 => 80,
                        _ => 1 + next(80) as usize,
                    };
                    let spread = [24, 200, 800, 1][case % 4];
                    scatter_players(&mut region, center, count, spread, &mut next);
                    region.global.properties.simulation_distance =
                        [-1, 0, 2, 5, 8, 12][next(6) as usize];
                    let mut rules = (*region.global.rules).clone();
                    let generate = if next(2) == 0 { "false" } else { "true" };
                    let _ = rules.assign(SPECTATORS_GENERATE_CHUNKS, generate);
                    region.global.rules = std::sync::Arc::new(rules);
                    let label = format!("{center:?} levels={levels} case={case}");
                    let spawning = spawning_chunks(&region);
                    assert_eq!(spawning, reference::spawning_chunks(&region), "{label}");
                    let inhabited = inhabited_time_chunks(&region);
                    assert_eq!(
                        inhabited,
                        reference::inhabited_time_chunks(&region),
                        "{label}"
                    );
                    let everything = spawning_chunk_candidates(player_positions(&region), |_| true);
                    assert_eq!(
                        everything,
                        reference::spawning_chunk_candidates(player_positions(&region), |_| true),
                        "{label}"
                    );
                    if levels {
                        // 已加载模式下两次收集是同一份，随机刻阶段才能复用刷怪那份。
                        // In loaded mode both collections are the same list, which is
                        // what lets the random-tick stage reuse the spawning one.
                        assert_eq!(spawning, inhabited, "{label}");
                    }
                    compared += 1;
                    nonempty += usize::from(!spawning.is_empty() && spawning != everything);
                }
            }
        }
        assert_eq!(compared, 96);
        assert!(
            nonempty >= 30,
            "只有 {nonempty} 组的刷怪区块非空且被加载或等级挡掉一部分"
        );
    }

    /// `tick` 交回的列表就是官方那一份：内容和随机刻阶段重新收集的相同，顺序是老写法的
    /// 列表用同一个世界随机源打乱的结果（打乱取数的个数也就相同）；`spawn_mobs` 关掉、
    /// 没有算数的玩家时不交回，随机刻阶段自己收集；无限模式不交回。
    ///
    /// The list `tick` hands back is vanilla's one list: the same set the random-tick
    /// stage would collect, in the order the old list gets from the same world random
    /// (so the shuffle draws as many numbers). Nothing comes back with `spawn_mobs` off,
    /// with no counted player, or in the infinite mode.
    #[test]
    fn tick_hands_back_the_shuffled_spawning_list() {
        let mut next = lcg(7);
        let center = ChunkPos::new(2, -1);
        let mut region = loaded_island(center, true, &mut next);
        for (case, count) in [1_usize, 2, 30, 80].into_iter().enumerate() {
            scatter_players(
                &mut region,
                center,
                count,
                [24, 200, 800, 60][case],
                &mut next,
            );
            for player in region.players.values_mut() {
                player.game_mode = GameMode::Survival;
            }
            let expected_set = reference::inhabited_time_chunks(&region);
            // 打乱之前没有别的取数，所以拿这一刻开头的随机源副本打乱老写法的列表。
            // Nothing draws before the shuffle, so a copy of the random at the start
            // of the tick shuffles the old list.
            let mut expected = reference::spawning_chunks(&region);
            let replay = region.random.clone();
            mc_bamboo_blocks::shuffle(replay.source(), &mut expected);
            let handed = tick(&mut region).expect("已加载模式交回列表");
            assert_eq!(handed, expected, "case {case}");
            let mut sorted = handed;
            sorted.sort_unstable();
            assert_eq!(sorted, expected_set, "case {case}");
            assert_eq!(sorted, inhabited_time_chunks(&region), "case {case}");
        }
        // `spawn_mobs` 关掉时官方仍收集并打乱：交回的列表和取数都和开着时一样。
        // With `spawn_mobs` off vanilla still collects and shuffles: the list and the draws
        // match the enabled case.
        region.global.block_rules.spawn_mobs = false;
        let mut expected = reference::spawning_chunks(&region);
        let replay = region.random.clone();
        mc_bamboo_blocks::shuffle(replay.source(), &mut expected);
        let handed = tick(&mut region).expect("spawn_mobs 关掉也交回列表");
        assert_eq!(handed, expected, "spawn_mobs 关掉照样打乱");
        let after = region.random.clone();
        assert_eq!(
            after.source().next_long(),
            replay.source().next_long(),
            "打乱取的随机数一样"
        );
        region.global.block_rules.spawn_mobs = true;
        let mut rules = (*region.global.rules).clone();
        let _ = rules.assign(SPECTATORS_GENERATE_CHUNKS, "false");
        region.global.rules = std::sync::Arc::new(rules);
        for player in region.players.values_mut() {
            player.game_mode = GameMode::Spectator;
        }
        assert!(tick(&mut region).is_none(), "没有算数的玩家");
        let mut infinite = loaded_island(center, false, &mut next);
        scatter_players(&mut infinite, center, 10, 60, &mut next);
        for player in infinite.players.values_mut() {
            player.game_mode = GameMode::Survival;
        }
        assert!(
            tick(&mut infinite).is_none(),
            "无限模式两处口径不同，不交回"
        );
    }

    #[test]
    fn the_spawn_chunk_square_is_seventeen_by_seventeen() {
        let chunks: Vec<ChunkPos> =
            reference::chunk_square(ChunkPos::new(0, 0), SPAWN_CHUNK_RADIUS).collect();
        // 官方的追踪器八方向传播，所以是 17×17 的方形，不是 8 格的菱形。
        // The vanilla tracker propagates in eight directions, so this is a 17 by 17
        // square, not an 8-step diamond.
        assert_eq!(chunks.len(), 289);
        assert!(chunks.contains(&ChunkPos::new(8, 8)));
        assert!(!chunks.contains(&ChunkPos::new(9, 0)));
    }
}
