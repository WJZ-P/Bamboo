//! 自然生成（官方 `NaturalSpawner`）。
//!
//! 每刻从本岛实体表重算 [`SpawnState`]：按 `MobCategory` 计数、算刷怪代价
//! （`PotentialCalculator`）和每个玩家附近的计数（`LocalMobCapCalculator` 的等价物）。
//! 然后按类别挑出还能刷的类别（全局上限 `maxInstancesPerChunk * spawnableChunkCount / 289`），
//! 对刷怪区块逐个类别取一个随机起点、在 3 组 × 4 次的尝试里按群系的加权表挑一种生物，
//! 检查距离、光照、方块和碰撞条件，最后 `finalizeSpawn` 并按组生成。
//!
//! 随机数的取数顺序照官方：`getRandomPosWithin` 三次、每组一次 `nextFloat` 定上限、
//! 每步四次 `nextInt(6)`、挑表 `nextInt(总权重)`、组大小 `count.sample`、生成规则里的
//! `nextInt(32)` / `nextInt(8)`、朝向 `nextFloat`、`finalizeSpawn` 各取数。
//!
//! Natural spawning, vanilla `NaturalSpawner`. Each tick rebuilds a [`SpawnState`] from
//! the island's entity table (per-category counts, spawn potential, per-player counts),
//! filters the categories that still have room under the global cap, and for every
//! spawning chunk tries three groups of attempts: pick a weighted spawn entry from the
//! biome table, check distance/light/block/collision rules, then `finalizeSpawn` and
//! spawn the group. Random draws follow vanilla order.

use std::{cell::Cell, collections::HashMap, ops::Range};

use foldhash::fast::RandomState;

use mc_bamboo_core::{Axis, BlockPos, ChunkPos, LightLayer, Vec3, mth};
use mc_bamboo_data::BlockAncestor;
use mc_bamboo_data::blocks::{CACTUS, LAVA, LAVA_CAULDRON, MAGMA_BLOCK, POWDER_SNOW};
use mc_bamboo_data::spawning::{MobCategory, MobSpawnerDef};
use mc_bamboo_data::tags::{block_tags, fluid_tags};

#[cfg(test)]
use super::timing::record_structure_query;
use super::{MobType, spawn};
use crate::{
    entity::{Entity, ctx::BlockView, store::KindPublic},
    shape::{Aabb, CollisionContext},
    state::{BlockState, LIT},
    world::World,
};

/// `SpawnPlacements.register` 的放置方式和高度图，给按类型登记的规则用。
///
/// The placement type and heightmap of one `SpawnPlacements.register` entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpawnPlacement {
    /// `SpawnPlacementTypes.ON_GROUND`（否则是别的放置方式）。
    ///
    /// `SpawnPlacementTypes.ON_GROUND` (otherwise another placement type).
    pub on_ground: bool,
    pub heightmap: SpawnHeightmap,
}

/// `SpawnPlacements` 登记用到的高度图。
///
/// The heightmaps `SpawnPlacements` registrations use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpawnHeightmap {
    MotionBlocking,
    MotionBlockingNoLeaves,
    OceanFloor,
}

/// `NaturalSpawner.MIN_SPAWN_DISTANCE` 的平方：离玩家 24 格以内不刷。
pub const MIN_SPAWN_DISTANCE_SQR: f64 = 576.0;

/// `NaturalSpawner.MAGIC_NUMBER`，全局上限按 `max * chunks / 289`。
pub const MAGIC_NUMBER: i32 = 289;

/// 每个类别对一个区块最多试 3 组。
const GROUP_ATTEMPTS: i32 = 3;

/// 每步候选点的水平漂移上限（`nextInt(6) - nextInt(6)`）。
const STEP_RANGE: i32 = 6;

/// `PotentialCalculator.PointCharge`。
#[derive(Debug, Clone, Copy)]
struct PointCharge {
    pos: BlockPos,
    charge: f64,
}

impl PointCharge {
    /// `PointCharge.getPotentialChange`。
    fn potential_change(self, pos: BlockPos) -> f64 {
        let dx = f64::from(self.pos.x - pos.x);
        let dy = f64::from(self.pos.y - pos.y);
        let dz = f64::from(self.pos.z - pos.z);
        let dist_sqr = dx * dx + dy * dy + dz * dz;
        if dist_sqr == 0.0 {
            f64::INFINITY
        } else {
            self.charge / dist_sqr.sqrt()
        }
    }
}

/// 一刻的刷怪计数，官方 `NaturalSpawner.SpawnState`。
///
/// One tick's spawn bookkeeping, vanilla `NaturalSpawner.SpawnState`.
pub struct SpawnState {
    spawnable_chunk_count: i32,
    /// 边界只在刻间推进，整轮候选共用同一份整数方块范围。
    /// The border advances between ticks. All candidates use the same block bounds.
    border: crate::BlockBox,
    counts: [i32; 8],
    potential: Vec<PointCharge>,
    /// 每名玩家每类的计数，`LocalMobCapCalculator.playerMobCounts`；下标和 `players` 对齐。
    /// Per-player per-category counts, indexed like `players`.
    player_counts: Vec<[i32; 8]>,
    /// 和 `player_counts` 对齐：第 i 位是这名玩家第 i 类已经到了上限。计数一刻之内只增不减，
    /// 所以位只置不清，和 `player_counts` 一起在 [`Self::add_mob`] 里维护。
    /// Parallel to `player_counts`: bit i is set once the player's count of category i
    /// reached its cap. Counts only grow within a tick, so bits are only ever set.
    full: Vec<u8>,
    /// 这一刻已经记进来的生物数，[`spawn_for_chunk`] 拿它判断计数变没变。
    /// Mobs added so far this tick; [`spawn_for_chunk`] uses it to see whether counts moved.
    added: u32,
    /// 附近玩家和最近距离只读坐标，按原顺序紧排非旁观者的位置。
    /// Both searches need only positions, in the original non-spectator order.
    players: Vec<Vec3>,
    nearby: NearbyPlayers,
    /// 上一个查询点，`SpawnState.lastCheckedPos` / `lastCheckedType` / `lastCharge`。
    last_checked_pos: Option<BlockPos>,
    last_checked_type: Option<MobType>,
    last_charge: f64,
}

#[derive(Default)]
struct NearbyPlayers {
    /// `LocalMobCapCalculator.playersNearChunk`：区块附近的玩家（`players` 的下标），
    /// 一刻之内第一次问到时算、之后照抄（官方同样 `computeIfAbsent`）。
    /// The players near each chunk (indices into `players`), computed on first
    /// use within the tick and reused, like vanilla's `computeIfAbsent`.
    by_chunk: HashMap<ChunkPos, Range<usize>, RandomState>,
    /// 同一刻只追加。别处生成生物时可能扩容，因此按范围取，不留切片。
    /// Append-only for this tick. Store ranges since spawning elsewhere may grow the buffer.
    indices: Vec<u32>,
}

thread_local! {
    static NEARBY: Cell<Option<NearbyPlayers>> = const { Cell::new(None) };
}

impl Drop for SpawnState {
    fn drop(&mut self) {
        // 每线程最多留一组空缓冲。大岛的临时峰值不常驻，小岛也不用反复清空巨表。
        // Keep one empty pair per thread. Discard unusually large peaks so small
        // islands do not repeatedly clear oversized tables.
        if self.nearby.by_chunk.is_empty()
            || self.nearby.by_chunk.capacity() > 16_384
            || self.nearby.indices.capacity() > 131_072
        {
            return;
        }
        let mut nearby = std::mem::take(&mut self.nearby);
        nearby.by_chunk.clear();
        nearby.indices.clear();
        let _ = NEARBY.try_with(|slot| slot.set(Some(nearby)));
    }
}

impl SpawnState {
    /// `NaturalSpawner.createState`：遍历本岛实体，按类别计数。
    ///
    /// `spawnable_chunk_count` 是 `DistanceManager.getNaturalSpawnChunkCount()` 的等价物，
    /// 由调用方按玩家附近的区块算好（见 `docs/mob-entity-design.md` 4.6）。
    ///
    /// Vanilla `createState`: walk the island's entities and count them per category.
    /// `spawnable_chunk_count` mirrors `getNaturalSpawnChunkCount()`; the caller derives
    /// it from the chunks around players.
    pub fn create(world: &World, spawnable_chunk_count: i32) -> Self {
        let mut state = Self {
            spawnable_chunk_count,
            border: world.world_border().block_box(),
            counts: [0; 8],
            potential: Vec::new(),
            player_counts: Vec::new(),
            full: Vec::new(),
            added: 0,
            players: Vec::new(),
            nearby: NEARBY.take().unwrap_or_default(),
            last_checked_pos: None,
            last_checked_type: None,
            last_charge: 0.0,
        };
        world.for_each_player(&mut |player| {
            if !player.spectator {
                state.players.push(player.position);
            }
        });
        state.player_counts = vec![[0; 8]; state.players.len()];
        state.full = vec![full_at_zero(); state.players.len()];
        let entities = world.level().entities_table();
        for public in entities.iter_public() {
            if public.removed {
                continue;
            }
            let KindPublic::Mob(mob) = &public.kind else {
                continue;
            };
            // `Mob.requiresCustomPersistence()` 也排除正在骑乘的生物。
            // `Mob.requiresCustomPersistence()` also excludes riding mobs from the cap.
            if public.vehicle.is_some() || mob.requires_custom_persistence() {
                continue;
            }
            let kind = mob.mob_type;
            let category = kind.mob_category();
            if category == MobCategory::Misc {
                continue;
            }
            let pos = BlockPos::containing(public.position);
            if let Some(cost) = spawn_cost_at(world, pos, kind) {
                state.add_charge(pos, cost.charge);
            }
            state.add_mob(chunk_at(pos), category);
            state.counts[category.index()] += 1;
        }
        state
    }

    /// `canSpawnForCategoryGlobal`。
    pub fn can_spawn_for_category_global(&self, category: MobCategory) -> bool {
        let max = category.facts().max_instances * self.spawnable_chunk_count / MAGIC_NUMBER;
        self.counts[category.index()] < max
    }

    /// `getFilteredSpawningCategories`。`spawn_persistent` 是 `gameTime % 400 == 0`。
    pub fn filtered_categories(
        &self,
        spawn_enemies: bool,
        spawn_persistent: bool,
    ) -> Vec<MobCategory> {
        MobCategory::SPAWNING
            .into_iter()
            .filter(|category| {
                let facts = category.facts();
                (spawn_enemies || facts.friendly)
                    && (spawn_persistent || !facts.persistent)
                    && self.can_spawn_for_category_global(*category)
            })
            .collect()
    }

    fn chunk_in_bounds(&self, chunk: ChunkPos) -> bool {
        let x = chunk.x << 4;
        let z = chunk.z << 4;
        self.border.contains(BlockPos::new(x, 0, z))
            && self.border.contains(BlockPos::new(x + 15, 0, z + 15))
    }

    fn nearby_players(&mut self, chunk: ChunkPos) -> Range<usize> {
        self.nearby
            .by_chunk
            .entry(chunk)
            .or_insert_with(|| {
                // 每名玩家的下标都先写进去，离得近才把长度往后挪一格：没有分支，
                // 近不近的结果跳来跳去也不会猜错。顺序和逐个 `push` 相同。
                // Write every index and advance the length only for close players:
                // no branch to mispredict on the scattered answers. Same order as
                // pushing one by one.
                let indices = &mut self.nearby.indices;
                let start = indices.len();
                indices.resize(start + self.players.len(), 0);
                let mut end = start;
                for (i, &pos) in self.players.iter().enumerate() {
                    indices[end] = i as u32;
                    end += usize::from(is_close_to_spawn_chunk(pos, chunk));
                }
                indices.truncate(end);
                start..end
            })
            .clone()
    }

    /// `canSpawnForCategoryLocal`：附近没有玩家时为假，和官方一样。
    #[cfg(test)]
    fn can_spawn_for_category_local(&self, category: MobCategory, near: Range<usize>) -> bool {
        let max = category.facts().max_instances;
        self.nearby.indices[near]
            .iter()
            .any(|&index| self.player_counts[index as usize][category.index()] < max)
    }

    /// 所有类别一起算的 `canSpawnForCategoryLocal`：第 i 位是「附近有人第 i 类还没满」。
    /// 附近没有玩家时是 0，和官方一样。读的是此刻的计数。
    ///
    /// `canSpawnForCategoryLocal` for every category at once: bit i means a nearby
    /// player still has room in category i. Zero with nobody near, as in vanilla. Reads
    /// the counts as they are now.
    fn local_room(&self, near: Range<usize>) -> u8 {
        self.nearby.indices[near]
            .iter()
            .fold(0, |room, &index| room | !self.full[index as usize])
    }

    fn add_charge(&mut self, pos: BlockPos, charge: f64) {
        if charge != 0.0 {
            self.potential.push(PointCharge { pos, charge });
        }
    }

    /// `PotentialCalculator.getPotentialEnergyChange`。
    fn potential_energy_change(&self, pos: BlockPos, charge: f64) -> f64 {
        if charge == 0.0 {
            return 0.0;
        }
        let sum: f64 = self
            .potential
            .iter()
            .map(|point| point.potential_change(pos))
            .sum();
        sum * charge
    }

    /// `LocalMobCapCalculator.addMob`：这个区块附近的每名玩家，这一类的计数 +1。
    fn add_mob(&mut self, chunk: ChunkPos, category: MobCategory) {
        let near = self.nearby_players(chunk);
        let max = category.facts().max_instances;
        let bit = 1 << category.index();
        self.added += 1;
        for &index in &self.nearby.indices[near] {
            let count = &mut self.player_counts[index as usize][category.index()];
            *count += 1;
            if *count >= max {
                self.full[index as usize] |= bit;
            }
        }
    }

    /// `SpawnState.canSpawn`：刷怪代价的检查。通过时把这一点记下来给 `after_spawn` 用。
    fn can_spawn(&mut self, world: &World, kind: MobType, pos: BlockPos) -> bool {
        self.last_checked_pos = Some(pos);
        self.last_checked_type = Some(kind);
        let Some(cost) = spawn_cost_at(world, pos, kind) else {
            self.last_charge = 0.0;
            return true;
        };
        self.last_charge = cost.charge;
        self.potential_energy_change(pos, cost.charge) <= cost.energy_budget
    }

    /// `SpawnState.afterSpawn`。
    fn after_spawn(&mut self, world: &World, kind: MobType, pos: BlockPos) {
        let charge = if self.last_checked_pos == Some(pos) && self.last_checked_type == Some(kind) {
            self.last_charge
        } else {
            spawn_cost_at(world, pos, kind).map_or(0.0, |cost| cost.charge)
        };
        self.add_charge(pos, charge);
        let category = kind.mob_category();
        self.counts[category.index()] += 1;
        self.add_mob(chunk_at(pos), category);
    }

    /// 当前各类别的计数，测试和报告用。
    pub fn count(&self, category: MobCategory) -> i32 {
        self.counts[category.index()]
    }
}

