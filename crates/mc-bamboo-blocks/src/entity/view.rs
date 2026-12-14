//! 只读方块视图的公共实现：算阶段只需要「读一格方块」这一个能力。
//!
//! 精确模式的 [`World`](crate::World) 和游戏层的只读区块视图共用这套形状、射线、
//! 流体查询，保证两种世界实现在算阶段读到同样的结果。除了方块状态，视图还要带
//! 高度范围和游戏规则这些不写在区块表里的只读事实。

use mc_bamboo_core::{BlockPos, ChunkPos, Direction, LightLayer, Vec3};
use mc_bamboo_data::{BlockAncestor, blocks, tags::block_tags};

use crate::{
    Aabb, BlockGameRules, BlockHit, BlockWeather, Precipitation, PrecipitationFacts, WorldBorder,
    shape::{self, CollisionContext},
    state::{BlockState, FluidState, SupportType},
    world::{
        CollisionBlocks, collect_block_collisions_with_sections, traverse_blocks,
        visit_block_collisions_with_sections,
    },
};

use super::ctx::{BlockView, PlayerView};

/// 算阶段要用的只读事实。所有字段按值传入，视图不借用世界。
#[derive(Debug, Clone, Copy)]
pub struct ViewFacts {
    /// 记录实体相交。 / Record inside checks.
    pub debug_intersections: bool,
    /// 记录寻路现场。 / Capture path search data.
    pub debug_paths: bool,
    pub min_y: i32,
    pub max_y: i32,
    pub rules: BlockGameRules,
    /// 天空光和方块光的常量值。有逐格光照的视图覆盖 [`BlockSource::brightness`]。
    pub sky_brightness: i32,
    pub block_brightness: i32,
    /// `getDifficulty().getId()`、`getSkyDarken()` 和 `getGameTime()` 的快照。
    /// 精确模式的 `World` 从 `Level` 读同一份答案。
    pub difficulty: i32,
    pub sky_darken: i32,
    pub game_time: i64,
    /// `Level.isRaining()` / `isThundering()` 的天气快照，和 `Level::block_weather()`
    /// 是同一份值；算阶段不借用世界，按值拷进来。
    pub weather: BlockWeather,
    /// `EnvironmentAttributes.MONSTERS_BURN`：主世界按 `day` 时间线求值，
    /// 发布方用 [`crate::sky::monsters_burn`] 从同一个时钟算好。
    pub monsters_burn: bool,
    /// `EnvironmentAttributes.VILLAGER_ACTIVITY` / `BABY_VILLAGER_ACTIVITY`：
    /// 主控按主世界时钟和 `villager_schedule.json` 关键帧发布给各岛，和 `sky_darken` 走同一条路径。
    ///
    /// `EnvironmentAttributes.VILLAGER_ACTIVITY` / `BABY_VILLAGER_ACTIVITY`: published
    /// by the master from the overworld clock and `villager_schedule.json`, on the same
    /// path as `sky_darken`.
    pub villager_activity: crate::entity::mob::brain::Activity,
    pub baby_villager_activity: crate::entity::mob::brain::Activity,
    /// 主世界时钟的整数刻（`getOverworldClockTime()`），区域难度和月相读它。
    pub clock_ticks: i64,
    /// 当前维度的时间线快照。 / Timeline snapshot for the current dimension.
    pub timelines: crate::sky::Timelines,
    /// `getSeaLevel()`：噪声主世界 63，超平坦 -63。
    ///
    /// `getSeaLevel()`: 63 for the noise overworld, -63 for superflat.
    pub sea_level: i32,
}

impl Default for ViewFacts {
    fn default() -> Self {
        Self {
            debug_paths: false,
            debug_intersections: false,
            min_y: -64,
            max_y: 319,
            rules: BlockGameRules::vanilla(),
            sky_brightness: 15,
            block_brightness: 0,
            difficulty: 2,
            sky_darken: 0,
            game_time: 0,
            weather: BlockWeather::CLEAR,
            monsters_burn: true,
            villager_activity: crate::sky::villager_activity(0),
            baby_villager_activity: crate::sky::baby_villager_activity(0),
            clock_ticks: 0,
            timelines: crate::sky::Timelines::of(&mc_bamboo_data::dimension::OVERWORLD),
            sea_level: 63,
        }
    }
}

/// 一个只需要 `block_state` 的只读视图。形状、射线、流体、边界都从这里推出。
///
/// 这里不要求 `Sync`：算阶段几条线程共享的那一份由并行驱动的参数类型
/// （`&(dyn BlockView + Sync)`）要求，实现者的字段都是 `Sync` 时 [`SourceView`] 自动满足；
/// 每批任务自己的视图（[`BlockSource::with_batch_source`]）带着内部可变的缓存，不是 `Sync`。
///
/// `Sync` is not required here: the view shared by the compute threads gets
/// that bound from the parallel driver's parameter type, while a per-batch
/// view ([`BlockSource::with_batch_source`]) carries an interior-mutable
/// cache and is not `Sync`.
pub trait BlockSource {
    /// 玩家脚下的攀爬状态。 / Climbing at the player's feet.
    fn player_on_climbable(&self, player: &PlayerView) -> bool {
        super::mob::living::player_climbing(player, |pos| self.block_state(pos))
    }

    /// 只读视图按需取并行随机源，没覆盖时不推进取数序号。
    /// Draw the parallel seed lazily so the built-in path keeps its random serial.
    fn compost_layers(
        &self,
        _attempt: crate::level::CompostAttempt<'_>,
        _random: Option<&dyn Fn() -> crate::LegacyRandom>,
    ) -> Option<i32> {
        None
    }

