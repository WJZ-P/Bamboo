//! 实体算阶段用的只读方块视图：只借 `&ChunkStore` 和几样算阶段需要的只读事实。
//!
//! `RegionLevel` 独占借着区块表（要记方块改动），落地阶段才需要它；算阶段不能
//! 同时借出一个可变世界和一个只读世界，所以这里单独做一份 `BlockView + Sync`。
//! 它和精确模式的 `World` 共用 `mc_bamboo_blocks::entity::view` 的查询实现。
//!
//! 方块实体只借按位置查询的部分。碰撞形状在算阶段前算一次，线程间共享。
//! Only the position lookup is shared. Workers reuse shapes computed before the batch.
//!
//! 读方块分两种视图，查询实现是同一份（[`WorldReads`]）：
//!
//! - 几条工作线程共享的 [`EntityBlockView`]，每次读都查区块表，是 `Sync`；
//! - 每批任务自己的一份（[`BlockSource::with_batch_source`]），事实仍读共享的
//!   [`ReadOnlyWorld`]，读方块经 [`ChunkStoreRef`] 记住上一次读到的区块。它带 `Cell`，不是
//!   `Sync`，只在建它的那条线程、那一批任务里用。
//!
//! Block reads come in two views over one query implementation
//! ([`WorldReads`]): the [`EntityBlockView`] shared by the workers, which
//! looks the chunk up on every read and is `Sync`; and one view per batch of
//! jobs, which reads the same shared facts but remembers the last chunk read
//! through a [`ChunkStoreRef`]. That one holds a `Cell`, is not `Sync`, and
//! is used only by the thread and batch that built it.

use std::collections::{BTreeMap, BTreeSet};

use mc_bamboo_blocks::{
    BlockState, PistonMoving, ShulkerBoxEntity, WorldBorder,
    entity::{
        ctx::PlayerView,
        view::{BlockSource, SourceView, ViewFacts},
    },
    shape::Aabb,
};
use mc_bamboo_core::{BlockPos, ChunkPos, LightLayer};
use mc_bamboo_data::{BlockAncestor, blocks};
use mc_bamboo_world::{
    light::SectionPos,
    poi::PoiStore,
    store::{ChunkStore, ChunkStoreRef},
};

use crate::tick_levels::TickLevels;

/// 算阶段只读的世界事实。字段都在 tick 开始时按值拷进来，不借用 `Region` 的可变部分。
pub(crate) struct ReadOnlyWorld<'a> {
    pub(crate) chunks: &'a ChunkStore,
    pub(crate) global: &'a crate::global::GlobalView,
    /// 同一份区块表上的群系查询（`Level.getBiome` / `getNoiseBiome`），和精确驱动的
    /// `RegionLevel` 给同一份答案。
    ///
    /// Biome queries over the same chunk table, answering like the precise driver's
    /// `RegionLevel`.
    pub(crate) biomes: crate::biome_lookup::LevelBiomes<'a>,
    /// 本岛 POI 表的只读快照：精确驱动从 `RegionLevel` 读，这里从同一份表读，
    /// 两种驱动不分叉（见 `docs/villager-plan.md` §6.2 风险 3）。
    pub(crate) poi: &'a PoiStore,
    /// 和精确驱动共用的实体 tick 集合，两种驱动跳过的实体必须一样。
    pub(crate) tick_levels: &'a TickLevels,
    pub(crate) facts: ViewFacts,
    /// 这个岛所在维度的事实表。
    ///
    /// The island's dimension facts.
    pub(crate) dimension: &'static mc_bamboo_data::dimension::DimensionFacts,
    pub(crate) block_entities: mc_bamboo_blocks::block_entity::BlockEntityLookup<'a>,
    pub(crate) cube_signals: &'a [(BlockPos, i32)],
    /// 盖子开着的潜影盒位置。`isFaceSturdy` 要读。
    pub(crate) open_shulker_boxes: BTreeSet<BlockPos>,
    /// 移动中活塞的碰撞形状。`isFaceSturdy` 读它，和精确驱动从方块实体表里
    /// 读到的形状必须一致。
    pub(crate) moving_piston_shapes: BTreeMap<BlockPos, Vec<Aabb>>,
    /// 潜影盒按开盖进度算出的碰撞形状。`collect_block_collisions` 用它让两种驱动
    /// 读到同一份方块实体事实。
    pub(crate) shulker_box_shapes: BTreeMap<BlockPos, Aabb>,
    /// 算阶段开始时拷下来的容器槽位快照（位置升序）。铜傀儡的只读查询读这一份；
    /// 精确驱动读当前容器表，两种驱动在「同一刻两只傀儡碰同一个箱子」时可能不同。
    /// 只有铜傀儡读它，岛上没有铜傀儡时不拷（空表）。
    ///
    /// Start-of-tick container snapshot for the copper golem's read-only
    /// queries; only copper golems read it, so it stays empty without one.
    pub(crate) container_snapshot: Vec<(BlockPos, Vec<mc_bamboo_protocol::item::ItemStack>)>,
    /// 算阶段开始时拷下来的箱子开盖人数快照（位置升序），和槽位快照同序。
    pub(crate) container_open_counts: Vec<(BlockPos, i32)>,
    /// 这一维度的世界边界快照，实体的碰撞要读它。
    ///
    /// This dimension's world-border snapshot; entity collisions read it.
    pub(crate) world_border: WorldBorder,
    /// 算阶段开始时按进服顺序拷下来的本岛玩家。
    ///
    /// This island's players, copied in join order at the start of the
    /// compute phase.
    pub(crate) players: Vec<PlayerView>,
    /// 按 ID 排序的攀爬玩家。 / Climbing players in id order.
    pub(crate) climbing_players: Vec<i32>,
    /// 算阶段只读的玩家物品栏，按玩家 ID 排列。
    ///
    /// Players' read-only inventories during the compute phase, sorted by player ID.
    pub(crate) player_inventories: Vec<(i32, &'a crate::inventory::Inventory)>,
    /// 算阶段开始时拷下来的睡眠状态（`PlayerId` 升序，只列睡着或醒来计数没归零的）。
    ///
    /// Sleep states copied at the start of the compute phase, in `PlayerId` order,
    /// listing only players asleep or with a running after-waking counter.
    pub(crate) player_sleeps: Vec<(i32, mc_bamboo_blocks::entity::ctx::PlayerSleep)>,
    /// 算阶段开始时的方块变更版本戳（守卫者激光视线缓存的键之一）。
    ///
    /// The block-change stamp at the start of the compute phase.
    pub(crate) block_change_stamp: u64,
    /// 计分板，生物按 UUID 查自己的队伍。
    pub(crate) scoreboard: &'a crate::scoreboard::Scoreboard,
    /// `GameRules.PVP`，`ServerPlayer.canHarmPlayer` 用。
    ///
    /// `GameRules.PVP`, read by `ServerPlayer.canHarmPlayer`.
    pub(crate) pvp: bool,
    /// 算阶段开头拷下来的本岛袭击快照（id 升序），村民和袭击者的 `getRaidAt` 读它。
    ///
    /// This island's raids copied at the start of the compute phase, in id order; the
    /// `getRaidAt` of villagers and raiders reads them.
    pub(crate) raids: Vec<mc_bamboo_blocks::entity::raid::RaidView>,
    /// 算阶段开头的龙战快照（只有持有龙战的末地岛有）。
    ///
    /// The dragon fight snapshot at the start of the compute phase.
    pub(crate) dragon_fight: Option<mc_bamboo_blocks::entity::mob::ender_dragon::FightView>,
}

