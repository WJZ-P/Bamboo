//! 新玩家进服与无床 / 锚重生的落脚点，照官方 `PlayerSpawnFinder.findSpawn`。
//!
//! 26.3 的两条链共用一个搜索：进服是 `PrepareSpawnTask.start` →
//! `PlayerSpawnFinder.findSpawn(level, worldRespawn.pos)`；重生若无可用个人出生点，
//! 是 `PlayerList.respawn` → `TeleportTransition.missingRespawnBlock` /
//! `createDefault` → `findAdjustedSharedSpawnPos` → `ServerPlayer.adjustSpawnLocation`
//! → 同一个 `findSpawn`。`/spawnpoint` 的强制个人点在方块允许时直接落地，
//! 不经过搜索（见 [`crate::player_respawn`]）。
//!
//! 搜索本身：`getGameType() == ADVENTURE` 直接 `fixupSpawnHeight`；否则半径取
//! `max(0, respawn_radius)` 与世界边界距离 `floor(getDistanceToBorder)` 的较小值，
//! 距离不大于 1 时半径为 1。候选数 `min(1024, (2r+1)^2)`，步长是和候选数互素的
//! `getCoprime`，起点偏移由 `RandomSource.createThreadLocalInstance().nextInt(count)`
//! 给出；依次加载候选区块并调 `getLevelRespawnPos` + `noCollisionNoLiquid`，
//! 第一个通过的列 `Vec3.atBottomCenterOf` 就是落点，全部失败再 `fixupSpawnHeight`。
//!
//! 官方逐个候选 `scheduleCandidate`：给候选所在区块挂 `SPAWN_SEARCH`（半径 0）票，区块
//! 加载完再在主线程上判这一列，没有超时。这里的 [`SpawnFinder`] 记住半径、步长、起点和
//! 下一个候选，在已交付的区块上一口气往下走，碰到没交付的区块就停下报 [`Step::NeedChunk`]，
//! 由主控挂票、等交付后接着走；不在这里同步生成区块，也不照没加载的列算落点。
//!
//! Join and bed/anchor-free respawn landings, following vanilla
//! `PlayerSpawnFinder.findSpawn`. Both paths share the same search: join uses
//! `PrepareSpawnTask.start`, while a respawn without a usable personal spawn
//! reaches it through `TeleportTransition.missingRespawnBlock` /
//! `createDefault` → `findAdjustedSharedSpawnPos` → `adjustSpawnLocation`.
//! A forced `/spawnpoint` lands directly when its two blocks allow respawning
//! (see [`crate::player_respawn`]).
//!
//! The search: `ADVENTURE` goes straight to `fixupSpawnHeight`; otherwise the
//! radius is `min(max(0, respawn_radius), floor(distanceToBorder))`, with a
//! minimum of 1 when the border distance is at most 1. `candidateCount` is
//! `min(1024, (2r+1)^2)`, the stride is `getCoprime`, and the start offset is
//! `RandomSource.createThreadLocalInstance().nextInt(count)`. Each candidate
//! column goes through `getLevelRespawnPos` + `noCollisionNoLiquid`; the first
//! success yields `Vec3.atBottomCenterOf`, and `fixupSpawnHeight` is the
//! all-candidates-failed fallback.
//!
//! Vanilla `scheduleCandidate` handles one candidate at a time: it tickets the
//! candidate's chunk with `SPAWN_SEARCH` (radius 0) and checks the column on
//! the main thread once the chunk is loaded, with no timeout. [`SpawnFinder`]
//! keeps the radius, stride, start offset and next candidate, walks on through
//! delivered chunks, and stops with [`Step::NeedChunk`] at an undelivered one so
//! the master can ticket it and resume after delivery. No synchronous
//! generation happens here and no landing is computed from unloaded columns.

use mc_bamboo_blocks::entity::JavaRandom;
use mc_bamboo_core::{BlockPos, ChunkPos, DimId, Vec3};
use mc_bamboo_data::{blocks, collision_shape, registries, state_fluid};
#[cfg(any(test, feature = "oracle-samples"))]
use mc_bamboo_data::{facts, state_facts};
use mc_bamboo_world::{chunk::HeightmapKind, store::ChunkStore};

use crate::{gamerules::GameRuleSet, world_options::LevelType, world_state::RespawnData};

/// 官方 `PlayerSpawnFinder` 的候选数上限。
/// The official `PlayerSpawnFinder` candidate cap.
const MAX_CANDIDATES: i32 = 1024;

/// 一次搜索的输入。
/// Inputs of one search.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Search<'a> {
    pub(crate) chunks: &'a ChunkStore,
    pub(crate) rules: &'a GameRuleSet,
    /// `WorldData.isFlatWorld()`；login / respawn 包也用它。
    /// `WorldData.isFlatWorld()`; also used by the login / respawn packets.
    pub(crate) level_type: LevelType,
    pub(crate) sea_level: i32,
    pub(crate) border: &'a mc_bamboo_blocks::WorldBorder,
    pub(crate) spawn: RespawnData,
    /// `WorldData.getGameType()`：冒险模式走 fixup 分支。
    /// `WorldData.getGameType()`: adventure goes through the fixup branch.
    pub(crate) default_game_mode: mc_bamboo_protocol::packet::play::GameMode,
}

impl Search<'_> {
    /// `ServerLevel.isFlat()` 与 `ChunkGenerator.getSeaLevel()` 的当前值。
    /// Current values of `ServerLevel.isFlat()` and `ChunkGenerator.getSeaLevel()`.
    pub(crate) fn level_flags(&self) -> (bool, i32) {
        if self.level_type.is_flat() {
            (true, mc_bamboo_world::flat::SEA_LEVEL)
        } else {
            (false, self.sea_level)
        }
    }
}

/// `NoiseBasedChunkGenerator.getSeaLevel()`：设置里的 `sea_level`。
/// `NoiseBasedChunkGenerator.getSeaLevel()`: the settings' `sea_level`.
pub(crate) fn noise_sea_level(level_type: LevelType) -> i32 {
    let Some(id) = level_type.settings_id() else {
        return mc_bamboo_world::flat::SEA_LEVEL;
    };
    mc_bamboo_worldgen::Worldgen::shared()
        .ok()
        .and_then(|worldgen| worldgen.settings(id).map(|settings| settings.sea_level))
        .unwrap_or(63)
}

/// 搜索还没法完成：候选区块没加载。调用方要等区块就绪后重试。
/// The search cannot finish yet: a candidate chunk is not loaded. The caller
/// must wait for chunk readiness and retry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct NotReady;