    fn block_state(&self, pos: BlockPos) -> BlockState;
    /// [`BlockView::with_batch_view`] 的实现：要给每批任务一份自己的读视图的来源，在自己的
    /// 栈上建好、套上 [`SourceView`]，拿它调 `run` 恰好一次。缺省不调，驱动用共享的这一份。
    ///
    /// The implementation of [`BlockView::with_batch_view`]: a source that
    /// wants a view per batch builds it on its own stack, wraps it in a
    /// [`SourceView`] and calls `run` with it exactly once. The default does
    /// not call `run`, and the driver uses the shared view.
    fn with_batch_source(&self, _run: &mut dyn FnMut(&dyn BlockView)) {}
    fn facts(&self) -> ViewFacts;
    /// 查询视图是否提供该区块，默认视图覆盖全域。
    /// Whether this source supplies the chunk. Views cover all chunks by default.
    fn chunk_loaded(&self, _chunk: ChunkPos) -> bool {
        true
    }
    /// 岛级的方块变更版本戳，默认 0（缓存不命中）。
    ///
    /// Island-level block-change stamp; 0 by default (the cache never hits).
    fn block_change_stamp(&self) -> u64 {
        0
    }

    /// 所在维度的事实表，同 `Level::dimension`。没有维度的视图按主世界。
    ///
    /// The dimension's fact table, as `Level::dimension`. Views without one use
    /// the overworld.
    fn dimension(&self) -> &'static mc_bamboo_data::dimension::DimensionFacts {
        &mc_bamboo_data::dimension::OVERWORLD
    }

    /// `EnvironmentAttributes.SNOW_GOLEM_MELTS`：按这一格的群系回答。
    /// 没有群系表的视图按主世界缺省（假）。
    ///
    /// `EnvironmentAttributes.SNOW_GOLEM_MELTS`, resolved for this cell's biome.
    /// Views without a biome palette use the overworld default (false).
    fn snow_golem_melts(&self, _pos: BlockPos) -> bool {
        false
    }

    /// 亮度：默认用 [`ViewFacts`] 里的常量。区块表有逐格光照时覆盖它。
    fn brightness(&self, layer: LightLayer, _pos: BlockPos) -> i32 {
        match layer {
            LightLayer::Sky => self.facts().sky_brightness,
            LightLayer::Block => self.facts().block_brightness,
        }
    }

    /// 这一格是否还有方块实体。 / Whether the cell still has a block entity.
    fn has_block_entity(&self, _pos: BlockPos) -> bool {
        false
    }

    /// 蜂巢是否已满。 / Whether the hive is full.
    fn beehive_full(&self, _pos: BlockPos) -> bool {
        false
    }

    /// 硫磺方块怪移动前脚下的信号。 / Signal at a sulfur cube's position before movement.
    fn best_own_or_neighbour_signal(&self, _pos: BlockPos) -> i32 {
        0
    }

    /// `Level.getBlockEntity(...) instanceof ShulkerBoxEntity` 的盖子状态。
    /// 默认没有方块实体；带方块实体表的视图要覆盖它，`isFaceSturdy` 才准。
    fn shulker_box_open(&self, _pos: BlockPos) -> bool {
        false
    }

    /// `Level.getBlockEntity(...) instanceof PistonMovingBlockEntity` 时的碰撞形状，
    /// 也就是官方 `MovingPistonBlock.getCollisionShape` 的结果。
    ///
    /// `None` 表示这一格没有这样的方块实体：官方这时给的是 `Shapes.empty()`。
    /// 算阶段借不到不是 `Sync` 的方块实体表，带这份表的视图在开头按位置拷出形状。
    /// `moving_piston` 标了 `dynamicShape`，`isFaceSturdy` 每次都要读这份形状，
    /// 不能用状态表里那份恒为空的形状。
    fn moving_piston_shape(&self, _pos: BlockPos) -> Option<&[Aabb]> {
        None
    }

    /// `ShulkerBoxBlockEntity.getBoundingBox(state)`，算阶段开始时就按位置拷出来的形状。
    fn shulker_box_shape(&self, _pos: BlockPos) -> Option<Aabb> {
        None
    }

    /// 区块的 `InhabitedTime`。没有区块表的视图给 0。
    fn inhabited_time(&self, _chunk: ChunkPos) -> i64 {
        0
    }

    /// POI 只读事实，和 [`crate::Level`] / [`BlockView`](super::ctx::BlockView)
    /// 上的同名方法给同一份答案。默认没有 POI 数据。
    fn poi_type_at(&self, _pos: BlockPos) -> Option<u8> {
        None
    }

    fn poi_count_in_range(
        &self,
        _center: BlockPos,
        _radius: i32,
        _kind: u8,
        _occupancy: u8,
    ) -> usize {
        0
    }

    fn poi_find_closest(
        &self,
        _center: BlockPos,
        _radius: i32,
        _kind: u8,
        _occupancy: u8,
        _position_filter: &dyn Fn(BlockPos) -> bool,
    ) -> Option<BlockPos> {
        None
    }

    fn poi_in_range(
        &self,
        _center: BlockPos,
        _radius: i32,
        _type_mask: u32,
        _occupancy: u8,
    ) -> Vec<(u8, BlockPos)> {
        Vec::new()
    }

    fn poi_sections_to_village(&self, _pos: BlockPos) -> i32 {
        7
    }

    fn poi_is_close_to_village(&self, _pos: BlockPos, _sections: i32) -> bool {
        false
    }

    /// 这一整段 16³ 里有没有可能产生碰撞形状的方块状态。默认按有算，
    /// 带区块表的视图覆盖它，让全空气段一次跳过。
    ///
    /// Whether a whole 16³ section has any state that can produce a collision
    /// shape. Defaults to yes; views with a chunk store override it to skip
    /// all-air sections in one query.
    fn section_has_collision(&self, _section_x: i32, _section_y: i32, _section_z: i32) -> bool {
        true
    }

    /// 这一整段 16³ 里没有寻路的危险邻居方块（`checkNeighbourBlocks` 会因它改类型的
    /// 方块）。一格 3×3×3 邻域覆盖到的段都安全时，寻路不用逐格扫那 24 个邻居。
    /// 默认按「不安全」回答，带区块表的视图覆盖它。
    ///
    /// Whether a whole 16³ section holds no dangerous pathfinding neighbour (a block
    /// that makes `checkNeighbourBlocks` change the type). When every section covering a
    /// cell's 3×3×3 neighbourhood is safe, pathfinding skips the 24-neighbour scan.
    /// Defaults to false; views with a chunk store override it.
    fn section_is_safe_path_neighbor(
        &self,
        _section_x: i32,
        _section_y: i32,
        _section_z: i32,
    ) -> bool {
        false
    }

    /// 心记录的嘎枝 UUID。读档首刻可能还没解析出实体引用。
    ///
    /// The heart's saved UUID, including the first tick before its reference resolves.
    fn creaking_protector(&self, _pos: BlockPos) -> Option<[i32; 4]> {
        None
    }

    /// 官方 `PoiManager.getInRange(#bee_home, ...)` 的全部位置，供
    /// `BeeLocateHiveGoal` 用；有 POI 表的视图覆盖它，没有 POI 数据的默认返回空。
    fn beehives_near(&self, _center: BlockPos, _radius: i32) -> Vec<BlockPos> {
        Vec::new()
    }

    /// `TransportItemsBetweenContainers` 的只读容器查询：本刻开始时的快照，
    /// 见 [`super::ctx::BlockView::container_slots`]。没有容器快照的视图返回空表。
    fn container_slots(&self, _pos: BlockPos) -> Vec<mc_bamboo_protocol::item::ItemStack> {
        Vec::new()
    }

    /// 本刻开始快照里的容器位置，见 [`super::ctx::BlockView::container_positions_in`]。
    fn container_positions_in(
        &self,
        _center: BlockPos,
        _horizontal: i32,
        _vertical: i32,
    ) -> Vec<BlockPos> {
        Vec::new()
    }

    /// 本刻开始快照里的箱子开盖人数，见 [`super::ctx::BlockView::container_open_count`]。
    fn container_open_count(&self, _pos: BlockPos) -> i32 {
        0
    }

    /// 这个区块里的实体现在 tick 不 tick。默认都 tick。
    ///
    /// 和 [`crate::Level::chunk_ticks_entities`] 必须给出同样的答案：精确驱动的
    /// `World` 转发到 `Level`，并行驱动的 `SourceView` 转发到这里，游戏层以后把
    /// 同一份判断拷进只读视图。
    fn chunk_ticks_entities(&self, _chunk: ChunkPos) -> bool {
        true
    }

    /// 见 [`crate::Level::chunk_has_entity_ticking_status`]，两者必须给出同样的答案。
    ///
    /// See [`crate::Level::chunk_has_entity_ticking_status`]; both must agree.
    fn chunk_has_entity_ticking_status(&self, chunk: ChunkPos) -> bool {
        self.chunk_ticks_entities(chunk)
    }

    /// 本岛的玩家，按官方 `ServerLevel.players()` 的顺序。默认没有玩家；
    /// 游戏层的只读视图覆盖它，让两种驱动看到同一份名单。
    ///
    /// This island's players, in `ServerLevel.players()` order. Empty by
    /// default; the game layer's read-only view overrides it so both drives
    /// see the same list.
    fn for_each_player(&self, _visit: &mut dyn FnMut(&super::ctx::PlayerView)) {}

    /// 按 uid 找 [`Self::for_each_player`] 名单里的一名玩家。缺省逐个比。
    ///
    /// One player of the [`Self::for_each_player`] list by uid; the default
    /// compares one by one.
    fn player_by_uid(&self, uid: super::EntityUid) -> Option<super::ctx::PlayerView> {
        let mut found = None;
        self.for_each_player(&mut |player| {
            if player.uid == uid {
                found = Some(*player);
            }
        });
        found
    }

    /// 按枚举顺序借用玩家装备。 / Borrow player equipment in slot ordinal order.
    fn player_visibility_equipment(
        &self,
        _uid: super::EntityUid,
    ) -> [Option<&mc_bamboo_protocol::item::ItemStack>; 8] {
        [None; 8]
    }

    /// 见 [`super::ctx::BlockView::player_sleep`]。默认醒着。
    ///
    /// See [`super::ctx::BlockView::player_sleep`]. Awake by default.
    fn player_sleep(&self, _uid: super::EntityUid) -> super::ctx::PlayerSleep {
        super::ctx::PlayerSleep::default()
    }

    /// 一个实体（按 UUID 找它的计分板名字）所在的队伍，和
    /// [`PlayerView::team`](super::ctx::PlayerView::team) 用同一套下标。默认谁都不在队伍里。
    ///
    /// The team of an entity looked up by UUID, indexed like `PlayerView::team`.
    fn entity_team(&self, _uuid: &[u8; 16]) -> Option<u32> {
        None
    }

    /// 见 [`Level::team_collision_rule`](crate::Level::team_collision_rule)。
    ///
    /// See [`Level::team_collision_rule`](crate::Level::team_collision_rule).
    fn team_collision_rule(&self, _index: u32) -> i32 {
        0
    }

    /// 见 [`Level::team_collisions_restricted`](crate::Level::team_collisions_restricted)。
    ///
    /// See [`Level::team_collisions_restricted`](crate::Level::team_collisions_restricted).
    fn team_collisions_restricted(&self) -> bool {
        false
    }

    /// 见 [`Level::players_can_harm`](crate::Level::players_can_harm)。
    ///
    /// See [`Level::players_can_harm`](crate::Level::players_can_harm).
    fn players_can_harm(&self, _attacker: Option<u32>, _target: Option<u32>) -> bool {
        true
    }

    /// 见 [`Level::teams_allow_damage`](crate::Level::teams_allow_damage)。
    ///
    /// See [`Level::teams_allow_damage`](crate::Level::teams_allow_damage).
    fn teams_allow_damage(&self, _attacker: Option<u32>, _target: Option<u32>) -> bool {
        true
    }

    /// 这片格子里有没有漏斗。默认按格读方块表；游戏层用预先拷出的位置集合覆盖它。
    /// 判定和 `World` 完全一致，所以两种视图、两种驱动发出的命令完全相同。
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

    /// `Level.getWorldBorder()`。算阶段的只读视图默认给官方默认边界；游戏层覆盖它，
    /// 让三种实体在 shrink 过的边界里也被挡住。
    ///
    /// `Level.getWorldBorder()`. The compute-phase read-only view defaults to the
    /// vanilla default border; the game layer overrides it so the three entity
    /// kinds also collide with a shrunken border.
    fn world_border(&self) -> WorldBorder {
        WorldBorder::default()
    }

    /// `getHeightmapPos(MOTION_BLOCKING, pos).getY()`：这一列挡运动的最高方块上面一格。
    /// 和 [`crate::Level::heightmap_y`] 的默认实现一致；有真实高度图的视图覆盖它。
    ///
    /// `getHeightmapPos(MOTION_BLOCKING, pos)`: the cell above the highest
    /// motion-blocking block. Views with a real heightmap override this.
    fn heightmap_y(&self, pos: BlockPos) -> i32 {
        let facts = self.facts();
        for y in (facts.min_y..=facts.max_y).rev() {
            let state = self.block_state(BlockPos::new(pos.x, y, pos.z));
            if state.is_tagged(block_tags::BLOCKS_MOTION_IN_HEIGHTMAP) || !state.fluid().is_empty()
            {
                return y + 1;
            }
        }
        facts.min_y - 1
    }

    /// `ServerLevel.getRaidAt(pos)` 的只读快照。默认没有袭击；游戏层的只读视图用算阶段
    /// 开头拷出的袭击快照覆盖它，见 [`crate::entity::raid::view_near`]。
    ///
    /// The read-only snapshot of `ServerLevel.getRaidAt(pos)`. No raid by default; the
    /// game layer's read-only view overrides it with the raids copied at the start of the
    /// compute phase, see [`crate::entity::raid::view_near`].
    fn raid_at(&self, _pos: BlockPos) -> Option<crate::entity::raid::RaidView> {
        None
    }

    /// 这个世界能不能跑 `findNearestMapStructure`（生成结构）。默认不能。
    ///
    /// Whether this level can run `findNearestMapStructure` (it generates structures). No by
    /// default.
    fn locates_structures(&self) -> bool {
        false
    }

    /// 末地龙战的快照。缺省没有；游戏层的只读视图用算阶段开头拷出的那份覆盖它。
    ///
    /// The dragon fight snapshot; none by default.
    fn dragon_fight(&self) -> Option<crate::entity::mob::ender_dragon::FightView> {
        None
    }

    /// `MOTION_BLOCKING_NO_LEAVES` 高度。缺省同 [`Self::heightmap_y`]。
    fn heightmap_no_leaves_y(&self, pos: BlockPos) -> i32 {
        self.heightmap_y(pos)
    }

    /// 这一格的群系降水条件。默认平原（暖、降雨），和 [`crate::Level`] 的默认一致。
    /// 游戏层的只读视图按区块调色板和群系温度覆盖它。
    ///
    /// Biome precipitation facts at this cell. Plains by default, like [`crate::Level`];
    /// the game layer overrides it with the chunk palette and biome temperature.
    fn precipitation_facts(&self, _pos: BlockPos) -> PrecipitationFacts {
        PrecipitationFacts::PLAINS
    }
}