/// 读一格方块的状态号的办法：共享视图每次查区块表，批视图记住上一次读到的区块。
/// 两种给出的结果逐位相同（[`ChunkStoreRef::block`] 和 [`ChunkStore::block`] 等价）。
///
/// How a block state id is read: the shared view looks the chunk up every
/// time, the batch view remembers the last chunk. Both give the same result.
pub(crate) trait BlockReads {
    fn block(&self, pos: BlockPos) -> Option<u32>;
}

impl BlockReads for &ChunkStore {
    #[inline(always)]
    fn block(&self, pos: BlockPos) -> Option<u32> {
        ChunkStore::block(self, pos)
    }
}

impl BlockReads for ChunkStoreRef<'_> {
    #[inline(always)]
    fn block(&self, pos: BlockPos) -> Option<u32> {
        ChunkStoreRef::block(self, pos)
    }
}

/// 算阶段的只读视图：事实全部读 `world`（经 [`Deref`](std::ops::Deref)），只有读方块走 `blocks`。
///
/// - `R = &ChunkStore`：几条线程共享的那一份（[`WorldReads::shared`]），`Sync`。
/// - `R = ChunkStoreRef`：一批任务自己的一份，在 [`BlockSource::with_batch_source`] 里建在
///   工作线程的栈上。它借的是 `world.chunks` 那同一个 `'a` 共享借用：算阶段没有人能拿到
///   `&mut ChunkStore`（落地阶段要等算阶段的视图全放掉才借得到），记住的区块不会过期，
///   所以没有失效这一步。
///
/// The compute-phase view: every fact is read from `world` (through
/// `Deref`), only block reads go through `blocks`. With `R = &ChunkStore` it
/// is the `Sync` view shared by the workers; with `R = ChunkStoreRef` it is
/// one batch's own view, built on the worker's stack. That one holds the same
/// `'a` shared borrow as `world.chunks`: nobody can obtain `&mut ChunkStore`
/// during the compute phase, so the remembered chunk never goes stale and
/// there is nothing to invalidate.
pub(crate) struct WorldReads<'w, 'a, R> {
    world: &'w ReadOnlyWorld<'a>,
    blocks: R,
}

impl<'w, 'a> WorldReads<'w, 'a, &'a ChunkStore> {
    /// 几条线程共享的视图：每次读方块都查区块表。
    ///
    /// The view shared by the workers: every block read looks the chunk up.
    pub(crate) const fn shared(world: &'w ReadOnlyWorld<'a>) -> Self {
        Self {
            world,
            blocks: world.chunks,
        }
    }
}