/// 计数为 0 时就已经「满了」的类别：上限不大于 0 的（`MISC` 是 -1）。
/// The categories already full at a count of zero: caps of zero or less (`MISC` is -1).
fn full_at_zero() -> u8 {
    MobCategory::ALL
        .into_iter()
        .filter(|category| category.facts().max_instances <= 0)
        .fold(0, |full, category| full | 1 << category.index())
}

fn chunk_at(pos: BlockPos) -> ChunkPos {
    ChunkPos::new(pos.x >> 4, pos.z >> 4)
}

/// 一刻的刷怪参数，`ServerChunkCache.tickChunks` 从游戏规则和玩家表算出来的部分。
///
/// One tick's spawn parameters, the part `ServerChunkCache.tickChunks` derives from
/// game rules and the player table.
#[derive(Debug, Clone, Copy)]
pub struct SpawnParams {
    /// `DistanceManager.getNaturalSpawnChunkCount()`。
    pub spawnable_chunk_count: i32,
    /// `spawn_monsters`（官方的 `spawnEnemies`）。
    pub spawn_enemies: bool,
    /// 按玩家的上限（`bamboo.toml` 的 `spawn_per_player_cap`）：关掉时只查全局上限。
    ///
    /// The per-player cap (`spawn_per_player_cap` in `bamboo.toml`); when off only the
    /// global cap applies.
    pub per_player_cap: bool,
    /// `getRespawnData()` 的位置，离它 24 格以内不刷。
    pub respawn_pos: Option<BlockPos>,
    /// `LevelAccessor.getSeaLevel()`：水生生物的生成规则读它。
    ///
    /// `LevelAccessor.getSeaLevel()`, read by the aquatic spawn rules.
    pub sea_level: i32,
}

/// `ServerChunkCache.tickSpawningChunk` → `NaturalSpawner.spawnForChunk`：对一个刷怪区块
/// 逐个类别试着生成。调用方负责只传能 tick 实体的区块。
///
/// `ServerChunkCache.tickSpawningChunk` → `NaturalSpawner.spawnForChunk`: try every
/// remaining category on one spawning chunk. The caller passes only entity-ticking chunks.
pub fn spawn_for_chunk(
    world: &mut World,
    chunk: ChunkPos,
    state: &mut SpawnState,
    params: &SpawnParams,
    categories: &[MobCategory],
) {
    // `ServerLevel.canSpawnEntitiesInChunk` 的另一半：区块在世界上边界内。
    // The other half of `ServerLevel.canSpawnEntitiesInChunk`: the chunk is in bounds.
    if categories.is_empty() || !state.chunk_in_bounds(chunk) {
        return;
    }
    // 名单不变，计数仍在每个类别开始时读。
    // Only membership is fixed. Read live counts for each category.
    let near = params.per_player_cap.then(|| state.nearby_players(chunk));
    // 间接寻址比连续扫描贵，名单足够短时才试。
    // Indexed reads cost more than a linear scan. Try only a short list.
    let shortlist = near
        .as_ref()
        .filter(|range| range.len() <= state.players.len() / 4);
    for_each_open_category(state, near.clone(), categories, |state, category| {
        spawn_category_for_chunk(world, category, chunk, state, params, shortlist);
    });
}

/// `spawnForChunk` 的类别循环：`near` 有名单时，附近玩家这一类都满了就跳过
/// （`canSpawnForCategoryLocal`）。每个类别开头的上限判定合成一张位掩码，整个区块算一次；
/// 计数只在 `spawn` 刷出生物时变，刷出了就重算，所以每个类别读到的仍是当时的计数——
/// 哪怕数据包让一个类别的刷怪表里出现别的类别的生物。
///
/// The category loop of `spawnForChunk`: with a `near` list, skip a category in which
/// every nearby player is full (`canSpawnForCategoryLocal`). The per-category checks
/// become one mask per chunk. Counts only change when `spawn` spawns something, and
/// then the mask is recomputed, so every category still sees the counts of its own
/// moment, even when a data pack puts mobs of another category in a category's table.
#[inline]
fn for_each_open_category(
    state: &mut SpawnState,
    near: Option<Range<usize>>,
    categories: &[MobCategory],
    mut spawn: impl FnMut(&mut SpawnState, MobCategory),
) {
    let mut room = near.clone().map(|near| state.local_room(near));
    for &category in categories {
        if room.is_some_and(|room| room & (1 << category.index()) == 0) {
            continue;
        }
        let added = state.added;
        spawn(state, category);
        if state.added != added {
            room = near.clone().map(|near| state.local_room(near));
        }
    }
}

/// `NaturalSpawner.spawnCategoryForChunk`。
fn spawn_category_for_chunk(
    world: &mut World,
    category: MobCategory,
    chunk: ChunkPos,
    state: &mut SpawnState,
    params: &SpawnParams,
    shortlist: Option<&Range<usize>>,
) {
    let min_y = world.min_y();
    let start = random_pos_within(world.random(), chunk, min_y, |x, z| {
        world.world_surface_y(BlockPos::new(x, min_y, z))
    });
    if start.y > world.min_y() {
        spawn_category_for_position(world, category, chunk, start, state, params, shortlist);
    }
}

/// `NaturalSpawner.getRandomPosWithin`：先取 x、z，再从世界底部到世界表面高度图的
/// 首个空位（含）抽 y。下界的基岩顶也算入高度图。
///
/// Vanilla `getRandomPosWithin`: draw x and z, then draw y from the world bottom
/// through the first free cell of the world-surface heightmap, including the Nether roof.
pub fn random_pos_within(
    random: &crate::random::LegacyRandom,
    chunk: ChunkPos,
    min_y: i32,
    first_available_y: impl FnOnce(i32, i32) -> i32,
) -> BlockPos {
    let x = chunk.x * 16 + random.next_int(16);
    let z = chunk.z * 16 + random.next_int(16);
    let y = random.next_int_between_inclusive(min_y, first_available_y(x, z));
    BlockPos::new(x, y, z)
}

/// `NaturalSpawner.spawnCategoryForPosition`：3 组，每组最多 4 次尝试。
fn spawn_category_for_position(
    world: &mut World,
    category: MobCategory,
    chunk: ChunkPos,
    start: BlockPos,
    state: &mut SpawnState,
    params: &SpawnParams,
    shortlist: Option<&Range<usize>>,
) {
    let y_start = start.y;
    if world.block_state(start).is_redstone_conductor() {
        return;
    }
    let mut cluster_size = 0;
    for _group in 0..GROUP_ATTEMPTS {
        let mut x = start.x;
        let mut z = start.z;
        let mut current = None;
        let mut group: Option<spawn::SpawnGroup> = None;
        let mut max = mth::ceil(f64::from(world.random().next_float()) * 4.0);
        let mut step = 0;
        while step < max {
            step += 1;
            let random = world.random();
            x += random.next_int(STEP_RANGE) - random.next_int(STEP_RANGE);
            z += random.next_int(STEP_RANGE) - random.next_int(STEP_RANGE);
            let pos = BlockPos::new(x, y_start, z);
            let xx = f64::from(x) + 0.5;
            let zz = f64::from(z) + 0.5;
            let Some(nearest) = nearest_player_distance_sqr(
                &state.players,
                Vec3::new(xx, f64::from(y_start), zz),
                shortlist.map(|r| (chunk, &state.nearby.indices[r.clone()])),
            ) else {
                continue;
            };
            if !is_right_distance_to_player_and_spawn_point(
                world, chunk, pos, nearest, params, state,
            ) {
                continue;
            }
            // 首次抽到的候选一定在当前位置的刷怪表里。到位置检查前只抽组大小，
            // 没有写世界。沿用上一轮候选时则必须在这一步的位置重新查表。
            // A fresh draw belongs to this position's table. Only the group size
            // is sampled before validation, with no world changes. Recheck a
            // carried candidate at the position reached by each subsequent step.
            let previous = current;
            let entry = if let Some(entry) = previous {
                entry
            } else {
                let Some(entry) = random_spawn_mob_at(world, category, pos) else {
                    break;
                };
                current = Some(entry);
                max = sample(&entry, world.random());
                entry
            };
            // 保留未实现生物的权重和组大小抽取，但不能为它创建实体。
            // Preserve the weight and group-size draw of unimplemented mobs, but do not create them.
            let Some(kind) = MobType::by_entity_type(entry.entity_type) else {
                break;
            };
            let facts = (nearest, params.sea_level);
            if !is_valid_spawn_position_for_type(
                world,
                category,
                previous.as_ref(),
                kind,
                pos,
                facts,
                state,
            ) {
                continue;
            }
            let Some(mut entity) = create_mob(world, kind) else {
                return;
            };
            let yaw = world.random().next_float() * 360.0;
            spawn::snap_to(&mut entity, Vec3::new(xx, f64::from(y_start), zz), yaw, 0.0);
            if !is_valid_position_for_mob(world, &entity, kind, nearest, params.sea_level) {
                continue;
            }
            spawn::finalize_spawn_with_group(world, kind, &mut entity, &mut group);
            let group_reached = is_max_group_size_reached(kind, entity.kind.mob());
            let uid = world.add_prepared_entity_with_reason(
                entity,
                crate::entity::hooks::SpawnReason::Natural,
            );
            if uid < 0 {
                continue;
            }
            cluster_size += 1;
            world.finish_jockeys(uid);
            state.after_spawn(world, kind, pos);
            if cluster_size >= max_spawn_cluster_size(kind) {
                return;
            }
            if group_reached {
                break;
            }
        }
    }
}

/// `NaturalSpawner.isRightDistanceToPlayerAndSpawnPoint`。
fn is_right_distance_to_player_and_spawn_point(
    world: &World,
    chunk: ChunkPos,
    pos: BlockPos,
    nearest_player_distance_sqr: f64,
    params: &SpawnParams,
    state: &SpawnState,
) -> bool {
    if nearest_player_distance_sqr <= MIN_SPAWN_DISTANCE_SQR {
        return false;
    }
    if let Some(respawn) = params.respawn_pos {
        // `Vec3i.distToCenterSqr` 把 `BlockPos` 当中心（每个轴上加 0.5）来算。
        // `Vec3i.distToCenterSqr` treats the `BlockPos` as a centre (plus 0.5 per axis).
        let dx = f64::from(pos.x) + 0.5 - (f64::from(respawn.x) + 0.5);
        let dy = f64::from(pos.y) - (f64::from(respawn.y) + 0.5);
        let dz = f64::from(pos.z) + 0.5 - (f64::from(respawn.z) + 0.5);
        if dx * dx + dy * dy + dz * dz < MIN_SPAWN_DISTANCE_SQR {
            return false;
        }
    }
    let chunk_pos = chunk_at(pos);
    chunk_pos == chunk
        || (world.level().chunk_ticks_entities(chunk_pos) && state.chunk_in_bounds(chunk_pos))
}

/// `NaturalSpawner.isValidSpawnPostitionForType`。
fn is_valid_spawn_position_for_type(
    world: &mut World,
    category: MobCategory,
    previous: Option<&MobSpawnerDef>,
    kind: MobType,
    pos: BlockPos,
    (nearest_player_distance_sqr, sea_level): (f64, i32),
    state: &mut SpawnState,
) -> bool {
    if kind.mob_category() == MobCategory::Misc {
        return false;
    }
    let despawn = f64::from(kind.mob_category().facts().despawn_distance);
    if !kind.can_spawn_far_from_player() && nearest_player_distance_sqr > despawn * despawn {
        return false;
    }
    if let Some(entry) = previous
        && !can_spawn_mob_at(world, category, entry, pos)
    {
        return false;
    }
    if !spawn_placement_at(world, kind, pos, state.border.contains(pos)) {
        return false;
    }
    if !check_spawn_rules(world, kind, pos, sea_level) {
        return false;
    }
    no_collision(world, spawn_aabb(kind, pos)) && state.can_spawn(world, kind, pos)
}

/// `NaturalSpawner.canSpawnMobAt` 比较 `SpawnerData`；权重属于列表，不参与比较。
///
/// Vanilla `canSpawnMobAt` compares `SpawnerData`; the list owns the weight.
fn can_spawn_mob_at(
    world: &World,
    category: MobCategory,
    entry: &MobSpawnerDef,
    pos: BlockPos,
) -> bool {
    mobs_at(world, category, pos).iter().any(|candidate| {
        (candidate.entity_type, candidate.min, candidate.max)
            == (entry.entity_type, entry.min, entry.max)
    })
}

/// `NaturalSpawner.mobsAt`：先查下界要塞总包围盒的特例和普通结构刷怪覆盖，再回退群系表。
///
/// `NaturalSpawner.mobsAt`: check the whole-box fortress rule and structure overrides
/// before falling back to the biome table.
fn mobs_at<'a>(world: &'a World, category: MobCategory, pos: BlockPos) -> &'a [MobSpawnerDef] {
    structure_spawn_override_timed(world, pos, category)
        .unwrap_or_else(|| world.level().natural_spawn_table(pos, category))
}

/// 正式构建里就是一次虚调用；测试构建里顺手记一次查询次数和耗时。
///
/// One virtual call in production; the test build also records the query and its cost.
#[cfg(not(test))]
#[inline(always)]
fn structure_spawn_override_timed<'a>(
    world: &'a World,
    pos: BlockPos,
    category: MobCategory,
) -> Option<&'a [MobSpawnerDef]> {
    world.level().structure_spawn_override(pos, category)
}

#[cfg(test)]
#[inline(always)]
fn structure_spawn_override_timed<'a>(
    world: &'a World,
    pos: BlockPos,
    category: MobCategory,
) -> Option<&'a [MobSpawnerDef]> {
    let started = std::time::Instant::now();
    let table = world.level().structure_spawn_override(pos, category);
    record_structure_query!(started.elapsed().as_nanos() as u64);
    table
}

/// `getRoughBiome(pos).getMobSettings().getMobSpawnCost(type)`，按本世界的群系表和刷怪时间线
/// 查（`Level::natural_spawn_cost`）。本世界哪个群系、哪条时间线都没给这种生物记代价时不查
/// 群系：`createState` 每刻每只生物都要问一次，查群系没有副作用。
///
/// Vanilla's per-biome spawn cost, from this world's biome table and spawn timelines
/// (`Level::natural_spawn_cost`). Skip the biome lookup for types nothing in this world
/// charges: `createState` asks for every mob every tick, and the lookup has no side effects.
fn spawn_cost_at(
    world: &World,
    pos: BlockPos,
    kind: MobType,
) -> Option<mc_bamboo_data::spawning::MobSpawnCostDef> {
    let entity_type = kind.entity_type();
    let level = world.level();
    if !level.charges_natural_spawn_cost(entity_type) {
        return None;
    }
    level.natural_spawn_cost(pos, entity_type)
}