/// 给任意 [`BlockSource`] 套上 [`BlockView`]。精确模式、并行模式、游戏层的
/// 只读视图共用这一份查询实现。
pub struct SourceView<T: BlockSource>(pub T);

impl<T: BlockSource> SourceView<T> {
    pub const fn new(source: T) -> Self {
        Self(source)
    }

    fn block_collisions_inner(
        &self,
        box_: Aabb,
        context: CollisionContext,
    ) -> Vec<(BlockPos, Vec<Aabb>)> {
        collect_block_collisions_with_sections(
            box_,
            context,
            CollisionBlocks {
                block_at: |pos| self.0.block_state(pos),
                piston_at: |pos| {
                    self.0
                        .block_state(pos)
                        .is(blocks::MOVING_PISTON)
                        .then(|| self.moving_piston_shape(pos))
                        .flatten()
                },
                shulker_at: |pos| self.0.shulker_box_shape(pos),
            },
            |x, y, z| self.0.section_has_collision(x, y, z),
        )
    }

    fn clip_collider_impl(
        &self,
        from: Vec3,
        to: Vec3,
        context: CollisionContext,
        fluid: ClipFluid,
    ) -> Option<BlockHit> {
        traverse_blocks(from, to, |pos| {
            let state = self.block_state(pos);
            let piston = state
                .is(blocks::MOVING_PISTON)
                .then(|| self.moving_piston_shape(pos))
                .flatten();
            let collider = shape::block_collision_boxes(
                state,
                pos,
                context,
                piston.as_deref(),
                self.0.shulker_box_shape(pos),
            );
            let block_hit = clip_with_interaction_override(&collider, state, from, to, pos);
            let fluid_hit = match fluid {
                ClipFluid::SourceOnly => clip_source(state.fluid(), pos, from, to),
                ClipFluid::None => None,
            };
            let distance = |hit: &Option<BlockHit>| {
                hit.map_or(f64::MAX, |hit| from.distance_to_sqr(hit.location))
            };
            if distance(&block_hit) <= distance(&fluid_hit) {
                block_hit
            } else {
                fluid_hit
            }
        })
    }
}