impl<'a, R> std::ops::Deref for WorldReads<'_, 'a, R> {
    type Target = ReadOnlyWorld<'a>;

    #[inline(always)]
    fn deref(&self) -> &ReadOnlyWorld<'a> {
        self.world
    }
}

impl<R: BlockReads> BlockSource for WorldReads<'_, '_, R> {
    #[inline]
    fn block_state(&self, pos: BlockPos) -> BlockState {
        BlockState(self.blocks.block(pos).unwrap_or(blocks::VOID_AIR))
    }

    fn compost_layers(
        &self,
        attempt: mc_bamboo_blocks::level::CompostAttempt<'_>,
        random: Option<&dyn Fn() -> mc_bamboo_blocks::LegacyRandom>,
    ) -> Option<i32> {
        let view = crate::block_drops::ChunkLevel::new(self.chunks, self.global, self.dimension);
        view.compost_layers(
            attempt,
            || {
                std::borrow::Cow::Owned(
                    random.map_or_else(|| mc_bamboo_blocks::LegacyRandom::new(0), |draw| draw()),
                )
            },
            |_| None,
        )
    }

    /// 给这一批任务建一份记住上一个区块的视图。它在这个栈帧里，`run` 返回就没了。
    /// 从批视图再要批视图也一样，各建各的。
    ///
    /// Build this batch a view that remembers the last chunk. It lives in
    /// this frame and is gone when `run` returns.
    fn with_batch_source(
        &self,
        run: &mut dyn FnMut(&dyn mc_bamboo_blocks::entity::ctx::BlockView),
    ) {
        let batch = SourceView::new(WorldReads {
            world: self.world,
            blocks: ChunkStoreRef::new(self.world.chunks),
        });
        run(&batch);
    }

    fn facts(&self) -> ViewFacts {
        self.facts
    }