/// 一次渐进式搜索的步骤结果（照官方 `PlayerSpawnFinder.scheduleNext` / `scheduleCandidate`）。
///
/// One step of an incremental search (matching vanilla `PlayerSpawnFinder.scheduleNext` /
/// `scheduleCandidate`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Step {
    /// 找到精确落点。 / Exact landing found.
    Found(Landing),
    /// 当前候选列所在的区块尚未加载，需挂 `TicketType::SpawnSearch`（半径 0）等待。
    /// The current candidate's chunk is not loaded yet; ticket it with `SPAWN_SEARCH`
    /// (radius 0) and wait.
    NeedChunk(ChunkPos),
}

/// 对应官方 `PlayerSpawnFinder` 的单次搜索状态机：构造时按官方口径固定半径、候选数、
/// 互素步长与随机起点，随后按候选顺序逐格推进；遇到未加载区块只返回 [`Step::NeedChunk`]
/// 让调用方挂 `SPAWN_SEARCH` 票并等待，不超时、不对未加载列求高度或兜底。
///
/// Stateful counterpart of vanilla `PlayerSpawnFinder`: construction fixes the radius,
/// candidate count, coprime stride and random start offset once, then [`Self::step`] walks
/// candidates in order; an unloaded chunk yields [`Step::NeedChunk`] for a `SPAWN_SEARCH`
/// ticket with no timeout and no partial fallback.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct SpawnFinder {
    spawn: RespawnData,
    radius: i32,
    side: i32,
    count: i32,
    coprime: i32,
    offset: i32,
    next_index: i32,
    adventure: bool,
    random_state: i64,
}

impl SpawnFinder {
    /// 照官方 `PlayerSpawnFinder.findSpawn` 构造一次搜索。`seed` 为 `None` 时从进程内随机源播种。
    /// Construct a search as in vanilla `PlayerSpawnFinder.findSpawn`. `seed = None` seeds
    /// from the process-wide random source.
    pub(crate) fn new(search: &Search<'_>, seed: Option<i64>) -> Self {
        let spawn = search.spawn;
        if search.default_game_mode == mc_bamboo_protocol::packet::play::GameMode::Adventure {
            return Self {
                spawn,
                radius: 0,
                side: 1,
                count: 0,
                coprime: 0,
                offset: 0,
                next_index: 0,
                adventure: true,
                random_state: 0,
            };
        }
        let wanted = search
            .rules
            .int(mc_bamboo_data::gamerules::RESPAWN_RADIUS)
            .max(0);
        let distance = search
            .border
            .distance_to_border(f64::from(spawn.pos.x), f64::from(spawn.pos.z));
        let border = distance.floor() as i32;
        let mut radius = wanted.min(border);
        if border <= 1 {
            radius = 1;
        }
        let side = radius.saturating_mul(2).saturating_add(1);
        let count = MAX_CANDIDATES.min(side.saturating_mul(side)).max(1);
        let coprime = if count <= 16 { count - 1 } else { 17 };
        let mut random = match seed {
            Some(state) => JavaRandom::from_state(state),
            None => JavaRandom::new(thread_local_seed()),
        };
        let offset = random.next_int_bounded(count);
        Self {
            spawn,
            radius,
            side,
            count,
            coprime,
            offset,
            next_index: 0,
            adventure: false,
            random_state: random.state(),
        }
    }

    /// 当前待检查的候选列（或兜底点）所在的区块。
    /// The chunk of the candidate column (or fallback position) checked next.
    pub(crate) fn next_chunk(&self) -> ChunkPos {
        if self.adventure || self.next_index >= self.count {
            return self.spawn.pos.chunk();
        }
        let (x, z) = self.candidate_xz(self.next_index);
        ChunkPos::new(x >> 4, z >> 4)
    }

    fn candidate_xz(&self, index: i32) -> (i32, i32) {
        let slot = (self.offset.wrapping_add(self.coprime.wrapping_mul(index))) % self.count;
        let x = self
            .spawn
            .pos
            .x
            .wrapping_add(slot % self.side)
            .wrapping_sub(self.radius);
        let z = self
            .spawn
            .pos
            .z
            .wrapping_add(slot / self.side)
            .wrapping_sub(self.radius);
        (x, z)
    }

    /// 在 `chunks` 上按官方顺序推进搜索，直到命中落点或碰到未加载区块。
    /// Advance the search on `chunks` in vanilla order until a landing is found
    /// or an unloaded chunk is reached.
    pub(crate) fn step(&mut self, chunks: &ChunkStore, is_flat: bool) -> Step {
        if self.adventure {
            let chunk = self.spawn.pos.chunk();
            if !is_flat && !chunks.is_loaded(chunk) {
                return Step::NeedChunk(chunk);
            }
            let fixed = fixup_spawn_height_loaded(chunks, is_flat, self.spawn.pos);
            return Step::Found(Landing {
                position: bottom_center(fixed),
                yaw: self.spawn.yaw,
                pitch: self.spawn.pitch,
                candidate: None,
                radius: 0,
                offset: 0,
                random_state: 0,
            });
        }
        while self.next_index < self.count {
            let (x, z) = self.candidate_xz(self.next_index);
            let chunk = ChunkPos::new(x >> 4, z >> 4);
            if !is_flat && !chunks.is_loaded(chunk) {
                return Step::NeedChunk(chunk);
            }
            if let Some(found) = level_respawn_pos_loaded(chunks, is_flat, x, z)
                && no_collision_no_liquid_loaded(chunks, is_flat, found)
            {
                return Step::Found(Landing {
                    position: bottom_center(found),
                    yaw: self.spawn.yaw,
                    pitch: self.spawn.pitch,
                    candidate: Some(found),
                    radius: self.radius,
                    offset: self.offset,
                    random_state: self.random_state,
                });
            }
            self.next_index += 1;
        }
        // `scheduleNext` 走完 count 个候选后，最后一个是
        // `fixupSpawnHeight(level, spawnSuggestion)` 的无条件兜底。
        // After `count` candidates `scheduleNext` unconditionally falls back to
        // `fixupSpawnHeight(level, spawnSuggestion)`.
        let chunk = self.spawn.pos.chunk();
        if !is_flat && !chunks.is_loaded(chunk) {
            return Step::NeedChunk(chunk);
        }
        let fixed = fixup_spawn_height_loaded(chunks, is_flat, self.spawn.pos);
        Step::Found(Landing {
            position: bottom_center(fixed),
            yaw: self.spawn.yaw,
            pitch: self.spawn.pitch,
            candidate: None,
            radius: self.radius,
            offset: self.offset,
            random_state: self.random_state,
        })
    }
}

/// 等待区块就绪时挂在玩家上的状态。`join` 还没发 `player_position`，
/// `respawn` 已经发过重生包，就绪后补一次 `player_position`。
///
/// Per-player state while chunks are pending. `join` has not sent
/// `player_position` yet; `respawn` already sent the respawn sequence and
/// completes it with one `player_position` once ready.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct PendingLanding {
    pub(crate) join: bool,
    pub(crate) finder: SpawnFinder,
}