impl<T: BlockSource> BlockView for SourceView<T> {
    fn debug_intersections(&self) -> bool {
        self.0.facts().debug_intersections
    }

    fn debug_paths(&self) -> bool {
        self.0.facts().debug_paths
    }

    fn player_on_climbable(&self, player: &PlayerView) -> bool {
        self.0.player_on_climbable(player)
    }

    fn block_state(&self, pos: BlockPos) -> BlockState {
        self.0.block_state(pos)
    }

    fn with_block_reader(&self, run: &mut dyn FnMut(crate::level::BlockReader<'_>)) {
        run(&|pos| self.0.block_state(pos));
    }

    fn compost_layers(
        &self,
        attempt: crate::level::CompostAttempt<'_>,
        random: Option<&dyn Fn() -> crate::LegacyRandom>,
    ) -> Option<i32> {
        self.0.compost_layers(attempt, random)
    }

    fn with_batch_view(&self, run: &mut dyn FnMut(&dyn BlockView)) {
        self.0.with_batch_source(run);
    }

    /// 按自己的具体类型套上并行驱动的每实体那一层：实体读方块经那一层直接静态调到这里。
    ///
    /// Wraps this concrete type in the parallel driver's per-entity layer, so
    /// an entity's block reads reach this view through static calls.
    fn with_parallel_entity_view(
        &self,
        uid: super::EntityUid,
        run: &mut dyn FnMut(&dyn BlockView),
    ) {
        run(&super::parallel::ParallelBlockView::new(self, uid));
    }

    fn block_change_stamp(&self) -> u64 {
        self.0.block_change_stamp()
    }

    fn section_is_safe_path_neighbor(
        &self,
        section_x: i32,
        section_y: i32,
        section_z: i32,
    ) -> bool {
        self.0
            .section_is_safe_path_neighbor(section_x, section_y, section_z)
    }

    fn moving_piston_shape(&self, pos: BlockPos) -> Option<Vec<Aabb>> {
        self.0.moving_piston_shape(pos).map(<[Aabb]>::to_vec)
    }

    fn shulker_box_shape(&self, pos: BlockPos) -> Option<Aabb> {
        self.0.shulker_box_shape(pos)
    }

    fn fluid_state(&self, pos: BlockPos) -> FluidState {
        self.block_state(pos).fluid()
    }

    fn block_collisions(
        &self,
        box_: Aabb,
        context: CollisionContext,
    ) -> Vec<(BlockPos, Vec<Aabb>)> {
        self.block_collisions_inner(box_, context)
    }

    /// 和 [`Self::block_collisions`] 同一套扫描（跳过没有碰撞的整段、只在移动活塞格取活塞形状），
    /// 只是不建列表。
    ///
    /// The same scan as [`Self::block_collisions`] (whole sections without
    /// collision skipped, piston shapes only on moving piston cells), without
    /// building a list.
    fn append_block_colliders(&self, bounds: Aabb, context: CollisionContext, out: &mut Vec<Aabb>) {
        visit_block_collisions_with_sections(
            bounds,
            context,
            CollisionBlocks {
                block_at: |pos| self.0.block_state(pos),
                piston_at: |pos| {
                    self.0
                        .block_state(pos)
                        .is(blocks::MOVING_PISTON)
                        .then(|| self.moving_piston_shape(pos))
                        .flatten()
                },
                shulker_at: |pos| self.0.shulker_box_shape(pos),
            },
            |x, y, z| self.0.section_has_collision(x, y, z),
            |_, shapes| out.extend_from_slice(shapes),
        );
    }

    fn find_supporting_block(
        &self,
        position: Vec3,
        box_: Aabb,
        context: CollisionContext,
    ) -> Option<BlockPos> {
        let mut main = None;
        let mut main_distance = f64::MAX;
        for (pos, _) in self.block_collisions_inner(box_, context) {
            let center = Vec3::new(
                f64::from(pos.x) + 0.5,
                f64::from(pos.y) + 0.5,
                f64::from(pos.z) + 0.5,
            );
            let distance = position.distance_to_sqr(center);
            let larger = main.is_none_or(|main: BlockPos| {
                (main.y, main.z, main.x).cmp(&(pos.y, pos.z, pos.x)).is_lt()
            });
            if distance < main_distance || distance == main_distance && larger {
                main = Some(pos);
                main_distance = distance;
            }
        }
        main
    }

    fn clip_fall_damage_resetting(&self, from: Vec3, to: Vec3) -> bool {
        const FULL: [Aabb; 1] = [Aabb::new(0.0, 0.0, 0.0, 1.0, 1.0, 1.0)];
        traverse_blocks(from, to, |pos| {
            let state = self.block_state(pos);
            let block_hit =
                if state.is_tagged(mc_bamboo_data::tags::block_tags::FALL_DAMAGE_RESETTING) {
                    shape::clip(&FULL, from, to, pos)
                } else {
                    None
                };
            let fluid = state.fluid();
            let fluid_hit = if fluid.is_water() && !fluid.is_empty() {
                let bounds = Aabb::new(0.0, 0.0, 0.0, 1.0, f64::from(fluid.own_height()), 1.0);
                shape::clip(&[bounds], from, to, pos)
            } else {
                None
            };
            let distance = |hit: Option<BlockHit>| {
                hit.map_or(f64::MAX, |hit| from.distance_to_sqr(hit.location))
            };
            if distance(block_hit) <= distance(fluid_hit) {
                block_hit.map(|_| ())
            } else {
                fluid_hit.map(|_| ())
            }
        })
        .is_some()
    }

    fn clip_collider_source_water(
        &self,
        from: Vec3,
        to: Vec3,
        context: CollisionContext,
    ) -> Option<BlockHit> {
        self.clip_collider_impl(from, to, context, ClipFluid::SourceOnly)
    }

    fn clip_collider(&self, from: Vec3, to: Vec3, context: CollisionContext) -> Option<BlockHit> {
        self.clip_collider_impl(from, to, context, ClipFluid::None)
    }

    fn is_face_sturdy(&self, pos: BlockPos, face: Direction, support: SupportType) -> bool {
        let state = self.block_state(pos);
        if state.is(blocks::MOVING_PISTON) {
            // 官方 `isFaceSturdy` 在 `dynamicShape` 方块上每次问 `getBlockSupportShape`，
            // 也就是方块实体的碰撞形状。快照里没有实体时那一份形状是空的。
            let empty: [Aabb; 0] = [];
            let boxes = self.0.moving_piston_shape(pos).unwrap_or(&empty);
            return shape::is_supporting(boxes, face, support);
        }
        if state.is_a(BlockAncestor::ShulkerBoxBlock) {
            if self.0.shulker_box_open(pos) {
                let boxes = [crate::behaviour::machines::open_support_shape(
                    state.get(crate::state::FACING),
                )];
                return shape::is_supporting(&boxes, face, support);
            }
            return shape::is_supporting(&shape::support_boxes(state, pos), face, support);
        }
        if state
            .block()
            .offset
            .is_some_and(|offset| offset.moves_shape)
        {
            return shape::is_supporting(&shape::support_boxes(state, pos), face, support);
        }
        state.is_face_sturdy(face, support)
    }

    fn has_chunk(&self, chunk: ChunkPos) -> bool {
        self.0.chunk_loaded(chunk)
    }

    fn is_loaded(&self, pos: BlockPos) -> bool {
        let facts = self.0.facts();
        (facts.min_y..=facts.max_y).contains(&pos.y)
            && (pos.x >> 4).abs() <= 2_097_061
            && (pos.z >> 4).abs() <= 2_097_061
            && self.0.chunk_loaded(ChunkPos::new(pos.x >> 4, pos.z >> 4))
    }

    fn is_in_world_bounds(&self, pos: BlockPos) -> bool {
        let facts = self.0.facts();
        (facts.min_y..=facts.max_y).contains(&pos.y)
            && (-30_000_000..30_000_000).contains(&pos.x)
            && (-30_000_000..30_000_000).contains(&pos.z)
    }

    fn min_y(&self) -> i32 {
        self.0.facts().min_y
    }

    fn max_y(&self) -> i32 {
        self.0.facts().max_y
    }

    fn brightness(&self, layer: LightLayer, pos: BlockPos) -> i32 {
        self.0.brightness(layer, pos)
    }

    fn block_game_rules(&self) -> BlockGameRules {
        self.0.facts().rules
    }

    fn fluid_height(&self, fluid: FluidState, pos: BlockPos) -> f32 {
        if crate::fluid::Fluid::of(fluid)
            .is_some_and(|kind| kind.is_same(self.fluid_state(pos.above())))
        {
            1.0
        } else {
            fluid.own_height()
        }
    }

    fn any_hopper_in(&self, min: BlockPos, max: BlockPos) -> bool {
        self.0.any_hopper_in(min, max)
    }

    fn chunk_ticks_entities(&self, chunk: ChunkPos) -> bool {
        self.0.chunk_ticks_entities(chunk)
    }

    fn chunk_has_entity_ticking_status(&self, chunk: ChunkPos) -> bool {
        self.0.chunk_has_entity_ticking_status(chunk)
    }

    fn for_each_player(&self, visit: &mut dyn FnMut(&PlayerView)) {
        self.0.for_each_player(visit);
    }

    fn player_by_uid(&self, uid: super::EntityUid) -> Option<PlayerView> {
        self.0.player_by_uid(uid)
    }

    fn player_visibility_equipment(
        &self,
        uid: super::EntityUid,
    ) -> [Option<&mc_bamboo_protocol::item::ItemStack>; 8] {
        self.0.player_visibility_equipment(uid)
    }

    fn player_sleep(&self, uid: super::EntityUid) -> super::ctx::PlayerSleep {
        self.0.player_sleep(uid)
    }

    fn entity_team(&self, uuid: &[u8; 16]) -> Option<u32> {
        self.0.entity_team(uuid)
    }

    fn team_collision_rule(&self, index: u32) -> i32 {
        self.0.team_collision_rule(index)
    }

    fn team_collisions_restricted(&self) -> bool {
        self.0.team_collisions_restricted()
    }

    fn players_can_harm(&self, attacker: Option<u32>, target: Option<u32>) -> bool {
        self.0.players_can_harm(attacker, target)
    }

    fn teams_allow_damage(&self, attacker: Option<u32>, target: Option<u32>) -> bool {
        self.0.teams_allow_damage(attacker, target)
    }

    fn world_border(&self) -> WorldBorder {
        self.0.world_border()
    }

    fn poi_type_at(&self, pos: BlockPos) -> Option<u8> {
        self.0.poi_type_at(pos)
    }

    fn poi_count_in_range(&self, center: BlockPos, radius: i32, kind: u8, occupancy: u8) -> usize {
        self.0.poi_count_in_range(center, radius, kind, occupancy)
    }

    fn poi_find_closest(
        &self,
        center: BlockPos,
        radius: i32,
        kind: u8,
        occupancy: u8,
        position_filter: &dyn Fn(BlockPos) -> bool,
    ) -> Option<BlockPos> {
        self.0
            .poi_find_closest(center, radius, kind, occupancy, position_filter)
    }

    fn poi_in_range(
        &self,
        center: BlockPos,
        radius: i32,
        type_mask: u32,
        occupancy: u8,
    ) -> Vec<(u8, BlockPos)> {
        self.0.poi_in_range(center, radius, type_mask, occupancy)
    }

    fn poi_sections_to_village(&self, pos: BlockPos) -> i32 {
        self.0.poi_sections_to_village(pos)
    }

    fn poi_is_close_to_village(&self, pos: BlockPos, sections: i32) -> bool {
        self.0.poi_is_close_to_village(pos, sections)
    }

    fn timelines(&self) -> crate::sky::Timelines {
        self.0.facts().timelines
    }

    fn sky_darken(&self) -> i32 {
        self.0.facts().sky_darken
    }

    fn difficulty(&self) -> i32 {
        self.0.facts().difficulty
    }

    fn sea_level(&self) -> i32 {
        self.0.facts().sea_level
    }

    fn dimension(&self) -> &'static mc_bamboo_data::dimension::DimensionFacts {
        self.0.dimension()
    }