    fn dimension(&self) -> &'static mc_bamboo_data::dimension::DimensionFacts {
        self.dimension
    }

    fn block_change_stamp(&self) -> u64 {
        self.block_change_stamp
    }

    fn brightness(&self, layer: LightLayer, pos: BlockPos) -> i32 {
        i32::from(self.chunks.light_value(layer, pos))
    }

    fn protects_creaking(&self, pos: BlockPos, uuid: &[u8; 16]) -> bool {
        use mc_bamboo_blocks::behaviour::misc::creaking_heart_entity::CreakingHeartEntity;
        self.block_entities
            .get::<CreakingHeartEntity>(pos)
            .is_some_and(|heart| heart.protects_creaking(uuid))
    }

    fn has_block_entity(&self, pos: BlockPos) -> bool {
        self.block_entities.contains(pos)
    }

    fn beehive_full(&self, pos: BlockPos) -> bool {
        use mc_bamboo_blocks::behaviour::machines::beehive_entity::BeehiveEntity;
        self.block_entities
            .get::<BeehiveEntity>(pos)
            .is_some_and(BeehiveEntity::is_full)
    }

    fn best_own_or_neighbour_signal(&self, pos: BlockPos) -> i32 {
        self.cube_signals
            .binary_search_by_key(&pos, |&(at, _)| at)
            .map_or(0, |i| self.cube_signals[i].1)
    }

    fn shulker_box_open(&self, pos: BlockPos) -> bool {
        self.open_shulker_boxes.contains(&pos)
    }

    fn moving_piston_shape(&self, pos: BlockPos) -> Option<&[Aabb]> {
        self.moving_piston_shapes.get(&pos).map(Vec::as_slice)
    }

    fn shulker_box_shape(&self, pos: BlockPos) -> Option<Aabb> {
        self.shulker_box_shapes.get(&pos).copied()
    }

    fn entity_team(&self, uuid: &[u8; 16]) -> Option<u32> {
        self.scoreboard.entity_team_index(uuid)
    }

    fn team_collision_rule(&self, index: u32) -> i32 {
        self.scoreboard.team_collision_by_index(index)
    }

    fn team_collisions_restricted(&self) -> bool {
        self.scoreboard.collisions_restricted()
    }

    fn players_can_harm(&self, attacker: Option<u32>, target: Option<u32>) -> bool {
        self.pvp && self.scoreboard.teams_allow_damage(attacker, target)
    }

    fn teams_allow_damage(&self, attacker: Option<u32>, target: Option<u32>) -> bool {
        self.scoreboard.teams_allow_damage(attacker, target)
    }

    fn inhabited_time(&self, chunk: ChunkPos) -> i64 {
        self.chunks.inhabited_time(chunk)
    }

    fn poi_type_at(&self, pos: BlockPos) -> Option<u8> {
        self.poi.get_type(pos)
    }

    fn poi_count_in_range(&self, center: BlockPos, radius: i32, kind: u8, occupancy: u8) -> usize {
        let Some(occupancy) = crate::poi_query::occupancy(occupancy) else {
            return 0;
        };
        self.poi
            .get_count_in_range(|found| found == kind, center, radius, occupancy)
    }

    fn poi_find_closest(
        &self,
        center: BlockPos,
        radius: i32,
        kind: u8,
        occupancy: u8,
        position_filter: &dyn Fn(BlockPos) -> bool,
    ) -> Option<BlockPos> {
        let occupancy = crate::poi_query::occupancy(occupancy)?;
        self.poi.find_closest(
            |found| found == kind,
            position_filter,
            center,
            radius,
            occupancy,
        )
    }

    fn poi_in_range(
        &self,
        center: BlockPos,
        radius: i32,
        type_mask: u32,
        occupancy: u8,
    ) -> Vec<(u8, BlockPos)> {
        let Some(occupancy) = crate::poi_query::occupancy(occupancy) else {
            return Vec::new();
        };
        self.poi
            .get_in_range(
                |found| (type_mask & (1_u32 << found)) != 0,
                center,
                radius,
                occupancy,
            )
            .into_iter()
            .map(|r| (r.kind, r.pos))
            .collect()
    }

    fn poi_sections_to_village(&self, pos: BlockPos) -> i32 {
        self.poi.sections_to_village(SectionPos::of(pos))
    }

    fn poi_is_close_to_village(&self, pos: BlockPos, sections: i32) -> bool {
        self.poi.is_close_to_village(pos, sections)
    }

    fn section_has_collision(&self, section_x: i32, section_y: i32, section_z: i32) -> bool {
        self.chunks
            .section_has_any_collision(ChunkPos::new(section_x, section_z), section_y)
    }

    fn section_is_safe_path_neighbor(
        &self,
        section_x: i32,
        section_y: i32,
        section_z: i32,
    ) -> bool {
        self.chunks
            .section_is_safe_path_neighbor(ChunkPos::new(section_x, section_z), section_y)
    }

    /// 官方 `PoiManager.getInRange(#bee_home, center, radius, ANY)`。并行驱动
    /// 读的是**本刻开始时拷下来的 POI 快照**（`self.poi`），算阶段内 Bee 找巢
    /// 不会看到别的实体这一刻新放 / 挖掉的蜂巢；精确驱动读的是 `RegionLevel`
    /// 的当前 `PoiStore`，两种驱动由同一份快照出发、不分叉。
    ///
    /// Vanilla `PoiManager.getInRange(#bee_home, center, radius, ANY)`. The
    /// parallel driver reads the **POI snapshot taken at the start of the tick**
    /// (`self.poi`), so hive lookups during the compute phase do not see hives
    /// placed or removed by other entities this tick.
    fn beehives_near(&self, center: BlockPos, radius: i32) -> Vec<BlockPos> {
        crate::poi_query::bee_homes_in_range(self.poi, center, radius)
            .into_iter()
            .map(|(_, pos)| pos)
            .collect()
    }

    fn container_open_count(&self, pos: BlockPos) -> i32 {
        self.container_open_counts
            .binary_search_by_key(&pos, |(at, _)| *at)
            .ok()
            .and_then(|index| self.container_open_counts.get(index))
            .map_or(0, |(_, count)| *count)
    }

    fn container_slots(&self, pos: BlockPos) -> Vec<mc_bamboo_protocol::item::ItemStack> {
        self.container_snapshot
            .binary_search_by_key(&pos, |(at, _)| *at)
            .ok()
            .and_then(|index| self.container_snapshot.get(index))
            .map(|(_, slots)| slots.clone())
            .unwrap_or_default()
    }

    fn container_positions_in(
        &self,
        center: BlockPos,
        horizontal: i32,
        vertical: i32,
    ) -> Vec<BlockPos> {
        self.container_snapshot
            .iter()
            .map(|(pos, _)| *pos)
            .filter(|pos| {
                (pos.x - center.x).abs() <= horizontal
                    && (pos.y - center.y).abs() <= vertical
                    && (pos.z - center.z).abs() <= horizontal
            })
            .collect()
    }

    /// 这片格子里有没有漏斗。和精确模式一致地按方块表逐格判定：算阶段里方块不变，
    /// 用不着每刻开头扫一遍全部已加载区块的调色板先记下漏斗在哪。
    ///
    /// Whether any hopper is in this box, checked cell by cell on the block
    /// table like the precise driver. Blocks do not change during the compute
    /// phase, so there is no need to scan every loaded palette for hoppers first.
    fn any_hopper_in(&self, min: BlockPos, max: BlockPos) -> bool {
        (min.y..=max.y).any(|y| {
            (min.z..=max.z).any(|z| {
                (min.x..=max.x).any(|x| {
                    self.block_state(BlockPos::new(x, y, z))
                        .is_a(BlockAncestor::HopperBlock)
                })
            })
        })
    }

    fn chunk_ticks_entities(&self, chunk: ChunkPos) -> bool {
        self.tick_levels.chunk_ticks_entities(chunk)
    }

    fn chunk_has_entity_ticking_status(&self, chunk: ChunkPos) -> bool {
        self.tick_levels.entity_listed(chunk)
    }

    fn player_on_climbable(&self, player: &PlayerView) -> bool {
        self.climbing_players.binary_search(&player.uid).is_ok()
    }

    fn for_each_player(&self, visit: &mut dyn FnMut(&PlayerView)) {
        for player in &self.players {
            visit(player);
        }
    }

    /// 玩家视图按 `PlayerId` 升序建好（[`crate::player::player_views`]），二分查找。
    ///
    /// The views are built in `PlayerId` order, so binary-search them.
    fn player_by_uid(&self, uid: mc_bamboo_blocks::entity::EntityUid) -> Option<PlayerView> {
        self.players
            .binary_search_by_key(&uid, |player| player.uid)
            .ok()
            .map(|index| self.players[index])
    }

    fn player_visibility_equipment(
        &self,
        uid: mc_bamboo_blocks::entity::EntityUid,
    ) -> [Option<&mc_bamboo_protocol::item::ItemStack>; 8] {
        self.player_inventories
            .binary_search_by_key(&uid, |(id, _)| *id)
            .ok()
            .map_or([None; 8], |index| {
                self.player_inventories[index].1.visibility_equipment()
            })
    }

    fn player_sleep(
        &self,
        uid: mc_bamboo_blocks::entity::EntityUid,
    ) -> mc_bamboo_blocks::entity::ctx::PlayerSleep {
        self.player_sleeps
            .binary_search_by_key(&uid, |(id, _)| *id)
            .map_or_else(|_| Default::default(), |index| self.player_sleeps[index].1)
    }

    fn world_border(&self) -> WorldBorder {
        self.world_border.clone()
    }

    /// 算阶段不借方块实体表，但高度图和群系调色板都在这份只读区块表里。
    /// 和精确 `RegionLevel` 的两个方法给同一份答案。
    fn heightmap_y(&self, pos: BlockPos) -> i32 {
        self.chunks
            .heightmap_y(pos)
            .unwrap_or(self.chunks.height().min_y() - 1)
    }

    /// `SNOW_GOLEM_MELTS` 不是全分辨率属性：取这一格所在 quart 的群系。
    ///
    /// `SNOW_GOLEM_MELTS` is not full-resolution: the quart biome of the cell.
    fn snow_golem_melts(&self, pos: BlockPos) -> bool {
        // 维度层（下界为真）或群系把它设成真，见 `Level::snow_golem_melts`。
        // The dimension layer (true in the Nether) or-ed with the biome table.
        self.dimension.attributes.snow_golem_melts
            || mc_bamboo_data::spawning::SNOW_GOLEM_MELTS
                .get(self.biomes.noise_biome_at(pos) as usize)
                .copied()
                .unwrap_or(false)
    }

    fn raid_at(&self, pos: BlockPos) -> Option<mc_bamboo_blocks::entity::raid::RaidView> {
        mc_bamboo_blocks::entity::raid::view_near(&self.raids, pos)
    }

    fn dragon_fight(&self) -> Option<mc_bamboo_blocks::entity::mob::ender_dragon::FightView> {
        self.dragon_fight
    }

    fn heightmap_no_leaves_y(&self, pos: BlockPos) -> i32 {
        self.chunks
            .column_height(
                mc_bamboo_world::chunk::HeightmapKind::MotionBlockingNoLeaves,
                pos.x,
                pos.z,
            )
            .unwrap_or(self.chunks.height().min_y())
    }

    fn precipitation_facts(&self, pos: BlockPos) -> mc_bamboo_blocks::PrecipitationFacts {
        precipitation_facts(self.biomes.biome(pos) as i32, pos, self.facts.sea_level)
    }
}