impl PendingLanding {
    pub(crate) fn join(finder: SpawnFinder) -> Self {
        Self { join: true, finder }
    }

    pub(crate) fn respawn(finder: SpawnFinder) -> Self {
        Self {
            join: false,
            finder,
        }
    }
}

/// 一次搜索的结果，供对拍逐项比较。
/// One search's result, so the oracle can compare every item.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Landing {
    pub(crate) position: Vec3,
    pub(crate) yaw: f32,
    pub(crate) pitch: f32,
    /// 命中的候选列；`fixupSpawnHeight` 兜底时是 `None`。
    /// The winning candidate column; `None` for the `fixupSpawnHeight` fallback.
    pub(crate) candidate: Option<BlockPos>,
    /// 官方 `PlayerSpawnFinder` 实际用过的半径。
    /// The radius actually used by vanilla `PlayerSpawnFinder`.
    pub(crate) radius: i32,
    /// 候选序列的起点偏移（官方 `offset`）。
    /// Start offset of the candidate walk (vanilla `offset`).
    pub(crate) offset: i32,
    /// 完成时的随机源内部状态（对拍用）。
    /// Internal random state on completion (for the oracle).
    pub(crate) random_state: i64,
}

impl Landing {
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn position_tuple(self) -> (f64, f64, f64) {
        (self.position.x, self.position.y, self.position.z)
    }
}

/// 对拍用：按官方 `PlayerSpawnFinder` 的构造顺序重放一次候选序列，
/// 返回 `(radius, offset, 随机源末态)`。冒险 / 强制个人点分支本身不取随机数，
/// 但 Java 对拍仍用这个口径报告这几个量。
/// Oracle helper: replay the official candidate walk's RNG draws and return
/// `(radius, offset, final RNG state)`. Adventure / forced personal branches
/// do not draw, but the Java oracle reports these values with the same seed.
#[cfg(feature = "oracle-samples")]
pub(crate) fn oracle_candidate_walk(search: &Search<'_>, seed: i64) -> (i32, i32, i64) {
    let wanted = search
        .rules
        .int(mc_bamboo_data::gamerules::RESPAWN_RADIUS)
        .max(0);
    let distance = search
        .border
        .distance_to_border(f64::from(search.spawn.pos.x), f64::from(search.spawn.pos.z));
    let border = distance.floor() as i32;
    let mut radius = wanted.min(border);
    if border <= 1 {
        radius = 1;
    }
    let side = radius.saturating_mul(2).saturating_add(1);
    let count = MAX_CANDIDATES.min(side.saturating_mul(side)).max(1);
    let mut random = JavaRandom::from_state(seed);
    let offset = random.next_int_bounded(count);
    (radius, offset, random.state())
}

/// 官方 `RandomSource.createThreadLocalInstance()` 的播种链：
/// `ThreadLocalRandom.current().nextLong()` → `SingleThreadedRandomSource.setSeed`
/// （xor 0x5DEECE66D 再掩 48 位）。对拍把 `ThreadLocalRandom` 的内部 `rnd`
/// 固定成 `thread_seed`，这里算出 `JavaRandom` 应有的初始状态。
///
/// Vanilla's `RandomSource.createThreadLocalInstance()` seeding chain:
/// `ThreadLocalRandom.current().nextLong()` → `SingleThreadedRandomSource.setSeed`
/// (xor 0x5DEECE66D then mask 48 bits). The oracle pins `ThreadLocalRandom`'s
/// internal `rnd` to `thread_seed`; this computes the matching `JavaRandom`
/// initial state.
#[cfg(feature = "oracle-samples")]
pub(crate) fn oracle_initial_seed(thread_seed: i64) -> i64 {
    const MULTIPLIER: u64 = 0x5_DEEC_E66D;
    const MASK: u64 = (1 << 48) - 1;
    // 对拍把 `PlayerSpawnFinder` 的随机源直接用固定种子构造：
    // `SingleThreadedRandomSource.setSeed` xor MULTIPLIER 得到 48 位初态。
    // The oracle constructs the official RNG from a fixed seed;
    // `SingleThreadedRandomSource.setSeed` xors MULTIPLIER for its state.
    ((thread_seed as u64 ^ MULTIPLIER) & MASK) as i64
}

/// 官方 `PlayerSpawnFinder.findSpawn` 的结果。给 `seed` 时随机源可复现
/// （生产代码传 `None`，照官方从线程本地随机源取不确定的种子；对拍传固定值）。
///
/// The result of vanilla `PlayerSpawnFinder.findSpawn`. A supplied `seed` makes
/// the random source reproducible; production passes `None` and uses the
/// official thread-local random, while the oracle passes a fixed seed.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn find_spawn(search: &Search<'_>, seed: Option<i64>) -> Result<Landing, NotReady> {
    let mut finder = SpawnFinder::new(search, seed);
    match finder.step(search.chunks, search.level_type.is_flat()) {
        Step::Found(landing) => Ok(landing),
        Step::NeedChunk(_) => Err(NotReady),
    }
}

/// 官方 `RandomSource.createThreadLocalInstance()` 用
/// `ThreadLocalRandom.current().nextLong()`；这里用进程内单调 + 时钟播种，
/// 保持逐次不同且不和世界的随机序列混在一起。
///
/// Vanilla's `RandomSource.createThreadLocalInstance()` uses
/// `ThreadLocalRandom.current().nextLong()`. A process-wide monotonic counter
/// plus the clock keeps successive searches distinct without sharing world RNG.
pub(crate) fn thread_local_seed() -> i64 {
    use std::{
        sync::atomic::{AtomicU64, Ordering},
        time::{SystemTime, UNIX_EPOCH},
    };
    static COUNTER: AtomicU64 = AtomicU64::new(0x9e37_79b9_7f4a_7c15);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    (nanos ^ COUNTER.fetch_add(0x9e37_79b9_7f4a_7c15, Ordering::Relaxed)) as i64
}

/// `Vec3.atBottomCenterOf`：y 贴着方块底，x / z 在方块中心。
/// `Vec3.atBottomCenterOf`: y at the block's bottom, x / z at its centre.
pub(crate) fn bottom_center(pos: BlockPos) -> Vec3 {
    Vec3::new(
        f64::from(pos.x) + 0.5,
        f64::from(pos.y),
        f64::from(pos.z) + 0.5,
    )
}