    fn motion_blocking_y(&self, pos: BlockPos) -> i32 {
        self.0.heightmap_y(pos)
    }

    fn game_time(&self) -> i64 {
        self.0.facts().game_time
    }

    fn has_block_entity(&self, pos: BlockPos) -> bool {
        self.0.has_block_entity(pos)
    }

    fn beehive_full(&self, pos: BlockPos) -> bool {
        self.0.beehive_full(pos)
    }

    fn best_own_or_neighbour_signal(&self, pos: BlockPos) -> i32 {
        self.0.best_own_or_neighbour_signal(pos)
    }

    fn creaking_protector(&self, pos: BlockPos) -> Option<[i32; 4]> {
        self.0.creaking_protector(pos)
    }

    fn beehives_near(&self, center: BlockPos, radius: i32) -> Vec<BlockPos> {
        self.0.beehives_near(center, radius)
    }

    fn container_open_count(&self, pos: BlockPos) -> i32 {
        self.0.container_open_count(pos)
    }

    fn container_slots(&self, pos: BlockPos) -> Vec<mc_bamboo_protocol::item::ItemStack> {
        self.0.container_slots(pos)
    }

    fn container_positions_in(
        &self,
        center: BlockPos,
        horizontal: i32,
        vertical: i32,
    ) -> Vec<BlockPos> {
        self.0.container_positions_in(center, horizontal, vertical)
    }