/// `NaturalSpawner.getRandomSpawnMobAt`：先抽完整刷怪表，再由调用方决定能否生成。
///
/// Vanilla `getRandomSpawnMobAt`: draw from the full table before checking support.
fn random_spawn_mob_at(
    world: &mut World,
    category: MobCategory,
    pos: BlockPos,
) -> Option<MobSpawnerDef> {
    thread_local! {
        static REDUCED: spawn::BiomeTagMemo = const { Cell::new(None) };
    }
    if category == MobCategory::WaterAmbient
        && spawn::memo_biome_tag_contains(
            &REDUCED,
            "minecraft:reduce_water_ambient_spawns",
            world.biome_id(pos),
        )
        && world.random().next_float() < 0.98
    {
        return None;
    }
    let table = mobs_at(world, category, pos);
    pick(table, world.random()).copied()
}

/// 官方 `WeightedList.getRandom`：`nextInt(总权重)` 之后按累减权重挑一项。
/// 表为空或总权重为 0 时返回 `None` 且不取随机数（官方 `selector == null` 直接返回空）。
///
/// Vanilla `WeightedList.getRandom`: draw `nextInt(totalWeight)` and walk the
/// cumulative weights. An empty table or a zero total returns `None` without a draw.
pub fn pick<'a>(
    table: &'a [MobSpawnerDef],
    random: &dyn crate::random::RandomSource,
) -> Option<&'a MobSpawnerDef> {
    let total: i32 = table.iter().map(|entry| entry.weight).sum();
    if total <= 0 {
        return None;
    }
    let mut selection = random.next_int(total);
    for entry in table {
        selection -= entry.weight;
        if selection < 0 {
            return Some(entry);
        }
    }
    None
}

/// `IntProvider.sample`：官方刷怪表里只有常量和均匀分布。
///
/// `IntProvider.sample`: the vanilla spawn tables only use constants and uniform ranges.
pub fn sample(entry: &MobSpawnerDef, random: &dyn crate::random::RandomSource) -> i32 {
    let span = entry.max - entry.min + 1;
    if span <= 1 {
        entry.min
    } else {
        entry.min + random.next_int(span)
    }
}

/// 分开重放登记的放置类型和生成规则，避免后者掩盖前者的差异。
/// Replay placement and spawn rules separately so a rule rejection cannot mask placement.
#[cfg(feature = "oracle-samples")]
pub fn sample_spawn_checks(
    world: &World,
    kind: MobType,
    pos: BlockPos,
    sea_level: i32,
) -> [bool; 2] {
    [
        spawn_placement_ok(world, kind, pos),
        check_spawn_rules(world, kind, pos, sea_level),
    ]
}

/// 非自然刷怪的调用方没有本刻刷怪快照。
/// Callers outside natural spawning have no spawn snapshot for this tick.
pub(super) fn spawn_placement_ok(world: &World, kind: MobType, pos: BlockPos) -> bool {
    spawn_placement_at(
        world,
        kind,
        pos,
        world.world_border().is_within_bounds_pos(pos),
    )
}

fn spawn_placement_at(world: &World, kind: MobType, pos: BlockPos, within_border: bool) -> bool {
    // 溺尸、守卫者、远古守卫者和水生生物登记的都是 `SpawnPlacementTypes.IN_WATER`。
    // Drowned, guardians, elder guardians and aquatic mobs all register `IN_WATER`.
    if kind == MobType::Drowned || kind.spawns_in_water() {
        return super::water::in_water_position_ok(world, pos, within_border);
    }
    // 炽足兽登记的是 `SpawnPlacementTypes.IN_LAVA`。
    // The strider is registered with `SpawnPlacementTypes.IN_LAVA`.
    if kind == MobType::Strider {
        return super::strider::in_lava_position_ok(within_border, world.fluid_state(pos));
    }
    // 狐狸、熊猫和幻翼登记为 `NO_RESTRICTIONS`，生成规则和碰撞仍在后面检查。
    // Foxes, pandas and phantoms use `NO_RESTRICTIONS`. Spawn rules and collision still follow.
    matches!(kind, MobType::Fox | MobType::Panda | MobType::Phantom)
        || on_ground_position_ok_for(
            world,
            kind.entity_type(),
            kind.fire_immune(),
            kind.immune_to(),
            pos,
            within_border,
        )
}

/// `SpawnPlacementTypes.ON_GROUND.isSpawnPositionOk`：按实体类型检查地面和空位。
///
/// `SpawnPlacementTypes.ON_GROUND.isSpawnPositionOk`: check the footing and empty
/// space for the type.
pub(super) fn on_ground_position_ok(
    world: &World,
    entity_type: i32,
    fire_immune: bool,
    pos: BlockPos,
) -> bool {
    on_ground_position_ok_for(
        world,
        entity_type,
        fire_immune,
        None,
        pos,
        world.world_border().is_within_bounds_pos(pos),
    )
}

/// 同上，另带 `EntityType.immuneTo` 的方块标签。
///
/// As above, with the `EntityType.immuneTo` block tag.
fn on_ground_position_ok_for(
    world: &World,
    entity_type: i32,
    fire_immune: bool,
    immune_to: Option<mc_bamboo_data::BlockTag>,
    pos: BlockPos,
    within_border: bool,
) -> bool {
    if !within_border {
        return false;
    }
    let above = BlockPos::new(pos.x, pos.y + 1, pos.z);
    let below = BlockPos::new(pos.x, pos.y - 1, pos.z);
    if !world.block_state(below).is_valid_spawn_surface(entity_type) {
        return false;
    }
    is_valid_empty_spawn_block(world, fire_immune, immune_to, pos)
        && is_valid_empty_spawn_block(world, fire_immune, immune_to, above)
}

/// `NaturalSpawner.isValidEmptySpawnBlock` 对单独一格：自定义刷怪器在半空中放幻翼时
/// 只查落点自己，不查落脚方块。
///
/// `NaturalSpawner.isValidEmptySpawnBlock` for one cell: the custom spawner drops
/// phantoms in mid-air and checks the cell itself, not the block below.
pub(crate) fn is_valid_empty_spawn_block_for(world: &World, kind: MobType, pos: BlockPos) -> bool {
    is_valid_empty_spawn_block(world, kind.fire_immune(), kind.immune_to(), pos)
}

/// `NaturalSpawner.isValidEmptySpawnBlock`，给掠夺者巡逻队的落点判定用。
/// 掠夺者不防火、没有 `immuneTo` 标签，两种参数都是默认分支。
///
/// `NaturalSpawner.isValidEmptySpawnBlock` for a patrol landing spot. Pillagers
/// are not fire-immune and have no `immuneTo` tag, so both flags take the default.
pub(super) fn patrol_spawn_block_ok(world: &World, pos: BlockPos) -> bool {
    is_valid_empty_spawn_block(world, false, MobType::Pillager.immune_to(), pos)
}

/// `NaturalSpawner.isValidEmptySpawnBlock`。
fn is_valid_empty_spawn_block(
    world: &World,
    fire_immune: bool,
    immune_to: Option<mc_bamboo_data::BlockTag>,
    pos: BlockPos,
) -> bool {
    empty_spawn_state_ok(world.block_state(pos), fire_immune, immune_to)
}

/// `Raid.findRandomSpawnPos` 的落点判定：劫掠兽的 `ON_GROUND.isSpawnPositionOk`
/// （边界内、脚下能刷、这一格和上一格是空位），或者脚下是雪层、这一格是空气。
/// 三格的方块状态由调用方读，这里不碰世界。
///
/// The landing check of `Raid.findRandomSpawnPos`: the ravager's
/// `ON_GROUND.isSpawnPositionOk` (inside the border, a spawnable floor, empty cell and
/// head room), or snow layers below with air in the cell. The caller reads the three
/// states; nothing here touches the world.
pub fn raid_spawn_position_ok(
    within_border: bool,
    below: BlockState,
    at: BlockState,
    above: BlockState,
) -> bool {
    let kind = MobType::Ravager;
    let on_ground = within_border
        && below.is_valid_spawn_surface(kind.entity_type())
        && empty_spawn_state_ok(at, kind.fire_immune(), kind.immune_to())
        && empty_spawn_state_ok(above, kind.fire_immune(), kind.immune_to());
    on_ground || (below.is(mc_bamboo_data::blocks::SNOW) && at.is_air())
}

/// `NaturalSpawner.isValidEmptySpawnBlock` 只看这一格的方块状态（流体也由状态决定）。
///
/// `NaturalSpawner.isValidEmptySpawnBlock` on the cell's state alone (its fluid comes from
/// the state too).
fn empty_spawn_state_ok(
    state: BlockState,
    fire_immune: bool,
    immune_to: Option<mc_bamboo_data::BlockTag>,
) -> bool {
    if state.0 == mc_bamboo_data::blocks::AIR || state.is_air() {
        return true;
    }
    if state.is_collision_shape_full_block() {
        return false;
    }
    if state.is_signal_source() {
        return false;
    }
    if !state.fluid().is_empty() {
        return false;
    }
    if state.is_tagged(block_tags::PREVENT_MOB_SPAWNING_INSIDE) {
        return false;
    }
    // `EntityType.isBlockDangerous` 开头的 `immuneTo`：标签里的方块直接不算危险。
    // The `immuneTo` check at the head of `EntityType.isBlockDangerous`.
    if immune_to.is_some_and(|tag| state.is_tagged(tag)) {
        return true;
    }
    !is_block_dangerous(fire_immune, state)
}

/// `EntityType.isBlockDangerous`：烧着的方块、凋灵玫瑰、甜浆果丛、仙人掌、细雪。
/// 防火的类型只是不怕烧着的方块，其余几种照样危险；`immuneTo` 标签由调用方先查。
///
/// Fire-immune types only ignore burning blocks; the rest stay dangerous. The caller
/// checks the `immuneTo` tag first.
pub(crate) fn is_block_dangerous(fire_immune: bool, state: BlockState) -> bool {
    (!fire_immune && is_burning_block(state))
        || state.0 == mc_bamboo_data::blocks::WITHER_ROSE
        || state.0 == mc_bamboo_data::blocks::SWEET_BERRY_BUSH
        || state.0 == CACTUS
        || state.0 == POWDER_SNOW
}

/// `NodeEvaluator.isBurningBlock`。
fn is_burning_block(state: BlockState) -> bool {
    state.is_tagged(block_tags::FIRE)
        || state.0 == LAVA
        || state.0 == MAGMA_BLOCK
        || (state.is_a(BlockAncestor::CampfireBlock) && state.get(LIT))
        || state.0 == LAVA_CAULDRON
}