/// `Biome.getPrecipitationAt(pos, seaLevel)` 和 `Biome.warmEnoughToRain(pos, seaLevel)`：
/// `biome` 是调用方用 `getBiome` 取到的群系，温度按 `pos` 和这一维度的海平面算。
/// 精确驱动的 `RegionLevel` 和算阶段的只读视图共用这一份。
///
/// `Biome.getPrecipitationAt(pos, seaLevel)` and `Biome.warmEnoughToRain(pos, seaLevel)`
/// for the `biome` the caller took with `getBiome`, with the temperature at `pos` and this
/// dimension's sea level. Shared by the precise `RegionLevel` and the read-only view.
pub(crate) fn precipitation_facts(
    biome: i32,
    pos: BlockPos,
    sea_level: i32,
) -> mc_bamboo_blocks::PrecipitationFacts {
    use mc_bamboo_worldgen::biome_temperature as climate;
    let biome = climate::BiomeClimate::of(biome);
    mc_bamboo_blocks::PrecipitationFacts {
        precipitation: match climate::precipitation_at(biome, pos.x, pos.y, pos.z, sea_level) {
            climate::Precipitation::None => mc_bamboo_blocks::Precipitation::None,
            climate::Precipitation::Rain => mc_bamboo_blocks::Precipitation::Rain,
            climate::Precipitation::Snow => mc_bamboo_blocks::Precipitation::Snow,
        },
        warm_enough_to_rain: biome.warm_enough_to_rain(pos.x, pos.y, pos.z, sea_level),
    }
}