    fn bees_stay_in_hive(&self, _pos: BlockPos) -> bool {
        let facts = self.0.facts();
        facts
            .timelines
            .bees_stay_in_hive_in(self.0.dimension(), facts.clock_ticks)
            || facts.weather.rain_level > 0.0
            || facts.weather.thunder_level > 0.0
    }

    fn can_see_sky(&self, pos: BlockPos) -> bool {
        self.brightness(LightLayer::Sky, pos) >= 15
    }

    fn max_local_raw_brightness(&self, pos: BlockPos, darken: i32) -> i32 {
        self.brightness(LightLayer::Block, pos)
            .max(self.brightness(LightLayer::Sky, pos) - darken)
    }

    fn is_raining(&self) -> bool {
        self.0.facts().weather.is_raining()
    }

    fn is_raining_at(&self, pos: BlockPos) -> bool {
        let facts = self.0.facts();
        if !facts.weather.is_raining() || !self.can_see_sky(pos) {
            return false;
        }
        if self.0.heightmap_y(pos) > pos.y {
            return false;
        }
        self.0.precipitation_facts(pos).precipitation == Precipitation::Rain
    }

    fn raid_at(&self, pos: BlockPos) -> Option<crate::entity::raid::RaidView> {
        self.0.raid_at(pos)
    }