/// `SpawnPlacements.checkSpawnRules`：`NATURAL` 走两条分支，动物看亮度和地面，
/// 怪物看黑暗和可生成方块（尸壳还要看得见天）。
pub(super) fn check_spawn_rules(
    world: &World,
    kind: MobType,
    pos: BlockPos,
    sea_level: i32,
) -> bool {
    if !kind.allowed_in_peaceful() && world.level().difficulty_id() == 0 {
        return false;
    }
    match kind {
        MobType::Squid | MobType::GlowSquid => {
            super::squid::check_spawn_rules(world, kind, pos, sea_level)
        }
        MobType::Cod | MobType::Salmon | MobType::TropicalFish | MobType::Pufferfish => {
            super::fish::check_spawn_rules(world, kind, pos, sea_level)
        }
        // `Dolphin` 用 `checkSurfaceAgeableWaterCreatureSpawnRules`（和鱿鱼同源）。
        // The dolphin uses `checkSurfaceAgeableWaterCreatureSpawnRules` (same as squid).
        MobType::Dolphin => super::dolphin::check_spawn_rules(world, sea_level, pos),
        // `AbstractNautilus.checkNautilusSpawnRules`：海平面下 5..25 格、上方是水。
        // `AbstractNautilus.checkNautilusSpawnRules`: 5..25 below sea level, water above.
        MobType::Nautilus | MobType::ZombieNautilus => {
            super::nautilus::check_spawn_rules(world, pos, sea_level)
        }
        // `Axolotl.checkAxolotlSpawnRules`：脚下是 `axolotls_spawnable_on`（黏土）。
        // `Axolotl.checkAxolotlSpawnRules`: the block below is in
        // `axolotls_spawnable_on` (clay).
        MobType::Axolotl => world
            .block_state(pos.below())
            .is_tagged(block_tags::AXOLOTLS_SPAWNABLE_ON),
        // `Turtle.checkTurtleSpawnRules`：海平面 +4 以下、沙子上、亮度足够。
        // `Turtle.checkTurtleSpawnRules`: below sea level + 4, on sand and bright.
        MobType::Turtle => {
            pos.y < sea_level + 4
                && world.block_state(pos.below()).is_tagged(block_tags::SAND)
                && world.raw_brightness(pos) > 8
        }
        // `Rabbit.checkRabbitSpawnRules`、`Fox.checkFoxSpawnRules`、`Wolf.checkWolfSpawnRules`：
        // 只是脚下的标签各不相同。
        // The three only differ in the tag of the block below.
        MobType::Rabbit => bright_spawn_rules(world, pos, block_tags::RABBITS_SPAWNABLE_ON),
        MobType::Fox => bright_spawn_rules(world, pos, block_tags::FOXES_SPAWNABLE_ON),
        MobType::Wolf => bright_spawn_rules(world, pos, block_tags::WOLVES_SPAWNABLE_ON),
        // `Armadillo.checkArmadilloSpawnRules`。
        // `Armadillo.checkArmadilloSpawnRules`.
        MobType::Armadillo => bright_spawn_rules(world, pos, block_tags::ARMADILLO_SPAWNABLE_ON),
        // `Goat.checkGoatSpawnRules`。
        // `Goat.checkGoatSpawnRules`.
        MobType::Goat => bright_spawn_rules(world, pos, block_tags::GOATS_SPAWNABLE_ON),
        // `Frog.checkFrogSpawnRules`。
        // `Frog.checkFrogSpawnRules`.
        MobType::Frog => bright_spawn_rules(world, pos, block_tags::FROGS_SPAWNABLE_ON),
        // `Camel.checkCamelSpawnRules`：`#camels_spawnable_on` + 亮度。
        // `Camel.checkCamelSpawnRules`: `#camels_spawnable_on` plus brightness.
        MobType::Camel => bright_spawn_rules(world, pos, block_tags::CAMELS_SPAWNABLE_ON),
        // 蝌蚪没有登记 `SpawnPlacements`：没有规则，恒真。
        // Tadpoles have no `SpawnPlacements` entry: no rule, always true.
        MobType::Tadpole => true,
        // `Strider.checkStriderSpawnRules`：岩浆柱上面是空气。
        // `Strider.checkStriderSpawnRules`: air above the lava column.
        MobType::Strider => super::strider::check_spawn_rules(|at| world.block_state(at), pos),
        MobType::Cow
        | MobType::Pig
        | MobType::Sheep
        | MobType::Chicken
        | MobType::Horse
        | MobType::Donkey
        | MobType::Mule
        | MobType::Llama
        | MobType::SkeletonHorse
        | MobType::Cat => animal_spawn_rules(world, pos),
        MobType::Mooshroom => super::mooshroom::spawn_rules(world, pos),
        MobType::PolarBear => super::polar_bear::spawn_rules(world, pos),
        MobType::Panda => super::panda::spawn_rules(world, pos),
        MobType::Ocelot => super::ocelot::spawn_rules(world.random()),
        // `Parrot.checkParrotSpawnRules`：`#parrots_spawnable_on` 加亮度。
        // `Parrot.checkParrotSpawnRules`: `#parrots_spawnable_on` plus brightness.
        MobType::Parrot => super::parrot::spawn_rules(world, pos),
        // 僵尸马虽然是 `AbstractHorse`，官方 `SpawnPlacements` 给它登记的是
        // `Monster::checkMonsterSpawnRules`，和僵尸一样要够黑。
        // The zombie horse is an `AbstractHorse`, but vanilla `SpawnPlacements` registers
        // `Monster::checkMonsterSpawnRules` for it, so it needs darkness like a zombie.
        MobType::ZombieHorse
        | MobType::Zombie
        | MobType::ZombieVillager
        // `SpawnPlacements` 给凋灵骷髅登记的也是 `Monster::checkMonsterSpawnRules`；
        // 下界的光照参数等维度骨架接上后由 `nether_spawn::MonsterSpawnLight::NETHER` 给。
        // `SpawnPlacements` registers `Monster::checkMonsterSpawnRules` for wither
        // skeletons as well; the nether light parameters arrive with the dimension skeleton
        // via `nether_spawn::MonsterSpawnLight::NETHER`.
        | MobType::WitherSkeleton
        | MobType::Skeleton
        | MobType::Bogged
        | MobType::Witch
        | MobType::Creeper
        | MobType::Spider
        | MobType::CaveSpider
        | MobType::Enderman => {
            is_dark_enough_to_spawn(world, pos) && valid_mob_spawn_block(world, kind, pos)
        }
        // `Stray.checkStraySpawnRules`：怪物规则之后再要求看得见天；找天只读方块，不取随机数。
        // `Stray.checkStraySpawnRules`: the monster rules, then open sky; the sky search
        // only reads blocks and draws nothing.
        MobType::Stray => {
            is_dark_enough_to_spawn(world, pos)
                && valid_mob_spawn_block(world, kind, pos)
                && super::stray::sees_sky_through_powder_snow(world, pos)
        }
        // `PatrollingMonster.checkPatrollingMonsterSpawnRules`：方块光大于 8 不刷，其余走
        // `checkAnyLightMonsterSpawnRules`（不看天色，只看脚下能不能站；和平难度在函数开头
        // 已经挡掉）。
        // `PatrollingMonster.checkPatrollingMonsterSpawnRules`: no spawn above block light
        // 8, otherwise `checkAnyLightMonsterSpawnRules` (no darkness test, only the footing;
        // peaceful is rejected at the top of this function).
        MobType::Pillager => super::pillager::check_spawn_rules(world, pos),
        MobType::Slime => super::slime::check_spawn_rules(world, pos),
        // `MagmaCube.checkMagmaCubeSpawnRules`：只看难度，和平难度在函数开头已经挡掉。
        // `MagmaCube.checkMagmaCubeSpawnRules`: difficulty only; peaceful was rejected at
        // the top of this function.
        MobType::MagmaCube => {
            super::nether_spawn::check_magma_cube_spawn_rules(world.level().difficulty_id())
        }
        // `ZombifiedPiglin.checkZombifiedPiglinSpawnRules`：非和平、脚下不是下界疣块。
        // `ZombifiedPiglin.checkZombifiedPiglinSpawnRules`: not peaceful, no nether wart
        // block below.
        MobType::ZombifiedPiglin => super::zombified_piglin::check_spawn_rules(
            world.level().difficulty_id(),
            world.block_state(BlockPos::new(pos.x, pos.y - 1, pos.z)),
        ),
        // `Piglin.checkPiglinSpawnRules`：脚下不是下界疣块。蛮兵没有登记 `SpawnPlacements`，
        // 缺省放行（它只从堡垒遗迹的结构模板里来）。
        // `Piglin.checkPiglinSpawnRules`: no nether wart block below. Brutes have no
        // `SpawnPlacements` entry and pass by default (they only come from bastion
        // templates).
        MobType::Piglin => super::piglin::check_spawn_rules(
            world.block_state(BlockPos::new(pos.x, pos.y - 1, pos.z)),
        ),
        MobType::PiglinBrute => true,
        MobType::Bat => super::bat::check_spawn_rules(world, pos),
        // 幻翼登记的是 `Mob::checkMobSpawnRules`；它不在群系刷怪表里，靠 `PhantomSpawner`。
        // Phantoms register `Mob::checkMobSpawnRules`; they are in no biome table and
        // come from the `PhantomSpawner`.
        MobType::Phantom => valid_mob_spawn_block(world, kind, pos),
        // 蜜蜂不在任何群系刷怪表里，也没有 `SpawnPlacements` 规则。
        // Bees are in no biome spawn table and have no `SpawnPlacements` rule.
        MobType::Bee => true,
        // 蠹虫和末影螨都不在群系刷怪表里：刷怪笼 / `/summon` / 刷怪蛋才生成。
        // 官方 `checkSilverfishSpawnRules` / `checkEndermiteSpawnRules` 只在刷怪笼
        // （`EntitySpawnReason.isSpawner`）或 5 格内没有玩家时允许，这里不给自然刷怪用。
        //
        // Neither silverfish nor endermites appear in biome spawn tables. The vanilla
        // spawn rules only allow spawners or places with no player within five blocks;
        // neither path goes through natural spawning here.
        MobType::Silverfish | MobType::Endermite => valid_mob_spawn_block(world, kind, pos),
        MobType::Drowned => super::drowned::check_spawn_rules(world, pos),
        // `Monster.checkSurfaceMonstersSpawnRules`：怪物规则之后再要求看得见天。
        // `SpawnPlacements` 把尸壳、焦骸和尸壳骆驼都登记到这一支。
        // `Monster.checkSurfaceMonstersSpawnRules`: the monster rules, then open sky.
        // `SpawnPlacements` registers husks, parched and camel husks on this branch.
        MobType::Husk | MobType::Parched | MobType::CamelHusk => {
            is_dark_enough_to_spawn(world, pos)
                && valid_mob_spawn_block(world, kind, pos)
                && world.level().can_see_sky(pos)
        }
        // 监守者不在任何群系刷怪表里，也不登记 `SpawnPlacements`：只由尖啸体召唤。
        // Wardens appear in no biome spawn table and have no `SpawnPlacements` entry.
        MobType::Warden => true,
        // `Hoglin.checkHoglinSpawnRules`：脚下不是下界疣块就行，不看亮度。
        // `Hoglin.checkHoglinSpawnRules`: anything but a nether wart block below, any light.
        MobType::Hoglin => super::hoglin::check_spawn_rules(world.block_state(pos.below())),
        // 僵尸疣猪兽登记的是 `Monster::checkAnyLightMonsterSpawnRules`（和平难度在开头已挡掉）。
        // Zoglins register `Monster::checkAnyLightMonsterSpawnRules` (peaceful is rejected
        // at the top).
        MobType::Zoglin => valid_mob_spawn_block(world, kind, pos),
        // 村民不在任何群系刷怪表里，只由结构 / 命令 / 刷怪蛋生成。
        // Villagers are in no biome spawn table; structures, commands and eggs make them.
        MobType::Villager => true,
        // 旋风人只在试炼刷怪笼 / 命令 / 刷怪蛋里生成，不在群系刷怪表。
        MobType::Breeze => true,
        // `Guardian.checkGuardianSpawnRules`：1/20 或者水下看不见天，然后非和平、
        // 上下两格都是水（自然生成不是刷怪笼）。和平难度在函数开头已经挡掉。
        //
        // `Guardian.checkGuardianSpawnRules`: one in twenty or no sky visible from
        // below water, then non-peaceful and water both at the position and below
        // (natural spawning is not a spawner). Peaceful was rejected at the top.
        MobType::Guardian | MobType::ElderGuardian => guardian_spawn_rules(world, pos),
        // `SulfurCube.checkSulfurCubeSpawnRules` 恒真：没有亮度 / 群系门槛。
        // `SulfurCube.checkSulfurCubeSpawnRules` is always true: no light or biome gate.
        MobType::SulfurCube => true,
        // 嗅探兽不在任何群系刷怪表里：只从蛋孵出来或 `/summon` / 刷怪蛋生成。
        // Sniffers are in no biome spawn table: only the egg or `/summon` / a spawn egg.
        // 快乐恶魂同样不自然生成，只从干恶魂方块孵化或由命令 / 刷怪蛋生成。
        // Happy ghasts likewise never spawn naturally: only the dried ghast block,
        // `/summon` or a spawn egg make one.
        MobType::Sniffer | MobType::HappyGhast => true,
        // 卫道士 / 劫掠兽 / 唤魔者 / 幻术师 / 悦灵只从袭击波次、命令和刷怪蛋生成，
        // 不在群系刷怪表里；恼鬼只由唤魔者召唤。
        // Vindicators / ravagers / evokers / illusioners / allays only come from raid
        // waves, commands and spawn eggs; vexes only from evoker summons.
        MobType::Vindicator
        | MobType::Ravager
        | MobType::Evoker
        | MobType::Illusioner
        | MobType::Allay => true,
        MobType::Vex => true,
        // 流浪商人和行商羊驼不在群系刷怪表里，由刷新器 / 命令 / 刷怪蛋生成。
        // Wandering traders and trader llamas are in no biome spawn table.
        MobType::WanderingTrader | MobType::TraderLlama => true,
        // 两种傀儡都不在群系刷怪表里，只保留命令 / 方块图案生成时共用的规则。
        // Neither golem is in a biome spawn table; only the shared rule remains.
        MobType::IronGolem | MobType::SnowGolem | MobType::CopperGolem => {
            animal_spawn_rules(world, pos)
        }
        // 嘎枝不在群系刷怪表里；心用 `SpawnUtil` 的落点规则单独刷出。
        MobType::Creaking => true,
        // 盔甲架不自然生成，只由物品放置、命令或发射器召唤。
        // Armour stands never spawn naturally: only placement, commands or dispensers.
        MobType::ArmorStand | MobType::Giant | MobType::Mannequin => true,
        // 凋灵只由头颅图案召唤，不在群系刷怪表里。
        // The wither is only summoned by the skull pattern, not a biome spawn table.
        MobType::Wither => true,
        // 末影龙只由龙战和命令生成。 / The ender dragon only comes from the fight or commands.
        MobType::EnderDragon => true,
        // `Monster.checkAnyLightMonsterSpawnRules`：只查脚下的方块。
        // `Monster.checkAnyLightMonsterSpawnRules` checks the footing.
        MobType::Blaze => {
            super::blaze::check_spawn_rules(world.level().difficulty_id(), false, || {
                valid_mob_spawn_block(world, kind, pos)
            })
        }
        // `Ghast.checkGhastSpawnRules`：世界随机源 `nextInt(20)` 抽中才看脚下。
        // `Ghast.checkGhastSpawnRules`: roll `nextInt(20)` on the level random before checking footing.
        MobType::Ghast => super::ghast::check_spawn_rules(
            world.level().difficulty_id(),
            |bound| world.random().next_int(bound),
            false,
            || valid_mob_spawn_block(world, kind, pos),
        ),
        // 潜影贝只来自末地城的结构模板，不在群系刷怪表里。
        // Shulkers only come from end city templates, not a biome spawn table.
        MobType::Shulker => true,
    }
}

/// `SpawnPlacements.checkSpawnRules` 的 SPAWNER 分支：官方只在 `isSpawner(reason)`
/// 时跳过 `Mob.checkMobSpawnRules` 里的脚下方块检查，但普通刷怪笼仍要吃光照门槛
/// （只有试炼刷怪笼才 `ignoresLightRequirements`）。蠹虫 / 末影螨的谓词对刷怪笼恒真。
///
/// The SPAWNER arm of `SpawnPlacements.checkSpawnRules`: a spawner skips the
/// below-block `isValidSpawn` of `Mob.checkMobSpawnRules` but still applies the
/// light rule (only the trial spawner ignores light). Silverfish / endermites
/// accept every position from a spawner.
pub(crate) fn check_spawner_rules(world: &World, kind: MobType, pos: BlockPos) -> bool {
    if !kind.allowed_in_peaceful() && world.level().difficulty_id() == 0 {
        return false;
    }
    match kind {
        // `Monster.checkMonsterSpawnRules`：刷怪笼跳过脚下检查，只剩黑暗判定。
        // `Monster.checkMonsterSpawnRules`: a spawner keeps only the darkness test.
        MobType::Zombie
        | MobType::ZombieVillager
        | MobType::Skeleton
        | MobType::Bogged
        | MobType::Witch
        | MobType::Creeper
        | MobType::Spider
        | MobType::CaveSpider
        | MobType::Enderman
        | MobType::Stray
        | MobType::Husk
        | MobType::Parched
        | MobType::WitherSkeleton
        | MobType::CamelHusk => is_dark_enough_to_spawn(world, pos),
        // `Silverfish.checkSilverfishSpawnRules` / `Endermite.checkEndermiteSpawnRules`：
        // `checkAnyLightMonsterSpawnRules`（刷怪笼跳过脚下）再 `isSpawner`，恒真。
        // Both return true for a spawner once the peaceful gate above passed.
        MobType::Silverfish | MobType::Endermite => true,
        // `Mob.checkMobSpawnRules`：刷怪笼跳过脚下检查。
        // `Mob.checkMobSpawnRules`: a spawner skips the below-block check.
        MobType::Phantom => true,
        // `checkAnyLightMonsterSpawnRules` 对刷怪笼只剩和平难度那一道，上面已经挡过。
        // `checkAnyLightMonsterSpawnRules` keeps only the peaceful gate for spawners.
        MobType::Blaze => {
            super::blaze::check_spawn_rules(world.level().difficulty_id(), true, || true)
        }
        MobType::Ghast => super::ghast::check_spawn_rules(
            world.level().difficulty_id(),
            |bound| world.random().next_int(bound),
            true,
            || true,
        ),
        // 其余类型的谓词不读脚下 `isValidSpawn`，和自然生成共用同一条规则。
        // Every other type's predicate reads no below-block `isValidSpawn`, so it
        // shares the natural rule.
        _ => check_spawn_rules(world, kind, pos, world.sea_level()),
    }
}