/// 给算阶段用的只读视图：几条工作线程共享的那一份。
///
/// The compute-phase view shared by the workers.
pub(crate) type EntityBlockView<'w, 'a> = SourceView<WorldReads<'w, 'a, &'a ChunkStore>>;

/// 构造只读视图时借的字段和 `RegionLevel` 借的字段不相交，所以调用方按字段拆借即可。
/// 这个断言钉住区块表和共享视图是 `Sync` 的：算阶段的线程会共享同一个引用。
/// 批视图不是 `Sync`（[`ChunkStoreRef`] 那边有编译期断言），也不需要是。
///
/// Pins that the chunk store and the shared view are `Sync`: the compute
/// threads share one reference. The batch view is not `Sync` (asserted next
/// to [`ChunkStoreRef`]) and does not need to be.
const _: () = {
    const fn assert_sync<T: Sync>() {}
    assert_sync::<ChunkStore>();
    assert_sync::<EntityBlockView<'static, 'static>>();
};

/// 算阶段开头从方块实体表里拷出的形状。表本身不是 `Sync`，算阶段借不到它。
#[derive(Debug, Default)]
pub(crate) struct BlockEntityShapes {
    pub(crate) open_shulker_boxes: BTreeSet<BlockPos>,
    pub(crate) moving_piston_shapes: BTreeMap<BlockPos, Vec<Aabb>>,
    pub(crate) shulker_box_shapes: BTreeMap<BlockPos, Aabb>,
}

/// 从方块实体表里拷出盖子开着的潜影盒位置，以及移动中活塞、潜影盒的碰撞形状。
/// 只在算阶段开头跑一次。
pub(crate) fn block_entity_shapes(
    chunks: &ChunkStore,
    entities: &mc_bamboo_blocks::BlockEntities,
) -> BlockEntityShapes {
    let mut shapes = BlockEntityShapes::default();
    entities.visit(|pos, entity| {
        if let Some(shulker) = entity.as_any().downcast_ref::<ShulkerBoxEntity>() {
            if !shulker.is_closed() {
                shapes.open_shulker_boxes.insert(pos);
            }
            let state = BlockState(chunks.block(pos).unwrap_or(blocks::VOID_AIR));
            shapes
                .shulker_box_shapes
                .insert(pos, shulker.bounding_box(state));
        }
        if let Some(piston) = entity.as_any().downcast_ref::<PistonMoving>() {
            shapes
                .moving_piston_shapes
                .insert(pos, piston.collision_shape());
        }
    });
    shapes
}

#[cfg(test)]
mod tests {
    use mc_bamboo_blocks::{Level, Precipitation};
    use mc_bamboo_core::{BlockPos, ChunkPos};
    use mc_bamboo_data::registries::biome;

    use super::*;