    fn locates_structures(&self) -> bool {
        self.0.locates_structures()
    }

    fn dragon_fight(&self) -> Option<crate::entity::mob::ender_dragon::FightView> {
        self.0.dragon_fight()
    }

    fn motion_blocking_no_leaves_y(&self, pos: BlockPos) -> i32 {
        self.0.heightmap_no_leaves_y(pos)
    }

    fn precipitates_at(&self, pos: BlockPos) -> bool {
        let facts = self.0.facts();
        if !facts.weather.is_raining() || !self.can_see_sky(pos) {
            return false;
        }
        if self.0.heightmap_y(pos) > pos.y {
            return false;
        }
        self.0.precipitation_facts(pos).precipitation != Precipitation::None
    }

    fn is_thundering(&self) -> bool {
        self.0.facts().weather.is_thundering()
    }

    fn snow_golem_melts(&self, pos: BlockPos) -> bool {
        self.0.snow_golem_melts(pos)
    }

    fn is_bright_outside(&self) -> bool {
        !self.0.dimension().has_fixed_time && self.sky_darken() < 4
    }

    fn monsters_burn(&self) -> bool {
        self.0.facts().monsters_burn
    }

    fn villager_activity(&self) -> crate::entity::mob::brain::Activity {
        self.0.facts().villager_activity
    }