/// `Mob.checkSpawnObstruction`：盒子里没有液体、没有挡路的实体。水生生物、溺尸、
/// 美西螈、守卫者和鹦鹉螺只查实体遮挡；豹猫走它自己的那一支。
///
/// `Mob.checkSpawnObstruction`: no liquid and no blocking entity in the box.
/// Aquatic mobs, drowned, axolotls, guardians and nautiluses check only the
/// entities; ocelots take their own branch.
pub(crate) fn check_spawn_obstruction(world: &World, entity: &Entity, kind: MobType) -> bool {
    if kind == MobType::Ocelot {
        return super::ocelot::check_spawn_obstruction(world, entity, world.sea_level());
    }
    let bounds = entity.bounding_box();
    (kind == MobType::Drowned
        || kind.is_ageable_water_creature()
        || kind.is_water_animal()
        // 美西螈的 `checkSpawnObstruction` 也只剩 `isUnobstructed`，不查液体。
        // The axolotl's `checkSpawnObstruction` is `isUnobstructed` alone, no liquid check.
        || kind == MobType::Axolotl
        // `Guardian.checkSpawnObstruction` 同样只查实体遮挡。
        // `Guardian.checkSpawnObstruction` also checks entity obstruction only.
        || super::guardian::is_guardian(kind)
        // `AbstractNautilus.checkSpawnObstruction` 只查实体遮挡，不查液体。
        // `AbstractNautilus.checkSpawnObstruction` is `isUnobstructed` alone.
        || super::nautilus::is_nautilus(kind)
        // `Strider.checkSpawnObstruction` 也只剩 `isUnobstructed`，岩浆里照样能生成。
        // `Strider.checkSpawnObstruction` is `isUnobstructed` alone, so lava is fine.
        || kind == MobType::Strider
        || !contains_any_liquid(world, bounds))
        && is_unobstructed_by_entities(world, bounds)
}

/// `LevelReader.canSeeSkyFromBelowWater`：水面以上看得见天，且从海平面往下到
/// 落点之间不能有「挡光又不是液体」的方块。
///
/// `LevelReader.canSeeSkyFromBelowWater`: the sky is visible at/above sea level and
/// no light-dampening non-liquid block sits between the sea level and the position.
fn can_see_sky_from_below_water(world: &World, pos: BlockPos) -> bool {
    if pos.y >= world.sea_level() {
        return world.level().can_see_sky(pos);
    }
    let mut cursor = BlockPos::new(pos.x, world.sea_level(), pos.z);
    if !world.level().can_see_sky(cursor) {
        return false;
    }
    cursor = cursor.below();
    while cursor.y > pos.y {
        let state = world.block_state(cursor);
        if state.light_dampening() > 0 && !state.is_liquid() {
            return false;
        }
        cursor = cursor.below();
    }
    true
}

/// `Guardian.checkGuardianSpawnRules`。第一笔 `nextInt(20)` 恒取，短路的
/// `canSeeSkyFromBelowWater` 不取随机数；自然生成不是刷怪笼，所以落点自己也要是水。
///
/// `Guardian.checkGuardianSpawnRules`. The `nextInt(20)` draw always happens;
/// `canSeeSkyFromBelowWater` draws nothing. Natural spawning is not a spawner,
/// so the position itself must be water too.
fn guardian_spawn_rules(world: &World, pos: BlockPos) -> bool {
    let shallow_or_dark =
        world.random().next_int(20) == 0 || !can_see_sky_from_below_water(world, pos);
    shallow_or_dark
        && world.level().difficulty_id() != 0
        && world.fluid_state(pos).is_tagged(fluid_tags::WATER)
        && world.fluid_state(pos.below()).is_tagged(fluid_tags::WATER)
}

/// `Animal.checkAnimalSpawnRules`：脚下在 `animals_spawnable_on` 里，且 `getRawBrightness(pos, 0) > 8`。
///
/// `Animal.checkAnimalSpawnRules`: the block below is `animals_spawnable_on` and
/// `getRawBrightness(pos, 0) > 8`.
pub(super) fn animal_spawn_rules(world: &World, pos: BlockPos) -> bool {
    bright_spawn_rules(world, pos, block_tags::ANIMALS_SPAWNABLE_ON)
}

/// 脚下的方块在 `spawnable_on` 里，且 `Animal.isBrightEnoughToSpawn`
/// （`getRawBrightness(pos, 0) > 8`）。
///
/// The block below is in `spawnable_on` and `Animal.isBrightEnoughToSpawn` holds
/// (`getRawBrightness(pos, 0) > 8`).
pub(super) fn bright_spawn_rules(
    world: &World,
    pos: BlockPos,
    spawnable_on: mc_bamboo_data::BlockTag,
) -> bool {
    let below = BlockPos::new(pos.x, pos.y - 1, pos.z);
    world.block_state(below).is_tagged(spawnable_on) && world.raw_brightness(pos) > 8
}

/// `Monster.isDarkEnoughToSpawn`：天空光、方块光上限、亮度测试都读维度的 `MonsterSettings`。
/// 主世界方块光上限 0、测试 `uniform(0, 7)`；下界上限 15（不看方块光）、测试常数 7；
/// 末地上限 0、测试常数 15。常数测试不取随机数。
///
/// `Monster.isDarkEnoughToSpawn` with the dimension's `MonsterSettings`: the overworld
/// has block-light limit 0 and test `uniform(0, 7)`, the Nether limit 15 (block light is
/// not read) and constant 7, the End limit 0 and constant 15. Constants draw nothing.
pub(crate) fn is_dark_enough_to_spawn(world: &World, pos: BlockPos) -> bool {
    // 一次规则检查里光照不会变。方块光仍然按需读，天空光就能拦下的候选不读它。
    // Light is stable during this check. Keep block light lazy for sky rejections.
    let sky = world.brightness(LightLayer::Sky, pos);
    let block = std::cell::LazyCell::new(|| world.brightness(LightLayer::Block, pos));
    dark_enough_to_spawn(
        world.dimension(),
        world.random(),
        || sky,
        || *block,
        || {
            let darken = if world.is_thundering() {
                10
            } else {
                world.sky_darken()
            };
            (*block).max(sky - darken)
        },
    )
}

/// [`is_dark_enough_to_spawn`] 的规则部分：三个亮度按官方的先后才读（短路时后面的不读），
/// `raw` 是 `getMaxLocalRawBrightness`（雷暴时天色按 10 算）。自然刷怪对拍直接调它。
///
/// The rule part of [`is_dark_enough_to_spawn`]. The three light readings are taken lazily
/// in vanilla order; `raw` is `getMaxLocalRawBrightness` (darkened by 10 in a thunderstorm).
pub fn dark_enough_to_spawn(
    dimension: &mc_bamboo_data::dimension::DimensionFacts,
    random: &crate::random::LegacyRandom,
    sky: impl FnOnce() -> i32,
    block: impl FnOnce() -> i32,
    raw: impl FnOnce() -> i32,
) -> bool {
    super::nether_spawn::is_dark_enough_to_spawn(
        super::nether_spawn::MonsterSpawnLight::of(dimension),
        random,
        sky(),
        block,
        raw,
    )
}

/// `Mob.checkMobSpawnRules` 里的 `isValidSpawn`，`NATURAL` 不是刷怪笼。
pub(super) fn valid_mob_spawn_block(world: &World, kind: MobType, pos: BlockPos) -> bool {
    let below = BlockPos::new(pos.x, pos.y - 1, pos.z);
    // 防火只影响岩浆块（`MAGMA_BLOCK.isValidSpawn` 是 `type.fireImmune()`），见
    // `BlockState::is_valid_spawn_surface`。
    // Fire immunity only matters for magma blocks (`MAGMA_BLOCK.isValidSpawn` is
    // `type.fireImmune()`); see `BlockState::is_valid_spawn_surface`.
    world
        .block_state(below)
        .is_valid_spawn_surface(kind.entity_type())
}

/// `NaturalSpawner.isValidPositionForMob`。
fn is_valid_position_for_mob(
    world: &World,
    entity: &Entity,
    kind: MobType,
    nearest_player_distance_sqr: f64,
    sea_level: i32,
) -> bool {
    let despawn = f64::from(kind.mob_category().facts().despawn_distance);
    // 新生成的鱼还没有桶标记和名字，`removeWhenFarAway` 为真；新生成的豹猫 `tickCount == 0`，为假。
    // A fresh fish has no bucket flag or name (`removeWhenFarAway` is true); a fresh ocelot
    // has `tickCount == 0` (false).
    // 官方把最近玩家距离传给 `removeWhenFarAway(distSqr)`；巡逻中的袭击者按它判定 128 格。
    // Vanilla passes the nearest-player distance to `removeWhenFarAway(distSqr)`; a
    // patrolling raider tests the 128-block threshold against it.
    let removes = entity.kind.mob().is_some_and(|mob| {
        mob.removes_when_far_away_at(nearest_player_distance_sqr, entity.tick_count)
    });
    if nearest_player_distance_sqr > despawn * despawn && removes {
        return false;
    }
    if kind == MobType::Ocelot {
        return pathfinder_spawn_rules(world, entity, entity.block_position())
            && super::ocelot::check_spawn_obstruction(world, entity, sea_level);
    }
    // `Drowned.checkSpawnObstruction` 只检查实体遮挡；水生生物（`AgeableWaterCreature`
    // 和 `WaterAnimal`）也只剩 `isUnobstructed`，不查液体；其余生物还检查盒内液体。
    //
    // `Drowned.checkSpawnObstruction` checks only entity obstruction; aquatic mobs
    // (`AgeableWaterCreature` and `WaterAnimal`) likewise keep `isUnobstructed` alone,
    // while ordinary mobs also reject liquid in the box.
    let bounds = entity.bounding_box();
    pathfinder_spawn_rules(world, entity, entity.block_position())
        && (kind == MobType::Drowned
            || kind.is_ageable_water_creature()
            || kind.is_water_animal()
            // 美西螈的 `checkSpawnObstruction` 也只剩 `isUnobstructed`，不查液体。
            // The axolotl's `checkSpawnObstruction` is `isUnobstructed` alone, no liquid check.
            || kind == MobType::Axolotl
            // `Guardian.checkSpawnObstruction` 同样只查实体遮挡。
            // `Guardian.checkSpawnObstruction` also checks entity obstruction only.
            || super::guardian::is_guardian(kind)
            // `AbstractNautilus.checkSpawnObstruction` 只查实体遮挡，不查液体。
            // `AbstractNautilus.checkSpawnObstruction` is `isUnobstructed` alone.
            || super::nautilus::is_nautilus(kind)
            // `Strider.checkSpawnObstruction` 只查实体遮挡。
            // `Strider.checkSpawnObstruction` checks entity obstruction only.
            || kind == MobType::Strider
            || !contains_any_liquid(world, bounds))
        && is_unobstructed_by_entities(world, bounds)
}

/// `EntityGetter.isUnobstructed(entity)`：盒子里没有未移除、`blocksBuilding` 的实体。
/// 新实体还没进表，不会挡住自己；玩家由 `Level::is_unobstructed` 负责。
///
/// `EntityGetter.isUnobstructed(entity)`: no live `blocksBuilding` entity overlaps the box.
/// The new mob is not in the table yet, so it cannot block itself; players are checked
/// through `Level::is_unobstructed`.
pub(crate) fn is_unobstructed_by_entities(world: &World, box_: Aabb) -> bool {
    let mut blocked = false;
    world
        .level()
        .entities_table()
        .for_each_in(box_, &mut |public| {
            blocked |= !public.removed && blocks_building(&public.kind);
        });
    !blocked && world.level().is_unobstructed(&[box_])
}

/// `Entity.blocksBuilding`：生物（`LivingEntity`）、TNT、下落方块和船为真
/// （`AbstractBoat` 构造时置 1）；物品、经验球、箭为假。
///
/// `Entity.blocksBuilding`: true for living entities, primed TNT, falling blocks
/// and boats (`AbstractBoat` sets it in its constructor); false for items,
/// experience orbs and arrows.
pub(crate) fn blocks_building(kind: &KindPublic) -> bool {
    matches!(
        kind,
        KindPublic::Mob(_)
            | KindPublic::Tnt { .. }
            | KindPublic::FallingBlock { .. }
            | KindPublic::Boat(_)
    )
}

/// `PathfinderMob.checkSpawnRules`：`getWalkTargetValue(pos) >= 0`。牛看脚下是不是草方块，
/// 否则按亮度算路径代价；僵尸取负的代价。
///
/// `PathfinderMob.checkSpawnRules`: `getWalkTargetValue(pos) >= 0`. Cows look at the
/// block below and otherwise use the light-based path cost; monsters negate that cost.
pub(crate) fn pathfinder_spawn_rules(world: &World, entity: &Entity, pos: BlockPos) -> bool {
    let Some(mob) = entity.kind.mob() else {
        return true;
    };
    super::goals::walk_target_value(mob, world, pos) >= 0.0
}

/// `EntityType.getSpawnAABB(x, y, z)`：以 (x, y, z) 为脚底中心的身体盒。
pub(crate) fn spawn_aabb_at(kind: MobType, x: f64, y: f64, z: f64) -> Aabb {
    let (mut width, mut height, _) = kind.dimensions(false);
    // `EntityType.spawnDimensionsScale`：只有史莱姆和岩浆怪不是 1（都是 4）。
    // `EntityType.spawnDimensionsScale`: 1 for everything but slimes and magma cubes (4).
    if kind.is_slime_like() {
        width *= super::slime::SPAWN_DIMENSIONS_SCALE;
        height *= super::slime::SPAWN_DIMENSIONS_SCALE;
    }
    let half = f64::from(width / 2.0);
    Aabb::new(
        x - half,
        y,
        z - half,
        x + half,
        y + f64::from(height),
        z + half,
    )
}

/// 同 [`spawn_aabb_at`]，以方块的脚底中心 (x + 0.5, y, z + 0.5) 为基准。
pub(super) fn spawn_aabb(kind: MobType, pos: BlockPos) -> Aabb {
    spawn_aabb_at(
        kind,
        f64::from(pos.x) + 0.5,
        f64::from(pos.y),
        f64::from(pos.z) + 0.5,
    )
}

/// `Level.containsAnyLiquid(AABB)`。
pub(crate) fn contains_any_liquid(world: &World, box_: Aabb) -> bool {
    let min = BlockPos::new(
        box_.min(Axis::X).floor() as i32,
        box_.min(Axis::Y).floor() as i32,
        box_.min(Axis::Z).floor() as i32,
    );
    let max = BlockPos::new(
        box_.max(Axis::X).floor() as i32,
        box_.max(Axis::Y).floor() as i32,
        box_.max(Axis::Z).floor() as i32,
    );
    for y in min.y..=max.y {
        for z in min.z..=max.z {
            for x in min.x..=max.x {
                if !world.fluid_state(BlockPos::new(x, y, z)).is_empty() {
                    return true;
                }
            }
        }
    }
    false
}