/// 读已加载（或超平坦模板）区块的一格方块状态。调用方已保证该列就绪。
/// Read one block state from a loaded chunk (or superflat template). Caller
/// guarantees the column is ready.
fn state_at_loaded(chunks: &ChunkStore, is_flat: bool, pos: BlockPos) -> u32 {
    if !chunks.height().contains(pos.y) {
        return blocks::AIR;
    }
    if let Some(state) = chunks.block(pos) {
        return state;
    }
    if is_flat {
        let chunk = chunks.chunk(pos.chunk());
        return chunk.block((pos.x & 15) as usize, pos.y, (pos.z & 15) as usize);
    }
    blocks::AIR
}

/// 读一个方块状态；噪声世界未交付列返回 `NotReady`。
/// Read one block state; an unloaded noise column returns `NotReady`.
#[cfg(any(test, feature = "oracle-samples"))]
fn state_at(search: &Search<'_>, pos: BlockPos) -> Result<u32, NotReady> {
    if !search.chunks.height().contains(pos.y) {
        return Ok(blocks::AIR);
    }
    if let Some(state) = search.chunks.block(pos) {
        return Ok(state);
    }
    if search.level_type.is_flat() {
        let chunk = search.chunks.chunk(pos.chunk());
        return Ok(chunk.block((pos.x & 15) as usize, pos.y, (pos.z & 15) as usize));
    }
    Err(NotReady)
}

/// `FluidState.isEmpty()`。
/// `FluidState.isEmpty()`.
fn fluid_is_empty(state: u32) -> bool {
    state_fluid(state).fluid == registries::fluid::EMPTY
}

/// `Block.isFaceFull(getCollisionShape(...), UP)`：碰撞形状的顶面覆盖整格。
/// `Block.isFaceFull(getCollisionShape(...), UP)`: the collision shape's top
/// face covers the whole block face.
fn face_full_up(state: u32) -> bool {
    collision_shape(state).iter().any(|box_| {
        box_.min_x <= 0.0
            && box_.max_x >= 1.0
            && box_.min_z <= 0.0
            && box_.max_z >= 1.0
            && (box_.max_y - 1.0).abs() < 1.0e-7
    })
}

/// `LevelChunk.getHeight(type, x, z)`：读已加载区块（或超平坦模板）里维护的高度图，
/// 返回最高的方块 y（不是它上面一格）。
/// `LevelChunk.getHeight(type, x, z)`: read the maintained heightmap of a loaded
/// chunk (or superflat template) and return the topmost block's y.
fn heightmap_y_loaded(chunks: &ChunkStore, kind: HeightmapKind, x: i32, z: i32) -> i32 {
    let chunk = ChunkPos::new(x >> 4, z >> 4);
    chunks
        .chunk(chunk)
        .heightmap_y(kind, (x & 15) as usize, (z & 15) as usize)
        - 1
}

/// `PlayerDimensions.makeBoundingBox` 的碰撞形状判据：只要有形状就算挡住玩家。
/// `PlayerDimensions.makeBoundingBox`: any collision shape blocks the player.
fn has_collision(state: u32) -> bool {
    !collision_shape(state).is_empty() || !fluid_is_empty(state)
}

/// `PlayerSpawnFinder.getLevelRespawnPos` 的一列判定（列所在区块已就绪）。
/// `PlayerSpawnFinder.getLevelRespawnPos` for one ready column.
fn level_respawn_pos_loaded(
    chunks: &ChunkStore,
    is_flat: bool,
    x: i32,
    z: i32,
) -> Option<BlockPos> {
    let min_y = chunks.height().min_y();
    let top = heightmap_y_loaded(chunks, HeightmapKind::MotionBlocking, x, z);
    if top < min_y {
        return None;
    }
    let surface = heightmap_y_loaded(chunks, HeightmapKind::WorldSurface, x, z);
    let floor = heightmap_y_loaded(chunks, HeightmapKind::OceanFloor, x, z);
    // 水面高于海底（`surface > ocean_floor`）时这一列站不住。
    // A liquid column whose surface sits above its ocean floor cannot hold a spawn.
    if surface <= top && surface > floor {
        return None;
    }
    // 从 topY+1 往下：先撞到流体就放弃，先撞到满碰撞顶面就站在它上面。
    // From topY+1 down: a fluid aborts; the first full collision top face wins.
    let mut y = top + 1;
    while y >= min_y {
        let state = state_at_loaded(chunks, is_flat, BlockPos::new(x, y, z));
        if !fluid_is_empty(state) {
            return None;
        }
        if face_full_up(state) {
            return Some(BlockPos::new(x, y + 1, z));
        }
        y -= 1;
    }
    None
}

/// `PlayerSpawnFinder.noCollisionNoLiquid`：玩家站在 `pos` 时脚和头两格
/// 都没有碰撞形状、没有流体，等价官方 `CollisionGetter.noCollision(null, AABB, true)`。
///
/// `PlayerSpawnFinder.noCollisionNoLiquid`: neither the feet nor the head block
/// has a collision shape or fluid, equivalent to vanilla
/// `CollisionGetter.noCollision(null, AABB, true)`.
fn no_collision_no_liquid_loaded(chunks: &ChunkStore, is_flat: bool, pos: BlockPos) -> bool {
    for y in [pos.y, pos.y + 1] {
        let state = state_at_loaded(chunks, is_flat, BlockPos::new(pos.x, y, pos.z));
        if has_collision(state) {
            return false;
        }
    }
    true
}

/// `PlayerSpawnFinder.fixupSpawnHeight`：从暂定点往上找能站的位置，再贴回地面。
/// `PlayerSpawnFinder.fixupSpawnHeight`: move up to a standable position, then
/// settle back onto the ground.
fn fixup_spawn_height_loaded(chunks: &ChunkStore, is_flat: bool, start: BlockPos) -> BlockPos {
    let standable = |y: i32| -> bool {
        for at in [y, y + 1] {
            let state = state_at_loaded(chunks, is_flat, BlockPos::new(start.x, at, start.z));
            if has_collision(state) {
                return false;
            }
        }
        true
    };
    let height = chunks.height();
    let max_y = height.max_y();
    let mut y = start.y;
    while !standable(y) && y < max_y {
        y += 1;
    }
    y -= 1;
    while standable(y) && y > height.min_y() {
        y -= 1;
    }
    BlockPos::new(start.x, y + 1, start.z)
}