    fn baby_villager_activity(&self) -> crate::entity::mob::brain::Activity {
        self.0.facts().baby_villager_activity
    }

    fn clock_ticks(&self) -> i64 {
        self.0.facts().clock_ticks
    }

    fn effective_difficulty(&self, pos: BlockPos) -> f32 {
        let clock = self.clock_ticks();
        crate::sky::effective_difficulty(
            self.difficulty(),
            clock,
            self.0.inhabited_time(ChunkPos::new(pos.x >> 4, pos.z >> 4)),
            self.timelines()
                .moon_brightness_in(self.0.dimension(), clock),
        )
    }
}

#[derive(Clone, Copy)]
enum ClipFluid {
    None,
    SourceOnly,
}

fn clip_with_interaction_override(
    outline: &[Aabb],
    state: BlockState,
    from: Vec3,
    to: Vec3,
    pos: BlockPos,
) -> Option<BlockHit> {
    let hit = shape::clip(outline, from, to, pos)?;
    let interaction = shape::clip(&shape::interaction_boxes(state), from, to, pos);
    match interaction {
        Some(closer)
            if from.distance_to_sqr(closer.location) < from.distance_to_sqr(hit.location) =>
        {
            Some(BlockHit {
                face: closer.face,
                ..hit
            })
        }
        _ => Some(hit),
    }
}

fn clip_source(fluid: FluidState, pos: BlockPos, from: Vec3, to: Vec3) -> Option<BlockHit> {
    if !fluid.is_source() {
        return None;
    }
    let bounds = Aabb::new(0.0, 0.0, 0.0, 1.0, f64::from(fluid.own_height()), 1.0);
    shape::clip(&[bounds], from, to, pos)
}

/// 测试用：一块平地，脚下是石头，没有方块实体。
#[cfg(test)]
pub(crate) struct FlatSource {
    pub floor_y: i32,
    pub facts: ViewFacts,
}

#[cfg(test)]
impl BlockSource for FlatSource {
    fn block_state(&self, pos: BlockPos) -> BlockState {
        if pos.y == self.floor_y {
            BlockState(blocks::STONE)
        } else {
            BlockState::AIR
        }
    }

    fn facts(&self) -> ViewFacts {
        self.facts
    }
}

#[cfg(test)]
mod precipitation_tests {
    use super::*;
    use crate::{World, entity::ctx::BlockView, testing::TestLevel, ticks::BlockTicks};

    #[test]
    fn timeline_cloud_intersection_uses_the_dimension_height_and_alpha() {
        use mc_bamboo_data::dimension::{END, NETHER, OVERWORLD};
        let bottom = f64::from(192.33_f32);
        let top = f64::from(192.33_f32 + 4.0);
        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::new();
        for dimension in [&OVERWORLD, &NETHER, &END] {
            level.dimension = dimension;
            let world = World::new(&mut level, &mut ticks);
            let visible = dimension.dim == OVERWORLD.dim;
            assert!(!world.is_in_clouds(bottom - 4.001, 4.0));
            assert_eq!(world.is_in_clouds(bottom - 4.0, 4.0), visible);
            assert_eq!(world.is_in_clouds(top, 4.0), visible);
            assert!(!world.is_in_clouds(top + 0.001, 4.0));
        }
    }

    /// `Level.precipitationAt(pos) != NONE`：要下雨、看得见天、不低于 `MOTION_BLOCKING`
    /// 高度图，群系还得降水。精确世界和算阶段的只读视图答案一样；晴天和压在方块下面都不算。
    ///
    /// `Level.precipitationAt(pos) != NONE` needs rain, open sky, not being below the
    /// `MOTION_BLOCKING` heightmap and a precipitating biome. The precise world and the
    /// compute-phase view agree; clear weather and cells under a block do not count.
    #[test]
    fn precipitation_needs_rain_sky_and_the_heightmap() {
        let rain = BlockWeather {
            rain_level: 1.0,
            thunder_level: 0.0,
        };
        for (weather, raining) in [(BlockWeather::CLEAR, false), (rain, true)] {
            let view = SourceView::new(FlatSource {
                floor_y: 0,
                facts: ViewFacts {
                    weather,
                    ..ViewFacts::default()
                },
            });
            let mut level = TestLevel::new();
            level.weather = weather;
            level.set(BlockPos::new(0, 0, 0), BlockState(blocks::STONE));
            let mut ticks = BlockTicks::new();
            let world = World::new(&mut level, &mut ticks);
            for (pos, open) in [
                (BlockPos::new(0, 1, 0), true),
                (BlockPos::new(0, -1, 0), false),
            ] {
                let expected = raining && open;
                assert_eq!(view.precipitates_at(pos), expected, "view at {pos:?}");
                assert_eq!(
                    BlockView::precipitates_at(&world, pos),
                    expected,
                    "world at {pos:?}"
                );
            }
        }
    }
}