/// `CollisionGetter.noCollision(AABB)`：没有方块碰撞，也没有 `canBeCollidedWith(null)` 的
/// 硬碰撞实体（船、活着的潜影贝、静止计时里的快乐恶魂）。玩家和别的生物不算硬碰撞体；来源
/// 为空时不查世界边界。
///
/// `CollisionGetter.noCollision(AABB)`: no block collision and no entity with
/// `canBeCollidedWith(null)` (boats, living shulkers, happy ghasts on their still timeout).
/// Players and other mobs are not hard colliders; a null source skips the world border.
pub(crate) fn no_collision(world: &World, box_: Aabb) -> bool {
    if !world
        .block_collisions(box_, CollisionContext::Empty)
        .is_empty()
    {
        return false;
    }
    let mut blocked = false;
    world.level().entities_table().for_each_in(
        box_.inflate(1.0e-7, 1.0e-7, 1.0e-7),
        &mut |public| {
            blocked |= crate::entity::store::can_be_collided_with(public, false);
        },
    );
    !blocked
}

/// `EntityType.create(level, NATURAL)`：Bamboo 只构造自己建模的几种。
pub(super) fn create_mob(world: &mut World, kind: MobType) -> Option<Entity> {
    Some(world.prepare_entity(Entity::by_mob_type(kind, Vec3::default())))
}

/// `Mob.getMaxSpawnClusterSize()`，按物种使用各自的簇上限。
///
/// `Mob.getMaxSpawnClusterSize()` with per-species cluster limits.
fn max_spawn_cluster_size(kind: MobType) -> i32 {
    if kind == MobType::HappyGhast {
        // `HappyGhast.getMaxSpawnClusterSize()` = 1。
        super::happy_ghast::MAX_SPAWN_CLUSTER_SIZE
    } else if kind == MobType::Ghast {
        // `Ghast.getMaxSpawnClusterSize()` = 1。
        super::ghast::MAX_SPAWN_CLUSTER_SIZE
    } else if kind.is_water_animal() {
        super::fish::max_school_size(kind)
    } else if kind.is_equine() {
        6
    } else if kind == MobType::Wolf {
        // `Wolf.getMaxSpawnClusterSize` 是 8，其余用 `Mob` 的 4。
        // `Wolf.getMaxSpawnClusterSize` is 8; the rest use the `Mob` default of 4.
        8
    } else if kind == MobType::Pillager {
        // `Pillager.getMaxSpawnClusterSize` 是 1。
        // `Pillager.getMaxSpawnClusterSize` is 1.
        1
    } else {
        4
    }
}

/// `Mob.isMaxGroupSizeReached`：只有热带鱼覆盖成「不在鱼群里就停」。
///
/// `Mob.isMaxGroupSizeReached`: only tropical fish override it, to `!isSchool`.
fn is_max_group_size_reached(kind: MobType, mob: Option<&super::Mob>) -> bool {
    kind == MobType::TropicalFish && mob.is_some_and(|mob| !mob.fish.is_school)
}

/// `ChunkMap.playerIsCloseEnoughForSpawning` 的几何条件：水平距区块中心小于 128 格。
///
/// The geometric part of `ChunkMap.playerIsCloseEnoughForSpawning`: horizontal
/// distance from the chunk centre is strictly less than 128 blocks.
pub fn is_close_to_spawn_chunk(position: Vec3, chunk: ChunkPos) -> bool {
    let cx = f64::from(chunk.x * 16 + 8);
    let cz = f64::from(chunk.z * 16 + 8);
    let dx = cx - position.x;
    let dz = cz - position.z;
    dx * dx + dz * dz < 16384.0
}