/// 界面「回出生点」落在哪：出生点那一列能站的高度，和重生在那一格一样。区块不在内存里时照存的那格，
/// 只有超平坦没改过的默认出生点按模板取地面，它的 y 只是占位，照着落会摔下去。
///
/// Where the admin UI's "back to spawn" lands: the height one can stand at in the spawn's column, as
/// respawning on that block would. With the chunk not in memory the saved block is used as is, except
/// for a superflat world's untouched default spawn: its y is a placeholder to fall from, so the
/// ground comes from the template.
pub(crate) fn above_ground(region: &crate::region::Region, spawn: BlockPos) -> Vec3 {
    let is_flat = region.dim == DimId::Overworld && region.global.world_gen.level_type.is_flat();
    let known = region.chunks.is_loaded(spawn.chunk())
        || is_flat && spawn == crate::world_state::DEFAULT_SPAWN_POS;
    bottom_center(if known {
        fixup_spawn_height_loaded(&region.chunks, is_flat, spawn)
    } else {
        spawn
    })
}

/// `Region` 上取一次搜索输入，世界出生点用存档里的那一份（进服的 `PrepareSpawnTask`
/// 读 `ServerLevelData.getRespawnData()`，不按边界调整）。
/// Collect a search's inputs from a `Region`, with the saved world spawn (joining reads
/// `ServerLevelData.getRespawnData()` in `PrepareSpawnTask`, unadjusted).
pub(crate) fn search_from(region: &crate::region::Region) -> Search<'_> {
    Search {
        chunks: &region.chunks,
        rules: &region.global.rules,
        level_type: region.global.world_gen.level_type,
        sea_level: region.global.world_gen.sea_level(),
        border: &region.global.world_border,
        spawn: region.global.spawn,
        default_game_mode: region.global.default_game_mode,
    }
}

/// 进服用存档里的出生点；重生走 `TeleportTransition.createDefault` /
/// `missingRespawnBlock`，读的是 `ServerLevel.getRespawnData()`，即按边界调整过的那份。
///
/// Joining uses the saved spawn; respawning goes through
/// `TeleportTransition.createDefault` / `missingRespawnBlock`, which read
/// `ServerLevel.getRespawnData()`, the border-adjusted one.
pub(crate) fn search_for(region: &crate::region::Region, join: bool) -> Search<'_> {
    let mut search = search_from(region);
    if !join {
        search.spawn = border_adjusted_spawn(&region.chunks, search.border, search.spawn);
    }
    search
}

/// 官方 `Level.getWorldBorderAdjustedRespawnData`：出生点那一格在边界里就原样用，
/// 否则换到边界中心那一列 `getHeightmapPos(MOTION_BLOCKING, containing(cx, 0, cz))`，
/// 朝向不变。`MinecraftServer.updateEffectiveRespawnData` 每刻在 `levels` 之前算一次，
/// `ServerLevel.getRespawnData()` 给的就是它。列所在区块没加载时官方 `Level.getHeight`
/// 给 `getMinY()`。边界中心不会超出 ±29999984，`getHeight` 里 ±3000 万之外的海平面分支走不到。
///
/// Vanilla `Level.getWorldBorderAdjustedRespawnData`: a spawn inside the border is used
/// as is; otherwise it moves to `getHeightmapPos(MOTION_BLOCKING, containing(cx, 0,
/// cz))` at the border centre, keeping the angles. `MinecraftServer
/// .updateEffectiveRespawnData` computes it every tick before `levels`, and
/// `ServerLevel.getRespawnData()` returns it. With the column's chunk unloaded vanilla
/// `Level.getHeight` gives `getMinY()`. The centre never exceeds ±29999984, so the
/// sea-level branch beyond ±30 000 000 in `getHeight` is unreachable.
pub(crate) fn border_adjusted_spawn(
    chunks: &ChunkStore,
    border: &mc_bamboo_blocks::WorldBorder,
    spawn: RespawnData,
) -> RespawnData {
    if border.is_within_bounds_pos(spawn.pos) {
        return spawn;
    }
    let x = mc_bamboo_core::mth::floor(border.center_x());
    let z = mc_bamboo_core::mth::floor(border.center_z());
    let chunk = ChunkPos::new(x >> 4, z >> 4);
    let y = if chunks.is_loaded(chunk) {
        chunks.chunk(chunk).heightmap_y(
            HeightmapKind::MotionBlocking,
            (x & 15) as usize,
            (z & 15) as usize,
        )
    } else {
        chunks.height().min_y()
    };
    RespawnData::of(spawn.dim, BlockPos::new(x, y, z), spawn.yaw, spawn.pitch)
}

/// 启动一次世界出生点落位搜索：立即在当前已加载区块上推进，命中则返回 `Ok(landing)`，
/// 否则返回挂着状态机的 `Err(finder)` 由调用方挂 `SPAWN_SEARCH` 票并等区块交付。
///
/// Start a world-spawn landing search: advance immediately on loaded chunks, returning
/// `Ok(landing)` when ready or `Err(finder)` so the caller can ticket `SPAWN_SEARCH`
/// and wait for delivery.
pub(crate) fn start_world_spawn(
    region: &crate::region::Region,
    join: bool,
) -> Result<Landing, SpawnFinder> {
    let search = search_for(region, join);
    let mut finder = SpawnFinder::new(&search, None);
    match finder.step(search.chunks, search.level_type.is_flat()) {
        Step::Found(landing) => Ok(landing),
        Step::NeedChunk(_) => Err(finder),
    }
}

/// 供对拍用：直接在一份 `Search` 上跑共用的落位逻辑（不需要完整 `Region`）。
/// For the oracle: run the shared landing logic on a bare `Search`.
#[cfg(any(test, feature = "oracle-samples"))]
pub(crate) fn landing_from_search(
    search: &Search<'_>,
    personal: Option<RespawnData>,
    seed: Option<i64>,
) -> Result<(Landing, bool), NotReady> {
    if let Some(personal) = personal
        && personal_spawn_ready(search, personal)
    {
        return Ok((
            Landing {
                position: Vec3::new(
                    f64::from(personal.pos.x) + 0.5,
                    f64::from(personal.pos.y) + 0.1,
                    f64::from(personal.pos.z) + 0.5,
                ),
                yaw: personal.yaw,
                pitch: personal.pitch,
                candidate: None,
                radius: 0,
                offset: 0,
                random_state: 0,
            },
            false,
        ));
    }
    let landing = find_spawn(search, seed)?;
    Ok((landing, personal.is_some()))
}

/// 个人点的两格能不能重生（官方 `isPossibleToRespawnInThis`）。
/// Whether a personal spawn's two blocks allow respawning.
#[cfg(any(test, feature = "oracle-samples"))]
pub(crate) fn personal_spawn_ready(search: &Search<'_>, spawn: RespawnData) -> bool {
    let feet = state_at(search, spawn.pos).unwrap_or(blocks::STONE);
    let head = state_at(search, spawn.pos.offset(0, 1, 0)).unwrap_or(blocks::STONE);
    respawn_block_allowed(feet) && respawn_block_allowed(head)
}