    /// 借着 `region` 的只读世界：没有玩家、容器和方块实体形状，别的字段照算阶段开头那样填。
    ///
    /// A read-only world over `region` without players, containers or block
    /// entity shapes; the other fields as at the start of the compute phase.
    fn read_only_world(
        region: &crate::region::Region,
        facts: ViewFacts,
        raids: Vec<mc_bamboo_blocks::entity::raid::RaidView>,
    ) -> ReadOnlyWorld<'_> {
        ReadOnlyWorld {
            chunks: &region.chunks,
            global: &region.global,
            biomes: crate::biome_lookup::LevelBiomes::new(&region.chunks, &region.global.world_gen),
            poi: &region.poi,
            tick_levels: &region.tick_levels,
            facts,
            dimension: region.facts,
            block_entities: region.block_entities.lookup(),
            cube_signals: &region.cube_signals,
            open_shulker_boxes: BTreeSet::new(),
            moving_piston_shapes: BTreeMap::new(),
            shulker_box_shapes: BTreeMap::new(),
            container_snapshot: Vec::new(),
            container_open_counts: Vec::new(),
            world_border: region.global.world_border.clone(),
            players: Vec::new(),
            climbing_players: Vec::new(),
            player_sleeps: Vec::new(),
            player_inventories: Vec::new(),
            block_change_stamp: 0,
            scoreboard: &region.global.scoreboard,
            pvp: true,
            raids,
            dragon_fight: None,
        }
    }

    /// 每批任务自己的视图（记住上一个区块）和几条线程共享的视图逐项给同一份答案：一串来回
    /// 穿过区块边界、踩到没加载的区块和世界外的读，方块、流体、碰撞、支撑面、漏斗、亮度
    /// 都一样；事实（游戏时间、海平面、袭击）也是同一份。回调恰好调一次，每次要都是新的一份。
    ///
    /// A batch's own view (remembering the last chunk) answers exactly like
    /// the view shared by the workers over a run of reads that crosses chunk
    /// borders and touches unloaded chunks and out-of-world heights: blocks,
    /// fluids, collisions, sturdy faces, hoppers and brightness all agree, and
    /// so do the facts. The callback runs exactly once, with a fresh view each
    /// time it is asked for.
    #[test]
    fn a_batch_view_answers_like_the_shared_view() {
        use mc_bamboo_blocks::{
            entity::ctx::BlockView, shape::CollisionContext, state::SupportType,
        };
        use mc_bamboo_core::Direction;

        let keys = crate::secure_chat::empty_keys();
        let mut region = crate::region::Region::with_keys(4, 20, false, false, keys);
        // 四个加载着的区块，(1, 1) 和更远的没加载。同一个局部坐标上每个区块放不同的方块，
        // 拿错区块一定读错。
        // Four loaded chunks; (1, 1) and beyond are not. Every chunk gets a
        // different block at the same local cells, so a wrong chunk shows.
        let marks = [
            (ChunkPos::new(0, 0), blocks::STONE),
            (ChunkPos::new(1, 0), blocks::OAK_FENCE),
            (ChunkPos::new(0, 1), blocks::HOPPER),
            (ChunkPos::new(-1, 0), blocks::WATER),
        ];
        for (pos, _) in marks {
            let column = Box::new(crate::region::RegionColumn::from_template());
            if region.deliver_column(pos, column).is_err() {
                panic!("a fresh region accepts deliveries");
            }
        }
        for (pos, state) in marks {
            for (x, y, z) in [(3, -60, 5), (15, -60, 15), (0, -59, 0), (8, 70, 8)] {
                let at = BlockPos::new(pos.x * 16 + x, y, pos.z * 16 + z);
                assert!(region.chunks.set_block(at, state), "{at:?}");
            }
        }
        assert!(region.chunks.is_loaded_mode());

        let facts = ViewFacts {
            game_time: 4242,
            sea_level: -63,
            ..ViewFacts::default()
        };
        let world = read_only_world(&region, facts, Vec::new());
        let shared = EntityBlockView::new(WorldReads::shared(&world));

        // 来回穿过 x = 0 / 16、z = 0 / 16 的区块边界，夹着世界外的高度和没加载的 (1, 1)。
        // Back and forth across the borders at x = 0 / 16 and z = 0 / 16, with
        // out-of-world heights and the unloaded (1, 1) in between.
        let mut path = Vec::new();
        for step in -20..40 {
            for y in [-61, -60, -59, 70, -65, 320] {
                path.push(BlockPos::new(step, y, 5));
                path.push(BlockPos::new(3, y, step));
                path.push(BlockPos::new(15 - step, y, 15));
                path.push(BlockPos::new(16 + (step & 1), y, 16 + step));
            }
        }
        let context = CollisionContext::Empty;
        let answers = |view: &dyn BlockView| {
            let mut cells = Vec::with_capacity(path.len());
            for &pos in &path {
                cells.push((
                    view.block_state(pos),
                    view.fluid_state(pos),
                    view.is_face_sturdy(pos, Direction::Up, SupportType::Full),
                    view.brightness(LightLayer::Sky, pos),
                ));
            }
            let boxes: Vec<_> = [(14.5, 15.5), (-1.5, 0.5), (15.5, 17.5), (2.5, 3.5)]
                .into_iter()
                .flat_map(|(min, max)| {
                    [
                        Aabb::new(min, -61.5, 4.5, max + 1.0, -58.5, 6.5),
                        Aabb::new(2.5, -61.5, min, 4.5, -58.5, max + 1.0),
                    ]
                })
                .map(|area| view.block_collisions(area, context))
                .collect();
            let hoppers: Vec<_> = [(0, 16), (16, 0), (-16, 0), (16, 16), (0, 0)]
                .into_iter()
                .map(|(x, z)| {
                    view.any_hopper_in(
                        BlockPos::new(x - 2, -61, z - 2),
                        BlockPos::new(x + 17, -59, z + 17),
                    )
                })
                .collect();
            (
                cells,
                boxes,
                hoppers,
                view.game_time(),
                view.sea_level(),
                view.raid_at(BlockPos::new(3, -60, 5)),
            )
        };
        let expected = answers(&shared);
        // 确实读到了四种方块、没加载的区块（虚空空气）和漏斗。
        // The four marks, the unloaded chunk (void air) and a hopper really show up.
        for (_, state) in marks {
            assert!(expected.0.iter().any(|cell| cell.0 == BlockState(state)));
        }
        assert!(
            expected
                .0
                .iter()
                .any(|cell| cell.0 == BlockState(blocks::VOID_AIR))
        );
        assert_eq!(expected.2, [true, false, true, true, true]);
        assert!(expected.1.iter().any(|found| !found.is_empty()));
        assert_eq!((expected.3, expected.4), (4242, -63));

        for _ in 0..2 {
            let mut calls = 0;
            shared.with_batch_view(&mut |batch| {
                calls += 1;
                assert!(
                    !std::ptr::addr_eq(std::ptr::from_ref(batch), std::ptr::from_ref(&shared)),
                    "批视图是另外建的一份"
                );
                assert_eq!(answers(batch), expected);
                // 同一份视图上再读一遍（这回每个区块都被记过又换掉过）仍然一样。
                // Reading again on the same view, after every chunk has been
                // remembered and replaced, still agrees.
                assert_eq!(answers(batch), expected);
                // 从批视图再要一份也行，各建各的。
                // A batch view can be asked for another one; each is its own.
                let mut nested = 0;
                batch.with_batch_view(&mut |inner| {
                    nested += 1;
                    assert_eq!(answers(inner), expected);
                });
                assert_eq!(nested, 1);
            });
            assert_eq!(calls, 1);
        }
    }

    /// 算阶段的只读视图和精确驱动的 `RegionLevel` 读同一份群系：降水条件和雪傀儡融化
    /// 逐格一致，并且确实读到了沙漠（热、不降水）和雪原（下雪）。
    ///
    /// The compute-phase view and the precise `RegionLevel` read the same biomes:
    /// precipitation facts and snow golem melting agree cell by cell, and the desert
    /// (hot, dry) and snowy plains (snow) really show up.
    #[test]
    fn the_read_only_view_answers_biomes_like_the_region_level() {
        let keys = crate::secure_chat::empty_keys();
        let mut region = crate::region::Region::with_keys(4, 20, false, false, keys);
        for (pos, id) in [
            (ChunkPos::new(0, 0), biome::DESERT),
            (ChunkPos::new(1, 0), biome::SNOWY_PLAINS),
        ] {
            let column = Box::new(crate::region::RegionColumn::from_template());
            if region.deliver_column(pos, column).is_err() {
                panic!("a fresh region accepts deliveries");
            }
            region.chunks.resolve_biomes(pos, |_, _| id as u32);
        }
        let sea_level = crate::natural_spawn::sea_level_of(&region.global);
        let cells: Vec<BlockPos> = [-64, -61, 0, 120, 319]
            .into_iter()
            .flat_map(|y| (-1..33).flat_map(move |x| (-1..17).map(move |z| BlockPos::new(x, y, z))))
            .collect();
        let view: Vec<_> = {
            let world = read_only_world(
                &region,
                ViewFacts {
                    sea_level,
                    ..ViewFacts::default()
                },
                Vec::new(),
            );
            let world = WorldReads::shared(&world);
            cells
                .iter()
                .map(|&pos| (world.precipitation_facts(pos), world.snow_golem_melts(pos)))
                .collect()
        };
        let (level, _) = region.block_level();
        let precise: Vec<_> = cells
            .iter()
            .map(|&pos| (level.precipitation_facts(pos), level.snow_golem_melts(pos)))
            .collect();
        assert_eq!(view, precise);
        assert!(
            view.iter()
                .any(|(facts, melts)| *melts && facts.precipitation == Precipitation::None)
        );
        assert!(
            view.iter()
                .any(|(facts, _)| facts.precipitation == Precipitation::Snow)
        );
    }

    /// 并行驱动的只读视图和精确驱动的 `RegionLevel` 给同一份 `getRaidAt`：附近有袭击时
    /// 都是同一场、同样的队长，远处都没有。以前只读视图恒为「没有袭击」。
    ///
    /// The parallel driver's read-only view and the precise `RegionLevel` give the same
    /// `getRaidAt`: the same raid and leaders nearby, none far away. The read-only view
    /// used to say "no raid" everywhere.
    #[test]
    fn the_read_only_view_answers_raids_like_the_region_level() {
        use mc_bamboo_blocks::{Level, entity::raid::Raid};

        let keys = crate::secure_chat::empty_keys();
        let mut region = crate::region::Region::with_keys(4, 20, false, false, keys);
        let center = BlockPos::new(8, -60, 8);
        let mut raid = Raid::new(center, 3);
        raid.leaders.insert(0, 12_345);
        region.raids.raids.insert(9, raid);
        let cells: Vec<BlockPos> = (-120..=140)
            .step_by(20)
            .map(|x| BlockPos::new(x, -60, 8))
            .collect();
        let view: Vec<_> = {
            let raids = region.raids.views(|uid| {
                region
                    .entities
                    .public_at(uid)
                    .is_some_and(|public| !public.removed)
            });
            let world = read_only_world(&region, ViewFacts::default(), raids);
            let view = SourceView::new(WorldReads::shared(&world));
            cells
                .iter()
                .map(|&pos| mc_bamboo_blocks::entity::ctx::BlockView::raid_at(&view, pos))
                .collect()
        };
        let (level, _) = region.block_level();
        let precise: Vec<_> = cells.iter().map(|&pos| level.raid_at(pos)).collect();
        assert_eq!(view, precise);
        assert!(
            view.iter()
                .any(|raid| raid.is_some_and(|raid| raid.id == 9))
        );
        assert!(view.iter().any(Option::is_none));
        // 队长实体不在世界里，不进 `leaders`。
        // The leader entity is not in the world, so it stays out of `leaders`.
        assert!(view.iter().flatten().all(|raid| raid.leader_count == 0));
    }
}