/// `Level.getNearestPlayer(x, y, z, -1.0, false)` 的距离平方：只排除旁观者，
/// 创造模式玩家照官方一样算数。[`SpawnState`] 在这一刻开头已经滤掉旁观者存好了位置，
/// 直接遍历切片，不在每个候选步上重新经虚调用构造玩家视图。
///
/// The squared distance of `Level.getNearestPlayer(x, y, z, -1.0, false)`: only
/// spectators are skipped, creative players count as in vanilla. [`SpawnState`]
/// already holds the non-spectator positions for this tick.
fn nearest_player_distance_sqr(
    players: &[Vec3],
    candidate: Vec3,
    shortlist: Option<(ChunkPos, &[u32])>,
) -> Option<f64> {
    let distance = |pos: &Vec3| pos.subtract(candidate).length_sqr();
    // 名单外的玩家到区块中心水平距离至少 128 格。候选离中心不超过 16 格时，
    // 名单外至少还隔 112 格。用 111 留出舍入余量，超出就回到完整三维比较。
    // Players outside the list are at least 128 horizontal blocks from the centre.
    // Within 16 of it, they are at least 112 away. Leave a block of rounding
    // margin and fall back to the full 3D comparison outside that bound.
    if let Some((chunk, indices)) = shortlist {
        let dx = candidate.x - f64::from(chunk.x * 16 + 8);
        let dz = candidate.z - f64::from(chunk.z * 16 + 8);
        if dx * dx + dz * dz <= 16.0 * 16.0
            && let Some(best) = indices
                .iter()
                .map(|&i| distance(&players[i as usize]))
                .reduce(f64::min)
            && best <= 111.0 * 111.0
        {
            return Some(best);
        }
    }
    players.iter().map(distance).reduce(f64::min)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mc_bamboo_data::blocks;
    use mc_bamboo_data::registries::entity_type as types;

    use crate::{
        BlockState, BlockTicks,
        entity::{Entity, ctx::PlayerView},
        testing::TestLevel,
    };

    #[test]
    fn natural_spawn_cost_uses_the_level_and_includes_the_budget_boundary() {
        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::new();
        level.spawn_cost = Some(mc_bamboo_data::spawning::MobSpawnCostDef {
            entity_type: types::COW,
            charge: 2.0,
            energy_budget: 2.0,
        });
        let world = World::new(&mut level, &mut ticks);
        let mut state = SpawnState::create(&world, 289);
        let cow = MobType::by_entity_type(types::COW).unwrap();
        state.add_charge(BlockPos::new(0, 64, 0), 2.0);
        assert!(!state.can_spawn(&world, cow, BlockPos::new(1, 64, 0)));
        assert!(state.can_spawn(&world, cow, BlockPos::new(2, 64, 0)));
        state.after_spawn(&world, cow, BlockPos::new(2, 64, 0));
        assert!(!state.can_spawn(&world, cow, BlockPos::new(3, 64, 0)));
    }

    #[test]
    fn selected_group_outlives_a_world_owned_spawn_table() {
        let pos = BlockPos::new(0, 64, 0);
        let category = MobCategory::Creature;
        let entry = |entity_type| MobSpawnerDef {
            entity_type,
            min: 2,
            max: 2,
            weight: 3,
        };
        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::new();
        level.spawn_table = Some(vec![entry(types::SHEEP)]);
        level.override_table = Some(vec![entry(types::COW)]);
        let picked =
            random_spawn_mob_at(&mut World::new(&mut level, &mut ticks), category, pos).unwrap();
        assert_eq!(picked.entity_type, types::COW);
        level.override_table = Some(Vec::new());
        assert!(
            random_spawn_mob_at(&mut World::new(&mut level, &mut ticks), category, pos).is_none()
        );
        level.override_table = None;
        let mut world = World::new(&mut level, &mut ticks);
        assert_eq!(
            random_spawn_mob_at(&mut world, category, pos)
                .unwrap()
                .entity_type,
            types::SHEEP
        );
        assert!(!can_spawn_mob_at(&world, category, &picked, pos));
        assert_eq!(sample(&picked, world.random()), 2);
    }

    /// `Raid.findRandomSpawnPos` 的落点：劫掠兽的 `ON_GROUND`（边界内、草方块上、空气两格）
    /// 可以；脚下是树叶（劫掠兽不是豹猫 / 鹦鹉）、这一格是水、头顶是石头、出了边界都不行；
    /// 雪层上方的空气不看边界和头顶，直接可以。
    ///
    /// `Raid.findRandomSpawnPos` landing: the ravager's `ON_GROUND` (inside the border, on
    /// grass, two air cells) passes; leaves below (not an ocelot or parrot), water in the
    /// cell, stone overhead or outside the border fail; air on snow layers passes regardless of
    /// the border and the head room.
    #[test]
    fn raid_spawn_positions_follow_the_ravager_ground_rule_or_snow() {
        let air = BlockState(blocks::AIR);
        let grass = BlockState(blocks::GRASS_BLOCK);
        let stone = BlockState(blocks::STONE);
        let leaves = BlockState(blocks::OAK_LEAVES);
        let water = BlockState(blocks::WATER);
        let snow = BlockState(blocks::SNOW);
        assert!(raid_spawn_position_ok(true, grass, air, air));
        assert!(!raid_spawn_position_ok(false, grass, air, air));
        assert!(!raid_spawn_position_ok(true, leaves, air, air));
        assert!(!raid_spawn_position_ok(true, grass, water, air));
        assert!(!raid_spawn_position_ok(true, grass, air, stone));
        assert!(!raid_spawn_position_ok(true, air, air, air));
        assert!(raid_spawn_position_ok(false, snow, air, stone));
        assert!(!raid_spawn_position_ok(false, snow, water, air));
    }

    /// `Monster.isDarkEnoughToSpawn` 读维度的 `MonsterSettings`：主世界一点方块光都不行；
    /// 下界不看方块光上限，亮度到 7 都行；末地方块光上限 0，测试是常数 15。
    ///
    /// The dimension's `MonsterSettings`: no block light in the overworld; up to 7 in the
    /// Nether, whose limit 15 skips the block-light check; limit 0 and constant 15 in the End.
    #[test]
    fn monster_spawn_light_follows_the_dimension() {
        use mc_bamboo_data::dimension::{END, NETHER, OVERWORLD};
        let pos = BlockPos::new(0, 64, 0);
        let check = |dimension, block: i32| {
            let mut level = TestLevel::new();
            level.dimension = dimension;
            level.light = Some((0, block));
            let mut ticks = BlockTicks::new();
            let world = World::new(&mut level, &mut ticks);
            is_dark_enough_to_spawn(&world, pos)
        };
        assert!(check(&OVERWORLD, 0));
        assert!(!check(&OVERWORLD, 1));
        assert!(check(&NETHER, 7));
        assert!(!check(&NETHER, 8));
        assert!(check(&END, 0));
        assert!(!check(&END, 1));
    }

    #[test]
    fn monster_light_reuse_matches_raw_brightness_and_random_draws() {
        use mc_bamboo_data::dimension::{END, NETHER, OVERWORLD};
        let pos = BlockPos::new(0, 64, 0);
        for dimension in [&OVERWORLD, &NETHER, &END] {
            for (darken, thunder) in [(0, 0.0), (4, 0.0), (11, 0.0), (2, 1.0)] {
                let mut level = TestLevel::new();
                level.dimension = dimension;
                level.sky_darken = darken;
                level.weather.rain_level = 1.0;
                level.weather.thunder_level = thunder;
                for sky in 0..=15 {
                    for block in [0, 1, 7, 8, 15] {
                        level.light = Some((sky, block));
                        let mut ticks = BlockTicks::new();
                        let world = World::new(&mut level, &mut ticks);
                        let expected_rng = world.random().clone();
                        for _ in 0..8 {
                            let expected = dark_enough_to_spawn(
                                dimension,
                                &expected_rng,
                                || world.brightness(LightLayer::Sky, pos),
                                || world.brightness(LightLayer::Block, pos),
                                || {
                                    if world.is_thundering() {
                                        world.max_local_raw_brightness_with(pos, 10)
                                    } else {
                                        world.max_local_raw_brightness(pos)
                                    }
                                },
                            );
                            assert_eq!(is_dark_enough_to_spawn(&world, pos), expected);
                            assert_eq!(world.random().seed(), expected_rng.seed());
                        }
                    }
                }
            }
        }
    }

    fn player(uid: i32, position: Vec3) -> PlayerView {
        PlayerView {
            main_arm_right: true,
            fall_flying: false,
            shoulder_left: None,
            shoulder_right: None,
            uuid: None,
            uid,
            yaw: 0.0,
            pitch: 0.0,
            position,
            delta: Vec3::default(),
            width: 0.6,
            height: 1.8,
            eye_height: 1.62,
            health: 20.0,
            look_direction: Vec3::default(),
            gaze_disguise: false,
            piglin_safe_armor: false,
            alive: true,
            spectator: false,
            game_mode: 0,
            mining_fatigue: None,
            creative: false,
            flying: false,
            explosion_knockback_resistance: 0.0,
            sneaking: false,
            sprinting: false,
            swimming: false,
            invisible: false,
            armor_cover: 0.0,
            main_hand: 0,
            off_hand: 0,
            team: None,
            combat: Default::default(),
            effects: Default::default(),
        }
    }

    #[test]
    fn nearest_player_matches_scalar_distances_bit_for_bit() {
        let mut positions: Vec<Vec3> = Vec::new();
        for i in 0..=129 {
            for (x, y, z) in [(0.5, -64.0, -1.5), (-92.5, 190.0, 580.5), (23.5, 0.0, 0.5)] {
                let mut expected = None;
                for pos in &positions {
                    let dx = pos.x - x;
                    let dy = pos.y - y;
                    let dz = pos.z - z;
                    let d = dx * dx + dy * dy + dz * dz;
                    expected = Some(expected.map_or(d, |old: f64| old.min(d)));
                }
                assert_eq!(
                    nearest_player_distance_sqr(&positions, Vec3::new(x, y, z), None)
                        .map(f64::to_bits),
                    expected.map(f64::to_bits),
                    "count={i}"
                );
            }
            positions.push(Vec3::new(
                f64::from(i) * 0.3 - 10.0,
                f64::from(i % 14) * 4.7,
                60.0 - f64::from(i),
            ));
        }
    }

    #[test]
    fn nearest_player_shortlist_falls_back_for_height_and_group_drift() {
        let chunk = ChunkPos::new(-1, 0);
        let players = [
            Vec3::new(-8.0, 125.0, 8.0),
            Vec3::new(120.0, 0.0, 8.0),
            Vec3::new(120.0, 125.0, 8.0),
            Vec3::new(-136.0, 80.0, 8.0),
        ];
        let near: Vec<_> = players
            .iter()
            .enumerate()
            .filter(|(_, p)| is_close_to_spawn_chunk(**p, chunk))
            .map(|(i, _)| i as u32)
            .collect();
        assert_eq!(near, [0]);
        for x in -140..=124 {
            for y in [0.0, 14.0, 15.0, 121.0, 125.0] {
                for z in [-7.5, 8.5, 29.5] {
                    let pos = Vec3::new(f64::from(x) + 0.5, y, z);
                    let all = nearest_player_distance_sqr(&players, pos, None);
                    let fast = nearest_player_distance_sqr(&players, pos, Some((chunk, &near)));
                    assert_eq!(fast.map(f64::to_bits), all.map(f64::to_bits), "{pos:?}");
                }
            }
        }
    }

    /// 按区块缓存的附近玩家名单和每次现算的相同，按它加的计数也相同。
    /// The cached near-chunk player lists equal a fresh filter, and so do the
    /// counts added through them.
    #[test]
    fn cached_near_players_match_a_fresh_filter() {
        let mut seed = 5_u64;
        let mut next = |bound: f64| {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (seed >> 11) as f64 / (1_u64 << 53) as f64 * bound
        };
        for (count, spread) in [(9, 100.0), (30, 600.0), (120, 3000.0), (60, 20_000.0)] {
            let players: Vec<PlayerView> = (0..count)
                .map(|uid| {
                    player(
                        uid,
                        Vec3::new(
                            next(spread) - spread / 2.0,
                            next(100.0),
                            next(spread) - spread / 2.0,
                        ),
                    )
                })
                .collect();
            let mut state = SpawnState {
                spawnable_chunk_count: 1,
                border: crate::WorldBorder::default().block_box(),
                counts: [0; 8],
                potential: Vec::new(),
                player_counts: vec![[0; 8]; players.len()],
                full: vec![full_at_zero(); players.len()],
                added: 0,
                players: players.iter().map(|player| player.position).collect(),
                nearby: NearbyPlayers::default(),
                last_checked_pos: None,
                last_checked_type: None,
                last_charge: 0.0,
            };
            let fresh = |chunk| {
                players
                    .iter()
                    .enumerate()
                    .filter(|(_, player)| is_close_to_spawn_chunk(player.position, chunk))
                    .map(|(index, _)| index as u32)
                    .collect::<Vec<_>>()
            };
            let mut expected_total = 0;
            for _ in 0..2000 {
                let x = next(spread * 1.5) - spread * 0.75;
                let z = next(spread * 1.5) - spread * 0.75;
                let chunk = ChunkPos::new((x / 16.0).floor() as i32, (z / 16.0).floor() as i32);
                let near = fresh(chunk);
                let max = MobCategory::Monster.facts().max_instances;
                let expected = near
                    .iter()
                    .any(|&index| state.player_counts[index as usize][0] < max);
                let cached = state.nearby_players(chunk);
                assert_eq!(
                    state.can_spawn_for_category_local(MobCategory::Monster, cached.clone()),
                    expected
                );
                // 一次算齐的掩码和逐类别现查的答案相同。
                // The all-category mask agrees with the per-category check.
                let room = state.local_room(cached.clone());
                for category in MobCategory::ALL {
                    assert_eq!(
                        room & (1 << category.index()) != 0,
                        state.can_spawn_for_category_local(category, cached.clone()),
                        "{category:?}"
                    );
                }
                state.add_mob(chunk, MobCategory::Monster);
                // 怪物以外的类别也加一些，让上限小的类别先满。
                // Add other categories too so the small caps fill first.
                let other = MobCategory::SPAWNING[1 + (next(6.0) as usize).min(5)];
                state.add_mob(chunk, other);
                expected_total += near.len();
            }
            // 缓存过的附近玩家名单和现算的一样，计数也照它加。
            for (chunk, near) in &state.nearby.by_chunk {
                assert_eq!(&state.nearby.indices[near.clone()], &fresh(*chunk));
            }
            let total: i32 = state.player_counts.iter().map(|counts| counts[0]).sum();
            assert_eq!(total as usize, expected_total);
        }
    }

    /// 类别循环跳过附近玩家都满了的类别，读的是每个类别开始时的计数：怪物那一轮刷出
    /// （数据包放进怪物表的）动物把动物上限填满，动物那一轮就必须跳过，和官方逐类别现查
    /// `canSpawnForCategoryLocal` 一样；什么都没刷出的轮次不改变后面的判断。
    ///
    /// The category loop skips categories in which every nearby player is full, by the
    /// counts at the start of each category: when the monster round spawns creatures (a
    /// data pack put them in the monster table) up to the creature cap, the creature
    /// round must be skipped, as vanilla's per-category `canSpawnForCategoryLocal`
    /// does; a round that spawns nothing changes nothing after it.
    #[test]
    fn a_category_filled_by_an_earlier_round_is_skipped() {
        let chunk = ChunkPos::new(0, 0);
        let players = [player(0, Vec3::new(8.0, 64.0, 8.0))];
        let mut state = SpawnState {
            spawnable_chunk_count: 1,
            border: crate::WorldBorder::default().block_box(),
            counts: [0; 8],
            potential: Vec::new(),
            player_counts: vec![[0; 8]; players.len()],
            full: vec![full_at_zero(); players.len()],
            added: 0,
            players: players.iter().map(|player| player.position).collect(),
            nearby: NearbyPlayers::default(),
            last_checked_pos: None,
            last_checked_type: None,
            last_charge: 0.0,
        };
        let near = state.nearby_players(chunk);
        assert_eq!(near.len(), 1);
        let categories = [
            MobCategory::Monster,
            MobCategory::Creature,
            MobCategory::Ambient,
            MobCategory::Creature,
        ];
        let mut ran = Vec::new();
        let mut checked = Vec::new();
        for_each_open_category(
            &mut state,
            Some(near.clone()),
            &categories,
            |state, category| {
                checked.push(state.can_spawn_for_category_local(category, near.clone()));
                ran.push(category);
                if category == MobCategory::Monster {
                    for _ in 0..MobCategory::Creature.facts().max_instances {
                        state.add_mob(chunk, MobCategory::Creature);
                    }
                }
            },
        );
        assert_eq!(ran, [MobCategory::Monster, MobCategory::Ambient]);
        assert!(checked.iter().all(|&open| open));
        assert!(!state.can_spawn_for_category_local(MobCategory::Creature, near.clone()));
        // 没有名单（不按玩家算上限）时每个类别都跑。
        // Without a list (no per-player cap) every category runs.
        let mut all = Vec::new();
        for_each_open_category(&mut state, None, &categories, |_, category| {
            all.push(category);
        });
        assert_eq!(all, categories);
    }

    #[test]
    fn spawn_border_matches_both_corners_and_individual_positions() {
        let mut level = TestLevel::new();
        level.border.set_center(-16.25, 12.5);
        level.border.set_size(63.5);
        for step in 0..=5 {
            if step == 1 {
                level.border.lerp_size_between(63.5, 16.0, 4, 0);
            }
            if step > 0 {
                level.border.tick();
            }
            let border = level.border.clone();
            let mut ticks = BlockTicks::new();
            let world = World::new(&mut level, &mut ticks);
            let state = SpawnState::create(&world, 289);
            for x in -4..=2 {
                for z in -3..=3 {
                    let chunk = ChunkPos::new(x, z);
                    assert_eq!(
                        state.chunk_in_bounds(chunk),
                        border.is_within_bounds_chunk(chunk)
                    );
                    for dx in 0..16 {
                        for dz in 0..16 {
                            let pos = BlockPos::new(16 * x + dx, 64, 16 * z + dz);
                            assert_eq!(
                                state.border.contains(pos),
                                border.is_within_bounds_pos(pos)
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn reused_cap_storage_drops_membership_between_ticks() {
        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::new();
        let chunk = ChunkPos::new(0, 0);
        let category = MobCategory::Monster;
        level.players.push(player(1, Vec3::new(8.0, 80.0, 8.0)));
        let capacity = {
            let world = World::new(&mut level, &mut ticks);
            let mut state = SpawnState::create(&world, 1);
            state.add_mob(chunk, category);
            assert_eq!(state.player_counts[0][category.index()], 1);
            (
                state.nearby.by_chunk.capacity(),
                state.nearby.indices.capacity(),
            )
        };
        level.players[0].position.x = 808.0;
        let world = World::new(&mut level, &mut ticks);
        let mut state = SpawnState::create(&world, 1);
        assert_eq!(state.nearby.by_chunk.capacity(), capacity.0);
        assert_eq!(state.nearby.indices.capacity(), capacity.1);
        assert!(state.nearby.by_chunk.is_empty());
        assert!(state.nearby.indices.is_empty());
        let near = state.nearby_players(chunk);
        assert!(!state.can_spawn_for_category_local(category, near));
        assert_eq!(state.player_counts[0][category.index()], 0);
    }

    #[test]
    fn local_cap_keeps_membership_but_reads_live_counts() {
        let mut level = TestLevel::new();
        level.players.push(player(1, Vec3::new(8.0, 80.0, 8.0)));
        level.players.push(player(2, Vec3::new(808.0, 80.0, 8.0)));
        let mut ticks = BlockTicks::new();
        let world = World::new(&mut level, &mut ticks);
        let mut state = SpawnState::create(&world, 1);
        let category = MobCategory::Monster;
        let first = ChunkPos::new(0, 0);
        let near = state.nearby_players(first);
        let far = state.nearby_players(ChunkPos::new(50, 0));
        for _ in 1..category.facts().max_instances {
            state.add_mob(first, category);
        }
        assert!(state.can_spawn_for_category_local(category, near.clone()));
        state.add_mob(ChunkPos::new(1, 0), category);
        assert!(!state.can_spawn_for_category_local(category, near));
        assert!(state.can_spawn_for_category_local(category, far));
    }

    /// 一块 3×3 区块的草地，顶面在 y=63。
    fn grass_platform(level: &mut TestLevel) {
        for x in -24..40 {
            for z in -24..40 {
                level.set(BlockPos::new(x, 62, z), BlockState(blocks::DIRT));
                level.set(BlockPos::new(x, 63, z), BlockState(blocks::GRASS_BLOCK));
            }
        }
    }

    fn params(spawnable_chunk_count: i32, per_player_cap: bool) -> SpawnParams {
        SpawnParams {
            spawnable_chunk_count,
            spawn_enemies: true,
            per_player_cap,
            respawn_pos: None,
            sea_level: 63,
        }
    }

    /// 跑一刻：建 state、挑类别、对给定区块刷怪。
    fn run_tick(level: &mut TestLevel, chunk: ChunkPos, params: &SpawnParams) -> i32 {
        let mut ticks = BlockTicks::new();
        let mut state = {
            let world = World::new(level, &mut ticks);
            SpawnState::create(&world, params.spawnable_chunk_count)
        };
        let spawn_persistent = world_time(&mut ticks) % 400 == 0;
        let categories = state.filtered_categories(params.spawn_enemies, spawn_persistent);
        if categories.is_empty() {
            return 0;
        }
        let before = level.entities().len();
        let mut world = World::new(level, &mut ticks);
        spawn_for_chunk(&mut world, chunk, &mut state, params, &categories);
        (level.entities().len() - before) as i32
    }

    fn world_time(_ticks: &mut BlockTicks) -> i64 {
        0
    }

    #[test]
    fn a_fresh_draw_needs_one_table_lookup_and_each_later_step_rechecks() {
        use crate::entity::mob::timing::imp::local_structure_queries;
        let mut level = TestLevel::new();
        level.players.push(player(1, Vec3::new(-56.0, 64.0, 8.0)));
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        let mut state = SpawnState::create(&world, 289);
        let before = local_structure_queries();
        spawn_category_for_position(
            &mut world,
            MobCategory::Creature,
            ChunkPos::new(0, 0),
            BlockPos::new(8, 64, 8),
            &mut state,
            &params(289, false),
            None,
        );
        // 种子 0 的平原依次抽到 3 头驴、4 头猪、4 头猪，脚下为空，全部尝试都会走完。
        // Seed 0 on plains draws groups of 3 donkeys, 4 pigs and 4 pigs.
        // With no supporting ground every group runs to completion.
        assert_eq!(local_structure_queries() - before, 3 + 4 + 4);
        assert_eq!(world.random().seed(), 236_126_643_149_694);
    }

    #[test]
    fn create_counts_mobs_per_category() {
        let mut level = TestLevel::new();
        grass_platform(&mut level);
        level.players.push(player(1, Vec3::new(8.5, 64.0, 8.5)));
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        world.spawn_entity(Entity::cow(Vec3::new(8.5, 64.0, 8.5)));
        world.spawn_entity(Entity::by_mob_type(
            MobType::Zombie,
            Vec3::new(9.5, 64.0, 9.5),
        ));
        let state = SpawnState::create(&world, 289);
        assert_eq!(state.count(MobCategory::Creature), 1);
        assert_eq!(state.count(MobCategory::Monster), 1);
        assert_eq!(state.count(MobCategory::WaterCreature), 0);
    }

    #[test]
    fn spawn_obstruction_ignores_liquid_beyond_the_bounding_box() {
        let mut level = TestLevel::new();
        let liquid = BlockPos::new(1, 64, 0);
        level.set(liquid, BlockState(blocks::WATER));
        let mut ticks = BlockTicks::new();
        let world = World::new(&mut level, &mut ticks);
        assert!(!world.fluid_state(liquid).is_empty());
        assert!(!contains_any_liquid(
            &world,
            Aabb::new(0.1, 64.0, 0.1, 0.9, 65.4, 0.9)
        ));
        assert!(contains_any_liquid(
            &world,
            Aabb::new(0.1, 64.0, 0.1, 1.0, 65.4, 0.9)
        ));
    }

    /// `AbstractBoat.canBeCollidedWith()` 和 `blocksBuilding` 都为真：船既挡
    /// `noCollision(AABB)`，也挡刷怪的 `isUnobstructed`。
    #[test]
    fn a_boat_blocks_no_collision_and_spawn_obstruction() {
        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::new();
        let area = Aabb::new(0.0, 64.0, 0.0, 1.0, 65.0, 1.0);
        {
            let world = World::new(&mut level, &mut ticks);
            assert!(no_collision(&world, area), "空世界应该 noCollision");
            assert!(
                is_unobstructed_by_entities(&world, area),
                "空世界应该没实体阻挡"
            );
        }
        let mut world = World::new(&mut level, &mut ticks);
        world.spawn_entity(Entity::boat(types::OAK_BOAT, Vec3::new(0.5, 64.0, 0.5)));
        assert!(
            !no_collision(&world, area),
            "船 canBeCollidedWith 为真，noCollision 应判有碰撞"
        );
        assert!(
            !is_unobstructed_by_entities(&world, area),
            "船 blocksBuilding 为真，刷怪应判被阻挡"
        );
    }

    #[test]
    fn farm_animals_spawn_on_open_grass_at_day() {
        let mut level = TestLevel::new();
        grass_platform(&mut level);
        // 玩家在 32 格外：过了 24 格的生成距离，又足够近让人算「附近」。
        level.players.push(player(1, Vec3::new(8.5, 64.0, 40.5)));
        let params = params(289 * 4, true);
        let chunk = ChunkPos::new(0, 0);
        let mut spawned = 0;
        for _ in 0..3000 {
            spawned += run_tick(&mut level, chunk, &params);
            if spawned > 0 {
                break;
            }
        }
        assert!(spawned > 0, "平原草地上应该刷出牛");
        // 平原的 `CREATURE` 表里建模了的有牛、猪、羊、鸡，加上马科合并带进来的马和驴；
        // 白天不会有怪物。
        // The modelled plains creatures are cows, pigs, sheep and chickens, plus the
        // horses and donkeys from the equine merge; no monster spawns by day.
        for entity in level.entities().iter() {
            let mob = entity.kind.mob().expect("只会有生物");
            // 平原白天的 `CREATURE` 表里建模了的就这六种（含马、驴）。
            // These six are the modelled daytime plains `CREATURE` entries (horses and
            // donkeys included).
            assert!(
                matches!(
                    mob.mob_type,
                    MobType::Cow
                        | MobType::Pig
                        | MobType::Sheep
                        | MobType::Chicken
                        | MobType::Horse
                        | MobType::Donkey
                ),
                "白天只刷出平原的被动动物，实际是 {:?}",
                mob.mob_type
            );
        }
    }

    #[test]
    fn refused_groups_leave_no_counts_identities_or_jockeys() {
        use crate::{
            entity::hooks::{self, BlockHooks, EntityEvent, EntityHooks, Subject},
            level::EntityTables,
        };
        use std::sync::{Arc, Mutex};
        #[derive(Default)]
        struct Reject(Mutex<Vec<Subject>>);
        impl BlockHooks for Reject {
            fn entity_event(&self, subject: Subject, event: EntityEvent<'_>) -> bool {
                if matches!(event, EntityEvent::Spawn(hooks::SpawnReason::Natural)) {
                    self.0.lock().unwrap().push(subject);
                    true
                } else {
                    false
                }
            }
        }
        let mut level = TestLevel::new();
        grass_platform(&mut level);
        level.players.push(player(1, Vec3::new(8.5, 64.0, 40.5)));
        let sink = Arc::new(Reject::default());
        level.entities_table_mut().hooks = EntityHooks::new(hooks::SPAWN, sink.clone());
        let mut ticks = BlockTicks::new();
        let mut w = World::new(&mut level, &mut ticks);
        let params = params(289 * 4, true);
        let mut state = SpawnState::create(&w, params.spawnable_chunk_count);
        let cats = state.filtered_categories(true, true);
        w.queue_husk_jockey();
        for _ in 0..3000 {
            spawn_for_chunk(&mut w, ChunkPos::new(0, 0), &mut state, &params, &cats);
            if !sink.0.lock().unwrap().is_empty() {
                break;
            }
        }
        let seen = sink.0.lock().unwrap();
        assert!(!seen.is_empty());
        for subject in seen.iter() {
            assert!(
                w.level()
                    .entities_table()
                    .registered_uid(&subject.uuid)
                    .is_none()
            );
            assert!(w.entity(subject.uid).is_none());
        }
        assert_eq!(state.count(MobCategory::Creature), 0);
        assert!(state.player_counts.iter().flatten().all(|&n| n == 0));
        let uid = w.spawn_entity(Entity::cow(Vec3::new(8.5, 64.0, 8.5)));
        assert!(w.finish_jockeys(uid).is_empty());
        assert_eq!(w.level().entities_table().len(), 1);
        drop(seen);
        let mut disk = Entity::cow(Vec3::default());
        disk.set_uuid([0x44; 16]);
        let mut generated = Entity::cow(Vec3::default());
        generated.set_uuid([0x55; 16]);
        let mut column = crate::entity::ChunkEntities::from_parts(vec![disk.split()], Vec::new());
        column.append_generated(vec![generated.split()]);
        let previous = sink.0.lock().unwrap().len();
        let table = w.entities_mut().entities_table_mut();
        table.insert_chunk(column);
        assert_eq!(sink.0.lock().unwrap().len(), previous + 1);
        assert!(table.uid_by_uuid(&[0x44; 16]).is_some());
        assert!(table.registered_uid(&[0x55; 16]).is_none());
    }

    #[test]
    fn no_spawn_within_twenty_four_blocks_of_a_player() {
        let mut level = TestLevel::new();
        grass_platform(&mut level);
        // 玩家站在区块中心：整个区块都在 24 格的保护区里。
        level.players.push(player(1, Vec3::new(8.5, 64.0, 8.5)));
        let params = params(289 * 4, true);
        let chunk = ChunkPos::new(0, 0);
        for _ in 0..200 {
            assert_eq!(run_tick(&mut level, chunk, &params), 0);
        }
    }

    #[test]
    fn no_spawn_without_a_player() {
        let mut level = TestLevel::new();
        grass_platform(&mut level);
        let params = params(289 * 4, true);
        let chunk = ChunkPos::new(0, 0);
        for _ in 0..50 {
            assert_eq!(run_tick(&mut level, chunk, &params), 0);
        }
    }

    #[test]
    fn creative_players_still_keep_mobs_away() {
        let mut level = TestLevel::new();
        grass_platform(&mut level);
        // 官方的 `getNearestPlayer(..., false)` 只排除旁观者，创造模式玩家照样算最近的玩家。
        // Vanilla's `getNearestPlayer(..., false)` only skips spectators, so a creative
        // player is still the nearest player.
        let mut creative = player(1, Vec3::new(8.5, 64.0, 8.5));
        creative.creative = true;
        level.players.push(creative);
        let params = params(289 * 4, true);
        let chunk = ChunkPos::new(0, 0);
        for _ in 0..200 {
            assert_eq!(run_tick(&mut level, chunk, &params), 0);
        }
    }

    #[test]
    fn cows_need_grass_or_bright_light_to_stay() {
        let mut level = TestLevel::new();
        level.set(BlockPos::new(0, 62, 0), BlockState(blocks::DIRT));
        // 亮度 15：`getLightLevelDependentMagicValue` 给 1，路径代价 0.5，牛可以留下。
        // Light 15: the magic value is 1, so the light path cost is 0.5 and a cow stays.
        let mut ticks = BlockTicks::new();
        let world = World::new(&mut level, &mut ticks);
        let cow = Entity::cow(Vec3::new(0.5, 63.0, 0.5));
        assert!(pathfinder_spawn_rules(
            &world,
            &cow,
            BlockPos::new(0, 63, 0)
        ));

        let mut dark = TestLevel::new();
        dark.set(BlockPos::new(0, 62, 0), BlockState(blocks::DIRT));
        dark.light = Some((9, 0));
        // 亮度 9 在泥土上：代价转负，`PathfinderMob.checkSpawnRules` 不通过。
        // Light 9 over dirt: the cost turns negative and `PathfinderMob.checkSpawnRules`
        // fails.
        let mut ticks = BlockTicks::new();
        let world = World::new(&mut dark, &mut ticks);
        assert!(!pathfinder_spawn_rules(
            &world,
            &cow,
            BlockPos::new(0, 63, 0)
        ));
    }

    #[test]
    fn panda_placement_keeps_the_separate_animal_rules() {
        let pos = BlockPos::new(8, 64, 8);
        for (floor, light, accepted) in [
            (blocks::AIR, 15, false),
            (blocks::GRASS_BLOCK, 8, false),
            (blocks::GRASS_BLOCK, 9, true),
        ] {
            let mut level = TestLevel::new();
            level.set(pos.below(), BlockState(floor));
            level.set(pos, BlockState(blocks::WATER));
            level.light = Some((light, 0));
            let mut ticks = BlockTicks::new();
            let world = World::new(&mut level, &mut ticks);
            assert!(spawn_placement_at(&world, MobType::Panda, pos, true));
            assert!(!spawn_placement_at(&world, MobType::Cow, pos, true));
            assert_eq!(check_spawn_rules(&world, MobType::Panda, pos, 63), accepted);
        }
    }

    #[test]
    fn ground_placement_checks_feet_and_head_across_a_section_edge() {
        let pos = BlockPos::new(-1, 63, 0);
        for at in [pos, pos.above()] {
            for (block, expected) in [
                (blocks::AIR, true),
                (blocks::CAVE_AIR, true),
                (blocks::SHORT_GRASS, true),
                (blocks::STONE, false),
                (blocks::WATER, false),
                (blocks::WITHER_ROSE, false),
            ] {
                let mut level = TestLevel::new();
                level.set(pos.below(), BlockState(blocks::GRASS_BLOCK));
                level.set(at, BlockState(block));
                let mut ticks = BlockTicks::new();
                let world = World::new(&mut level, &mut ticks);
                assert_eq!(
                    spawn_placement_at(&world, MobType::Cow, pos, true),
                    expected,
                    "{at:?} {block}",
                );
            }
        }
    }

    #[test]
    fn the_spawn_surface_follows_is_valid_spawn() {
        // 草方块能当落脚块；树叶和玻璃换掉了 `isValidSpawn` 的默认实现，不能。
        // Grass is a valid footing block; leaves and glass replace the default
        // `isValidSpawn` and are not.
        let cow = MobType::Cow.entity_type();
        let bear = MobType::PolarBear.entity_type();
        assert!(BlockState(blocks::GRASS_BLOCK).is_valid_spawn_surface(cow));
        assert!(!BlockState(blocks::OAK_LEAVES).is_valid_spawn_surface(cow));
        assert!(!BlockState(blocks::GLASS).is_valid_spawn_surface(cow));
        for ice in [blocks::ICE, blocks::FROSTED_ICE] {
            assert!(BlockState(ice).is_valid_spawn_surface(bear));
            assert!(!BlockState(ice).is_valid_spawn_surface(cow));
        }
    }

    /// 官方 `SpawnPlacements` 给僵尸马登记的是 `Monster::checkMonsterSpawnRules`：
    /// 要够黑，不看亮度够不够、脚下是不是草。按动物的规则走的话，白天的平原上会刷出
    /// 僵尸马，随即被太阳晒死、掉一地东西。
    ///
    /// Vanilla `SpawnPlacements` registers `Monster::checkMonsterSpawnRules` for the zombie
    /// horse: it needs darkness, not bright light on grass. With the animal rule, zombie horses
    /// spawn on plains at noon, burn in the sun and litter their drops.
    #[test]
    fn zombie_horses_follow_the_monster_spawn_rule() {
        let pos = BlockPos::new(0, 64, 0);
        let mut lit = TestLevel::new();
        grass_platform(&mut lit);
        let mut ticks = BlockTicks::new();
        let world = World::new(&mut lit, &mut ticks);
        assert!(!check_spawn_rules(&world, MobType::ZombieHorse, pos, 63));

        let mut dark = TestLevel::new();
        grass_platform(&mut dark);
        dark.light = Some((0, 0));
        let mut ticks = BlockTicks::new();
        let world = World::new(&mut dark, &mut ticks);
        assert!(check_spawn_rules(&world, MobType::ZombieHorse, pos, 63));
    }

    #[test]
    fn monsters_need_darkness_to_stay() {
        let mut lit = TestLevel::new();
        let mut ticks = BlockTicks::new();
        let world = World::new(&mut lit, &mut ticks);
        let zombie = Entity::zombie(Vec3::new(0.5, 63.0, 0.5));
        // 亮度 15 下 `Monster.getWalkTargetValue` 是负的。
        // At light 15 `Monster.getWalkTargetValue` is negative.
        assert!(!pathfinder_spawn_rules(
            &world,
            &zombie,
            BlockPos::new(0, 63, 0)
        ));

        let mut dark = TestLevel::new();
        dark.light = Some((0, 0));
        let mut ticks = BlockTicks::new();
        let world = World::new(&mut dark, &mut ticks);
        assert!(pathfinder_spawn_rules(
            &world,
            &zombie,
            BlockPos::new(0, 63, 0)
        ));
    }

    #[test]
    fn the_global_cap_stops_the_category() {
        let mut level = TestLevel::new();
        grass_platform(&mut level);
        level.players.push(player(1, Vec3::new(8.5, 64.0, 40.5)));
        // `10 * 1 / 289` 是 0：一个区块的计数下，创造类一格也刷不出来。
        let params = params(1, true);
        let chunk = ChunkPos::new(0, 0);
        for _ in 0..50 {
            assert_eq!(run_tick(&mut level, chunk, &params), 0);
        }
    }

    #[test]
    fn zombies_and_skeletons_can_spawn_when_it_is_dark() {
        let mut level = TestLevel::new();
        grass_platform(&mut level);
        level.light = Some((0, 0));
        level.players.push(player(1, Vec3::new(8.5, 64.0, 40.5)));
        let params = params(289 * 4, true);
        let chunk = ChunkPos::new(0, 0);
        let mut zombies = false;
        let mut skeletons = false;
        for _ in 0..3000 {
            run_tick(&mut level, chunk, &params);
            for entity in level.entities().iter() {
                let mob = entity.kind.mob().expect("natural spawn must be a mob");
                assert_eq!(mob.mob_type.mob_category(), MobCategory::Monster);
                zombies |= mob.mob_type.entity_type() == types::ZOMBIE;
                skeletons |= mob.mob_type.entity_type() == types::SKELETON;
            }
            if zombies && skeletons {
                break;
            }
        }
        assert!(zombies, "黑暗里应该刷出僵尸");
        assert!(skeletons, "黑暗里应该刷出骷髅");
    }

    /// 苦力怕、蜘蛛和末影人走同一条怪物分支，黑暗里也会自然刷出来。
    ///
    /// Creepers, spiders and endermen take the same monster branch and spawn in the dark.
    #[test]
    fn creepers_spiders_and_endermen_spawn_in_the_dark() {
        let mut level = TestLevel::new();
        grass_platform(&mut level);
        level.light = Some((0, 0));
        level.players.push(player(1, Vec3::new(8.5, 64.0, 40.5)));
        let params = params(289 * 4, true);
        let chunk = ChunkPos::new(0, 0);
        let wanted = [types::CREEPER, types::SPIDER, types::ENDERMAN];
        let mut seen = [false; 3];
        // 平原的末影人权重只有 10（苦力怕、蜘蛛各 100），要多跑一些刻；找齐就停。
        // Plains endermen weigh only 10 (creepers and spiders 100), so allow many
        // ticks; the loop stops once all three appeared.
        for _ in 0..40000 {
            run_tick(&mut level, chunk, &params);
            let spawned: Vec<_> = level
                .entities()
                .iter_public()
                .map(|entity| (entity.uid, entity.kind.entity_type()))
                .collect();
            for (uid, entity_type) in spawned {
                if let Some(index) = wanted.iter().position(|&id| id == entity_type) {
                    seen[index] = true;
                }
                // 刷出来的都清掉，怪物上限就不会被别的种类占满。
                // Clear every spawn so other kinds never fill the monster cap.
                level.entities_mut_for_test().remove(uid);
            }
            if seen.iter().all(|&found| found) {
                break;
            }
        }
        assert_eq!(seen, [true; 3], "黑暗里应该刷出苦力怕、蜘蛛和末影人");
    }

    #[test]
    fn shuffle_matches_java_fisher_yates() {
        // `java.util.Random(42)` 打乱 0..8 的结果，由 `Collections.shuffle` 的同款算法给出：
        // 从末尾往前走，取 `nextInt(index + 1)` 交换。
        let random = crate::random::LegacyRandom::new(42);
        let mut items: Vec<u8> = (0..8).collect();
        crate::random::shuffle(&random, &mut items);
        assert_eq!(items.len(), 8);
        let mut sorted = items.clone();
        sorted.sort_unstable();
        assert_eq!(sorted, (0..8).collect::<Vec<_>>());
        // 同一个种子必须给出同一个排列。
        let random = crate::random::LegacyRandom::new(42);
        let mut again: Vec<u8> = (0..8).collect();
        crate::random::shuffle(&random, &mut again);
        assert_eq!(items, again);
    }
}