/// `Block.isPossibleToRespawnInThis`：不是固体也不是液体。
/// `Block.isPossibleToRespawnInThis`: neither solid nor liquid.
#[cfg(any(test, feature = "oracle-samples"))]
fn respawn_block_allowed(state: u32) -> bool {
    let facts = state_facts(state);
    facts & facts::SOLID == 0 && facts & mc_bamboo_data::facts::LIQUID == 0
}

/// 推进岛上所有挂着等出生落点区块的玩家（照官方 `PlayerSpawnFinder.scheduleNext`：
/// 逐候选等待，无超时、绝不照未加载区块算兜底）。返回仍需挂 `TicketType::SpawnSearch`
/// 票的区块列表。
///
/// Advance every player on this region waiting for spawn chunks (matching vanilla
/// `PlayerSpawnFinder.scheduleNext`: wait candidate-by-candidate with no timeout and
/// never evaluate unloaded chunks). Returns chunks that still need a `SPAWN_SEARCH`
/// ticket.
pub(crate) fn finish_pending(region: &mut crate::region::Region) -> Vec<ChunkPos> {
    use crate::inbound::PlayerId;

    let is_flat = region.global.world_gen.level_type.is_flat();
    let pending: Vec<PlayerId> = region
        .players
        .iter()
        .filter(|(_, player)| player.spawn_pending.is_some())
        .map(|(&id, _)| id)
        .collect();
    let mut needed = Vec::new();
    for id in pending {
        let Some(mut state) = region.players.get(&id).and_then(|p| p.spawn_pending) else {
            continue;
        };
        match state.finder.step(&region.chunks, is_flat) {
            Step::Found(landing) => finish_one(region, id, state.join, landing),
            Step::NeedChunk(chunk) => {
                if let Some(player) = region.players.get_mut(&id) {
                    player.spawn_pending = Some(state);
                }
                if !needed.contains(&chunk) {
                    needed.push(chunk);
                }
            }
        }
    }
    needed
}

/// 一名玩家的落位：重生补 `player_position`（和官方 `connection.teleport` 一致），
/// 进服走 `movement::teleport`；两者都更新服务端坐标和 `player_grid`，
/// 跨岛搬运照 1b 的路径由主控按玩家所在区块完成。
///
/// Place one player: respawn appends `player_position` (like vanilla
/// `connection.teleport`), join uses `movement::teleport`. Both update the
/// server-side position and grid; cross-island relocation uses the 1b path.
pub(crate) fn finish_one(
    region: &mut crate::region::Region,
    id: crate::inbound::PlayerId,
    join: bool,
    landing: Landing,
) {
    let position = landing.position;
    let yaw = landing.yaw;
    let pitch = landing.pitch;
    if join {
        let tick = region.tick;
        if let Some(player) = region.players.get_mut(&id) {
            player.yaw = yaw;
            player.pitch = pitch;
            crate::movement::teleport(
                player,
                &mut region.links,
                &mut region.player_grid,
                tick,
                position,
            );
        }
    } else {
        crate::command::place_player_at_respawn(region, id, position, yaw, pitch);
    }
    if let Some(player) = region.players.get_mut(&id) {
        player.spawn_pending = None;
        player.health_sync = crate::player_hurt::HealthSync::of(player);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mc_bamboo_blocks::WorldBorder;
    use mc_bamboo_data::blocks;
    use mc_bamboo_world::MIN_Y;

    fn flat<'a>(
        chunks: &'a ChunkStore,
        rules: &'a GameRuleSet,
        spawn: BlockPos,
        radius: i32,
    ) -> Search<'a> {
        // 测试专用：借用一份静态边界，够大，半径不被它裁小。
        // Test-only: a static, huge border so the radius is not clamped.
        static BORDER: std::sync::LazyLock<WorldBorder> =
            std::sync::LazyLock::new(WorldBorder::default);
        let _ = radius;
        Search {
            chunks,
            rules,
            level_type: LevelType::Flat,
            sea_level: mc_bamboo_world::flat::SEA_LEVEL,
            border: &BORDER,
            spawn: RespawnData::of(mc_bamboo_core::DimId::Overworld, spawn, 0.0, 0.0),
            default_game_mode: mc_bamboo_protocol::packet::play::GameMode::Creative,
        }
    }

    /// `getWorldBorderAdjustedRespawnData`：边界里的出生点不动；在边界外就换到边界中心
    /// 那一列 `MOTION_BLOCKING` 的高度（超平坦的草上面一格），朝向保留；那一列没加载时
    /// 高度是 `getMinY()`。
    ///
    /// `getWorldBorderAdjustedRespawnData`: a spawn inside the border stays; outside, it
    /// moves to the `MOTION_BLOCKING` height of the border centre column (one above the
    /// flat grass) with its angles; an unloaded column gives `getMinY()`.
    #[test]
    fn a_spawn_outside_the_border_moves_to_the_centre_column() {
        let chunks = ChunkStore::flat();
        let mut border = WorldBorder::default();
        let spawn = RespawnData::of(
            mc_bamboo_core::DimId::Overworld,
            BlockPos::new(8, 70, 8),
            45.0,
            10.0,
        );
        assert_eq!(border_adjusted_spawn(&chunks, &border, spawn), spawn);
        let _ = border.set_center(100.7, -40.2);
        let _ = border.set_size(16.0);
        let adjusted = border_adjusted_spawn(&chunks, &border, spawn);
        assert_eq!(adjusted.pos, BlockPos::new(100, -60, -41));
        assert_eq!((adjusted.yaw, adjusted.pitch), (45.0, 10.0));
        let unloaded = ChunkStore::loaded();
        assert_eq!(
            border_adjusted_spawn(&unloaded, &border, spawn).pos,
            BlockPos::new(100, MIN_Y, -41)
        );
    }

    #[test]
    fn radius_zero_finds_the_exact_spawn_column() {
        let rules = GameRuleSet::vanilla();
        let mut assigned = rules.clone();
        let _ = assigned.assign(mc_bamboo_data::gamerules::RESPAWN_RADIUS, "0");
        let chunks = ChunkStore::flat();
        let landing = find_spawn(
            &flat(&chunks, &assigned, BlockPos::new(8, 0, 8), 0),
            Some(1),
        )
        .expect("infinite flat chunks are ready");
        assert_eq!(landing.position_tuple(), (8.5, -60.0, 8.5));
        assert_eq!(landing.candidate, Some(BlockPos::new(8, -60, 8)));
        assert_eq!(landing.radius, 0);
        assert_eq!(landing.offset, 0);
    }

    #[test]
    fn default_radius_finds_a_grass_surface_near_the_spawn() {
        let rules = GameRuleSet::vanilla();
        let chunks = ChunkStore::flat();
        let landing = find_spawn(&flat(&chunks, &rules, BlockPos::new(8, 0, 8), 10), Some(42))
            .expect("infinite flat chunks are ready");
        assert_eq!(landing.radius, 10);
        assert_eq!(landing.position.y, -60.0);
        let pos = landing.candidate.expect("flat has standable columns");
        assert!((-2..=18).contains(&pos.x) && (-2..=18).contains(&pos.z));
        assert_eq!(pos.y, -60);
        // 草方块在落脚点正下方。/ Grass is directly below the landing column.
        assert_eq!(
            chunks.block(BlockPos::new(pos.x, -61, pos.z)),
            Some(blocks::GRASS_BLOCK)
        );
    }

    /// 区块没就绪时返回 `NotReady`；全部就绪后同一个搜索给出同一个精确落点。
    /// An unready chunk yields `NotReady`; once delivered the same search gives
    /// the same exact landing.
    #[test]
    fn unready_noise_chunk_defers_until_the_same_landing_is_available() {
        use mc_bamboo_world::column::ChunkColumn;
        let mut rules = GameRuleSet::vanilla();
        let _ = rules.assign(mc_bamboo_data::gamerules::RESPAWN_RADIUS, "0");
        static BORDER: std::sync::LazyLock<WorldBorder> =
            std::sync::LazyLock::new(WorldBorder::default);
        let mut chunks = ChunkStore::loaded();
        let spawn = RespawnData::of(
            mc_bamboo_core::DimId::Overworld,
            BlockPos::new(40, -60, 40),
            0.0,
            0.0,
        );
        let unready = Search {
            chunks: &chunks,
            rules: &rules,
            level_type: LevelType::Normal,
            sea_level: 63,
            border: &BORDER,
            spawn,
            default_game_mode: mc_bamboo_protocol::packet::play::GameMode::Creative,
        };
        assert_eq!(find_spawn(&unready, Some(7)), Err(NotReady));
        // 走正式的区块交付路径：种子无关的模板就是噪声世界这一格的等价内容。
        // Deliver through the real chunk path; the template stands in for the
        // generated column (the algorithm only reads its heightmaps / blocks).
        chunks.load(ChunkPos::new(2, 2), Box::new(ChunkColumn::from_template()));
        let ready = Search {
            chunks: &chunks,
            rules: &rules,
            level_type: LevelType::Normal,
            sea_level: 63,
            border: &BORDER,
            spawn,
            default_game_mode: mc_bamboo_protocol::packet::play::GameMode::Creative,
        };
        let landing = find_spawn(&ready, Some(7)).expect("交付后能算落点");
        assert_eq!(landing.position_tuple(), (40.5, -60.0, 40.5));
        assert_eq!(landing.candidate, Some(BlockPos::new(40, -60, 40)));
        assert_eq!(landing.radius, 0);
    }

    /// 冒险模式：findSpawn 直接 fixupSpawnHeight，不受半径 / 随机源影响。
    /// Adventure: findSpawn goes straight to fixupSpawnHeight, with no scatter.
    #[test]
    fn adventure_skips_the_scatter() {
        let mut rules = GameRuleSet::vanilla();
        let _ = rules.assign(mc_bamboo_data::gamerules::RESPAWN_RADIUS, "10");
        let chunks = ChunkStore::flat();
        let mut search = flat(&chunks, &rules, BlockPos::new(8, 0, 8), 10);
        search.default_game_mode = mc_bamboo_protocol::packet::play::GameMode::Adventure;
        let landing = find_spawn(&search, Some(42)).expect("chunks ready");
        assert_eq!(landing.position_tuple(), (8.5, -60.0, 8.5));
        assert_eq!(landing.radius, 0);
        assert_eq!(landing.offset, 0);
    }

    /// 强制个人点两格可重生时直接落地；被实心方块堵住时回退到搜索。
    /// A forced personal spawn lands directly when its two blocks allow
    /// respawning, and falls back to the search when blocked.
    #[test]
    fn forced_personal_spawn_uses_the_official_direct_branch() {
        let mut rules = GameRuleSet::vanilla();
        let _ = rules.assign(mc_bamboo_data::gamerules::RESPAWN_RADIUS, "0");
        let mut chunks = ChunkStore::flat();
        let personal = RespawnData::of(
            mc_bamboo_core::DimId::Overworld,
            BlockPos::new(4, -60, 4),
            0.0,
            0.0,
        );
        assert!(personal_spawn_ready(
            &flat(&chunks, &rules, BlockPos::new(8, 0, 8), 0),
            personal
        ));
        let (direct, missing) = landing_from_search(
            &flat(&chunks, &rules, BlockPos::new(8, 0, 8), 0),
            Some(personal),
            Some(1),
        )
        .expect("chunks ready");
        assert!(!missing);
        assert_eq!(direct.position_tuple(), (4.5, -59.9, 4.5));
        // 个人点被石头堵住：官方回退到世界出生点 + findSpawn，并发 missing 包。
        chunks.set_block(BlockPos::new(4, -60, 4), blocks::STONE);
        let (fallback, missing) = landing_from_search(
            &flat(&chunks, &rules, BlockPos::new(8, 0, 8), 0),
            Some(personal),
            Some(1),
        )
        .expect("chunks ready");
        assert!(missing);
        assert_eq!(fallback.position_tuple(), (8.5, -60.0, 8.5));
    }

    /// 交付一个在 `surface_y - 1` 放 `fill`、在 `surface_y` 放 `top` 的区块，供固定种子测试。
    /// Deliver a chunk with `fill` at `surface_y - 1` and `top` at `surface_y`.
    fn load_solid_chunk(
        chunks: &mut ChunkStore,
        chunk: ChunkPos,
        fill: u32,
        top: u32,
        surface_y: i32,
    ) {
        chunks.finish_light_updates();
        chunks.load(
            chunk,
            Box::new(mc_bamboo_world::column::ChunkColumn::from_template()),
        );
        let base_x = chunk.x * 16;
        let base_z = chunk.z * 16;
        for dx in 0..16 {
            for dz in 0..16 {
                chunks.set_block(BlockPos::new(base_x + dx, surface_y - 1, base_z + dz), fill);
                chunks.set_block(BlockPos::new(base_x + dx, surface_y, base_z + dz), top);
            }
        }
        chunks.finish_light_updates();
    }

    /// 噪声世界冷启动：超过 40 刻（测试跑 200 刻）区块仍未交付时，绝不超时或回退到
    /// 未加载列的 `y = -63`；一旦当前候选区块交付，立即落到精确地表高度。
    ///
    /// Cold-start noise world: waiting past 40 ticks (tested for 200) without chunk
    /// delivery never times out or lands at `y = -63` on an unloaded column; as soon as
    /// the current candidate chunk arrives, the player lands on the exact surface.
    #[test]
    fn pending_landing_waits_past_40_ticks_and_lands_on_surface() {
        use crate::{inbound::PlayerId, player::Player, region::Region};
        use mc_bamboo_protocol::packet::play::ClientInformation;

        let mut region = Region::new(2, 20, false);
        region.chunks = ChunkStore::loaded();
        region.global.world_gen.level_type = LevelType::Normal;
        region.global.spawn = RespawnData::of(
            mc_bamboo_core::DimId::Overworld,
            BlockPos::new(96, 64, -32),
            0.0,
            0.0,
        );
        let search = search_for(&region, true);
        let finder = SpawnFinder::new(&search, Some(12345));
        let expected_chunk = finder.next_chunk();

        let id = PlayerId(1);
        let mut player = Player::new(
            id,
            uuid::Uuid::nil(),
            "ColdBot".into(),
            mc_bamboo_protocol::packet::play::GameMode::Survival,
            ClientInformation::default(),
            crate::region::temporary_position(&region),
        );
        player.spawn_pending = Some(PendingLanding::join(finder));
        region.insert_player(player);

        // 连续推进 200 刻（远超旧版 40 刻超时）：仍保持等待，绝不落到 y = -63。
        // Advance 200 ticks (well past the old 40-tick timeout): still pending, never y = -63.
        for _ in 0..200 {
            let needed = finish_pending(&mut region);
            assert_eq!(needed, vec![expected_chunk]);
            let player = &region.players[&id];
            assert!(
                player.spawn_pending.is_some(),
                "pending spawn must not time out before candidate chunk loads"
            );
            assert!(
                player.position().y > 0.0,
                "pending player must not fall back to bedrock y=-63"
            );
        }

        // 只交付当前候选所在的单个区块（其余半径内区块仍未加载）：立即落在精确地表 y = 71。
        // Deliver only the single candidate chunk: lands immediately at exact surface y = 71.
        load_solid_chunk(
            &mut region.chunks,
            expected_chunk,
            blocks::STONE,
            blocks::GRASS_BLOCK,
            70,
        );
        let needed = finish_pending(&mut region);
        assert!(needed.is_empty());
        let player = &region.players[&id];
        assert!(player.spawn_pending.is_none());
        assert_eq!(player.position().y, 71.0);
    }

    /// 逐候选推进：第一个候选区块全是水时，跳过其中所有候选列并在下一个候选区块停下，
    /// 不重掷随机数；第二个候选区块交付后落点与一次性 `find_spawn` 完全一致。
    ///
    /// Candidate-by-candidate stepping: when the first candidate chunk is all water,
    /// skip its columns and pause on the next candidate chunk without rerolling RNG;
    /// once delivered, the landing matches one-shot `find_spawn`.
    #[test]
    fn spawn_finder_steps_across_water_chunk_without_rerolling() {
        static BORDER: std::sync::LazyLock<WorldBorder> =
            std::sync::LazyLock::new(WorldBorder::default);
        let rules = GameRuleSet::vanilla();
        let mut chunks = ChunkStore::loaded();
        let spawn = RespawnData::of(
            mc_bamboo_core::DimId::Overworld,
            BlockPos::new(8, 64, 8),
            0.0,
            0.0,
        );
        let search = Search {
            chunks: &chunks,
            rules: &rules,
            level_type: LevelType::Normal,
            sea_level: 63,
            border: &BORDER,
            spawn,
            default_game_mode: mc_bamboo_protocol::packet::play::GameMode::Survival,
        };
        let mut finder = SpawnFinder::new(&search, Some(42));
        let first_chunk = finder.next_chunk();
        assert_eq!(finder.step(&chunks, false), Step::NeedChunk(first_chunk));

        // 第一块全淹在水里（水下有石头，surface > ocean_floor）。
        // First chunk is submerged (stone floor under water, surface > ocean_floor).
        load_solid_chunk(&mut chunks, first_chunk, blocks::STONE, blocks::WATER, 62);
        let Step::NeedChunk(second_chunk) = finder.step(&chunks, false) else {
            panic!("water-only first chunk should advance to another unloaded chunk");
        };
        assert_ne!(second_chunk, first_chunk);

        // 第二块是可站立的草地：立即命中，且与一次性 `find_spawn` 相同。
        // Second chunk is standable grass: resolves and matches one-shot `find_spawn`.
        load_solid_chunk(
            &mut chunks,
            second_chunk,
            blocks::STONE,
            blocks::GRASS_BLOCK,
            72,
        );
        let Step::Found(stepped) = finder.step(&chunks, false) else {
            panic!("standable second chunk must yield a landing");
        };
        assert_eq!(stepped.position.y, 73.0);

        let full_search = Search {
            chunks: &chunks,
            rules: &rules,
            level_type: LevelType::Normal,
            sea_level: 63,
            border: &BORDER,
            spawn,
            default_game_mode: mc_bamboo_protocol::packet::play::GameMode::Survival,
        };
        assert_eq!(find_spawn(&full_search, Some(42)), Ok(stepped));
    }

    /// 冒险模式与全部候选失败兜底：出生点区块未加载时绝不拿未加载列跑 `fixupSpawnHeight`。
    /// Adventure mode and all-candidates-failed fallback never run `fixupSpawnHeight`
    /// on an unloaded spawn column.
    #[test]
    fn fixup_fallback_requires_loaded_spawn_chunk() {
        static BORDER: std::sync::LazyLock<WorldBorder> =
            std::sync::LazyLock::new(WorldBorder::default);
        let mut rules = GameRuleSet::vanilla();
        let _ = rules.assign(mc_bamboo_data::gamerules::RESPAWN_RADIUS, "0");
        let mut chunks = ChunkStore::loaded();
        let spawn = RespawnData::of(
            mc_bamboo_core::DimId::Overworld,
            BlockPos::new(8, 64, 8),
            0.0,
            0.0,
        );
        let search = Search {
            chunks: &chunks,
            rules: &rules,
            level_type: LevelType::Normal,
            sea_level: 63,
            border: &BORDER,
            spawn,
            default_game_mode: mc_bamboo_protocol::packet::play::GameMode::Adventure,
        };
        let mut finder = SpawnFinder::new(&search, Some(1));
        assert_eq!(
            finder.step(&chunks, false),
            Step::NeedChunk(ChunkPos::new(0, 0))
        );
        load_solid_chunk(
            &mut chunks,
            ChunkPos::new(0, 0),
            blocks::STONE,
            blocks::GRASS_BLOCK,
            65,
        );
        let Step::Found(landing) = finder.step(&chunks, false) else {
            panic!("loaded spawn chunk must resolve adventure fixup");
        };
        assert_eq!(landing.position_tuple(), (8.5, 66.0, 8.5));
    }
}
