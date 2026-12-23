//! 实体的一刻：对一个上下文接口的函数，配两种驱动。
//!
//! 见 `docs/world-model-design.md` 第 3 节和第 8 节。实体逻辑不直接拿世界的 `&mut`：
//! 只读方块走 [`BlockView`]，读写自己走显式的 `me: &mut Entity`，对世界和别的实体的
//! 影响走 [`EntityCtx::emit`]。
//!
//! `me` 是驱动把存储里的 [`EntityRow`] 拼出来的完整视图。没有把它放进 `EntityCtx` 的
//! `me()` / `me_mut()` 方法里：物理代码要同时读写 `me`、读 `ctx.blocks()`、再调
//! `ctx.emit()`，把自己的引用挂到 `ctx` 上会让 `&mut ctx` 和 `me` 的借用纠缠在一起。
//! `me` 作为显式的 tick 参数，借用检查器能看到它和 `ctx` 不相交，也不需要 `unsafe`。
//! `ctx.blocks()` 只在单次调用的期间借用 `ctx`，不能跨过 `emit`。
//!
//! 两种驱动共用同一个 [`apply`]：精确模式在 `emit` 里当场调用它，并行模式把命令
//! 缓冲起来，落地阶段按顺序调用。**tick 函数不能根据 `emit` 之后自己的状态分支**；
//! 「看结果再决定」的逻辑全在 [`apply`] 里，那里能直接改发出者。

use mc_bamboo_core::{BlockPos, ChunkPos, Direction, LightLayer, Vec3};
use mc_bamboo_protocol::item::ItemStack;

use crate::{
    BlockGameRules, BlockHit, WorldBorder,
    shape::{Aabb, CollisionContext},
    state::{BlockState, FluidState, SupportType},
    world::World,
};

use super::{
    Entity, EntityPublic, EntityUid, FallingBlock,
    lightning::LightningTick,
    mob::{skeleton_horse::TrapSpawn, throttle},
};

/// 只读的方块/碰撞视图。实体逻辑和寻路只经它读世界；并行阶段共享同一份只读快照。
///
/// 方法名和 [`World`] 的只读方法一致，实体逻辑改参数类型时函数体不用改。
pub trait BlockView {
    /// 是否记录实体检查过的格子。 / Whether to report cells checked by entities.
    fn debug_intersections(&self) -> bool {
        false
    }

    /// 只在有订阅时保留寻路现场。 / Keep search data only while subscribed.
    fn debug_paths(&self) -> bool {
        false
    }

    fn block_state(&self, pos: BlockPos) -> BlockState;

    /// 用与逐格查询等价的读函数调用一次 `run`，只在这次只读扫描内复用区块。
    /// Call `run` once with an equivalent block reader scoped to this read-only scan.
    fn with_block_reader(&self, run: &mut dyn FnMut(crate::level::BlockReader<'_>)) {
        run(&|pos| self.block_state(pos));
    }
    /// 玩家作为推挤候选时的 onClimbable。
    /// Player climbing state for push selection.
    fn player_on_climbable(&self, player: &PlayerView) -> bool {
        super::mob::living::player_climbing(player, |pos| self.block_state(pos))
    }
    /// 并行驱动的每个工作线程每批任务调一次：实现可以在自己的栈上建一份只归这一批、
    /// 这条线程用的读视图（比如记住上一次读到的区块），拿它调 `run` **恰好一次**，
    /// `run` 返回后视图就没了。视图给出的答案必须和 `self` 逐位相同。
    ///
    /// 缺省不调 `run`，驱动就直接用共享的这一份。视图只在回调期间借出去，所以它活不过
    /// 这一批任务，也到不了别的线程；它本身不必是 `Sync`。
    ///
    /// Called once per batch of jobs by each worker of the parallel driver:
    /// an implementation may build a view owned by this batch and this thread
    /// on its own stack (say, one remembering the last chunk read), call `run`
    /// with it **exactly once**, and drop it when `run` returns. The view must
    /// answer exactly like `self`.
    ///
    /// The default does not call `run`, and the driver then uses the shared
    /// view directly. The view is only lent for the callback, so it cannot
    /// outlive the batch or reach another thread, and need not be `Sync`.
    fn with_batch_view(&self, _run: &mut dyn FnMut(&dyn BlockView)) {}
    /// 并行驱动要给实体 `uid` 套上按实体派生世界随机数的那一层（`parallel.rs` 的
    /// `ParallelBlockView`）时先问视图自己：实现可以按自己的具体类型套上那一层，拿它调
    /// `run` **恰好一次**。这样实体读方块穿过那一层是静态调用、能内联，每次读少一次虚调用。
    /// 套出来的必须就是那一层（答案和驱动自己套的逐位相同），所以只有本 crate 里的
    /// [`SourceView`](super::view::SourceView) 覆盖它。
    ///
    /// 缺省不调 `run`，驱动就按 `&dyn BlockView` 自己套。
    ///
    /// Asked by the parallel driver before it wraps a view in the per-entity
    /// layer deriving the level random for entity `uid` (`ParallelBlockView`
    /// in `parallel.rs`): an implementation may wrap its own concrete type in
    /// that layer and call `run` with it **exactly once**, so block reads pass
    /// through the layer as static, inlinable calls, saving one virtual call
    /// per read. It must be that very layer (answering bit for bit like the
    /// driver's own wrapping), so only this crate's
    /// [`SourceView`](super::view::SourceView) overrides it. The default does
    /// not call `run`, and the driver wraps the `&dyn BlockView` itself.
    fn with_parallel_entity_view(&self, _uid: EntityUid, _run: &mut dyn FnMut(&dyn BlockView)) {}
    /// `Level.getBestOwnOrNeighbourSignal(pos)`：`SulfurCube.primeWhenOnPoweredPosition`
    /// 读它判断脚下有没有红石信号。默认没有信号。
    ///
    /// `Level.getBestOwnOrNeighbourSignal(pos)`, read by the sulfur cube's
    /// powered-position prime check. Defaults to zero.
    fn best_own_or_neighbour_signal(&self, _pos: BlockPos) -> i32 {
        0
    }
    /// `MovingPistonBlock.getCollisionShape`：这一格移动中活塞的方块实体算出的形状，
    /// 相对这一格的最小角。`None` 表示没有这样的方块实体，官方给 `Shapes.empty()`。
    ///
    /// `MovingPistonBlock.getCollisionShape`: the shape computed by the moving-piston block
    /// entity at this cell, relative to the cell's minimum corner. `None` means there is
    /// no such block entity, for which vanilla returns `Shapes.empty()`.
    fn moving_piston_shape(&self, pos: BlockPos) -> Option<Vec<Aabb>>;
    /// `ShulkerBoxBlock.getShape`：这一格潜影盒实体按开盖进度算出的碰撞形状。
    /// `None` 表示没有实体，官方这时给 `Shapes.block()`。
    fn shulker_box_shape(&self, pos: BlockPos) -> Option<Aabb>;
    fn fluid_state(&self, pos: BlockPos) -> FluidState;
    fn block_collisions(&self, box_: Aabb, context: CollisionContext)
    -> Vec<(BlockPos, Vec<Aabb>)>;
    /// 按原扫描顺序把方块碰撞盒追加到已有的碰撞体后面。
    /// Append block boxes in scan order after any existing colliders.
    fn append_block_colliders(&self, bounds: Aabb, context: CollisionContext, out: &mut Vec<Aabb>) {
        self.with_block_reader(&mut |block_at| {
            crate::world::visit_block_collisions(
                bounds,
                context,
                crate::world::CollisionBlocks {
                    block_at,
                    piston_at: |pos| self.moving_piston_shape(pos),
                    shulker_at: |pos| self.shulker_box_shape(pos),
                },
                |_, shapes| out.extend_from_slice(shapes),
            );
        });
    }
    fn find_supporting_block(
        &self,
        position: Vec3,
        box_: Aabb,
        context: CollisionContext,
    ) -> Option<BlockPos>;
    fn clip_fall_damage_resetting(&self, from: Vec3, to: Vec3) -> bool;
    fn clip_collider_source_water(
        &self,
        from: Vec3,
        to: Vec3,
        context: CollisionContext,
    ) -> Option<BlockHit>;
    fn clip_collider(&self, from: Vec3, to: Vec3, context: CollisionContext) -> Option<BlockHit>;
    /// `ClipContext.Block.VISUAL` 的视线 clip：用 [`mc_bamboo_data::visual_shape`]
    /// 而不是碰撞形状，玻璃 / 铁栏杆 / 细雪等透明方块不挡视线。默认实现逐格读
    /// [`Self::block_state`]。
    fn clip_visual(&self, from: Vec3, to: Vec3) -> Option<BlockHit> {
        crate::world::traverse_blocks(from, to, |pos| {
            let boxes = crate::shape::visual_boxes(self.block_state(pos), pos);
            crate::shape::clip(&boxes, from, to, pos)
        })
    }
    /// 岛级的方块变更版本戳：方块或影响射线形状的方块实体一变就换一个值。
    /// 没有版本戳的视图给 0（这时缓存不会命中，行为等同于没有缓存）。
    ///
    /// Island-level block-change stamp: changes whenever a block or a shape-affecting
    /// block entity changes. Views without a stamp return 0 (the cache then never
    /// hits, which is equivalent to no cache).
    fn block_change_stamp(&self) -> u64 {
        0
    }
    /// 这一整段 16³ 里没有寻路的危险邻居方块，见
    /// [`BlockSource::section_is_safe_path_neighbor`](super::view::BlockSource::section_is_safe_path_neighbor)。
    /// 默认按「不安全」回答：寻路照常逐格扫邻居，结果不变。
    ///
    /// Whether a 16³ section holds no dangerous pathfinding neighbour. Defaults to
    /// false, in which case pathfinding scans the neighbours cell by cell as before.
    fn section_is_safe_path_neighbor(
        &self,
        _section_x: i32,
        _section_y: i32,
        _section_z: i32,
    ) -> bool {
        false
    }
    fn is_face_sturdy(&self, pos: BlockPos, face: Direction, support: SupportType) -> bool;
    fn is_loaded(&self, pos: BlockPos) -> bool;
    /// `LevelReader.hasChunk` 只看水平区块，不检查候选方块的高度。
    /// `LevelReader.hasChunk` tests the column independently of the candidate's height.
    fn has_chunk(&self, chunk: ChunkPos) -> bool {
        self.is_loaded(BlockPos::new(chunk.x << 4, self.min_y(), chunk.z << 4))
    }
    fn is_in_world_bounds(&self, pos: BlockPos) -> bool;
    fn min_y(&self) -> i32;
    fn max_y(&self) -> i32;
    fn brightness(&self, layer: LightLayer, pos: BlockPos) -> i32;
    fn block_game_rules(&self) -> BlockGameRules;
    /// `FlowingFluid` 的流体顶面高度。
    fn fluid_height(&self, fluid: FluidState, pos: BlockPos) -> f32;
    /// `Level.getWorldBorder()`：实体碰撞要读的边界快照。默认是官方默认边界。
    ///
    /// `Level.getWorldBorder()`: the border snapshot entity collisions read.
    /// The default is the vanilla default border.
    fn world_border(&self) -> WorldBorder {
        WorldBorder::default()
    }

    /// 一次读一片方块状态，默认逐格调 [`BlockView::block_state`]。
    ///
    /// 以后碰撞扫掠和寻路的热循环用它省掉逐格虚调用；这次物理代码先不改。
    fn read_states(&self, min: BlockPos, max: BlockPos, out: &mut Vec<BlockState>) {
        for y in min.y..=max.y {
            for z in min.z..=max.z {
                for x in min.x..=max.x {
                    out.push(self.block_state(BlockPos::new(x, y, z)));
                }
            }
        }
    }

    /// 这片格子里有没有漏斗方块。物品只在这时发 `SuckIntoHopper`：漏斗不存在时
    /// 那条命令的整个处理函数什么也不会做，省掉落地阶段的虚调用和扫描。
    fn any_hopper_in(&self, min: BlockPos, max: BlockPos) -> bool;

    /// 这个区块里的实体现在 tick 不 tick。默认都 tick。
    ///
    /// 算阶段靠这一份只读事实跳过不在实体 tick 范围的实体；它们仍在世界里，
    /// 别的实体照常查得到。和 [`crate::Level::chunk_ticks_entities`] 必须给出同样的答案：
    /// [`World`] 实现本方法时转发到后者，游戏层的只读视图以后也从同一个判断取值。
    ///
    /// Whether entities in this chunk tick now. All do by default. The compute phase uses this
    /// read-only fact to skip entities outside the entity-ticking range; they stay in the world
    /// and are still visible to others. This must agree with
    /// [`crate::Level::chunk_ticks_entities`], which [`World`] forwards to.
    fn chunk_ticks_entities(&self, _chunk: ChunkPos) -> bool {
        true
    }

    /// 见 [`crate::Level::chunk_has_entity_ticking_status`]，两者必须给出同样的答案。
    ///
    /// See [`crate::Level::chunk_has_entity_ticking_status`]; both must agree.
    fn chunk_has_entity_ticking_status(&self, chunk: ChunkPos) -> bool {
        self.chunk_ticks_entities(chunk)
    }

    /// 这一格的蜂巢是否已满（3 只）。 / Whether the hive at this cell is full (three bees).
    fn beehive_full(&self, _pos: BlockPos) -> bool {
        false
    }

    /// 这一格有没有方块实体表条目。`World` 转发到 `Level`。
    fn has_block_entity(&self, _pos: BlockPos) -> bool {
        false
    }

    /// 心记录的嘎枝 UUID。读档首刻可能还没解析出实体引用。
    ///
    /// The heart's saved UUID, including the first tick before its reference resolves.
    fn creaking_protector(&self, _pos: BlockPos) -> Option<[i32; 4]> {
        None
    }

    /// 官方 `PoiManager.getInRange(#bee_home, center, radius, ANY)` 的全部位置，
    /// 保持官方遍历序；有 POI 数据的视图覆盖它，没有的默认返回空。
    fn beehives_near(&self, _center: BlockPos, _radius: i32) -> Vec<BlockPos> {
        Vec::new()
    }

    /// `TransportItemsBetweenContainers` 的只读查询：这一格自己的槽位，不含大箱子的另一半。
    /// 没放过东西的容器没有条目，返回空表。精确驱动读到同一刻里别的实体刚改的内容，并行
    /// 驱动读到这一刻开头的内容，所以「两只铜傀儡同一刻碰同一个箱子」时可能不同（见 `docs/features.md`）。
    ///
    /// The slots of this cell alone, without the other half of a double chest, for
    /// `TransportItemsBetweenContainers`. A container that never held anything has no entry and
    /// yields an empty list. The precise driver sees what other entities changed this tick, the
    /// parallel one the start of the tick, so two golems opening the same chest in one tick can
    /// diverge (see `docs/features.md`).
    fn container_slots(&self, _pos: BlockPos) -> Vec<mc_bamboo_protocol::item::ItemStack> {
        Vec::new()
    }

    /// 以 `center` 的方块为中心、`horizontal`（x/z）与 `vertical`（y）为半径的盒子里的全部
    /// 箱子（`ChestBlockEntity`：普通、陷阱、铜箱子），有没有放过东西都算。
    ///
    /// Every chest (`ChestBlockEntity`: plain, trapped and copper) in the box around `center`,
    /// whether or not it ever held anything.
    fn chest_positions_in(
        &self,
        _center: BlockPos,
        _horizontal: i32,
        _vertical: i32,
    ) -> Vec<BlockPos> {
        Vec::new()
    }

    /// `BaseContainerBlockEntity.isLocked`：只看这一格，不看大箱子的另一半。
    ///
    /// `BaseContainerBlockEntity.isLocked` for this cell alone, not the other half of a double
    /// chest.
    fn container_locked(&self, _pos: BlockPos) -> bool {
        false
    }

    /// `ChestBlockEntity.getEntitiesWithContainerOpen()` 是否有打开者，
    /// 铜傀儡排队和猫找箱子坐时用。
    fn container_open_count(&self, _pos: BlockPos) -> i32 {
        0
    }

    /// 官方 `EnvironmentAttributeSystem.getValue(BEES_STAY_IN_HIVE, pos)`。
    ///
    /// 主世界按时间线的两条关键帧给值；`RAIN` / `THUNDER` 两张天气覆盖层在雨强
    /// 或雷暴强度大于 0 时把它设为真。别的维度没有这套时间线，按缺省假处理。
    ///
    /// Vanilla `EnvironmentAttributeSystem.getValue(BEES_STAY_IN_HIVE, pos)`: the
    /// overworld timeline contributes the two keyframes, and the rain/thunder weather
    /// layers force it true while their intensity is positive.
    fn bees_stay_in_hive(&self, _pos: BlockPos) -> bool {
        false
    }

    /// `getGameTime()`：岛的时钟。没有时钟的视图给 0。
    fn game_time(&self) -> i64 {
        0
    }

    /// 世界里的玩家，按官方 `ServerLevel.players()` 的顺序。生物的视线、诱惑、
    /// 消失判定都从这里读。默认没有玩家。
    ///
    /// The players, in `ServerLevel.players()` order. Default: none.
    fn for_each_player(&self, _visit: &mut dyn FnMut(&PlayerView)) {}

    /// 按 uid 找 [`Self::for_each_player`] 名单里的一名玩家，不在时返回 `None`。缺省逐个比；
    /// 两种真实驱动覆盖成在按 uid 升序的视图上二分查找。
    ///
    /// One player of the [`Self::for_each_player`] list by uid, `None` when absent.
    /// The default compares one by one; both real drivers binary-search their
    /// uid-ordered views.
    fn player_by_uid(&self, uid: EntityUid) -> Option<PlayerView> {
        let mut found = None;
        self.for_each_player(&mut |player| {
            if player.uid == uid {
                found = Some(*player);
            }
        });
        found
    }

    /// 按枚举顺序借用玩家装备。 / Borrow player equipment in slot ordinal order.
    fn player_visibility_equipment(&self, _uid: EntityUid) -> [Option<&ItemStack>; 8] {
        [None; 8]
    }

    /// 这名玩家的睡眠状态（猫趴主人身上、清晨送礼读它）。默认醒着、计数 0。
    ///
    /// This player's sleep state, read by cats relaxing on their owner and the
    /// morning gift. Default: awake with a zero counter.
    fn player_sleep(&self, _uid: EntityUid) -> PlayerSleep {
        PlayerSleep::default()
    }

    /// 一个实体（按 UUID 找它的计分板名字）所在的队伍，和 [`PlayerView::team`]
    /// 用同一套下标。默认谁都不在队伍里。
    ///
    /// The team of an entity looked up by UUID, indexed like [`PlayerView::team`].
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

    /// `getSkyDarken()`：昼夜和天气让天空光暗了多少。
    fn sky_darken(&self) -> i32 {
        0
    }

    /// `getDifficulty().getId()`：0 和平到 3 困难。默认普通。
    ///
    /// `getDifficulty().getId()`, 0 peaceful through 3 hard. Normal by default.
    fn difficulty(&self) -> i32 {
        2
    }

    /// `Level.getSeaLevel()`：生成器的海平面。默认是噪声主世界的 63；超平坦是 -63，
    /// 由游戏层的只读视图按世界类型给出。
    ///
    /// `Level.getSeaLevel()`: the generator's sea level. Defaults to the noise
    /// overworld's 63; superflat is -63, which the game's read-only view supplies.
    fn sea_level(&self) -> i32 {
        63
    }

    /// 所在维度的事实表，同 `Level::dimension`。缺省主世界；包着别的视图的实现要转发。
    ///
    /// The dimension's fact table, as `Level::dimension`. Defaults to the
    /// overworld; views wrapping another view must forward.
    fn dimension(&self) -> &'static mc_bamboo_data::dimension::DimensionFacts {
        &mc_bamboo_data::dimension::OVERWORLD
    }

    /// 维度默认时间线及当前测试追加的层。 / Dimension timelines including active test layers.
    fn timelines(&self) -> crate::sky::Timelines {
        crate::sky::Timelines::of(self.dimension())
    }

    /// `canSeeSky(pos)`：天空光是 15 就看得见天。
    fn can_see_sky(&self, _pos: BlockPos) -> bool {
        false
    }

    /// `getHeightmapPos(MOTION_BLOCKING, pos).getY()`：这一列挡运动的最高方块上面一格，整列
    /// 都不挡时是世界底部下面一格。缺省实现逐格读方块；有真实高度图的视图覆盖它。
    ///
    /// `getHeightmapPos(MOTION_BLOCKING, pos).getY()`: one above the highest
    /// motion-blocking block of the column, or one below the world bottom when nothing
    /// blocks. The default reads blocks one by one; views with a real heightmap override it.
    fn motion_blocking_y(&self, pos: BlockPos) -> i32 {
        for y in (self.min_y()..=self.max_y()).rev() {
            let state = self.block_state(BlockPos::new(pos.x, y, pos.z));
            if state.is_tagged(mc_bamboo_data::tags::block_tags::BLOCKS_MOTION_IN_HEIGHTMAP)
                || !state.fluid().is_empty()
            {
                return y + 1;
            }
        }
        self.min_y() - 1
    }

    /// `getMaxLocalRawBrightness(pos, skyDarken)`：方块光和减去天色后的天空光里亮的那个。
    fn max_local_raw_brightness(&self, _pos: BlockPos, _darken: i32) -> i32 {
        0
    }

    /// `Level.isRaining()`：全局下雨（蜜蜂授粉目标按它停）。
    ///
    /// `Level.isRaining()`: global rain (stops bee pollination).
    fn is_raining(&self) -> bool {
        false
    }

    /// `Level.isRainingAt(pos)`。
    fn is_raining_at(&self, _pos: BlockPos) -> bool {
        false
    }

    /// `ServerLevel.precipitationAt(pos) != Biome.Precipitation.NONE`：正在下雨、看得见天、
    /// 不低于 `MOTION_BLOCKING` 高度图，而且 `getBiome(pos)` 在这一格降水（雨或雪）。
    /// 快乐恶魂淋着雨雪时回血更快。没有天气和群系数据的视图按「不降水」。
    ///
    /// `ServerLevel.precipitationAt(pos) != Biome.Precipitation.NONE`: raining, sky
    /// visible, not below the `MOTION_BLOCKING` heightmap, and `getBiome(pos)` precipitates
    /// (rain or snow) here. Happy ghasts heal faster under it. Views without weather and
    /// biome data say no.
    fn precipitates_at(&self, _pos: BlockPos) -> bool {
        false
    }

    /// `EnvironmentAttributes.CLOUD_HEIGHT`：主世界缺省 192.33。没有环境属性表的
    /// 视图按主世界算；别的维度可以覆盖。
    ///
    /// `EnvironmentAttributes.CLOUD_HEIGHT`: the overworld default is 192.33. Views
    /// without the attribute table use the overworld value; other dimensions override.
    fn cloud_height(&self) -> f32 {
        192.33
    }

    /// `Entity.isInClouds()`：云的颜色 alpha 不为 0（只有主世界），且实体从脚底到头顶跨过
    /// `[cloudHeight, cloudHeight + 4]`。快乐恶魂据此选快 / 慢回血周期。
    ///
    /// `Entity.isInClouds()`: non-zero cloud colour alpha and an entity spanning
    /// `[cloudHeight, cloudHeight + 4]`. Happy ghasts use it to pick the heal period.
    fn is_in_clouds(&self, y: f64, height: f32) -> bool {
        // `CLOUD_COLOR` 的缺省值全透明，只有主世界的维度层给了不透明的云色；下界、末地没有云。
        // The `CLOUD_COLOR` default is transparent; only the overworld layer sets an opaque one.
        if self.dimension().dim != mc_bamboo_data::dimension::DimId::Overworld {
            return false;
        }
        let cloud = self.cloud_height();
        y + f64::from(height) >= f64::from(cloud) && y <= f64::from(cloud + 4.0)
    }

    /// `Level.isThundering()`：担心基因的熊猫在雷雨天会坐下。
    ///
    /// `Level.isThundering()`: a worried panda sits down during a thunderstorm.
    fn is_thundering(&self) -> bool {
        false
    }

    /// `EnvironmentAttributes.SNOW_GOLEM_MELTS`：热群系和下界为真。
    /// 没有群系表的视图按主世界缺省（假）。
    ///
    /// `EnvironmentAttributes.SNOW_GOLEM_MELTS`: true in hot biomes and the Nether.
    /// Views without biome data use the overworld default (false).
    fn snow_golem_melts(&self, _pos: BlockPos) -> bool {
        false
    }

    /// `SnowLayerBlock.canSurvive`：脚下不能托住一层雪时返回假。
    /// 移动活塞和潜影盒用当前时刻的碰撞形状。
    ///
    /// `SnowLayerBlock.canSurvive` checks the live collision face for moving
    /// pistons and shulker boxes.
    fn snow_layer_can_survive(&self, pos: BlockPos) -> bool {
        use mc_bamboo_core::Direction;
        let below_pos = pos.below();
        let below = self.block_state(below_pos);
        if below.is_tagged(mc_bamboo_data::tags::block_tags::CANNOT_SUPPORT_SNOW_LAYER) {
            return false;
        }
        if below.is_tagged(mc_bamboo_data::tags::block_tags::SUPPORT_OVERRIDE_SNOW_LAYER) {
            return true;
        }
        if below.is(mc_bamboo_data::blocks::MOVING_PISTON) {
            return self
                .moving_piston_shape(below_pos)
                .is_some_and(|shape| crate::shape::is_face_full(&shape, Direction::Up));
        }
        if below.is_a(mc_bamboo_data::BlockAncestor::ShulkerBoxBlock) {
            return self
                .shulker_box_shape(below_pos)
                .is_none_or(|shape| crate::shape::is_face_full(&[shape], Direction::Up));
        }
        let boxes =
            crate::shape::collision_boxes(below, below_pos, crate::shape::CollisionContext::Empty);
        crate::shape::is_face_full(&boxes, Direction::Up)
            || below.is(mc_bamboo_data::blocks::SNOW) && below.get(crate::state::LAYERS) == 8
    }

    /// `Level.isBrightOutside()`：有固定时间的维度（下界、末地）恒假；主世界天色暗于 4 才算白天。
    ///
    /// `Level.isBrightOutside()`: always false in fixed-time dimensions (the Nether,
    /// the End); in the overworld it is day while `skyDarken` stays below 4.
    fn is_bright_outside(&self) -> bool {
        !self.dimension().has_fixed_time && self.sky_darken() < 4
    }

    /// `EnvironmentAttributes.MONSTERS_BURN`：只有主世界的 `day` 时间线会把它设成真。
    ///
    /// `EnvironmentAttributes.MONSTERS_BURN`: only the overworld `day` timeline sets it.
    fn monsters_burn(&self) -> bool {
        self.timelines()
            .monsters_burn_in(self.dimension(), self.clock_ticks())
    }

    /// `EnvironmentAttributes.VILLAGER_ACTIVITY`：成年村民当前日程活动。
    ///
    /// `EnvironmentAttributes.VILLAGER_ACTIVITY`: current scheduled activity for adult villagers.
    fn villager_activity(&self) -> crate::entity::mob::brain::Activity {
        crate::sky::villager_activity_in(self.dimension(), self.clock_ticks())
    }

    /// `EnvironmentAttributes.BABY_VILLAGER_ACTIVITY`：幼年村民当前日程活动。
    ///
    /// `EnvironmentAttributes.BABY_VILLAGER_ACTIVITY`: current scheduled activity for baby villagers.
    fn baby_villager_activity(&self) -> crate::entity::mob::brain::Activity {
        crate::sky::baby_villager_activity_in(self.dimension(), self.clock_ticks())
    }

    /// POI 查询族，和 [`crate::Level`] 上的同名方法给同一份答案
    /// （精确 / 并行驱动不分叉）。默认没有 POI 数据。
    fn poi_type_at(&self, _pos: BlockPos) -> Option<u8> {
        None
    }

    /// `occupancy`：0 = HAS_SPACE，1 = IS_OCCUPIED，2 = ANY。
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

    /// `PoiManager.getInRange`：按官方遍历序返回半径内匹配类型位掩码与占用口径的全部 `(kind, pos)`。
    ///
    /// `PoiManager.getInRange`: all `(kind, pos)` within `radius` matching `type_mask`
    /// and `occupancy`, in vanilla traversal order.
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

    /// `ServerLevel.getRaidAt(pos)`。默认没有袭击。
    fn raid_at(&self, _pos: BlockPos) -> Option<crate::entity::raid::RaidView> {
        None
    }

    /// 这个世界能不能跑 `findNearestMapStructure`。默认不能。
    ///
    /// Whether this level can run `findNearestMapStructure`. No by default.
    fn locates_structures(&self) -> bool {
        false
    }

    /// 末地的龙战给龙看的那几个数（`ServerLevel.getDragonFight()`）。缺省没有。
    ///
    /// What the dragon reads from the dragon fight; none by default.
    fn dragon_fight(&self) -> Option<crate::entity::mob::ender_dragon::FightView> {
        None
    }

    /// `getHeightmapPos(MOTION_BLOCKING_NO_LEAVES, pos).getY()`。缺省同
    /// [`Self::motion_blocking_y`]。
    ///
    /// `getHeightmapPos(MOTION_BLOCKING_NO_LEAVES, pos).getY()`.
    fn motion_blocking_no_leaves_y(&self, pos: BlockPos) -> i32 {
        self.motion_blocking_y(pos)
    }

    /// `getOverworldClockTime()`：主世界时钟的整数刻。没有时钟的视图给 0。
    fn clock_ticks(&self) -> i64 {
        0
    }

    /// `getCurrentDifficultyAt(pos).getEffectiveDifficulty()`：区域难度。
    /// 默认把区块的 `InhabitedTime` 当 0。
    fn effective_difficulty(&self, _pos: BlockPos) -> f32 {
        let clock = self.clock_ticks();
        crate::sky::effective_difficulty(
            self.difficulty(),
            clock,
            0,
            self.timelines().moon_brightness_in(self.dimension(), clock),
        )
    }

    /// `level.random.nextFloat()`。只有精确模式的世界能当场取世界随机数；
    /// 并行的只读视图给 0，取数的地方列在设计稿的性能模式差异里。
    fn level_random_float(&self) -> f32 {
        0.0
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

    /// `level.random.nextInt(bound)`：大脑行为的时长、偶尔看人的间隔用它。并行视图同上给 0。
    ///
    /// `level.random.nextInt(bound)`, for brain behaviour durations and look intervals;
    /// 0 on parallel views as above.
    fn level_random_int(&self, _bound: i32) -> i32 {
        0
    }

    /// `level.random.nextBoolean()`，并行视图同上。
    fn level_random_boolean(&self) -> bool {
        false
    }

    /// `level.random.nextDouble()`，并行视图同上给 0。
    fn level_random_double(&self) -> f64 {
        0.0
    }

    /// 生物身上装备的 `hurtAndBreak(amount, entity, slot)`：耐久附魔用 `level.random`。
    /// 返回装备是不是坏了。并行的只读视图没有世界随机源，按没有耐久附魔算
    /// （带耐久附魔的装备扣耐久的次数和原版不同，是性能模式差异）。
    fn hurt_mob_equipment(
        &self,
        stack: &mut mc_bamboo_protocol::item::ItemStack,
        amount: i32,
    ) -> bool {
        crate::durability::hurt_equipment(stack, amount, &crate::random::LegacyRandom::new(0))
    }
}

/// 生物选药或决策时要看的目标药水效果（女巫的 `performRangedAttack` 读前三项，村民
/// 打折和送礼读村庄英雄的等级）。
///
/// Target potion effects inspected by mob AI (`Witch.performRangedAttack` reads the first
/// three; villager discounts and gifts read the hero-of-the-village amplifier).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TargetEffects {
    pub slowness: bool,
    pub poison: bool,
    pub weakness: bool,
    /// `HERO_OF_THE_VILLAGE` 的等级，没有这个效果是 `None`。
    ///
    /// The `HERO_OF_THE_VILLAGE` amplifier, `None` without the effect.
    pub hero_of_the_village: Option<i32>,
    /// 有没有 `BREATH_OF_THE_NAUTILUS`，鹦鹉螺给骑手续效果时读。
    ///
    /// Whether `BREATH_OF_THE_NAUTILUS` is active, read when a nautilus refreshes it on
    /// its rider.
    pub breath_of_the_nautilus: bool,
    /// `DARKNESS` 的剩余刻数（无限是 `INFINITE`），没有这个效果是 `None`。
    /// `MobEffectUtil.addEffectToPlayersAround` 用它判断黑暗要不要续。
    ///
    /// The remaining `DARKNESS` ticks (`INFINITE` when infinite), `None` without the effect.
    /// `MobEffectUtil.addEffectToPlayersAround` reads it to decide whether to refresh darkness.
    pub darkness: Option<i32>,
}

impl TargetEffects {
    /// 从效果表提取这几项。
    ///
    /// Extracts these fields from an active effect map.
    pub fn from_map(effects: &super::mob::effects::EffectMap) -> Self {
        use mc_bamboo_data::registries::mob_effect;
        Self {
            slowness: effects.has(mob_effect::SLOWNESS),
            poison: effects.has(mob_effect::POISON),
            weakness: effects.has(mob_effect::WEAKNESS),
            hero_of_the_village: effects
                .get(mob_effect::HERO_OF_THE_VILLAGE)
                .map(|instance| instance.amplifier),
            breath_of_the_nautilus: effects.has(mob_effect::BREATH_OF_THE_NAUTILUS),
            darkness: effects
                .get(mob_effect::DARKNESS)
                .map(|instance| instance.duration),
        }
    }
}

/// 一名玩家的睡眠状态：`LivingEntity.isSleeping()` 和 `Player.getSleepTimer()`
/// （`sleepCounter`：睡着时涨到 100 封顶，醒来后从 100 涨到 110 归零）。
///
/// A player's sleep state: `LivingEntity.isSleeping()` and `Player.getSleepTimer()`
/// (`sleepCounter`: up to 100 while asleep, then 100 to 110 and back to 0 after waking).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PlayerSleep {
    pub sleeping: bool,
    pub timer: i32,
}

/// 生物看得见的一个玩家。
///
/// A player as seen by mobs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlayerView {
    pub uid: EntityUid,
    pub uuid: Option<[u8; 16]>,
    /// `LivingEntity.isFallFlying()`（共享标志位 7）。附着烟花按它决定要不要加速。
    ///
    /// `LivingEntity.isFallFlying()` (shared flag 7): an attached firework boosts
    /// only while the player is still gliding.
    pub fall_flying: bool,
    /// `Player.getMainArm()`：`true` 是右手、`false` 是左手。附着烟花按它和手持
    /// 物品算 `getHandHoldingItemAngle` 的 `+80°` / `-80°` 偏移。
    ///
    /// `Player.getMainArm()`: `true` for a right main arm, `false` for left. An attached
    /// firework uses it (and the held items) to pick the `+80°` / `-80°` hand offset.
    pub main_arm_right: bool,
    pub position: Vec3,
    /// `Entity.getDeltaMovement()`，女巫计算投掷提前量时读它。
    ///
    /// `Entity.getDeltaMovement()`, read by witches to lead thrown potions.
    pub delta: Vec3,
    /// `Entity.getBbWidth()`。玩家碰撞盒宽恒 0.6。
    ///
    /// `Entity.getBbWidth()`. A player's box is always 0.6 wide.
    pub width: f32,
    /// `Entity.getBbHeight()`：站立 1.8，蹲下 1.5，游泳、爬行、滑翔和激流自旋 0.6
    /// （`Avatar.POSES`）。
    ///
    /// `Entity.getBbHeight()`: 1.8 standing, 1.5 crouching, 0.6 swimming, crawling, gliding or in
    /// a riptide spin (`Avatar.POSES`).
    pub height: f32,
    pub eye_height: f32,
    /// `LivingEntity.getHealth()`，女巫选毒药还是伤害药水时读它。
    ///
    /// `LivingEntity.getHealth()`, read by witches when picking poison vs harming.
    pub health: f32,
    pub look_direction: Vec3,
    pub gaze_disguise: bool,
    /// `PiglinAi.isWearingSafeArmor`：四个盔甲槽里有一件 `#piglin_safe_armor`。
    ///
    /// `PiglinAi.isWearingSafeArmor`: one of the four armour slots holds
    /// `#piglin_safe_armor`.
    pub piglin_safe_armor: bool,
    pub alive: bool,
    pub spectator: bool,
    pub creative: bool,
    /// `getAbilities().flying`：创造且飞行中的玩家不被打进 `getHitPlayers`。
    ///
    /// `getAbilities().flying`: a creative, flying player is left out of `getHitPlayers`.
    pub flying: bool,
    /// `getAttributeValue(EXPLOSION_KNOCKBACK_RESISTANCE)`：爆炸击退抗性，
    /// 爆炸保护附魔和盔甲修饰符会提高它。
    ///
    /// `getAttributeValue(EXPLOSION_KNOCKBACK_RESISTANCE)`; blast protection and
    /// armor modifiers raise it.
    pub explosion_knockback_resistance: f64,
    /// 官方 `GameType` 的 ID：0 生存、1 创造、2 冒险、3 旁观。
    /// `isSurvival()` 为真的是生存（0）和冒险（2）。
    ///
    /// Vanilla `GameType` id: 0 survival, 1 creative, 2 adventure, 3 spectator.
    /// `isSurvival()` holds for survival (0) and adventure (2).
    pub game_mode: i32,
    /// 身上的挖掘疲劳 `(等级, 剩余刻数)`；没有该效果时是 `None`。
    ///
    /// The active mining fatigue `(amplifier, remaining ticks)`; `None` when absent.
    pub mining_fatigue: Option<(i32, i32)>,
    /// `isDiscrete()`，也就是潜行。
    pub sneaking: bool,
    /// `isSprinting()`：犰狳会被疾跑的玩家吓到。
    ///
    /// `isSprinting()`; sprinting players scare armadillos.
    pub sprinting: bool,
    /// `Entity.isSwimming()`（共享标志位 4）：海豚会跟着游泳的玩家游。
    ///
    /// `Entity.isSwimming()` (shared flag 4); dolphins swim with a swimming player.
    pub swimming: bool,
    pub invisible: bool,
    /// `getArmorCoverPercentage()`，隐身时才用。
    pub armor_cover: f32,
    /// 主手和副手的物品 ID，空手是 0。
    pub main_hand: i32,
    pub off_hand: i32,
    /// 所在队伍（`getTeam()`）在计分板队伍表里的下标，同一刻的快照里一队一个值；
    /// 不在队伍里是 `None`。只用来判断和生物是不是同队。
    pub team: Option<u32>,
    /// 朝向，骑乘时用作骑手的朝向（`AbstractHorse.getRiddenRotation`）。
    ///
    /// The facing, used as the rider's rotation while riding
    /// (`AbstractHorse.getRiddenRotation`).
    pub yaw: f32,
    pub pitch: f32,
    /// 战斗记忆，被驯服的狼保护主人时读。
    ///
    /// Combat memory, read by tamed wolves guarding their owner.
    pub combat: PlayerCombat,
    /// 目标身上的缓慢 / 中毒 / 虚弱状态，女巫选药时读它。
    ///
    /// Whether the target has slowness, poison or weakness, read by witches.
    pub effects: TargetEffects,
    /// 左右肩上鹦鹉的品种 ID；`None` 表示空肩。鹦鹉上肩前判断有没有空位。
    ///
    /// Variant ids of the parrots on the left / right shoulder; `None` is an
    /// empty shoulder, checked before a parrot perches.
    pub shoulder_left: Option<i32>,
    pub shoulder_right: Option<i32>,
}

/// 玩家的 `getLastHurtByMob` / `getLastHurtMob` 和两个时间戳（玩家自己的 tick 数），
/// 以及 `getLastDamageSource(100)` 存在且不在 `#no_wolf_retaliation` 里。
///
/// A player's `getLastHurtByMob` / `getLastHurtMob` with their timestamps (the
/// player's own tick count), and whether `getLastDamageSource(100)` exists and
/// is outside `#no_wolf_retaliation`.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PlayerCombat {
    /// 客户端上报的运动与当前载具，用于动能接触。 / Reported movement and mount for kinetic contacts.
    pub known_movement: Vec3,
    /// 玩家自己的接触状态，供靠近玩家的生物判断。
    /// The player's contact flags for approaching mobs.
    pub in_water: bool,
    /// 玩家当前是否在细雪中。
    /// Whether the player is in powder snow.
    pub in_powder_snow: bool,
    pub vehicle: Option<EntityUid>,
    /// 玩家自己的 `tickCount`（两个时间戳都按它记）。
    ///
    /// The player's own `tickCount`, the clock of both timestamps.
    pub tick_count: i32,
    pub last_hurt_by_mob: Option<EntityUid>,
    pub last_hurt_by_mob_timestamp: i32,
    pub last_hurt_mob: Option<EntityUid>,
    pub last_hurt_mob_timestamp: i32,
    pub retaliation_damage: bool,
}

impl PlayerView {
    /// 潜行和隐身对可见度的倍率，装备倍率按观察者另算。
    ///
    /// Visibility from sneaking and invisibility, before observer-specific equipment.
    pub fn base_visibility_percent(&self) -> f64 {
        let mut visibility = if self.sneaking { 0.8 } else { 1.0 };
        if self.invisible {
            visibility *= 0.7 * f64::from(mc_bamboo_core::mth::java_max_f32(self.armor_cover, 0.1));
        }
        visibility
    }

    /// 给定观察者类型时的可见度。 / Visibility to the given observer type.
    pub fn visibility_percent(&self, blocks: &dyn BlockView, observer: i32) -> f64 {
        super::mob::equipment::player_visibility(
            blocks,
            self.uid,
            self.base_visibility_percent(),
            observer,
        )
    }

    pub fn eye_y(&self) -> f64 {
        self.position.y + f64::from(self.eye_height)
    }

    pub fn eye_position(&self) -> Vec3 {
        Vec3::new(self.position.x, self.eye_y(), self.position.z)
    }
}

impl BlockView for World<'_> {
    fn debug_intersections(&self) -> bool {
        self.level()
            .game_event_listeners()
            .and_then(|t| t.debug.as_ref())
            .is_some_and(|d| d.intersections)
    }

    fn debug_paths(&self) -> bool {
        self.level()
            .game_event_listeners()
            .and_then(|t| t.debug.as_ref())
            .is_some_and(|d| d.paths)
    }

    fn player_on_climbable(&self, player: &PlayerView) -> bool {
        self.level().player_on_climbable(player)
    }

    fn block_state(&self, pos: BlockPos) -> BlockState {
        World::block_state(self, pos)
    }

    fn with_block_reader(&self, run: &mut dyn FnMut(crate::level::BlockReader<'_>)) {
        World::with_block_reader(self, run);
    }

    fn best_own_or_neighbour_signal(&self, pos: BlockPos) -> i32 {
        World::best_own_or_neighbour_signal(self, pos)
    }

    fn moving_piston_shape(&self, pos: BlockPos) -> Option<Vec<Aabb>> {
        World::moving_piston_shape(self, pos)
    }

    fn shulker_box_shape(&self, pos: BlockPos) -> Option<Aabb> {
        World::shulker_box_shape(self, pos)
    }

    fn fluid_state(&self, pos: BlockPos) -> FluidState {
        World::fluid_state(self, pos)
    }

    fn block_collisions(
        &self,
        box_: Aabb,
        context: CollisionContext,
    ) -> Vec<(BlockPos, Vec<Aabb>)> {
        World::block_collisions(self, box_, context)
    }

    fn append_block_colliders(&self, bounds: Aabb, context: CollisionContext, out: &mut Vec<Aabb>) {
        self.visit_collisions(bounds, context, &mut |_, shapes| {
            out.extend_from_slice(&shapes)
        });
    }

    fn find_supporting_block(
        &self,
        position: Vec3,
        box_: Aabb,
        context: CollisionContext,
    ) -> Option<BlockPos> {
        World::find_supporting_block(self, position, box_, context)
    }

    fn clip_fall_damage_resetting(&self, from: Vec3, to: Vec3) -> bool {
        World::clip_fall_damage_resetting(self, from, to)
    }

    fn clip_collider_source_water(
        &self,
        from: Vec3,
        to: Vec3,
        context: CollisionContext,
    ) -> Option<BlockHit> {
        World::clip_collider_source_water(self, from, to, context)
    }

    fn clip_collider(&self, from: Vec3, to: Vec3, context: CollisionContext) -> Option<BlockHit> {
        World::clip_collider(self, from, to, context)
    }

    fn block_change_stamp(&self) -> u64 {
        self.level().block_change_stamp()
    }

    fn is_face_sturdy(&self, pos: BlockPos, face: Direction, support: SupportType) -> bool {
        World::is_face_sturdy(self, pos, face, support)
    }

    fn has_chunk(&self, chunk: ChunkPos) -> bool {
        self.level().chunk_is_loaded(chunk)
    }

    fn is_loaded(&self, pos: BlockPos) -> bool {
        World::is_loaded(self, pos)
    }

    fn is_in_world_bounds(&self, pos: BlockPos) -> bool {
        World::is_in_world_bounds(self, pos)
    }

    fn min_y(&self) -> i32 {
        World::min_y(self)
    }

    fn max_y(&self) -> i32 {
        World::max_y(self)
    }

    fn sea_level(&self) -> i32 {
        World::sea_level(self)
    }

    fn timelines(&self) -> crate::sky::Timelines {
        self.level().timelines()
    }

    fn dimension(&self) -> &'static mc_bamboo_data::dimension::DimensionFacts {
        World::dimension(self)
    }

    fn motion_blocking_y(&self, pos: BlockPos) -> i32 {
        self.level().heightmap_y(pos)
    }

    fn brightness(&self, layer: LightLayer, pos: BlockPos) -> i32 {
        World::brightness(self, layer, pos)
    }

    fn block_game_rules(&self) -> BlockGameRules {
        World::block_game_rules(self)
    }

    fn fluid_height(&self, fluid: FluidState, pos: BlockPos) -> f32 {
        crate::fluid::height(fluid, self, pos)
    }

    fn world_border(&self) -> WorldBorder {
        World::world_border(self)
    }

    fn any_hopper_in(&self, min: BlockPos, max: BlockPos) -> bool {
        (min.y..=max.y).any(|y| {
            (min.z..=max.z).any(|z| {
                (min.x..=max.x).any(|x| {
                    self.block_state(BlockPos::new(x, y, z))
                        .is_a(mc_bamboo_data::BlockAncestor::HopperBlock)
                })
            })
        })
    }

    fn poi_type_at(&self, pos: BlockPos) -> Option<u8> {
        self.level().poi_type_at(pos)
    }

    fn poi_count_in_range(&self, center: BlockPos, radius: i32, kind: u8, occupancy: u8) -> usize {
        self.level()
            .poi_count_in_range(center, radius, kind, occupancy)
    }

    fn poi_find_closest(
        &self,
        center: BlockPos,
        radius: i32,
        kind: u8,
        occupancy: u8,
        position_filter: &dyn Fn(BlockPos) -> bool,
    ) -> Option<BlockPos> {
        self.level()
            .poi_find_closest(center, radius, kind, occupancy, position_filter)
    }

    fn poi_in_range(
        &self,
        center: BlockPos,
        radius: i32,
        type_mask: u32,
        occupancy: u8,
    ) -> Vec<(u8, BlockPos)> {
        self.level()
            .poi_in_range(center, radius, type_mask, occupancy)
    }

    fn poi_sections_to_village(&self, pos: BlockPos) -> i32 {
        self.level().poi_sections_to_village(pos)
    }

    fn poi_is_close_to_village(&self, pos: BlockPos, sections: i32) -> bool {
        self.level().poi_is_close_to_village(pos, sections)
    }

    fn raid_at(&self, pos: BlockPos) -> Option<crate::entity::raid::RaidView> {
        self.level().raid_at(pos)
    }

    fn locates_structures(&self) -> bool {
        self.level().locates_structures()
    }

    fn dragon_fight(&self) -> Option<crate::entity::mob::ender_dragon::FightView> {
        self.level().dragon_fight_view()
    }

    fn motion_blocking_no_leaves_y(&self, pos: BlockPos) -> i32 {
        self.level().heightmap_no_leaves_y(pos)
    }

    fn chunk_ticks_entities(&self, chunk: ChunkPos) -> bool {
        self.level().chunk_ticks_entities(chunk)
    }

    fn chunk_has_entity_ticking_status(&self, chunk: ChunkPos) -> bool {
        self.level().chunk_has_entity_ticking_status(chunk)
    }

    fn game_time(&self) -> i64 {
        World::game_time(self)
    }

    fn creaking_protector(&self, pos: BlockPos) -> Option<[i32; 4]> {
        use crate::behaviour::misc::creaking_heart_entity::CreakingHeartEntity;
        self.block_entity::<CreakingHeartEntity>(pos)
            .and_then(CreakingHeartEntity::creaking_uuid)
    }

    fn beehives_near(&self, center: BlockPos, radius: i32) -> Vec<BlockPos> {
        World::beehives_near(self, center, radius)
    }

    fn beehive_full(&self, pos: BlockPos) -> bool {
        self.block_entity::<crate::behaviour::machines::beehive_entity::BeehiveEntity>(pos)
            .is_some_and(|hive| hive.is_full())
    }

    fn has_block_entity(&self, pos: BlockPos) -> bool {
        World::has_block_entity(self, pos)
    }

    fn container_open_count(&self, pos: BlockPos) -> i32 {
        self.level().container_open_count(pos)
    }

    fn container_locked(&self, pos: BlockPos) -> bool {
        self.level().container_locked(pos)
    }

    fn container_slots(&self, pos: BlockPos) -> Vec<mc_bamboo_protocol::item::ItemStack> {
        // 精确驱动：`slots_at` 读的是当前世界的容器槽位表（只读、内部可变性记录访问）。
        self.slots_at(pos)
    }

    fn chest_positions_in(
        &self,
        center: BlockPos,
        horizontal: i32,
        vertical: i32,
    ) -> Vec<BlockPos> {
        self.level()
            .chest_positions_in(center, horizontal, vertical)
    }

    fn bees_stay_in_hive(&self, pos: BlockPos) -> bool {
        World::bees_stay_in_hive(self, pos)
    }

    fn for_each_player(&self, visit: &mut dyn FnMut(&PlayerView)) {
        self.level().for_each_player(visit);
    }

    fn player_by_uid(&self, uid: EntityUid) -> Option<PlayerView> {
        self.level().player_view(uid)
    }

    fn player_visibility_equipment(&self, uid: EntityUid) -> [Option<&ItemStack>; 8] {
        self.level().player_visibility_equipment(uid)
    }

    fn player_sleep(&self, uid: EntityUid) -> PlayerSleep {
        let level = self.level();
        PlayerSleep {
            sleeping: level.player_sleeping(uid),
            timer: level.player_sleep_timer(uid),
        }
    }

    fn entity_team(&self, uuid: &[u8; 16]) -> Option<u32> {
        self.level().entity_team(uuid)
    }

    fn team_collision_rule(&self, index: u32) -> i32 {
        self.level().team_collision_rule(index)
    }

    fn team_collisions_restricted(&self) -> bool {
        self.level().team_collisions_restricted()
    }

    fn players_can_harm(&self, attacker: Option<u32>, target: Option<u32>) -> bool {
        self.level().players_can_harm(attacker, target)
    }

    fn teams_allow_damage(&self, attacker: Option<u32>, target: Option<u32>) -> bool {
        self.level().teams_allow_damage(attacker, target)
    }

    fn sky_darken(&self) -> i32 {
        self.level().sky_darken()
    }

    fn villager_activity(&self) -> crate::entity::mob::brain::Activity {
        self.level().villager_activity()
    }

    fn baby_villager_activity(&self) -> crate::entity::mob::brain::Activity {
        self.level().baby_villager_activity()
    }

    fn difficulty(&self) -> i32 {
        self.level().difficulty_id()
    }

    fn can_see_sky(&self, pos: BlockPos) -> bool {
        self.level().can_see_sky(pos)
    }

    fn max_local_raw_brightness(&self, pos: BlockPos, darken: i32) -> i32 {
        self.brightness(LightLayer::Block, pos)
            .max(self.brightness(LightLayer::Sky, pos) - darken)
    }

    fn is_raining(&self) -> bool {
        World::is_raining(self)
    }

    fn is_raining_at(&self, pos: BlockPos) -> bool {
        self.level().is_raining_at(pos)
    }

    fn precipitates_at(&self, pos: BlockPos) -> bool {
        // `Level.precipitationAt`：先看天气、天空和高度图，最后才问群系。
        // `Level.precipitationAt`: weather, sky and heightmap first, the biome last.
        if !World::is_raining(self)
            || !self.level().can_see_sky(pos)
            || self.level().heightmap_y(pos) > pos.y
        {
            return false;
        }
        self.level().precipitation_facts(pos).precipitation != crate::weather::Precipitation::None
    }

    fn is_thundering(&self) -> bool {
        World::is_thundering(self)
    }

    fn snow_golem_melts(&self, pos: BlockPos) -> bool {
        self.level().snow_golem_melts(pos)
    }

    fn is_bright_outside(&self) -> bool {
        self.level().is_bright_outside()
    }

    fn monsters_burn(&self) -> bool {
        self.level().monsters_burn()
    }

    fn clock_ticks(&self) -> i64 {
        self.level().clock_ticks()
    }

    fn effective_difficulty(&self, pos: BlockPos) -> f32 {
        let clock = self.level().clock_ticks();
        crate::sky::effective_difficulty(
            self.level().difficulty_id(),
            clock,
            self.level()
                .inhabited_time(ChunkPos::new(pos.x >> 4, pos.z >> 4)),
            self.level()
                .timelines()
                .moon_brightness_in(self.level().dimension(), clock),
        )
    }

    fn level_random_float(&self) -> f32 {
        self.random().next_float()
    }

    fn compost_layers(
        &self,
        attempt: crate::level::CompostAttempt<'_>,
        _random: Option<&dyn Fn() -> crate::LegacyRandom>,
    ) -> Option<i32> {
        self.level().compost_layers(attempt)
    }

    fn level_random_int(&self, bound: i32) -> i32 {
        self.random().next_int(bound)
    }

    fn level_random_boolean(&self) -> bool {
        self.random().next_boolean()
    }

    fn level_random_double(&self) -> f64 {
        self.random().next_double()
    }

    fn hurt_mob_equipment(
        &self,
        stack: &mut mc_bamboo_protocol::item::ItemStack,
        amount: i32,
    ) -> bool {
        crate::durability::hurt_equipment(stack, amount, self.random())
    }
}

/// 驱动在每刻开头按 uid 升序算好的降频计划。只由刻号、uid、距离和令牌桶决定，
/// 精确和并行两种驱动构造出同一份；豁免由实体自己的 tick 覆盖成全速档。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThrottlePlan {
    pub tier: throttle::Tier,
    /// 这一刻决策（目标选择器、目标、大脑）跑不跑。
    pub decisions_run: bool,
    /// 距离上次决策运行过了几刻（至少 1）。全速档 / 精确模式下恒为 1；
    /// 降频 / 休眠档按这个间隔推进大脑的记忆过期与传感器倒计时。
    ///
    /// Ticks elapsed since the last decision run (at least 1). Always 1 in full-speed /
    /// precise mode; throttled / sleeping brains advance memory expiry and sensor
    /// countdowns by this gap.
    pub decision_gap: i64,
    /// 休眠档每 20 刻的完整 tick 里不主动走动（AI 停摆，物理照跑）。
    pub no_active_move: bool,
    /// 限量唤醒的有效期（绝对刻号）；不大于当前刻号表示没被唤醒。
    pub wake_until: i64,
}

impl ThrottlePlan {
    /// 开关关着、或名单里没有这个实体：官方完整 tick。
    pub const FULL: Self = Self {
        tier: throttle::Tier::Full,
        decisions_run: true,
        decision_gap: 1,
        no_active_move: false,
        wake_until: i64::MIN,
    };
}

/// 实体一刻能用到的全部上下文。精确和并行各有一个实现。
///
/// 读别的实体只能读到 [`EntityPublic`]，访问顺序按 uid 升序。世界随机源不在这里：
/// 意图命令在 [`apply`] 里跑完整逻辑，所有 `level.random` 取数都发生在那里，
/// 两种驱动的取数顺序因此相同。
pub trait EntityCtx {
    /// 当前 tick 的实体 ID。
    fn uid(&self) -> EntityUid;
    /// 只读的方块视图。调用方只在这个方法调用的期间借用，不能跨过 `emit`。
    fn blocks(&self) -> &dyn BlockView;
    /// 驱动给这一刻这个实体算好的降频计划。缺省是完整 tick（精确模式）。
    fn throttle_plan(&self) -> ThrottlePlan {
        ThrottlePlan::FULL
    }
    /// 按 ID 读别的实体的公开数据。自己已经被驱动从表里取出来，查不到是正常的。
    fn other(&self, uid: EntityUid) -> Option<EntityPublic>;
    /// 借用别的实体的公开数据，找到时返回 `true`。热路径里用它省掉整份
    /// [`EntityPublic`] 的克隆。默认退回 [`Self::other`] 的克隆实现；精确和并行
    /// 两种真实驱动都覆盖成直接借用表里的那一行。
    ///
    /// Borrows another entity's public data; `true` when found. Hot paths use it to
    /// avoid cloning a whole [`EntityPublic`]. The default falls back to the cloning
    /// [`Self::other`]; both real drivers override it to borrow the stored row directly.
    fn with_other(&self, uid: EntityUid, visit: &mut dyn FnMut(&EntityPublic)) -> bool {
        match self.other(uid) {
            Some(public) => {
                visit(&public);
                true
            }
            None => false,
        }
    }
    /// 按 ID 读一名玩家（骑手）。不在本岛时返回 `None`。
    ///
    /// Reads one player (a rider) by id. `None` when they are not on this island.
    fn player(&self, uid: EntityUid) -> Option<PlayerView> {
        self.blocks().player_by_uid(uid)
    }

    /// 按持久身份解析本岛可见实体。 / Resolve a visible island entity by UUID.
    fn uid_by_uuid(&self, uuid: &[u8; 16]) -> Option<EntityUid> {
        let uid = self.registered_uid(uuid)?;
        let mut visible = false;
        self.with_other(uid, &mut |entity| visible = !entity.removed);
        visible.then_some(uid)
    }

    /// 当前维度已登记的编号。 / Runtime ID claimed in this dimension.
    fn registered_uid(&self, uuid: &[u8; 16]) -> Option<EntityUid>;

    /// [`Self::with_other`] 读的那张实体表的工作站戳
    /// （[`EntityStore::job_site_stamp`](super::EntityStore::job_site_stamp)）。
    /// 不是直接读实体表的上下文返回 `None`，调用方就不缓存。
    ///
    /// The job-site stamp of the entity table behind [`Self::with_other`]
    /// ([`EntityStore::job_site_stamp`](super::EntityStore::job_site_stamp)). A context
    /// that does not read the table directly returns `None` and callers cache nothing.
    fn job_site_stamp(&self) -> Option<u64> {
        None
    }

    /// 从本岛玩家或实体读取持久身份。 / Read the UUID of a local player or entity.
    fn uuid_of(&self, uid: EntityUid) -> Option<[u8; 16]> {
        let mut uuid = None;
        self.with_other(uid, &mut |other| uuid = Some(other.uuid));
        uuid.or_else(|| self.player(uid)?.uuid)
    }

    /// 这一刻参与 tick 的实体 ID，按 uid 升序。
    fn entity_uids(&self) -> Vec<EntityUid>;
    /// 范围查询，按 uid 升序访问。空间索引查出来之后要排序。
    fn for_each_other_in(&self, area: Aabb, visit: &mut dyn FnMut(&EntityPublic));
    /// 同 [`Self::for_each_other_in`]，但只访问 `types` 里那几种注册表实体类型；
    /// 顺序仍是 uid 升序，结果与全量扫描后过滤完全相同。
    ///
    /// Like [`Self::for_each_other_in`] but only the given registry entity types;
    /// still in ascending uid order, identical to filtering a full scan.
    fn for_each_other_of_types_in(
        &self,
        area: Aabb,
        types: &[i32],
        visit: &mut dyn FnMut(&EntityPublic),
    ) {
        self.for_each_other_in(area, &mut |public| {
            if types.contains(&public.kind.entity_type()) {
                visit(public);
            }
        });
    }
    /// 同 [`Self::for_each_other_in`]，但 `visit` 返回 `true` 才算一个够数的
    /// 结果：挤压上限下推到查询里，凑够 `limit` 个就停止枚举。
    ///
    /// Like [`Self::for_each_other_in`], but only `true` returns count towards
    /// `limit`; the push cap stops enumeration once it has enough candidates.
    fn pushable_others(
        &self,
        area: Aabb,
        limit: usize,
        visit: &mut dyn FnMut(&EntityPublic) -> bool,
    ) {
        let mut seen = 0;
        self.for_each_other_in(area, &mut |public| {
            if seen < limit && visit(public) {
                seen += 1;
            }
        });
    }
    /// 范围查询里只需要 ID 时用这个：不复制公开数据，共享表里那一份。
    fn for_each_other_uid_in(&self, area: Aabb, visit: &mut dyn FnMut(EntityUid));
    /// 这一刻实体表里有没有硬碰撞实体（船、活着的潜影贝）。为假时移动不必查别人的
    /// 碰撞箱；缺省保守地返回真。
    ///
    /// Whether the entity table holds any hard collider (boats, living shulkers)
    /// this tick. When false, movement can skip the collider query; the default
    /// conservatively says true.
    fn any_hard_colliders(&self) -> bool {
        true
    }
    /// 提交一条对外影响。精确模式当场落地，并行模式进缓冲。
    ///
    /// `me` 是发出者的完整视图；落地函数可以直接改它，tick 函数在 `emit` 之后
    /// 看到的就是改完的自己。tick 函数不能根据 `emit` 之后自己的状态分支。
    fn emit(&mut self, command: Command, me: &mut Entity);
    /// 精确驱动在本次伤害返回前生成；并行驱动在串行落地时访问世界。
    /// Spawn before returning the hit in precise mode, or at serial commit in parallel mode.
    fn reinforce_zombie(
        &mut self,
        me: &mut Entity,
        _mob: &mut super::mob::Mob,
        target: EntityUid,
        valid: bool,
    ) {
        self.emit(Command::ReinforceZombie { target, valid }, me);
    }

    /// 精确驱动直接施加伤害；并行驱动在命令落地时按实际结果发送反馈。
    /// The exact driver returns hit feedback immediately, the parallel driver emits it at commit.
    fn spear_hits(
        &mut self,
        hits: super::mob::spear::Hits,
        me: &mut Entity,
        _mob: &mut super::mob::Mob,
    ) -> bool {
        self.emit(Command::SpearHits(Box::new(hits)), me);
        false
    }

    /// 打出这次伤害的物品，伤害事件的监听方问到时才取。算阶段只有挂在线程上的。
    /// The item behind this damage, fetched when a listener of a damage event asks. During
    /// compute only one hanging on the thread is known.
    fn attacking_item(&self, source: &super::mob::DamageSource) -> Option<ItemStack> {
        super::hooks::lent_weapon(source.direct?)
    }

    /// 认领羊驼队尾。并行模式推迟到落地，返回 None。
    /// Claim a llama tail, returning None when deferred until parallel commit.
    fn claim_caravan_tail(&mut self, me: &mut Entity, head: EntityUid) -> Option<bool> {
        self.emit(Command::JoinCaravan { head }, me);
        None
    }

    /// 读档时取得绳结；并行算阶段缺少绳结时交给提交阶段创建并重连。
    /// Resolves a saved knot, deferring creation and attachment to parallel commit if needed.
    fn restore_leash_knot(&mut self, pos: BlockPos, me: &mut Entity) -> Option<EntityUid> {
        let mut found = None;
        let center = super::leash_knot::knot_position(pos);
        self.for_each_other_in(
            Aabb::new(
                center.x - 1.0,
                center.y - 1.0,
                center.z - 1.0,
                center.x + 1.0,
                center.y + 1.0,
                center.z + 1.0,
            ),
            &mut |entity| {
                if matches!(entity.kind, super::KindPublic::LeashKnot{pos: p, ..} if p == pos) {
                    found = Some(entity.uid);
                }
            },
        );
        if found.is_none() {
            self.emit(Command::RestoreLeashKnot(pos), me);
        }
        found
    }

    /// 当场生成商人交易表（`getOffers()` 的懒生成）。精确驱动转给世界；并行驱动生成不了，
    /// 返回 `None`，调用方改发 [`Command::GenerateMerchantOffers`] 在提交阶段补上。
    ///
    /// Generate a merchant's offers on the spot (the lazy `getOffers()`). The precise driver
    /// asks the world; the parallel driver cannot and returns `None`, so the caller emits
    /// [`Command::GenerateMerchantOffers`] to fill them in at commit.
    fn merchant_offers(
        &mut self,
        _request: &crate::entity::mob::villager::MerchantOffersRequest,
    ) -> Option<Vec<mc_bamboo_protocol::merchant::MerchantOffer>> {
        None
    }

    /// 精确驱动当场尝试进入；并行驱动在提交阶段按实体顺序争用门。
    ///
    /// Enter immediately in the precise driver, or compete for the gateway
    /// in entity order at commit in the parallel driver.
    fn enter_end_gateway(
        &mut self,
        _pos: BlockPos,
        _delay: crate::portal_travel::DelayKind,
    ) -> bool {
        false
    }
    /// 生物打一名玩家（官方 `Mob.doHurtTarget` 里的 `target.hurtServer`），返回 `wasHurt`。
    ///
    /// 精确驱动当场落地，返回真实结果；并行驱动缓冲成 [`Command::HurtPlayer`]，
    /// 一律按打中算（性能模式的已知差异）。
    ///
    /// `attacker` 是打人的生物这一刻完整的公开数据（tick 期间 `me.kind` 被临时取走，
    /// 死亡消息要从这里拿名字和 UUID）。
    ///
    /// A mob hits a player. The precise driver applies it at once and returns the real
    /// `wasHurt`; the parallel driver buffers a command and reports a hit.
    fn hurt_player(
        &mut self,
        target: EntityUid,
        source: crate::entity::mob::DamageSource,
        amount: f32,
        me: &mut Entity,
        attacker: &EntityPublic,
    ) -> bool {
        let _ = attacker;
        self.emit(
            Command::HurtPlayer {
                target,
                source,
                amount,
            },
            me,
        );
        true
    }

    /// 同 [`EntityCtx::hurt_player`]，另外交回玩家举盾挡下时要给攻击者
    /// `blockedByItem` 的事实。并行驱动拿不到挡没挡（已知差异），一律是 `None`。
    ///
    /// Like [`EntityCtx::hurt_player`], also returning what the attacker's
    /// `blockedByItem` needs when the player's shield stopped the blow. The parallel
    /// driver cannot know (a known difference) and always reports `None`.
    fn hurt_player_blocked(
        &mut self,
        target: EntityUid,
        source: crate::entity::mob::DamageSource,
        amount: f32,
        me: &mut Entity,
        attacker: &EntityPublic,
    ) -> (bool, Option<crate::level::ItemBlocked>) {
        (self.hurt_player(target, source, amount, me, attacker), None)
    }

    /// 生物近战打表里的另一只生物（`Mob.doHurtTarget` 的 `hurtServer`），返回 `wasHurt`。
    /// 精确驱动当场落地；并行驱动缓冲成 [`Command::HurtMob`] 并返回 `None`，伤害来源带着
    /// [`crate::entity::mob::DamageSource::post_attack`] 时落地阶段补跑命中后的附魔效果。
    ///
    /// A mob's melee hit on another mob in the table (`Mob.doHurtTarget`'s `hurtServer`),
    /// returning `wasHurt`. The precise driver lands it at once; the parallel driver buffers a
    /// [`Command::HurtMob`] and returns `None`, and when the source carries
    /// [`crate::entity::mob::DamageSource::post_attack`] the commit runs the post-attack
    /// enchantment effects.
    fn hurt_mob_now(
        &mut self,
        target: EntityUid,
        source: crate::entity::mob::DamageSource,
        amount: f32,
        on_hit: Option<super::mob::effects::EffectInstance>,
        me: &mut Entity,
    ) -> Option<bool> {
        self.emit(
            Command::HurtMob {
                target,
                source,
                amount,
                on_hit,
            },
            me,
        );
        None
    }

    /// 精确驱动当场借出世界跑 `run`，返回真；并行驱动的算阶段没有世界，什么也不跑，返回假。
    /// 命中后的附魔效果要在攻击者还拿在手里时碰被打者和世界随机数，靠它。
    ///
    /// The precise driver lends the world to `run` at once and returns true; the parallel
    /// driver's compute phase has no world, runs nothing and returns false. Post-attack
    /// enchantment effects use it to reach the victim and the level random while the attacker
    /// is still held.
    fn with_world(&mut self, _run: &mut dyn FnMut(&mut World<'_>)) -> bool {
        false
    }
}

/// 下落方块「算」阶段得到的落地判定事实，随命令带进落地阶段。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LandFacts {
    pub pos: BlockPos,
    pub current_state: BlockState,
    pub is_concrete: bool,
    pub stuck_in_water: bool,
}

/// 一条对外影响，按「意图」而不是底层操作划分。
///
/// 底层操作（写方块、发事件、生成实体、取世界随机数）都在 [`apply`] 的内部发生。
/// 给以后生物和 AI 预留的命令名：`ChangeBlock`、`TriggerBlock`、
/// `Spawn`、`Remove`、`ScheduleTick`、`Depart`。这次不实现。
#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    /// 按实体顺序汇入本岛的观察记录。 / Merge debug observations in entity order.
    DebugIntersection(crate::game_event::registry::DebugEvent),
    /// 骑乘移动中本实体刚产生的事件。 / Events produced by this entity during mounted movement.
    RidingEvents(Vec<super::mob::MobEvent>),
    /// 乘客按自身的摔落规则结算。 / Apply each passenger's own fall rules.
    PassengerFall {
        target: EntityUid,
        distance: f64,
        multiplier: f32,
        kind: super::mob::DamageKind,
    },
    /// 同一刻矛接触的所有目标。 / All contacts from one spear use tick.
    SpearHits(Box<super::mob::spear::Hits>),
    /// `AbstractBoat.tickBubbleColumn` 的气泡柱冲量：广播实体事件（71/72），
    /// down 方向还要 `ejectPassengers()`，把甩下来的乘客交给游戏层。
    ///
    /// `AbstractBoat.tickBubbleColumn`: broadcast an entity event (71/72) and,
    /// for a downward column, eject the passengers.
    BoatBubbleEvent {
        event: u8,
        ejected: Vec<EntityUid>,
    },
    /// `AbstractBoat.tick` 第 9 步的 `entity.startRiding(this)`，发出者是船。落地时复核后
    /// 才挂两边，见 [`super::boat::board_at_commit`]；上不了船时 `push` 是算阶段的推挤参数
    /// （对方位置、船自己能否被推回），没有就是高度门控不让推。
    ///
    /// `AbstractBoat.tick`'s `entity.startRiding(this)`, issued by the boat. Both sides are
    /// linked after the recheck at commit, see [`super::boat::board_at_commit`]; when boarding
    /// fails, `push` holds the compute-time push arguments (the other's position and whether
    /// the boat itself is pushed back), or none when the height gate forbids the push.
    BoardBoat {
        passenger: EntityUid,
        push: Option<(Vec3, bool)>,
    },
    /// 生物（me）自己骑上去：`LivingEntity.startRiding(vehicle)`（`force = false`）。
    /// 猪灵 `Mount` 用；`Piglin.startRiding` 换载具那一步已经在发出前做完。
    ///
    /// The mob (me) mounts: `LivingEntity.startRiding(vehicle)` with `force = false`. Used by
    /// the piglin `Mount`; `Piglin.startRiding`'s vehicle swap is done before emitting.
    MobStartRiding {
        vehicle: EntityUid,
    },
    /// 生物（me）下来：`LivingEntity.stopRiding()`，按载具的
    /// `getDismountLocationForPassenger` 落位。
    ///
    /// The mob (me) gets off: `LivingEntity.stopRiding()`, landing at the vehicle's
    /// `getDismountLocationForPassenger`.
    MobStopRiding,
    /// 生物（me）在自己的 tick 里已经断开了自己这一侧（`unRide` 后马上换位置的瞬移）：
    /// 落地时只从载具的乘客名单里摘掉，并在载具位置发 `ENTITY_DISMOUNT`，不再挪位置。
    ///
    /// The mob (me) already let go of its own side in its tick (a teleport right after
    /// `unRide`): drop it from the vehicle's passenger list and post `ENTITY_DISMOUNT` at the
    /// vehicle, without moving the mob.
    LeaveVehicle {
        vehicle: EntityUid,
    },
    /// `ShoulderRidingEntity.setEntityOnShoulder`：这只鹦鹉（me）落到玩家肩上。
    /// 落地先按 [`World::claim_shoulder`] 复核还有没有空肩，有就把整只鹦鹉的 NBT 交给
    /// 游戏层，随后把鹦鹉从世界移除；没有就留在世界里。
    ///
    /// `ShoulderRidingEntity.setEntityOnShoulder`: this parrot (me) perches on a
    /// player's shoulder. Landing rechecks a free shoulder with [`World::claim_shoulder`];
    /// when one is left the whole parrot goes to the game layer as NBT and leaves the
    /// world, otherwise it stays.
    SetEntityOnShoulder {
        player: EntityUid,
        /// 落地前的 `saveWithoutId` NBT（含 `id`）。目标里才有完整的鹦鹉状态；
        /// `apply` 拿到的 `me` 在 tick 期间是占位实体，不能再序列化。
        ///
        /// The `saveWithoutId` tag (including `id`) taken in the goal, where the
        /// full parrot state is available; `apply` only sees a placeholder `me`.
        tag: mc_bamboo_nbt::Tag,
    },
    /// 实体移动 / 死亡等发出的游戏事件。并行驱动攒到落地阶段按 uid 顺序投递。
    GameEvent {
        event: crate::game_event::GameEvent,
        position: Vec3,
        context: crate::game_event::dispatch::EventContext,
    },
    ShootMobArrow {
        position: Vec3,
        direction: Vec3,
        owner_uuid: [u8; 16],
        weapon: ItemStack,
        ammo: ItemStack,
        difficulty: i32,
        /// `Stray.getArrow` / `Bogged.getArrow` 加的效果：（效果 ID，时长）。
        ///
        /// The effect added by `Stray.getArrow` / `Bogged.getArrow`: (effect id, duration).
        effect: Option<(i32, i32)>,
        /// `WitherSkeleton.getArrow` 点燃箭。
        ///
        /// `WitherSkeleton.getArrow` sets the arrow on fire.
        ignite: bool,
    },
    ArrowImpact {
        block: Option<BlockHit>,
        hits: Vec<super::arrow::ArrowEntityHit>,
        end: Vec3,
    },
    /// `Llama.spit` 生成口水（`Projectile.spawnProjectileUsingShoot`）。
    ///
    /// `Llama.spit` spawns a spit (`Projectile.spawnProjectileUsingShoot`).
    ShootLlamaSpit(super::spit::SpitShot),
    /// `Drowned.performRangedAttack`：溺尸朝目标扔一支不可捡的三叉戟。
    ///
    /// `Drowned.performRangedAttack`: a drowned throws a non-pickupable trident.
    ShootTrident(super::arrow::TridentShot),
    /// `LlamaSpit.onHitEntity`：口水打到一个实体。
    ///
    /// `LlamaSpit.onHitEntity`: the spit hit an entity.
    SpitHit(super::spit::SpitHit),
    /// `EvokerAttackSpellGoal.createSpellEntity`：召唤一颗尖牙。
    ///
    /// `EvokerAttackSpellGoal.createSpellEntity`: spawn one fang.
    SpawnFangs {
        position: mc_bamboo_core::Vec3,
        y_rot: f32,
        delay: i32,
        owner: EntityUid,
        owner_uuid: [u8; 16],
    },
    /// `EvokerSummonSpellGoal.performSpellCasting`：召唤三只恼鬼。
    ///
    /// `EvokerSummonSpellGoal.performSpellCasting`: summon three vexes.
    SummonVex {
        summons: Vec<super::mob::vex::VexSummon>,
        owner: EntityUid,
        owner_uuid: [u8; 16],
    },
    /// `EvokerWololoSpellGoal.performSpellCasting`：把一只羊染红。
    ///
    /// `EvokerWololoSpellGoal.performSpellCasting`: dye one sheep red.
    SheepSetColor {
        target: EntityUid,
        color: i32,
    },
    /// `OfferFlowerGoal.stop` 举满了花：把虞美人交给对象（`area` 是铁傀儡的外扩盒），
    /// 收不收看对象落地时的状态。
    ///
    /// `OfferFlowerGoal.stop` after the full offer: hand the poppy to the target (`area` is
    /// the golem's inflated box); whether it is taken depends on the target when this lands.
    IronGolemGift {
        target: EntityUid,
        area: Aabb,
    },
    /// `IllusionerBlindnessSpellGoal.performSpellCasting`：给目标挂致盲。
    ///
    /// `IllusionerBlindnessSpellGoal.performSpellCasting`: blind the target.
    BlindTarget {
        target: EntityUid,
        effect: i32,
        duration: i32,
    },
    /// 鸡蛋这一刻撞到东西：`ThrownEgg.onHit`（打目标、孵小鸡、碎掉）。
    ///
    /// The egg hit something this tick: `ThrownEgg.onHit` (hurt, hatch, break).
    EggImpact {
        hit: super::thrown_egg::EggHit,
    },
    /// 将存活珍珠的续票交给所属维度。 / Renew a surviving pearl's ticket in its dimension.
    PearlTicket {
        owner: [u8; 16],
        chunk: mc_bamboo_core::ChunkPos,
    },
    /// 玩家 / 雪傀儡 / 发射器扔出的一枚 `ThrowableItemProjectile`。
    ///
    /// A `ThrowableItemProjectile` thrown by a player, snow golem or dispenser.
    ThrowThrowable {
        shot: Box<super::thrown_egg::EggShot>,
    },
    /// 铁傀儡命中后把目标抛起来：`setDeltaMovement(add(0, 0.4 * (1 - resistance), 0))`。
    ///
    /// An iron golem's hit lifts the target by `0.4 * (1 - knockback resistance)`.
    LiftMob {
        target: EntityUid,
        lift: f64,
    },
    /// 雪傀儡脚下四角铺一层雪。
    ///
    /// A snow golem places a snow layer at the four cells under its feet.
    PlaceSnowTrail {
        cells: Vec<BlockPos>,
    },
    /// `Creaking.hurtServer` 打到绑定嘎枝：心放树脂 / 连线，不掉血。
    CreakingHeartHurt {
        home: BlockPos,
    },
    /// 附魔 `replace_disk`（冰霜行者）：把算阶段选中的格子逐格 `setBlockAndUpdate` 成 `state`，
    /// 写成功时以穿戴者为来源发 `trigger_game_event`。
    ///
    /// Enchantment `replace_disk` (frost walker): `setBlockAndUpdate` each cell picked in the
    /// compute phase to `state`, emitting `trigger_game_event` from the wearer on success.
    EnchantmentReplaceCells {
        cells: Vec<BlockPos>,
        state: BlockState,
        game_event: Option<crate::game_event::GameEvent>,
    },
    /// `Entity.sendBubbleColumnParticles`：在气泡柱这一格的上面发粒子，取 8 次世界随机数。
    /// 并行模式落地时才取，次数不变。
    ///
    /// `Entity.sendBubbleColumnParticles`: particles above this bubble-column cell, drawing
    /// eight level-random doubles; the parallel driver draws them at commit, same count.
    BubbleColumnParticles {
        pos: BlockPos,
    },
    /// 附魔 `replace_block` / `set_block_properties`：`setBlockAndUpdate` 写进去，成功时以穿戴者
    /// 为来源在方块中心发 `trigger_game_event`。谓词和「状态没变」在算阶段已经判过。
    ///
    /// Enchantment `replace_block` / `set_block_properties`: `setBlockAndUpdate`, then on
    /// success emit `trigger_game_event` at the block centre sourced by the wearer. The
    /// predicate and the unchanged-state check ran in the compute phase.
    EnchantmentSetBlock {
        pos: BlockPos,
        state: BlockState,
        game_event: Option<crate::game_event::GameEvent>,
    },
    /// 附魔 `spawn_particles`：参数在算阶段从实体随机源取好，这里只发包。
    ///
    /// Enchantment `spawn_particles`: the arguments were drawn from the entity random in the
    /// compute phase; this only sends the packet.
    EnchantmentParticles {
        particle: mc_bamboo_data::enchantment::Particle,
        position: Vec3,
        velocity: Vec3,
        speed: f32,
    },
    /// 附魔 `play_sound`：音量、音高在算阶段取好。
    ///
    /// Enchantment `play_sound`: volume and pitch were drawn in the compute phase.
    EnchantmentSound {
        sound: mc_bamboo_data::variant::SoundRef,
        position: Vec3,
        source: mc_bamboo_data::sounds::SoundSource,
        volume: f32,
        pitch: f32,
    },
    /// 附魔 `summon_entity`：在 `position` 生成 `entities` 里的一种。
    ///
    /// Enchantment `summon_entity`: spawn one of `entities` at `position`.
    EnchantmentSummon {
        entities: mc_bamboo_data::enchantment::HolderSet,
        join_team: bool,
        position: Vec3,
    },
    /// 扔出的药水这一刻撞到东西：`AbstractThrownPotion.onHit`。
    ///
    /// The splash potion hit something this tick: `AbstractThrownPotion.onHit`.
    /// `AreaEffectCloud.serverTick` 每 5 刻给受害者挂效果的那一段。
    ///
    /// The every-five-ticks effect pass of `AreaEffectCloud.serverTick`.
    AreaEffectCloudApply,
    /// 小火球这一刻命中了，落地时走 `hitTargetOrDeflectSelf` → `onHit`。
    ///
    /// The small fireball hit something this tick; lands through `hitTargetOrDeflectSelf`.
    SmallFireballImpact(super::small_fireball::FireballHit),
    /// `BlazeAttackGoal` 射出一枚小火球。
    ///
    /// `BlazeAttackGoal` fires one small fireball.
    ShootSmallFireball(Box<super::small_fireball::FireballShot>),
    /// `GhastShootFireballGoal` 射出一枚大火球。
    ///
    /// `GhastShootFireballGoal` fires one large fireball.
    ShootLargeFireball {
        shot: Box<super::small_fireball::FireballShot>,
        explosion_power: i32,
    },
    /// 大火球这一刻命中了，落地时走 `hitTargetOrDeflectSelf` → `LargeFireball.onHit`。
    ///
    /// The large fireball hit something this tick; lands through `hitTargetOrDeflectSelf`
    /// → `LargeFireball.onHit`.
    LargeFireballImpact(super::small_fireball::FireballHit),
    /// 生成一朵造好的区域效果云（苦力怕爆炸后的 `spawnLingeringCloud`）。
    ///
    /// Spawns a ready-made area effect cloud (a creeper's `spawnLingeringCloud`).
    SpawnAreaEffectCloud(Box<Entity>),
    SplashPotionImpact {
        hit: super::splash_potion::SplashHit,
    },
    /// 闪电这一刻的落地事实：引火、铜除锈、命中实体。
    ///
    /// One lightning tick: fires, copper cleaning and entity hits.
    LightningTick(LightningTick),
    /// `OminousItemSpawner.tickServer`：预警音、掉物 / 投射物、3021 和游戏事件。
    ///
    /// One ominous item spawner tick: warning sound, drop / shot, 3021 and game event.
    OminousItemSpawnerTick(super::ominous_item_spawner::SpawnerTick),
    /// `EyeOfEnder.tick` 到点：死亡音效、掉物品或 2003 碎裂事件。
    ///
    /// `EyeOfEnder.tick` expiry: death sound, dropped item or 2003 shatter event.
    EyeOfEnderFinish(super::eye_of_ender::EyeOfEnderFinish),
    /// `EndCrystal.tick`：末地里水晶所在的空气格放火。
    ///
    /// `EndCrystal.tick`: fire in the crystal's air cell in the end.
    EndCrystalFire {
        pos: BlockPos,
    },
    /// 风弹这一刻命中：`AbstractWindCharge.onHitBlock` / `onHitEntity` 的爆炸。
    WindChargeImpact(super::wind_charge::WindChargeHit),
    /// `AbstractWindCharge.tick`：飞出 `getMaxY() + 30` 后在原地 `explode(position())`。
    ///
    /// `AbstractWindCharge.tick`: above `getMaxY() + 30` it runs `explode(position())` in place.
    WindChargeBurst,
    /// `WitherBoss.performRangedAttack`：射出一枚凋灵之首。
    ///
    /// `WitherBoss.performRangedAttack`: fire one wither skull.
    ShootWitherSkull(Box<super::wither_skull::WitherSkullShot>),
    /// 凋灵之首这一刻命中：`WitherSkull.onHitEntity` 的伤害 / 凋零效果和 `onHit` 的爆炸。
    ///
    /// A wither skull hit this tick: damage / wither effect of
    /// `WitherSkull.onHitEntity` and the blast of `onHit`.
    WitherSkullImpact(super::wither_skull::WitherSkullHit),
    /// `DragonStrafePlayerPhase` 射出一枚龙息弹。
    ///
    /// `DragonStrafePlayerPhase` fires one dragon fireball.
    ShootDragonFireball(Box<super::dragon_fireball::DragonFireballShot>),
    /// 龙息弹这一刻命中：`DragonFireball.onHit`（打中射手时接着飞，否则放龙息云、消失）。
    ///
    /// A dragon fireball hit this tick: `DragonFireball.onHit`.
    DragonFireballImpact(super::dragon_fireball::DragonFireballHit),
    /// `EnderDragon.checkWalls`：这些格子 `removeBlock(pos, false)`，然后在 `event` 发 2008
    /// 号世界事件。
    ///
    /// `EnderDragon.checkWalls`: remove these blocks, then level event 2008.
    DragonBreakBlocks {
        blocks: Vec<BlockPos>,
        event: BlockPos,
    },
    /// `DragonSittingFlamingPhase` 喷出的龙息云（半径 5、200 刻、瞬间伤害、药效四分之一）。
    ///
    /// The dragon-breath cloud of `DragonSittingFlamingPhase`.
    DragonFlame {
        dragon: EntityUid,
        dragon_uuid: [u8; 16],
        position: Vec3,
    },
    /// `DragonSittingFlamingPhase.end`：收回这条龙喷出去的那朵云。
    ///
    /// `DragonSittingFlamingPhase.end`: discard the dragon's flame cloud.
    DiscardDragonFlame {
        dragon: EntityUid,
    },
    /// `entity.igniteForSeconds(1)`（坐着的龙把打来的箭 / 风弹点着）。
    ///
    /// `entity.igniteForSeconds(1)` on an arrow or wind charge.
    IgniteEntity {
        target: EntityUid,
        ticks: i32,
    },
    /// `EnderDragonFight.updateDragon`（血条进度、龙有名字时血条改名），`killed` 时接着
    /// `setDragonKilled`。
    ///
    /// `EnderDragonFight.updateDragon` (bar progress, the bar renamed after a
    /// named dragon), then `setDragonKilled` when `killed`.
    DragonFightUpdate {
        uuid: [u8; 16],
        progress: f32,
        name: Option<mc_bamboo_nbt::Tag>,
        killed: bool,
    },
    /// `ShulkerAttackGoal.tick`：`addFreshEntity(new ShulkerBullet(level, this, target, axis))`。
    ///
    /// `ShulkerAttackGoal.tick`: `addFreshEntity(new ShulkerBullet(level, this, target, axis))`.
    ShootShulkerBullet(super::shulker_bullet::BulletShot),
    /// 潜影弹这一刻命中：`onHitEntity` 的伤害 / 漂浮，或 `onHitBlock` 的粒子和音效。
    ///
    /// A shulker bullet hit this tick: the damage / levitation of `onHitEntity` or
    /// the particles and sound of `onHitBlock`.
    ShulkerBulletHit(super::shulker_bullet::BulletHit),
    /// 命中旋风人时在其位置播反弹音效。
    /// Play the deflection sound at the breeze.
    BreezeDeflectSound(EntityUid, Vec3),
    /// 浮漂挂住可转向投射物前命中它。
    /// A fishing hook strikes a redirectable projectile before attaching.
    RedirectProjectile(EntityUid),
    /// `FishingHook.onHitBlock` 里的 `Projectile.onHitBlock`：浮漂打中的方块按
    /// `BlockState.onProjectileHit` 反应（紫水晶响一声）。速度和位置是命中那一刻的，
    /// 并行驱动落地时浮漂已经挪过了。
    ///
    /// `Projectile.onHitBlock` inside `FishingHook.onHitBlock`: the block the hook struck
    /// reacts through `BlockState.onProjectileHit` (amethyst chimes). Velocity and position are
    /// as of the hit, since the hook has already moved by the parallel driver's commit.
    FishingHookHitBlock {
        hit: crate::context::BlockHit,
        delta: Vec3,
        position: Vec3,
    },
    /// `Shulker.onPeekAmountChange`：张开的壳把这些实体按 `MoverType.SHULKER` 推开。
    ///
    /// `Shulker.onPeekAmountChange`: the opening lid moves these entities with
    /// `MoverType.SHULKER`.
    ShulkerPush {
        area: Aabb,
        movement: Vec3,
    },
    /// `Shulker.hitByShulkerBullet` 抽中复制：在原位置生成一只同色的潜影贝。
    ///
    /// `Shulker.hitByShulkerBullet` rolled a duplicate: a same-coloured shulker at
    /// the old position.
    DuplicateShulker {
        position: Vec3,
        color: i8,
    },
    /// 烟花火箭这一刻爆炸：`FireworkRocketEntity.explode`（实体事件 17、伤害、消失）。
    ///
    /// A firework rocket exploding this tick: `FireworkRocketEntity.explode`
    /// (entity event 17, damage, discard).
    FireworkRocketExplode {
        hit: Option<super::firework_rocket::FireworkHit>,
    },
    /// 烟花火箭第一刻的发射音 `entity.firework_rocket.launch`。
    ///
    /// The launch sound on the firework's first tick.
    FireworkRocketLaunch {
        position: Vec3,
    },
    /// 钓鱼浮漂在 `catchingFish` 里产生的粒子和溅水音。
    ///
    /// Particle and splash-sound side effects from `FishingHook.catchingFish`.
    FishingEffects(Vec<super::fishing_hook::FishingEffect>),
    /// `FireworkRocketEntity.tick` 附着分支给滑翔玩家算出的新速度：官方
    /// `attachedToEntity.setDeltaMovement(...)`。玩家由客户端驱动，服务端只把
    /// 这份速度落到玩家的速度字段，移动校验的 `expected` 会读到它。
    ///
    /// The new velocity the attached branch of `FireworkRocketEntity.tick` computes for a
    /// gliding player: vanilla `attachedToEntity.setDeltaMovement(...)`. The client drives
    /// movement; the server just lands this velocity on the player's field, which the
    /// movement check reads as its `expected` term.
    SetPlayerDelta {
        target: crate::entity::EntityUid,
        delta: Vec3,
    },
    /// 生成一枚烟花火箭。`CelebrateVillagersSurvivedRaid` 的庆祝烟花以后从这里走；
    /// 现在没有调用方，是给 raid-1c 留的接口。
    ///
    /// Spawn a firework rocket. The raid victory celebration will emit this once
    /// raid-1c lands; there is no caller yet, so it is the interface for that work.
    SpawnFireworkRocket(Box<super::firework_rocket::FireworkShot>),
    /// `Breeze.Shoot`：朝目标射出一枚旋风人风弹。
    ShootBreezeWindCharge(Box<super::wind_charge::WindChargeShot>),
    /// 骷髅陷阱马被玩家触发：视觉闪电和四名骷髅骑士。
    ///
    /// A skeleton trap triggered by a player: a visual bolt and four riders.
    SkeletonTrap(TrapSpawn),
    /// 女巫扔一瓶药水：`Projectile.spawnProjectileUsingShoot`。
    ///
    /// The witch throws one potion: `Projectile.spawnProjectileUsingShoot`.
    ThrowSplashPotion {
        shot: Box<super::splash_potion::SplashShot>,
    },
    /// 生物的弩 `CrossbowItem.performShooting`：装着的箭和烟花火箭逐支生成、射出。
    ///
    /// A mob's crossbow `CrossbowItem.performShooting`: spawn and shoot each loaded arrow or
    /// firework rocket.
    ShootCrossbow {
        shots: Vec<super::mob::crossbow::CrossbowShot>,
    },
    /// `Raider.HoldGroundAttackGoal` 的喊话：同伴 `setTarget(target)`，`stop` 那次还
    /// `setAggressive(true)`。
    ///
    /// The shout of `Raider.HoldGroundAttackGoal`: allies `setTarget(target)`, and the
    /// `stop` call also does `setAggressive(true)`.
    RaiderShout {
        others: Vec<EntityUid>,
        target: EntityUid,
        aggressive: bool,
    },
    /// `LongDistancePatrolGoal` 的队长给同伴 `setPatrolTarget(pathTarget)`。
    ///
    /// A patrol leader's `setPatrolTarget(pathTarget)` on its companions.
    SetPatrolTarget {
        others: Vec<EntityUid>,
        target: BlockPos,
    },
    /// TNT 引信归零：整段爆炸，包括射线、洗牌、逐格破坏、连锁点燃、掉落和伤害物品。
    Explode {
        used_portal: bool,
        center: Vec3,
        radius: f32,
        /// 发出者（点燃的 TNT）这一刻的公开数据：它已经被 `discard` 出表，
        /// 死亡消息要靠它拿 `entity.minecraft.tnt` 的显示名和 `show_entity`。
        ///
        /// The emitter (primed TNT) public data: it has been discarded from the table,
        /// so the death message needs it for the `entity.minecraft.tnt` name and `show_entity`.
        source: Box<EntityPublic>,
        /// 点燃它的活体（打火石点着的玩家），没有就是 `None`。
        ///
        /// The living entity that lit it (a player with flint and steel), if any.
        owner: Option<EntityUid>,
        /// 点燃者的 UUID，见 [`super::mob::DamageSource::owner_credit`]。
        /// The igniter's UUID, see [`super::mob::DamageSource::owner_credit`].
        owner_uuid: Option<[u8; 16]>,
    },
    /// 生物引发的爆炸（`Level.ExplosionInteraction.MOB`）：射线、伤害生物和玩家、
    /// 按 `mobGriefing` 破坏方块。发出者就是爆炸的来源实体。
    ///
    /// A mob-caused explosion (`Level.ExplosionInteraction.MOB`): rays, damage to mobs and
    /// players, and block damage under `mobGriefing`. The emitter is the source entity.
    ExplodeMob {
        center: Vec3,
        radius: f32,
        /// 来源生物这一刻的公开数据：它正在 tick，`me.kind` 是占位，死亡消息要靠它拿名字。
        ///
        /// The source mob's public data: it is mid-tick with a placeholder `me.kind`, and
        /// death messages need its name.
        source: Box<EntityPublic>,
    },
    /// 硫磺方块怪引信归零的爆炸（`mobGriefing ? TNT : NONE`，见
    /// [`World::explode_sulfur_cube`]）。发出者就是爆炸的来源实体。
    ///
    /// A sulfur cube's fuse explosion (`mobGriefing ? TNT : NONE`, see
    /// [`World::explode_sulfur_cube`]). The emitter is the source entity.
    ExplodeSulfurCube {
        center: Vec3,
        radius: f32,
        /// `ExplosionData.causesFire`。
        fire: bool,
        /// 同 [`Command::ExplodeMob`] 的 `source`。 / As `source` of [`Command::ExplodeMob`].
        source: Box<EntityPublic>,
    },
    /// 下落方块这一刻的落地判定和后果：能不能放回去、发 1031 还是 1029、
    /// 要不要掉成物品、自己消不消失。需要 `&mut World` 的只读判定也在这里。
    ///
    /// 位置、当前状态、是否浸水这些是「算」阶段用自己这一刻的移动算出来的只读事实，
    /// 不是世界写入；带在命令里，落地阶段不用重算（混凝土粉末的水源射线要用旧位置）。
    LandFallingBlock {
        data: FallingBlock,
        entity_drops: bool,
        land: LandFacts,
    },
    /// 与附近的物品合并。候选 ID 按 uid 升序，落地时重新读双方当前状态。
    MergeWithNeighbours {
        others: Vec<EntityUid>,
    },
    /// 漏斗吸取：跑 `HopperBlock.entityInside` 的整段，写容器也写自己。
    SuckIntoHopper,
    /// `Entity.spawnAtLocation`：生成一件掉落物。
    DropItem {
        stack: ItemStack,
    },
    /// 非活体在细雪中移动产生的一片雪花。
    /// One snowflake from a nonliving entity moving in powder snow.
    Snowflake(super::powder_snow::Snowflake),
    /// 潜影弹受伤时的声音和粒子。
    /// Sound and particles from a shulker bullet taking damage.
    HurtShulkerBullet {
        pos: Vec3,
        silent: bool,
    },
    /// 载具已经在本刻承受伤害，这里按顺序发事件、掉落和下车。
    /// The vehicle has taken the hit locally; publish events, drops and dismounts in order.
    VehicleDamage {
        hit: crate::world::VehicleDamage,
        kind: super::mob::DamageKind,
        pos: Vec3,
    },
    /// `level.playSound(null, x, y, z, sound, source, volume, pitch)`：已经算好音高（随机数在
    /// tick 里按官方顺序取过）。
    ///
    /// `level.playSound(null, x, y, z, sound, source, volume, pitch)` with the pitch already
    /// drawn in the tick, in vanilla order.
    PlaySound {
        sound: u16,
        source: mc_bamboo_data::sounds::SoundSource,
        position: Vec3,
        volume: f32,
        pitch: f32,
    },
    /// 容器物品被毁时在原地生成一件掉落物，速度用实体自己的随机源。
    /// `ItemUtils.onContainerDestroyed`: `new ItemEntity(level, x, y, z, stack)`.
    DropItemAtPosition {
        stack: ItemStack,
        position: Vec3,
    },
    /// `LivingEntity.createWitherRose`：被凋灵 Boss 杀死的生物脚下生成凋灵玫瑰。
    ///
    /// `LivingEntity.createWitherRose`: a mob killed by the wither boss grows a
    /// wither rose at its feet.
    CreateWitherRose {
        pos: BlockPos,
    },
    /// `Creeper.killedEntity`：闪电苦力怕炸死的生物按 `charged_creeper/root` 掉头颅；
    /// `doMobLoot` 关着或这只苦力怕已经掉过就不掉。
    ///
    /// `Creeper.killedEntity`: a mob killed by a powered creeper drops a head from
    /// `charged_creeper/root`, unless `doMobLoot` is off or this creeper already dropped one.
    ChargedCreeperSkull {
        creeper: EntityUid,
        request: super::mob::EntityLootRequest,
    },
    /// `Leashable.dropLeash` / `setLeashedTo` 的 `notifyLeasheeRemoved`：旧牵引者是
    /// 拴绳结且没有生物还拴着它时，结消失。
    ///
    /// `notifyLeasheeRemoved` from `Leashable.dropLeash` / `setLeashedTo`: the old
    /// holder is a fence knot and no mob is left tied to it, so the knot vanishes.
    NotifyLeasheeRemoved(EntityUid),
    /// 快乐恶魂被四点绳牵引者通知。 / Refreshes a happy ghast holding a quad leash.
    NotifyQuadLeashHolder(EntityUid),
    /// 读回栅栏位置时重建绳结。 / Restores a fence knot for a saved attachment.
    RestoreLeashKnot(BlockPos),
    /// `LeashFenceKnotEntity.dropItem`：栅栏没了，结消失时放 `LEAD_UNTIED`（只放音、
    /// 不掉拴绳，26.3 就是这样）。
    ///
    /// `LeashFenceKnotEntity.dropItem`: play `LEAD_UNTIED` when the fence is gone.
    /// Sound only, no item drop, matching 26.3.
    LeashKnotUntied {
        position: Vec3,
        /// `true` 表示 `BlockAttachedEntity.move`/`push` 走 `kill`（发 `ENTITY_DIE`）；
        /// `false` 表示 `tick` 里 `!survives()` 走 `discard()`。
        killed: bool,
    },
    /// 悬挂实体（画 / 物品展示框）因失去支撑自然脱落：播音效、掉物品、更新比较器。
    ///
    /// A hanging entity (painting / item frame) detached after failing `survives()`.
    DropHanging(super::hanging::HangingDrop),
    /// `ThrownTrident` 主人不可接受时的 `spawnAtLocation(stack, 0.1f)`：比通用
    /// `DropItem` 多抬高 0.1 格（`(double) 0.1f`）。
    ///
    /// `ThrownTrident`'s `spawnAtLocation(stack, 0.1f)` for an unacceptable
    /// owner: 0.1 above the entity (`(double) 0.1f`), unlike the plain `DropItem`.
    DropTridentItem {
        stack: ItemStack,
    },
    /// `Entity.playSound(TRIDENT_RETURN, 10, 1)`：忠诚三叉戟第一刻的返回音效。
    ///
    /// `Entity.playSound(TRIDENT_RETURN, 10, 1)`: the first-tick return sound of a
    /// loyal trident.
    TridentReturnSound {
        position: Vec3,
    },
    /// `LivingEntity.pushEntities` 里的一次 `doPush`：对方被推开，自己被推回来。
    /// 落地时按双方当前的位置重算，`from` 是算阶段看到的对方位置。
    PushMob {
        other: EntityUid,
        from: Vec3,
        self_pushable: bool,
    },
    /// 死亡战利品表，与装备和经验分开，保留原版的生成顺序。
    ///
    /// Death loot table, separate from equipment and XP to preserve vanilla order.
    DropMobLoot(super::mob::MobDeathLoot),
    /// 开始收死亡掉落，只在有人听时排。 / Start gathering death drops; queued only when heard.
    BeginDeathDrops,
    /// 收完，问过再生成，见 [`super::death_drops`]。 / Gathered; ask, then spawn, see [`super::death_drops`].
    EndDeathDrops(Option<Box<(super::mob::DamageSource, i32)>>),
    EndermanBlock {
        origin: BlockPos,
        pos: BlockPos,
        place: bool,
    },
    /// 受伤僵尸尝试呼援。 / An injured zombie attempts to summon help.
    ReinforceZombie {
        target: EntityUid,
        valid: bool,
    },
    /// 各同类用自己的随机源重新计时。 / Each neighbour resamples its own anger timer.
    RefreshUniversalAnger {
        others: Vec<EntityUid>,
        now: i64,
    },
    /// 商队入队与离队。 / Join or leave a caravan.
    JoinCaravan {
        head: EntityUid,
    },
    LeaveCaravan {
        head: EntityUid,
    },
    /// `LivingEntity.dropExperience`：若 `!ignore_consumed` 且经验已被幽匿催发体消费
    /// （`experience_consumed`），跳过随机抽数与经验球生成；否则按 `(base, roll)` 抽经验。
    ///
    /// `LivingEntity.dropExperience`: unless `ignore_consumed` (used by `EnderDragon`),
    /// skip both RNG draws and orb spawning when a catalyst already consumed experience.
    AwardDeathExperience {
        base: i32,
        roll: crate::game_event::dispatch::ExperienceRoll,
        ignore_consumed: bool,
        /// 杀手装备上的 `mob_experience` 效果（`processMobExperience`），命中时求好条件。
        /// The killer's `mob_experience` effects (`processMobExperience`), conditions fixed at
        /// the hit.
        killer: crate::enchantment::killer::ValueProgram,
    },
    /// `SculkSensorBlock.stepOn`：踩在未激活的幽匿 / 校频幽匿感测体上，强制排入 `STEP` 振动。
    ///
    /// `SculkSensorBlock.stepOn`: stepping on an inactive sculk or calibrated sculk
    /// sensor force-schedules a `STEP` vibration.
    StepOnSculkSensor {
        pos: BlockPos,
    },
    /// `SculkShriekerBlock.stepOn`：踩上尖啸体的实体经 `tryGetPlayer` 找到了这名玩家。
    ///
    /// `SculkShriekerBlock.stepOn`: `tryGetPlayer` found this player for the entity standing
    /// on a sculk shrieker.
    StepOnSculkShrieker {
        pos: BlockPos,
        player: EntityUid,
    },
    /// `LivingEntity.die` 开头的 `awardKillScore` 和后面的 `killedEntity`：交给游戏层
    /// 给玩家记分，见 [`Effect::KillScore`](crate::Effect::KillScore)。
    ///
    /// `awardKillScore` and `killedEntity` in `LivingEntity.die`: handed to the game
    /// layer, see [`Effect::KillScore`](crate::Effect::KillScore).
    AwardKillScore {
        credit: Option<[u8; 16]>,
        blow: Option<EntityUid>,
        victim: i32,
        victim_uuid: [u8; 16],
        killing_blow: crate::KillingBlow,
        victim_position: Vec3,
        victim_head: Option<ItemStack>,
    },
    /// `Raider.die`：把英雄与离队信息交给游戏层。
    ///
    /// `Raider.die`: hand hero credit and roster removal to the game layer.
    RaiderDied {
        uid: EntityUid,
        position: mc_bamboo_core::Vec3,
        killer: Option<[u8; 16]>,
    },
    /// `ExperienceOrb.scanForMerges`：周围同值的球合并到自己身上。
    MergeExperienceOrbs {
        others: Vec<EntityUid>,
        value: i32,
    },
    /// 给伴侣设冷却，生成幼崽和经验球；发起繁殖的亲本已进入冷却。
    ///
    /// Reset the other parent and spawn offspring and XP; the initiating parent is on cooldown.
    BreedAnimals {
        partner: EntityUid,
        position: mc_bamboo_core::Vec3,
        parent: Box<super::mob::living::BreedFather>,
    },
    /// `HurtByTargetGoal.alertOthers` 在狼身上：别的狼 `setTarget(target)`。
    ///
    /// `HurtByTargetGoal.alertOthers` for wolves: the others target the attacker.
    WolfAlert {
        others: Vec<EntityUid>,
        target: EntityUid,
    },
    /// `Warden.applyDarknessAround`：给半径内的玩家上黑暗效果，落地阶段按
    /// 当前位置查询，避免算阶段重复遍历玩家。
    ///
    /// `Warden.applyDarknessAround`: darkness on nearby players; resolved in the
    /// landing phase against current positions.
    WardenDarkness {
        center: Vec3,
        radius: i32,
        ticks: i32,
    },
    /// 按真实受伤结果结算的一次近战。 / A melee attack resolved against the actual hurt result.
    MeleeHit(super::mob::living::MeleeHit),
    /// 保留刻初行，在岛线程完整运行这只攻击玩家的生物。 / Tick this player attacker from its starting row on the island.
    PlayerMeleeTick(ThrottlePlan),
    /// 珍珠在飞行时按实体顺序求投射物碰撞。 / Resolve projectile collisions in entity order while a pearl is in flight.
    ProjectileTick(ThrottlePlan),
    /// 监守者的命中前动画和声音。 / The warden's pre-hit animation and sound.
    WardenAttack {
        at: Vec3,
        pitch: Option<f32>,
    },
    /// `Mob.doHurtTarget` 打到玩家：本刻实体循环内按玩家 `hurtServer` 的正式入口落地。
    HurtPlayer {
        target: EntityUid,
        source: super::mob::DamageSource,
        amount: f32,
    },
    /// 玩家挨音波时，等伤害受理后读取击退抗性，合并处理并行驱动延后的两步。
    /// Resolve a player's sonic hit and resistance together, even when deferred.
    SonicBoomPlayer {
        target: EntityUid,
        source: super::mob::DamageSource,
        direction: mc_bamboo_core::Vec3,
    },
    /// 相交时给玩家的水平推力。 / Horizontal impulse on a player at contact.
    ContactPush {
        target: EntityUid,
        push: Vec3,
    },
    /// `SonicBoom` 打中后 `target.push(dx, dy, dz)`：不走 `knockback`，只加速度。
    /// 玩家由游戏层把同样的向量加到速度上。
    ///
    /// The `target.push(dx, dy, dz)` after a landed sonic boom: a velocity add,
    /// not the `knockback` formula.
    SonicBoomPush {
        target: EntityUid,
        player: bool,
        push: mc_bamboo_core::Vec3,
    },
    /// `LivingEntity.causeExtraKnockback` 给受害者补的那一次 `knockback`。
    /// 普通近战在受理伤害之后施加。 / Ordinary melee applies this after damage is accepted.
    ExtraKnockback {
        target: EntityUid,
        player: bool,
        strength: f64,
        dx: f64,
        dz: f64,
    },
    /// `Zombie.doHurtTarget` 的着火传染（打到玩家）。
    IgnitePlayer {
        target: EntityUid,
        ticks: i32,
    },
    /// `Mob.doHurtTarget` 打到另一头生物。`on_hit` 是命中后立刻挂上的效果
    /// （洞穴蜘蛛的中毒），只有伤害真的落地才生效。
    ///
    /// `Mob.doHurtTarget` against another mob. `on_hit` is applied only if the hurt lands
    /// (the cave spider's poison).
    HurtMob {
        target: EntityUid,
        source: super::mob::DamageSource,
        amount: f32,
        on_hit: Option<super::mob::effects::EffectInstance>,
    },
    /// 鹦鹉螺给骑手的环境效果没有来源，海豚和远古守卫者以自身为来源。
    /// Rider breath has no source. Dolphins and elder guardians pass themselves to addEffect.
    AddPlayerEffect {
        target: EntityUid,
        effect: i32,
        duration: i32,
        amplifier: i32,
        ambient: bool,
        from_self: bool,
    },
    /// `Axolotl.onStopAttacking`：美西螈放下攻击目标时，目标已经死了、最后一下是玩家打的、
    /// 那名玩家在美西螈碰撞箱外扩 20 格内（不算旁观者），就给玩家
    /// `applySupportingEffects`。
    ///
    /// `Axolotl.onStopAttacking`: when the axolotl drops its attack target, the target is dead,
    /// its last damage came from a player, and that player is within the axolotl's box
    /// inflated by 20 (spectators excluded), run `applySupportingEffects` on the player.
    AxolotlStopAttacking {
        target: EntityUid,
    },
    /// `ElderGuardian.customServerAiStep`：给挂上挖掘疲劳的玩家发
    /// `GUARDIAN_ELDER_EFFECT` 游戏事件包。
    ///
    /// `ElderGuardian.customServerAiStep`: send the `GUARDIAN_ELDER_EFFECT` game
    /// event packet to a player who received mining fatigue.
    /// `DolphinSwimToTreasureGoal.start` 的结构定位请求：
    /// `findNearestMapStructure(#dolphin_located, origin, 50, false)`。
    ///
    /// The structure lookup request from `DolphinSwimToTreasureGoal.start`:
    /// `findNearestMapStructure(#dolphin_located, origin, 50, false)`.
    LocateDolphinTreasure {
        origin: BlockPos,
    },
    GuardianElderEffect {
        target: EntityUid,
        silent: bool,
    },
    /// `BreakDoorGoal` / `RemoveBlockGoal` 的 `levelEvent(event, pos, data)`。
    MobLevelEvent {
        event: i32,
        pos: mc_bamboo_core::BlockPos,
        data: i32,
    },
    /// `ServerLevel.globalLevelEvent`：发给全服所有玩家（不是 64 格内）。
    ///
    /// `ServerLevel.globalLevelEvent`: broadcast to every player, not just nearby ones.
    GlobalLevelEvent {
        event: i32,
        pos: mc_bamboo_core::BlockPos,
        data: i32,
    },
    /// `RingBell` 的 `BellBlock.attemptToRing(entity, level, pos, null)`：村民敲响钟。
    ///
    /// `RingBell`'s `BellBlock.attemptToRing(entity, level, pos, null)`.
    RingBell {
        pos: mc_bamboo_core::BlockPos,
    },
    /// `CelebrateVillagersSurvivedRaid` 生成烟花火箭：携带构造好的烟花物品（`FIREWORKS`
    /// 组件含飞行时长与 BURST 爆炸）和放烟花的村民，记录一条效果并生成真的烟花实体
    /// （`new FireworkRocketEntity(level, villager, x, eyeY, z, stack)`）。
    ///
    /// `CelebrateVillagersSurvivedRaid` spawning a firework rocket: carries the built
    /// firework item (with its `FIREWORKS` component: flight duration and BURST explosion)
    /// and the villager, records an effect and spawns the real rocket entity.
    SpawnFirework {
        position: mc_bamboo_core::Vec3,
        item: ItemStack,
        owner: EntityUid,
    },
    /// `TurtleLayEggGoal` 的 `level.setBlockAndUpdate` 加产蛋音效。蛋放在 `pos`，音效在
    /// 目标 tick 时海龟自己的方块位置 `sound_pos`。
    ///
    /// `TurtleLayEggGoal`'s `level.setBlockAndUpdate` plus the egg-laying sound. The eggs go
    /// to `pos`; the sound plays at `sound_pos`, the turtle's own block position during the
    /// goal tick.
    LayTurtleEgg {
        pos: mc_bamboo_core::BlockPos,
        sound_pos: mc_bamboo_core::BlockPos,
        eggs: i32,
    },
    /// `CopperGolem.turnToStatue`：把铜傀儡换成氧化雕像方块（姿态、朝向）。
    ///
    /// `CopperGolem.turnToStatue`: replace the golem with an oxidised statue block
    /// (pose and facing).
    CopperGolemStatue {
        pos: mc_bamboo_core::BlockPos,
        pose: u8,
        facing: mc_bamboo_core::Direction,
    },
    /// `TransportItemsBetweenContainers.pickUpItems`：从箱子取最多 16 个物品进主手。
    /// 落地阶段才读箱子（两条命令冲突时按 uid 顺序、后到的看前一条的结果）。
    ///
    /// Pick up to 16 items from a chest into the main hand. Applied at the landing
    /// phase so conflicting commands are ordered by uid (first come, first served).
    CopperGolemPickUp {
        pos: mc_bamboo_core::BlockPos,
    },
    /// `TransportItemsBetweenContainers.putDownItem`：把主手物品放进箱子，剩余留主手。
    ///
    /// Place the held stack into a chest, keeping any remainder in the main hand.
    CopperGolemPutDown {
        pos: mc_bamboo_core::BlockPos,
        /// 主手在发出命令那一刻的物品堆（落地时箱子可能已被别的傀儡改过）。
        held: mc_bamboo_protocol::item::ItemStack,
    },
    /// `Container.startOpen/stopOpen`：铜傀儡开箱 / 关箱，人数、声音、开盖和陷阱箱的信号
    /// 都在落地阶段串行应用，别的铜傀儡下一刻就能读到。
    ///
    /// A copper golem opening or closing a chest. Count, sound, lid and the trapped chest
    /// signal are applied serially at the landing phase.
    CopperGolemChestOpen {
        pos: mc_bamboo_core::BlockPos,
        open: bool,
    },
    /// `ServerLevel.destroyBlockProgress(breaker, pos, progress)`：`BreakDoorGoal` 的
    /// 门上裂纹，`progress` 为 -1 时清掉。
    DestroyProgress {
        pos: mc_bamboo_core::BlockPos,
        progress: i32,
    },
    /// `BreakDoorGoal.tick` 到点：`removeBlock(pos, false)`，再 `levelEvent(1021)`
    /// 和 `levelEvent(2001, 拆完以后这一格的状态)`。
    BreakDoor {
        pos: mc_bamboo_core::BlockPos,
    },
    /// `level.removeBlock(pos, false)`：`BreakDoorGoal` 破门、`RemoveBlockGoal` 啄碎海龟蛋。
    /// 只换成这一格的流体或空气，`2001` 之类的事件由调用方另发。
    RemoveMobBlock {
        pos: mc_bamboo_core::BlockPos,
    },
    /// 兔子吃掉一龄胡萝卜作物。
    ///
    /// A rabbit removes one growth stage from a carrot crop.
    RabbitEatCarrots {
        pos: mc_bamboo_core::BlockPos,
    },
    /// `SilverfishWakeUpFriendsGoal`：`Level.destroyBlock(pos, true, silverfish)`。
    /// 破坏虫蚀方块会再走 `spawnAfterBreak`，也就是又生成一只蠹虫。
    ///
    /// `SilverfishWakeUpFriendsGoal`'s griefing branch: destroying an infested
    /// block runs `spawnAfterBreak` and spawns another silverfish.
    SilverfishBreak {
        pos: mc_bamboo_core::BlockPos,
    },
    /// `mobGriefing` 关掉时 `setBlockAndUpdate(pos, hostStateByInfested(state))`。
    ///
    /// With `mobGriefing` off, replace the infested block by its host state.
    SilverfishReveal {
        pos: mc_bamboo_core::BlockPos,
        host: crate::BlockState,
    },
    /// `SilverfishMergeWithStoneGoal.start`：把宿主方块变成虫蚀方块，蠹虫消失。
    ///
    /// `SilverfishMergeWithStoneGoal.start`: infest the host block and remove the mob.
    SilverfishMerge {
        pos: mc_bamboo_core::BlockPos,
    },
    /// `Fox.pickUpItem` 的世界一侧：多出来的放回地上，原来叼着的吐出去，捡起的那件消失。
    ///
    /// The level side of `Fox.pickUpItem`: drop the extra, spit the old item
    /// and discard the picked entity.
    FoxPickUpItem {
        thrower: [u8; 16],
        item: EntityUid,
        spit: Option<ItemStack>,
        spit_at: mc_bamboo_core::Vec3,
    },
    /// `FoxBreedGoal.start` 对伴侣调的 `clearStates`。
    FoxClearStates {
        target: EntityUid,
    },
    /// `FoxEatBerriesGoal.pickSweetBerries` 的世界一侧。
    FoxPickBerries {
        pos: mc_bamboo_core::BlockPos,
        age: i32,
        took_one: bool,
    },
    /// `CaveVines.use` 被狐狸调用。
    FoxPickGlowBerries {
        pos: mc_bamboo_core::BlockPos,
    },
    /// `TurtleEggBlock.destroyEgg` 里取世界随机数之后的部分：`nextInt(chance) == 0`
    /// 时 `decreaseEggs`。世界随机数只在落地时取，两种驱动取数顺序一样。
    TrampleTurtleEgg {
        pos: mc_bamboo_core::BlockPos,
        chance: i32,
    },
    /// `FarmlandBlock.fallOn` 批准的踩踏。
    /// A trample allowed by `FarmlandBlock.fallOn`.
    TrampleFarmland {
        pos: BlockPos,
    },
    /// 蜂蜜块着陆音与实体事件 54。
    /// Honey-block landing sound and entity event 54.
    LandOnHoney {
        source: mc_bamboo_data::sounds::SoundSource,
    },
    /// `HoneyBlock.maybeDoSlideEffects`（活体、矿车、TNT 和船贴着蜂蜜块滑下来时）：两次
    /// `level.random.nextInt(5)`，第一次中了在实体位置放滑落声（`source` 为空是静音的实体，只取数
    /// 不出声），第二次中了广播实体事件 53。落地时取数，并行驱动不会拿只读视图的 0 当成每刻都中。
    ///
    /// `HoneyBlock.maybeDoSlideEffects` (living entities, minecarts, TNT and boats sliding down
    /// honey): two `level.random.nextInt(5)` rolls; the first plays the slide sound at the entity
    /// (no `source` for a silent entity, which rolls without a sound), the second broadcasts
    /// entity event 53. The rolls happen when the command lands, so the parallel driver never
    /// reads a read-only view's 0 as a hit every tick.
    HoneySlideEffects {
        source: Option<mc_bamboo_data::sounds::SoundSource>,
    },
    /// 落地后读取最新支撑状态，再投递 `HIT_GROUND`。
    /// Read the new support state after landing and dispatch `HIT_GROUND`.
    HitGround {
        supporting: Option<BlockPos>,
        fallback: crate::BlockState,
    },
    /// `ZombieAttackTurtleEggGoal.playBreakSound`：音高取世界随机数。
    TurtleEggBreakSound {
        pos: mc_bamboo_core::BlockPos,
    },
    /// `level.playSound(null, pos, sound, source, volume, pitch)`：方块中心的音效。
    MobBlockSound {
        pos: mc_bamboo_core::BlockPos,
        sound: &'static str,
        source: mc_bamboo_data::sounds::SoundSource,
        volume: f32,
        pitch: f32,
    },
    ProjectileExtinguished {
        pitch: f32,
    },
    /// `Pufferfish.touch`：先 `hurtServer`，打中了才下毒并放蜇刺声。
    ///
    /// `Pufferfish.touch`: hurt first, and only on a hit add the poison and the sting
    /// sound.
    PufferSting {
        target: EntityUid,
        source: super::mob::DamageSource,
        amount: f32,
        seconds: i32,
        position: mc_bamboo_core::Vec3,
    },
    /// `AbstractSchoolingFish.startFollowing`：跟随者记住领头并给领头的群计数加一。
    ///
    /// `AbstractSchoolingFish.startFollowing`: the follower remembers its leader and the
    /// leader's school count goes up by one.
    SchoolFollow {
        leader: EntityUid,
        follower: EntityUid,
    },
    /// `AbstractSchoolingFish.stopFollowing`：跟随者离开，领头群计数减一。
    ///
    /// `AbstractSchoolingFish.stopFollowing`: the follower leaves and the leader's count
    /// goes down by one.
    SchoolLeave {
        leader: EntityUid,
        follower: EntityUid,
    },
    /// `EatBlockGoal.tick` 在 `mobGriefing` 下的改方块：吃掉脚下的草，或把下面的草方块变成泥土。
    ///
    /// `EatBlockGoal.tick` under `mobGriefing`: eat the plant at the feet, or turn the grass
    /// block below into dirt.
    EatBlock {
        pos: mc_bamboo_core::BlockPos,
        grass_below: bool,
    },
    /// 先求鸡蛋礼物表再决定音效和事件。
    /// Resolve the egg gift before deciding on sound and events.
    LayEgg,
    /// `dropFromGiftLootTable(.., spawnAtLocation)`：普通礼物表，掉在原点。
    ///
    /// `dropFromGiftLootTable(.., spawnAtLocation)`: unconditional gift drops, dropped at
    /// the origin.
    DropEntityLoot(super::mob::EntityLootRequest),
    /// `dropFromGiftLootTable(.., (level, stack) -> addFreshEntity(new ItemEntity(level, x, y, z,
    /// stack)))`：礼物表每件都放在 `at`，速度照常随机、没有拾取延迟（猫的清晨礼物）。
    ///
    /// `dropFromGiftLootTable(.., (level, stack) -> addFreshEntity(new ItemEntity(level, x, y,
    /// z, stack)))`: every stack goes to `at` with the usual random velocity and no pickup
    /// delay (the cat's morning gift).
    DropGiftAt {
        request: super::mob::EntityLootRequest,
        at: mc_bamboo_core::Vec3,
    },
    /// `Mob.convertTo(type, ConversionParams.single(..))`：按 `from` 这一刻的状态造出目标
    /// 生物；发出者自己随后 `discard`。`level_event` 是转化音效的世界事件。
    ///
    /// `Mob.convertTo(type, ConversionParams.single(..))`: create the target from the state
    /// `from` has this tick; the emitter discards itself. `level_event` is the conversion
    /// sound.
    ConvertMob {
        from: Box<super::mob::Mob>,
        to: super::mob::MobType,
        level_event: i32,
        /// 新生物要不要跑 `Zombie.handleAttributes`（僵尸变溺尸的 `postConversionStep`）。
        ///
        /// Whether the new mob runs `Zombie.handleAttributes`, the zombie's
        /// `postConversionStep`.
        zombie_attributes: bool,
    },
    /// `AbstractCubeMob.remove`：死掉的史莱姆被移除时，按 `from` 这一刻的状态分裂出小一号的
    /// 几只。数量和朝向已经在发出者的随机源上取好。
    ///
    /// `AbstractCubeMob.remove`: a dead slime splits into smaller cubes built from the state
    /// `from` has this tick. The count and facings were already drawn on the emitter's random.
    SplitCubeMob {
        from: Box<super::mob::Mob>,
        half_size: i32,
        children: Vec<super::mob::slime::SplitChild>,
        leash_drop: Option<super::mob::leash::LeashDrop>,
    },
    /// 试炼效果的落地（编织放网、盘旋风爆、渗浆生史莱姆、寄生生蠹虫），取数已经在发出者身上
    /// 做完。
    ///
    /// A trial effect's landing (weaving cobwebs, the wind-charged burst, oozing slimes,
    /// infested silverfish); the draws were already made on the emitter.
    TrialEffect(super::mob::trial_effects::TrialEffectCommand),
    /// 改另一只跑大脑的生物的记忆（`AnimalMakeLove` 给伴侣设繁殖、走路和看的目标）。
    ///
    /// Writes another brain-driven mob's memory (`AnimalMakeLove` setting the partner's
    /// breed, walk and look targets).
    SetBrainMemory {
        target: EntityUid,
        memory: super::mob::brain::memory::MemoryType,
        value: Option<super::mob::brain::memory::MemoryValue>,
    },
    /// `RamTarget.tick` 撞到活体之后的击退：伤害和命中后效果已经在发命令之前打过，这里不管
    /// 打没打中都 `knockback(strength, dx, dz)`（`source` / `amount` 给玩家单独问盾牌用）。
    ///
    /// The knockback after `RamTarget.tick` hits a living entity: the damage and post-attack
    /// effects were dealt before the command; this knocks back with `knockback(strength, dx,
    /// dz)` whether or not it landed (`source` / `amount` ask a player's shield separately).
    RamHit {
        target: EntityUid,
        player: bool,
        source: super::mob::DamageSource,
        amount: f32,
        strength: f64,
        dx: f64,
        dz: f64,
    },
    /// `HoglinBase.hurtAndThrowTarget` 的后半：`hurtServer(mobAttack)`，攻击者成年且打中了
    /// （或被盾挡下走 `blockedByItem`）就 `throwTarget`。
    ///
    /// The second half of `HoglinBase.hurtAndThrowTarget`: `hurtServer(mobAttack)`, then
    /// `throwTarget` when an adult attacker hit (or was shield-blocked into
    /// `blockedByItem`).
    HoglinHit(super::mob::hoglin::HoglinHit),
    /// `HoglinAi.broadcastAttackTarget` / `broadcastRetreat`：按名单顺序改同伴疣猪兽的大脑。
    ///
    /// `HoglinAi.broadcastAttackTarget` / `broadcastRetreat`: change the allied hoglins'
    /// brains in list order.
    HoglinAlly {
        others: Vec<EntityUid>,
        target: EntityUid,
        target_position: Vec3,
        retreat: bool,
    },
    /// `Tadpole.ageUp`：`convertTo(FROG, ConversionParams.single(this, false, false), ..)`，
    /// 按 `from` 这一刻的状态造出青蛙；发出者自己随后 `discard`。
    ///
    /// `Tadpole.ageUp`: `convertTo(FROG, ConversionParams.single(this, false, false), ..)`
    /// builds the frog from the state `from` has this tick; the emitter discards itself.
    TadpoleGrowUp {
        from: Box<super::mob::Mob>,
    },
    /// 蜜蜂进巢：把当前生物存进 `BeehiveBlockEntity`，再把它从实体表里移除。
    BeeEnterHive {
        hive: BlockPos,
        occupant: Box<crate::behaviour::machines::beehive_entity::Occupant>,
        saved_flower: Option<BlockPos>,
    },
    /// 蜜蜂授粉作物：写方块状态并发 2011 事件。
    BeeGrowCrop {
        pos: BlockPos,
        state: BlockState,
    },
    /// `Bee.tick` 的花蜜粒子：每次两发 `level.random.nextDouble()`。
    BeeNectarParticles {
        count: usize,
    },
    /// `TryLaySpawnOnFluidNearLand`：`setBlockAndUpdate(pos, FROGSPAWN)`。
    ///
    /// `TryLaySpawnOnFluidNearLand`: `setBlockAndUpdate(pos, FROGSPAWN)`.
    LayFrogspawn {
        pos: BlockPos,
    },
    /// `ShootTongue.tick` 伸舌头的那一刻：`target.setDeltaMovement(delta)`。
    ///
    /// The tongue shot of `ShootTongue.tick`: `target.setDeltaMovement(delta)`.
    SetMobDelta {
        target: EntityUid,
        delta: Vec3,
    },
    /// `Entity.push(x, y, z)`：把一段速度加到目标现有的 delta 上（劫掠兽的强撞击）。
    ///
    /// `Entity.push(x, y, z)`: add a velocity onto the target's current delta
    /// (the ravager's strong knockback).
    AddMobDelta {
        target: EntityUid,
        delta: Vec3,
    },
    /// `ShootTongue.eatEntity`：`doHurtTarget`，打死了当场 `remove(KILLED)`。
    ///
    /// `ShootTongue.eatEntity`: `doHurtTarget`, then `remove(KILLED)` at once on a kill.
    FrogEat {
        target: EntityUid,
        source: super::mob::DamageSource,
        amount: f32,
    },
    /// `new ItemEntity(level, x, y, z, stack, dx, dy, dz)` 加 `addFreshEntity`：
    /// 山羊掉角，速度由调用方给。
    ///
    /// `new ItemEntity(level, x, y, z, stack, dx, dy, dz)` plus `addFreshEntity`: a goat
    /// dropping a horn with the caller's velocity.
    DropItemWithDelta {
        stack: ItemStack,
        delta: Vec3,
    },
    /// 猪灵的群体提醒（`broadcastAngerTarget` / `broadcastUniversalAnger` /
    /// `broadcastRetreat` / 打猎后的冷却）：落地时对着每一只自己的状态算。
    ///
    /// A piglin group alert (`broadcastAngerTarget` / `broadcastUniversalAnger` /
    /// `broadcastRetreat` / the post-hunt cooldown), evaluated against each piglin's own
    /// state when it lands.
    PiglinAlert {
        others: Vec<EntityUid>,
        alert: super::mob::piglin_ai::PiglinAlert,
    },
    /// 猪灵以物易物：落地时按 `gameplay/piglin_bartering` 抽，再朝 `target` 上方扔。
    ///
    /// A piglin barter: rolls `gameplay/piglin_bartering` when it lands and throws the
    /// stacks toward above `target`.
    PiglinBarter {
        request: super::mob::EntityLootRequest,
        target: Vec3,
    },
    /// 海豚把玩具抛回水里，40 刻后可以再捡。
    /// A dolphin tosses its toy back with a 40-tick pickup delay.
    DolphinToss {
        stack: ItemStack,
        position: Vec3,
        delta: Vec3,
        thrower: [u8; 16],
    },
    /// 在伤害结算时给攻击玩家记统计。
    /// Award the attacking player's statistic during damage calculation.
    AwardCustomStat {
        player: EntityUid,
        stat: i32,
        amount: i32,
    },
    /// 实体 AI 对一名玩家的进度触发器调用，落地时交给游戏层（[`crate::Effect::Advancement`]）。
    ///
    /// An advancement trigger call from entity AI, handed to the game layer on apply
    /// ([`crate::Effect::Advancement`]).
    Advancement {
        player: EntityUid,
        event: crate::level::AdvancementEvent,
    },
    /// `HurtByTargetGoal.alertOthers`：把 `enemy` 设成这些同伴的目标（已有目标的跳过）。
    ///
    /// `HurtByTargetGoal.alertOthers`: make `enemy` the target of these allies, skipping
    /// those that already have one.
    AlertMobs {
        others: Vec<EntityUid>,
        enemy: EntityUid,
    },
    /// 僵尸一支的 `HurtByTargetGoal.alertOthers` 和 `ZombifiedPiglin.alertOthers`：
    /// 这些同伴里此刻还没有目标的 `setTarget(enemy)`（僵尸猪灵的 `setTarget` 会抽计时）。
    ///
    /// The zombie-branch `HurtByTargetGoal.alertOthers` and `ZombifiedPiglin.alertOthers`:
    /// each of these kin still without a target runs `setTarget(enemy)` (a zombified
    /// piglin's `setTarget` draws its timers).
    AlertZombies {
        others: Vec<EntityUid>,
        enemy: EntityUid,
    },
    /// `Panda.pickUpItem`：主手已在 tick 内放上 `taken`；落地时吃掉地上那堆，
    /// 地上已经没了或数量变了时按落地这一刻的状态改回主手。
    ///
    /// `Panda.pickUpItem`: the tick already put `taken` in the main hand; the commit
    /// discards the ground item, and puts the hand back in line with the item as it is
    /// now when it is gone or its count changed.
    PickUpItem {
        item: EntityUid,
        taken: ItemStack,
    },
    /// `Raider.pickUpItem` 的灾厄旗帜分支：tick 里已经戴上旗帜、当上队长；落地时旗帜
    /// 还在就掉旧头盔（`drop_old` 是 tick 里掷的结果）、登记本波队长、吃掉掉落物，已经被
    /// 别人拿走就把头盔和队长身份换回去。
    ///
    /// The ominous banner branch of `Raider.pickUpItem`: the tick already put the banner
    /// on and made this raider a captain. At commit, while the banner is still there, the
    /// old helmet drops (`drop_old` is the roll made in the tick), the wave leader is
    /// registered and the item goes; when someone already took it, the helmet and the
    /// captain flag go back.
    RaiderPickUpBanner {
        kind: super::mob::MobType,
        item: EntityUid,
        old: ItemStack,
        old_drop_chance: f32,
        drop_old: bool,
        was_leader: bool,
        /// 袭击 id 和波次。
        ///
        /// The raid id and wave.
        raid: Option<(i32, i32)>,
    },
    /// `PathfindToRaidGoal.recruitNearby`：附近没加入袭击的袭击者加入这场袭击。
    RaiderJoinRaid {
        id: i32,
        wave: i32,
        others: Vec<EntityUid>,
    },
    /// `PhantomSweepAttackGoal.canContinueToUse`：幻翼 16 格内的每只猫按名单顺序 `hiss()`。
    ///
    /// `PhantomSweepAttackGoal.canContinueToUse`: every cat within 16 blocks of the
    /// phantom runs `hiss()`, in list order.
    CatHiss {
        cats: Vec<EntityUid>,
    },
    /// `Panda.afterSneeze`：附近的成年熊猫原地跳一下。
    ///
    /// `Panda.afterSneeze`: nearby adult pandas hop.
    JumpMobs {
        others: Vec<EntityUid>,
    },
    /// 村民对另一只村民的改动：繁殖伴侣的实体事件 / 吃饭 / 年龄，八卦对象的八卦时刻，
    /// 目击者的声望，召唤铁傀儡之后的 `GolemSensor.golemDetected`。
    ///
    /// A villager changing another villager: the breeding partner's entity events / eating /
    /// age, the gossip partner's gossip time, a witness's reputation, and
    /// `GolemSensor.golemDetected` after a golem was summoned.
    VillagerOther {
        target: EntityUid,
        op: super::mob::villager::OtherOp,
    },
    /// `VillagerMakeLove.breed` 的伴侣和幼崽一侧（发起者自己的年龄在 tick 里已经改了）。
    ///
    /// The partner and child side of `VillagerMakeLove.breed` (the initiator's own age was
    /// set in its tick).
    VillagerBirth(Box<super::mob::villager::Birth>),
    /// `SpawnUtil.trySpawnMob(IRON_GOLEM, MOB_SUMMONED, ...)` 选好落点、取完世界随机数之后的
    /// 生成。
    ///
    /// The spawn after `SpawnUtil.trySpawnMob(IRON_GOLEM, MOB_SUMMONED, ...)` picked the spot
    /// and drew the level randoms.
    SpawnSummonedGolem(Box<super::mob::villager::SummonedGolem>),
    /// `DoorBlock.setOpen(entity, level, state, pos, open)`：同一种门且开关状态不同才
    /// `setBlock(10)`、放开 / 关门声（世界随机源取音高）、发 `BLOCK_OPEN` / `BLOCK_CLOSE`。
    ///
    /// `DoorBlock.setOpen(entity, level, state, pos, open)`: only for the same door with a
    /// different open state, `setBlock(10)`, the open / close sound (pitch from the level
    /// random) and `BLOCK_OPEN` / `BLOCK_CLOSE`.
    SetDoorOpen {
        pos: BlockPos,
        open: bool,
    },
    /// `BehaviorUtils.throwItem(entity, stack, pos)`（村民、悦灵、猪灵都走这一个）：扔出的
    /// 掉落物带 `setDefaultPickUpDelay`（10 刻内谁都捡不起来）。`position` / `delta` 由扔
    /// 东西的一方算好。
    ///
    /// `BehaviorUtils.throwItem(entity, stack, pos)` (villagers, allays and piglins all use
    /// it): the thrown item gets `setDefaultPickUpDelay` (nobody can pick it up for 10
    /// ticks). The thrower computes `position` / `delta`.
    ThrowItem {
        thrower: [u8; 16],
        stack: ItemStack,
        position: Vec3,
        delta: Vec3,
    },
    /// 并行驱动里没法当场生成的交易表：提交阶段生成，商人那时还没有交易表才写进去。
    ///
    /// Offers the parallel driver could not generate in place: generated at commit and
    /// stored only if the merchant still has none.
    GenerateMerchantOffers {
        request: crate::entity::mob::villager::MerchantOffersRequest,
    },
    /// `GiveGiftToHero.throwGift`：落地时按礼物战利品表抽，逐件 `BehaviorUtils.throwItem`
    /// 朝英雄扔出去。
    ///
    /// `GiveGiftToHero.throwGift`: roll the gift loot table when this lands and
    /// `BehaviorUtils.throwItem` each stack at the hero.
    VillagerGift {
        thrower: [u8; 16],
        request: super::mob::EntityLootRequest,
        position: Vec3,
        eye_y: f64,
        target: Vec3,
    },
    /// `AcquirePoi` 的 `PoiManager.take`：在 `pos` 处扣一张匹配 `type_mask` 的 POI 票。
    /// 算阶段已经记下 `memory` 并放了 `event`；落地扣票失败（并行驱动里先落地的村民已经
    /// 扣走）就撤回这两样，和精确驱动里后 tick 的村民按 `HAS_SPACE` 找不到这一格一致。
    ///
    /// `AcquirePoi`'s `PoiManager.take`: consumes one ticket for a matching POI at `pos`. The
    /// compute already recorded `memory` and queued `event`; when the take fails at landing
    /// (on the parallel driver an earlier villager took it), both are withdrawn, as a villager
    /// ticking later on the precise driver finds no `HAS_SPACE` POI there.
    PoiTake {
        pos: BlockPos,
        type_mask: u32,
        memory: super::mob::brain::memory::MemoryType,
        event: Option<u8>,
    },
    /// `PoiManager.release`：归还 `pos` 处 POI 的一张票。
    ///
    /// `PoiManager.release`: releases one ticket for the POI at `pos`.
    ReleaseRememberedPoi(super::mob::villager::RememberedPoi),
    /// 归还本地 POI。 / Release a local POI.
    PoiRelease {
        pos: BlockPos,
    },
    /// 海豚和硫磺方块怪从空槽开始，拾取被抢时恢复掉落概率。
    /// Dolphins and sulfur cubes start with an empty slot and restore its chance on contention.
    SpecialMobPickup {
        item: EntityUid,
        kind: super::mob::MobType,
        slot: mc_bamboo_protocol::packet::play::EquipmentSlot,
        taken: ItemStack,
        chance: f32,
    },
    /// `Mob.pickUpItem`（僵尸、骷髅这类走通用捡东西的生物）：`slot` 在 tick 里已经换成
    /// `taken`；落地时 `take`、扣地上那堆，地上不够的部分从槽里退回去。
    ///
    /// `Mob.pickUpItem` for mobs on the generic pickup (zombies, skeletons...): the tick
    /// already put `taken` in `slot`; the commit runs `take` and shrinks the ground stack,
    /// giving back from the slot whatever the ground no longer covers.
    MobPickUpItem {
        kind: super::mob::MobType,
        item: EntityUid,
        slot: mc_bamboo_protocol::packet::play::EquipmentSlot,
        taken: ItemStack,
    },
    /// `Villager.pickUpItem` / `Allay.pickUpItem`（`InventoryCarrier.pickUpItem`）：背包已在
    /// tick 内加了 `taken`；落地时消耗或更新地上那堆，地上不够的部分从背包退回去。
    ///
    /// `Villager.pickUpItem` / `Allay.pickUpItem` (`InventoryCarrier.pickUpItem`): the
    /// tick already added `taken` to the inventory; the commit discards or shrinks
    /// the ground item and takes back whatever the item no longer covers.
    VillagerPickUpItem {
        kind: super::mob::MobType,
        item: EntityUid,
        taken: ItemStack,
    },
    /// `WorkAtComposter.compostItems`：先清空已满的堆肥桶产出骨粉。
    ///
    /// `WorkAtComposter.compostItems`: empties a ready composter to drop bone meal.
    VillagerCompostExtract {
        pos: BlockPos,
    },
    /// `WorkAtComposter.compostItems`：落地堆肥桶的新层数并发 `levelEvent(1500)`。
    ///
    /// `WorkAtComposter.compostItems`: commits the new composter level and emits `levelEvent(1500)`.
    VillagerCompostFinish {
        pos: BlockPos,
        level: i32,
        success: bool,
    },
    /// `ServerLevel.destroyBlock(pos, drop, entity)`：破坏方块并按需掉落。
    ///
    /// `ServerLevel.destroyBlock(pos, drop, entity)`: destroys a block, optionally dropping loot.
    DestroyBlock {
        pos: BlockPos,
        drop: bool,
    },
    /// `LayeredCauldronBlock.handleEntityOnFireInside`：着火的生物让这口锅降一层，`state` 是
    /// `entityInside` 时读到的那一份。
    ///
    /// `LayeredCauldronBlock.handleEntityOnFireInside`: a burning mob lowers this cauldron one
    /// level; `state` is the one read at `entityInside`.
    CauldronOnFire {
        pos: BlockPos,
        state: BlockState,
    },
    /// `PowderSnowBlock.entityInside` 里着火的生物烧掉细雪：`level.destroyBlock(pos, false)`，
    /// 不带破坏者，`BLOCK_DESTROY` 没有源实体。
    ///
    /// A burning mob melting powder snow in `PowderSnowBlock.entityInside`:
    /// `level.destroyBlock(pos, false)` with no breaker, so `BLOCK_DESTROY` has no source entity.
    MeltPowderSnow {
        pos: BlockPos,
    },
    /// 着火（且不防火）的非生物实体进了分层炼药锅：`mayInteract` 过了就让锅降一层。`owner`
    /// 是弹射物的主人，别的实体是 `None`（`Entity.mayInteract` 恒真）。生物走 [`Self::CauldronOnFire`]。
    ///
    /// A burning (and not fire-immune) non-mob entity inside a layered cauldron: the cauldron
    /// is lowered one level when `mayInteract` allows. `owner` is a projectile's owner, `None`
    /// for other entities (`Entity.mayInteract` is always true). Mobs use
    /// [`Self::CauldronOnFire`].
    EntityCauldronOnFire {
        pos: BlockPos,
        state: BlockState,
        owner: Option<EntityUid>,
    },
    /// `HarvestFarmland` 播种：放置作物默认状态并播放 `minecraft:item.crop.plant`。
    ///
    /// `HarvestFarmland` planting: sets crop default state and plays `minecraft:item.crop.plant`.
    PlantCrop {
        pos: BlockPos,
        state: BlockState,
    },
    /// `UseBonemeal`：`BoneMealItem.growCrop` + `Effect::BoneMealUsed`。`slot` 是计算阶段
    /// 已经扣掉一个骨粉的那一格，没施成时还回去。
    ///
    /// `UseBonemeal`: `BoneMealItem.growCrop` + `Effect::BoneMealUsed`. `slot` already gave
    /// up one bone meal in compute and gets it back when nothing was fertilized.
    GrowCrop {
        pos: BlockPos,
        slot: usize,
    },
    /// `Entity.spawnAtLocation(level, stack, yOffset)`。
    ///
    /// `Entity.spawnAtLocation(level, stack, yOffset)`.
    DropAtLocation {
        pos: Vec3,
        stack: mc_bamboo_protocol::item::ItemStack,
    },
    /// `LivingEntity.startSleeping` / `stopSleeping`：切换床的 `OCCUPIED` 属性。
    ///
    /// `LivingEntity.startSleeping` / `stopSleeping`: toggles a bed's `OCCUPIED` property.
    SetBedOccupied {
        pos: BlockPos,
        occupied: bool,
    },
    /// `DetectorRailBlock.checkPressed`：矿车压过探测铁轨时把它点亮。
    ///
    /// `DetectorRailBlock.checkPressed`: power a detector rail while a minecart is on it.
    MinecartDetectorRail {
        pos: BlockPos,
    },
    /// `checkInsideBlocks` 里压力板、绊线的 `entityInside`：按访问顺序逐格执行。
    /// 状态是访问时读到的那一份，`entity` 是这一刻移动之后的自己。
    ///
    /// The `entityInside` of pressure plates and tripwires met by `checkInsideBlocks`, run cell
    /// by cell in visit order with the state read at the visit.
    EntityInsideBlocks {
        cells: Vec<(BlockPos, BlockState)>,
        entity: crate::behaviour::entity_inside::InsideEntity,
    },
    /// 并行提交时尝试进入折跃门。 / Try entering a gateway at parallel commit.
    EnterEndGateway {
        pos: BlockPos,
        delay: crate::portal_travel::DelayKind,
    },
    /// 下界传送门计时结束。 / The nether portal timer fired.
    NetherPortalTransit {
        entry: BlockPos,
    },
    /// 折跃门计时结束，把入口交给游戏层。 / Resolve the gateway entry after the timer fires.
    EndGatewayTransit {
        entry: BlockPos,
    },
    /// 移动和触块之后处理下落方块的传送与原身落地。
    /// Process a falling block's portal and source landing after movement and contacts.
    FinishFallingPortal,
    /// 末地传送门的计时到了，交给游戏层换维度（[`crate::Effect::EndPortalTransit`]）。
    ///
    /// The end portal timer fired; the game layer changes the dimension.
    EndPortalTransit,
    /// `MinecartTNT.explode`：半径随速度变化，且铁轨不参与破坏。
    ///
    /// `MinecartTNT.explode`: speed-dependent radius, with rails left intact.
    MinecartExplode {
        center: Vec3,
        radius: f32,
        source: Box<EntityPublic>,
        owner: Option<EntityUid>,
    },
    /// `MinecartHopper.suckInItems`：把碰撞盒附近的物品实体吸进 5 格。
    ///
    /// `MinecartHopper.suckInItems`: pull nearby item entities into its 5 slots.
    MinecartHopperSuck,
    /// 矿车的碰撞和自动上车。 / Minecart collisions and automatic boarding.
    MinecartPushAndPickup,
    /// 矿车回应生物的碰撞。 / A cart responds to a mob's collision.
    PushMinecart {
        other: EntityUid,
    },
    /// 激活铁轨让矿车上的乘客下车。 / An activator rail ejects the cart's riders.
    MinecartEject {
        passengers: Vec<EntityUid>,
    },
    /// 激活铁轨触发命令。 / An activator rail triggers a command.
    ActivateMinecartCommand(super::minecart::CommandActivation),
    /// `MinecartTNT.primeFuse`：激活铁轨点燃了 TNT 矿车，广播实体事件 70，不静音时在矿车
    /// 位置放 `TNT_PRIMED`（方块音源，1 / 1）。
    ///
    /// `MinecartTNT.primeFuse`: an activator rail lit a TNT cart; broadcast entity event 70
    /// and, unless the cart is silent, play `TNT_PRIMED` at it (blocks, 1 / 1).
    MinecartPrimed,
    /// 移动后推进刷怪笼矿车。 / Tick the cart's spawner after movement.
    TickMinecartSpawner,
}

impl Command {
    /// `Entity.handlePortal` 的计时到了：按门的种类（没有记下种类时当下界门）发对应的命令。
    ///
    /// `Entity.handlePortal` fired: the command for the portal kind (a
    /// missing kind counts as the nether portal).
    pub(crate) fn portal_transit(
        kind: Option<crate::portal_travel::PortalKind>,
        entry: BlockPos,
    ) -> Self {
        match kind {
            Some(crate::portal_travel::PortalKind::End) => Self::EndPortalTransit,
            Some(crate::portal_travel::PortalKind::EndGateway) => Self::EndGatewayTransit { entry },
            _ => Self::NetherPortalTransit { entry },
        }
    }
}

/// 正在 tick 的载具挨一下环境伤害：`VehicleEntity.hurtServer`，岩浆时再按 `Entity.lavaHurt`
/// 在 `hurtServer` 为真（已移除也返回真）、`shouldPlayLavaHurtSound` 缺省为真、不静音时放
/// `GENERIC_BURN`，音高取实体随机数。
///
/// One environmental hit on the ticking vehicle: `VehicleEntity.hurtServer`, then for lava,
/// like `Entity.lavaHurt`, `GENERIC_BURN` when `hurtServer` returned true (a removed vehicle
/// does too), `shouldPlayLavaHurtSound` defaults to true and the vehicle is not silent, with a
/// pitch from the entity random.
pub(crate) fn vehicle_environment_hit(
    me: &mut Entity,
    ctx: &mut dyn EntityCtx,
    kind: super::mob::DamageKind,
    amount: f32,
) -> bool {
    let source = super::mob::DamageSource::environment(kind);
    if super::hooks::rejects_damage(me, &source, amount) {
        return false;
    }
    let hit = crate::world::VehicleDamage::apply(
        me,
        &source,
        amount,
        None,
        ctx.blocks().block_game_rules().tnt_explodes,
    );
    let Some(hit) = hit else { return false };
    ctx.emit(
        Command::VehicleDamage {
            hit,
            kind,
            pos: me.position,
        },
        me,
    );
    if kind == super::mob::DamageKind::Lava {
        lava_hurt_sound(me, ctx);
    }
    hit.removed.is_some()
}

/// 岩浆伤害成功后的烧灼声；静音实体连音高的随机数也不取。
/// Play the burn sound after a lava hit. A silent entity skips the pitch draw.
pub(crate) fn lava_hurt_sound(me: &mut Entity, ctx: &mut dyn EntityCtx) {
    use mc_bamboo_data::sounds;
    let (source, silent) = match &me.kind {
        super::EntityKind::Item(item) => (sounds::AMBIENT, item.silent),
        super::EntityKind::ExperienceOrb(orb) => (sounds::AMBIENT, orb.silent),
        super::EntityKind::ShulkerBullet(bullet) => (sounds::HOSTILE, bullet.silent),
        super::EntityKind::Boat(boat) => (sounds::NEUTRAL, boat.silent),
        super::EntityKind::Minecart(cart) => (sounds::NEUTRAL, cart.silent),
        _ => return,
    };
    if !silent {
        let pitch = 2.0 + me.random.next_float() * 0.4;
        ctx.emit(
            Command::PlaySound {
                position: me.position,
                sound: sounds::sound_event("minecraft:entity.generic.burn"),
                source,
                volume: 0.4,
                pitch,
            },
            me,
        );
    }
}

/// 所有命令共用的落地入口。两种驱动调的是同一个函数。
///
/// `me` 是发出者，`world` 有整个 region 的写权限。处理函数直接改世界、改别的实体、
/// 改发出者，没有任何回写补丁。
pub fn apply(command: Command, me: &mut Entity, world: &mut World) {
    match command {
        Command::DebugIntersection(event) => {
            if let Some(debug) = world
                .level_mut()
                .game_event_listeners_mut()
                .and_then(|t| t.debug.as_mut())
            {
                debug.pending.push(event);
            }
        }
        Command::RidingEvents(events) => {
            world.push_effect(crate::Effect::RidingEvents((me.id, events)))
        }
        Command::PassengerFall {
            target,
            distance,
            multiplier,
            kind,
        } => {
            world.cause_passenger_fall(target, distance, multiplier, kind);
        }
        Command::BoatBubbleEvent { event, ejected } => {
            world.push_effect(crate::Effect::BoatBubbleEvent {
                entity: me.id,
                event,
                ejected,
            });
        }
        Command::MobStartRiding { vehicle } => {
            world.mob_start_riding(me, vehicle);
        }
        Command::SpearHits(batch) => {
            // 落地阶段攻击者整个拿在手里，荆棘反打它要用。
            // The attacker is held whole at commit; Thorns hits it back.
            let mut batch = Some(*batch);
            let feedback = me
                .with_mob(|me, mob| {
                    batch
                        .take()
                        .is_some_and(|batch| batch.apply(world, Some((me, mob))))
                })
                .unwrap_or(false)
                || batch.take().is_some_and(|batch| batch.apply(world, None));
            if feedback {
                world.push_effect(crate::Effect::EntityEvent {
                    entity: me.id,
                    event: 2,
                });
            }
        }
        Command::MobStopRiding => world.mob_stop_riding(me),
        Command::LeaveVehicle { vehicle } => world.leave_vehicle(me, vehicle),
        Command::BoardBoat { passenger, push } => {
            if !super::boat::board_at_commit(me, passenger, world)
                && let Some((from, self_pushable)) = push
            {
                super::mob::living::apply_push(me, passenger, from, self_pushable, world);
            }
        }
        Command::SetEntityOnShoulder { player, tag } => {
            // 目标里已经按官方 `Entity.save` 写好整份 NBT（含 `id`）：交给游戏层
            // 存进玩家肩膀，再把鹦鹉从世界移除。玩家不在或这一刻的空肩已被先落地的鹦鹉
            // 占满时，`setEntityOnShoulder` 返回 false，鹦鹉留在世界里。
            // The goal already wrote the full NBT (with `id`) as vanilla `Entity.save`
            // does: the game layer stores it on the shoulder and the parrot leaves the
            // world. When the player is gone or parrots landing earlier this tick filled the
            // free shoulders, `setEntityOnShoulder` returns false and the parrot stays.
            if world.claim_shoulder(player) {
                world.push_effect(crate::Effect::PlayerShoulder { player, tag });
                if !super::shoulder::keep_entity_on_perch() {
                    me.discard();
                }
            }
        }
        Command::GameEvent {
            event,
            position,
            context,
        } => world.game_event_for_entity(event, position, context, Some(me)),
        Command::Explode {
            used_portal,
            center,
            radius,
            source,
            owner,
            owner_uuid,
        } => world.explode_tnt_inner(
            center,
            radius,
            source,
            owner.map(|uid| (uid, owner_uuid)),
            false,
            used_portal,
        ),
        Command::ExplodeMob {
            center,
            radius,
            source,
        } => world.explode_mob(&source, center, radius, None),
        Command::ExplodeSulfurCube {
            center,
            radius,
            fire,
            source,
        } => world.explode_sulfur_cube(&source, center, radius, fire),
        Command::LandFallingBlock {
            data,
            entity_drops,
            land,
        } => {
            super::falling::land_falling_block(me, data, entity_drops, land, world);
        }
        Command::MergeWithNeighbours { others } => {
            Entity::apply_merge_with_neighbours(me, &others, world);
        }
        Command::ShootMobArrow {
            position,
            direction,
            owner_uuid,
            weapon,
            ammo,
            difficulty,
            effect,
            ignite,
        } => {
            let shot = super::mob::skeleton::MobArrowShot {
                position,
                direction,
                owner_uuid,
                weapon,
                ammo,
                difficulty,
                effect,
                ignite,
            };
            super::mob::skeleton::spawn_arrow(world, me.id, shot);
        }
        Command::ArrowImpact { block, hits, end } => {
            super::arrow::impact(me, world, hits, block, end)
        }
        Command::ShootLlamaSpit(shot) => super::spit::spawn(world, me.id, shot),
        Command::ShootTrident(shot) => {
            world.spawn_trident_shot(shot);
        }
        Command::SpitHit(hit) => super::spit::hit_entity(me, world, hit),
        Command::PearlTicket { owner, chunk } => {
            if !me.removed {
                world
                    .level_mut()
                    .pearl_event(super::thrown_egg::PearlEvent::Ticket {
                        uid: me.id,
                        owner,
                        chunk,
                    });
            }
        }
        Command::EggImpact { hit } => super::thrown_egg::impact(me, world, hit),
        Command::ThrowThrowable { shot } => {
            world.spawn_egg_shot(&shot);
        }
        Command::LiftMob { target, lift } => {
            world.with_entity_mut(target, &mut |entity| {
                entity.delta = entity.delta.add(mc_bamboo_core::Vec3::new(0.0, lift, 0.0));
                entity.with_mob(|_, mob| mob.hurt_marked = true);
            });
        }
        Command::PlaceSnowTrail { cells } => {
            let snow = crate::BlockState(mc_bamboo_data::blocks::SNOW);
            for pos in cells {
                // 世界方块事件拒绝时这一格不放雪，也不发游戏事件。
                // A vetoed form places no snow and emits no game event here.
                if world.vetoes_entity_form(me.id, pos, snow) {
                    continue;
                }
                world.set_block_and_update(pos, snow);
                // `SnowGolem.aiStep`：每放一格雪就发 `BLOCK_PLACE`（`Context.of(this, snow)`），
                // 不看 `setBlockAndUpdate` 的返回值。
                // `SnowGolem.aiStep`: `BLOCK_PLACE` (`Context.of(this, snow)`) after each
                // snow layer, whatever `setBlockAndUpdate` returned.
                world.game_event_at_block(
                    crate::game_event::GameEvent::BlockPlace,
                    pos,
                    Some(me.id),
                    Some(snow),
                );
            }
        }
        Command::CreakingHeartHurt { home } => {
            world.with_block_entity::<
                crate::behaviour::misc::creaking_heart_entity::CreakingHeartEntity,
                _,
            >(home, |heart, world| {
                if heart.protects_creaking(&me.uuid) {
                    heart.creaking_hurt(world, me);
                }
            });
        }
        Command::EnchantmentReplaceCells {
            cells,
            state,
            game_event,
        } => {
            for pos in cells {
                // `ReplaceDisk.apply`：`triggerGameEvent` 的来源是穿靴子的实体。
                // `ReplaceDisk.apply`: the wearer sources `triggerGameEvent`.
                if !world.vetoes_entity_form(me.id, pos, state)
                    && world.set_block_and_update(pos, state)
                    && let Some(event) = game_event
                {
                    world.game_event_at_block(event, pos, Some(me.id), None);
                }
            }
        }
        Command::BubbleColumnParticles { pos } => super::bubble_column::send_particles(world, pos),
        Command::EnchantmentSetBlock {
            pos,
            state,
            game_event,
        } => {
            if world.set_block_and_update(pos, state)
                && let Some(event) = game_event
            {
                world.game_event_at_block(event, pos, Some(me.id), None);
            }
        }
        Command::EnchantmentParticles {
            particle,
            position,
            velocity,
            speed,
        } => world.enchantment_particles(&particle, position, velocity, speed),
        Command::EnchantmentSound {
            sound,
            position,
            source,
            volume,
            pitch,
        } => super::weapon::play_effect_sound(world, position, &sound, source, volume, pitch),
        Command::EnchantmentSummon {
            entities,
            join_team,
            position,
        } => {
            let team_of = join_team.then_some(me.uuid);
            super::weapon::summon_at(world, position, &entities, None, team_of);
        }
        Command::SplashPotionImpact { hit } => super::splash_potion::impact(me, world, hit),
        Command::AreaEffectCloudApply => super::area_effect_cloud::apply(me, world),
        Command::SmallFireballImpact(hit) => super::small_fireball::impact(me, world, hit),
        Command::ShootSmallFireball(shot) => {
            world.spawn_small_fireball(&shot);
        }
        Command::ShootLargeFireball {
            shot,
            explosion_power,
        } => {
            world.spawn_large_fireball(&shot, explosion_power);
        }
        Command::LargeFireballImpact(hit) => super::large_fireball::impact(me, world, hit),
        Command::SpawnAreaEffectCloud(cloud) => {
            world.spawn_entity(*cloud);
        }
        Command::LightningTick(facts) => super::lightning::apply(me, world, facts),
        Command::OminousItemSpawnerTick(facts) => {
            super::ominous_item_spawner::apply(me, world, facts);
        }
        Command::EyeOfEnderFinish(facts) => {
            super::eye_of_ender::apply_finish(me, world, facts);
        }
        Command::EndCrystalFire { pos } => super::end_crystal::apply_fire(world, me.id, pos),
        Command::WindChargeImpact(hit) => super::wind_charge::impact(me, world, hit),
        Command::WindChargeBurst => super::wind_charge::explode(me, world, me.position),
        Command::ShootWitherSkull(shot) => {
            world.spawn_wither_skull_shot(&shot);
        }
        Command::WitherSkullImpact(hit) => super::wither_skull::impact(me, world, hit),
        Command::ShootDragonFireball(shot) => {
            world.spawn_dragon_fireball_shot(&shot);
        }
        Command::DragonFireballImpact(hit) => super::dragon_fireball::impact(me, world, hit),
        Command::DragonBreakBlocks { mut blocks, event } => {
            // 世界方块事件：Paper 把末影龙撞碎方块当作实体爆炸，监听方可以删格，删空就不碎。
            // Paper treats the dragon breaking blocks as an entity explosion; listeners may
            // drop cells, and an empty list breaks nothing.
            if world.watches(crate::block_hooks::EXPLODE)
                && world.vetoes(crate::block_hooks::BlockChange::Explode {
                    center: me.position,
                    power: 0.0,
                    source: Some(me.id),
                    source_type: Some(me.kind.entity_type()),
                    blocks: &mut blocks,
                })
            {
                blocks.clear();
            }
            if !blocks.is_empty() {
                for pos in blocks {
                    world.remove_block(pos);
                }
                world.level_event(2008, event, 0);
            }
        }
        Command::DragonFlame {
            dragon,
            dragon_uuid,
            position,
        } => super::area_effect_cloud::spawn_dragon_flame(world, dragon, dragon_uuid, position),
        Command::DiscardDragonFlame { dragon } => {
            super::area_effect_cloud::discard_dragon_flame(world, dragon);
        }
        Command::IgniteEntity { target, ticks } => world.ignite_by_dragon(target, ticks, me.id),
        Command::DragonFightUpdate {
            uuid,
            progress,
            name,
            killed,
        } => {
            if killed {
                world.push_effect(crate::Effect::EnderDragonKilled {
                    uuid,
                    progress,
                    name,
                });
            } else {
                world.push_effect(crate::Effect::EnderDragonUpdated {
                    uuid,
                    progress,
                    name,
                });
            }
        }
        Command::ShootShulkerBullet(shot) => {
            super::shulker_bullet::spawn(world, &shot);
        }
        Command::RedirectProjectile(uid) => super::throwable_hit::redirect(me, world, uid),
        Command::FishingHookHitBlock {
            hit,
            delta,
            position,
        } => super::fishing_hook::hit_block(me, world, hit, delta, position),
        Command::BreezeDeflectSound(id, at) => super::arrow::breeze_deflect_sound(world, id, at),
        Command::ShulkerBulletHit(hit) => super::shulker_bullet::hit(me, world, hit),
        Command::ShulkerPush { area, movement } => {
            super::mob::shulker::push(me, world, area, movement);
        }
        Command::DuplicateShulker { position, color } => {
            super::mob::shulker::duplicate(world, position, color);
        }
        Command::FireworkRocketExplode { hit } => {
            super::firework_rocket::explode(me, world, hit);
        }
        Command::FireworkRocketLaunch { position } => {
            world.play_sound(
                position,
                mc_bamboo_data::sounds::sound_event("minecraft:entity.firework_rocket.launch"),
                mc_bamboo_data::sounds::AMBIENT,
                3.0,
                1.0,
                false,
            );
        }
        Command::FishingEffects(effects) => super::fishing_hook::apply_effects(world, effects),
        Command::SetPlayerDelta { target, delta } => {
            let _ = world.level_mut().set_player_delta_now(target, delta);
        }
        Command::SpawnFireworkRocket(shot) => {
            let _ = world.spawn_firework(&shot);
        }
        Command::ShootBreezeWindCharge(shot) => {
            world.spawn_wind_charge_shot(&shot);
        }
        Command::SkeletonTrap(facts) => super::mob::skeleton_horse::spawn_trap(world, me, facts),
        Command::ThrowSplashPotion { shot } => {
            world.spawn_splash_shot(&shot);
        }
        Command::ShootCrossbow { shots } => {
            for shot in shots {
                match shot {
                    super::mob::crossbow::CrossbowShot::Arrow(shot) => {
                        world.spawn_arrow_shot(shot);
                    }
                    super::mob::crossbow::CrossbowShot::Firework(shot) => {
                        world.spawn_firework(&shot);
                    }
                }
            }
        }
        Command::SpawnFangs {
            position,
            y_rot,
            delay,
            owner,
            owner_uuid,
        } => {
            super::evoker_fangs::spawn(world, position, y_rot, delay, owner, owner_uuid);
            // `EvokerAttackSpellGoal.createSpellEntity`：生成尖牙后发 `ENTITY_PLACE`（来源为唤魔者）。
            // `EvokerAttackSpellGoal.createSpellEntity`: emit `ENTITY_PLACE` from the evoker at fangs pos.
            world.game_event_with_entity(
                crate::game_event::GameEvent::EntityPlace,
                position,
                Some(owner),
                None,
            );
        }
        Command::SummonVex {
            summons,
            owner,
            owner_uuid,
        } => {
            super::mob::vex::summon(world, &summons, owner, owner_uuid);
        }
        Command::SheepSetColor { target, color } => {
            super::mob::sheep::set_color_uid(world, target, color);
        }
        Command::IronGolemGift { target, area } => {
            super::mob::golem_goals::give_flower(world, target, area);
        }
        Command::BlindTarget {
            target,
            effect,
            duration,
        } => {
            let instance = super::mob::effects::EffectInstance::new(effect, duration);
            if world.entity(target).is_some() {
                world.give_mob_effect(target, instance);
            } else {
                // `IllusionerBlindnessSpellGoal`：`addEffect(..., Illusioner.this)`。
                world.give_player_effect_from(
                    target,
                    instance,
                    Some(super::mob::effects::EffectSource::of(me)),
                );
            }
        }
        Command::RaiderShout {
            others,
            target,
            aggressive,
        } => super::mob::raider::apply_shout(world, &others, target, aggressive),
        Command::SetPatrolTarget { others, target } => {
            super::mob::raider::apply_patrol_target(world, &others, target);
        }
        Command::SuckIntoHopper => crate::hopper::suck_touching_item(world, me),
        Command::NotifyQuadLeashHolder(holder) => {
            world.with_entity_mut(holder, &mut |entity| {
                entity.with_mob(|_, mob| {
                    if mob.mob_type == super::mob::MobType::HappyGhast {
                        super::mob::happy_ghast::notify_leash_holder(mob, true);
                    }
                });
            });
        }
        Command::RestoreLeashKnot(pos) => {
            me.with_leashable(|_, target| {
                let attachment = super::mob::leash::LeashDelayed::Knot(pos);
                if target
                    .leash()
                    .as_ref()
                    .is_some_and(|d| d.holder.is_none() && d.attachment == attachment)
                {
                    let uid = super::leash_knot::get_or_create(world, pos);
                    super::mob::leash::set_leashed_to(target, uid, attachment);
                }
            });
        }
        Command::NotifyLeasheeRemoved(holder) => {
            super::leash_knot::notify_leashee_removed(world, holder);
        }
        Command::LeashKnotUntied { position, killed } => {
            if killed {
                super::hanging::emit_entity_die(world, position, me.id, None);
            }
            world.play_sound(
                position,
                mc_bamboo_data::sound_event("minecraft:item.lead.untied"),
                mc_bamboo_data::sounds::NEUTRAL,
                1.0,
                1.0,
                false,
            );
        }
        Command::DropHanging(drop) => {
            super::hanging::apply_drop_command(world, me, drop);
        }
        Command::DropItem { stack } => {
            world.drop_from_entity(me, me.position, stack);
        }
        Command::Snowflake(flake) => world.push_effect(crate::Effect::Snowflake(flake)),
        Command::HurtShulkerBullet { pos, silent } => {
            super::shulker_bullet::hurt_effects(world, me.id, pos, silent)
        }
        Command::VehicleDamage { hit, kind, pos } => {
            world.finish_vehicle_damage(
                me.id,
                pos,
                &super::mob::DamageSource::environment(kind),
                hit,
                Some(me),
            );
        }
        Command::PlaySound {
            sound,
            source,
            position,
            volume,
            pitch,
        } => {
            world.play_sound(position, sound, source, volume, pitch, false);
        }
        Command::DropItemAtPosition { stack, position } => {
            if !stack.is_empty() {
                world.spawn_entity(Entity::ground_item(position, stack));
            }
        }
        Command::ChargedCreeperSkull { creeper, request } => {
            world.drop_charged_creeper_skull(me, creeper, request);
        }
        Command::CreateWitherRose { pos } => {
            use mc_bamboo_data::{blocks, items};
            let rose = crate::BlockState(blocks::WITHER_ROSE);
            // `WitherRoseBlock.canSurvive` 走行为表的 `mayPlaceOn`（脚下格下方是否
            // `#supports_wither_rose`），不是直接比标签。
            //
            // `WitherRoseBlock.canSurvive` goes through the behaviour table's
            // `mayPlaceOn`, not a bare tag check.
            let place = world.block_game_rules().mob_griefing
                && world.block_state(pos).is_air()
                && rose.can_survive(world, pos);
            if place {
                world.set_block_and_update(pos, rose);
            } else {
                // `new ItemEntity(level, getX(), getY(), getZ(), stack)`：实体脚底坐标。
                // `new ItemEntity(level, getX(), getY(), getZ(), stack)`: exact entity position.
                world.drop_from_entity(me, me.position, ItemStack::new(items::WITHER_ROSE, 1));
            }
        }
        Command::DropTridentItem { stack } => {
            world.drop_from_entity(
                me,
                me.position.add(Vec3::new(0.0, f64::from(0.1_f32), 0.0)),
                stack,
            );
        }
        Command::TridentReturnSound { position } => {
            world.play_sound(
                position,
                mc_bamboo_data::sounds::sound_event("minecraft:item.trident.return"),
                mc_bamboo_data::sounds::NEUTRAL,
                10.0,
                1.0,
                false,
            );
        }
        Command::PushMob {
            other,
            from,
            self_pushable,
        } => super::mob::living::apply_push(me, other, from, self_pushable, world),
        Command::EndermanBlock { origin, pos, place } => {
            super::mob::enderman::apply_block_goal(me, world, origin, pos, place)
        }
        Command::ReinforceZombie { target, valid } => {
            me.with_mob(|me, mob| {
                super::mob::zombie_spawn::reinforce(me, mob, world, target, valid)
            });
        }
        Command::RefreshUniversalAnger { others, now } => {
            for id in others {
                world.with_entity_mut(id, &mut |entity| {
                    entity.with_mob(|me, mob| super::mob::neutral::refresh(me, mob, now));
                });
            }
        }
        Command::JoinCaravan { head } => super::mob::equine::caravan::commit_join(world, me, head),
        Command::LeaveCaravan { head } => {
            super::mob::equine::caravan::release_tail(world, me.id, head)
        }
        Command::BeginDeathDrops => super::death_drops::begin(me),
        Command::EndDeathDrops(died) => {
            super::death_drops::finish(world, me, died.as_deref());
        }
        Command::DropMobLoot(mut loot) => {
            if loot.carried.is_some()
                && let Some(providers) = world.level().enchantment_providers()
            {
                let special = ((BlockView::effective_difficulty(world, me.block_position()) - 2.0)
                    / 2.0)
                    .clamp(0.0, 1.0);
                let mut tool =
                    mc_bamboo_protocol::item::ItemStack::new(mc_bamboo_data::items::DIAMOND_AXE, 1);
                crate::enchantment::apply_for_entity(
                    providers,
                    "minecraft:enderman_loot_drop",
                    &mut tool,
                    special,
                    me,
                );
                loot.carried_tool = Some(Box::new(tool));
            }
            for stack in world.mob_loot_drops(loot, me) {
                world.drop_from_entity(me, me.position, stack);
            }
        }
        Command::AwardKillScore {
            credit,
            blow,
            victim,
            victim_uuid,
            killing_blow,
            victim_head,
            victim_position,
        } => {
            world.push_effect(crate::Effect::KillScore {
                victim_position,
                credit,
                blow,
                victim,
                victim_uuid,
                killing_blow,
                victim_head,
            });
        }
        Command::RaiderDied {
            uid,
            position,
            killer,
        } => {
            world.push_effect(crate::Effect::RaiderDied {
                uid,
                position,
                killer,
            });
        }
        Command::AwardDeathExperience {
            base,
            roll,
            ignore_consumed,
            killer,
        } => {
            if !ignore_consumed
                && (me.experience_consumed
                    || me.kind.mob().is_some_and(|mob| mob.skip_drop_experience))
            {
                return;
            }
            let mut reward = roll.sample(base, &mut me.random);
            // `getExperienceReward` → `processMobExperience`：值效果的随机数取死者自己的。
            // `getExperienceReward` → `processMobExperience`: value effects draw from the dying
            // mob's own random.
            if !killer.is_empty() {
                let random = &mut me.random;
                reward = crate::enchantment::killer::int_value(
                    killer.apply(reward as f32, &mut || random.next_float()),
                );
            }
            let heard = world.level().entity_hooks().mask & super::hooks::DROPS != 0;
            if reward > 0 && !(heard && super::death_drops::hold_experience(me.id, reward)) {
                super::orb::award(world, me.position, reward);
            }
        }
        Command::StepOnSculkSensor { pos } => {
            let state = world.block_state(pos);
            crate::behaviour::misc::sculk_entity::step_on(
                world,
                pos,
                state,
                me.position,
                None,
                Some(me.id),
                Some(me.uuid),
            );
        }
        Command::StepOnSculkShrieker { pos, player } => {
            crate::behaviour::misc::sculk_shrieker::step_on(world, pos, player);
        }
        Command::MergeExperienceOrbs { others, value } => {
            super::orb::apply_merge(me, &others, value, world)
        }
        Command::BreedAnimals {
            partner,
            position,
            parent,
        } => super::mob::living::apply_breed(me, partner, position, *parent, world),
        Command::WolfAlert { others, target } => {
            super::mob::wolf_goals::apply_alert(world, &others, target);
        }
        Command::WardenDarkness {
            center,
            radius,
            ticks,
        } => {
            let team = world.level().entity_team(&me.uuid);
            world.darkness_around(
                center,
                radius,
                ticks,
                Some(super::mob::effects::EffectSource::of(me)),
                team,
            );
        }
        Command::MeleeHit(hit) => {
            me.with_mob(|me, mob| hit.land(me, mob, world));
        }
        Command::PlayerMeleeTick(plan) | Command::ProjectileTick(plan) => {
            if world.level().entity_hooks().mask & super::hooks::DAMAGE_EVENTS != 0 {
                world
                    .level()
                    .entity_hooks()
                    .clone()
                    .scope(|| me.tick(&mut PreciseCtx::with_plan(world, me.id, plan)));
            } else {
                me.tick(&mut PreciseCtx::with_plan(world, me.id, plan));
            }
        }
        Command::HurtPlayer {
            target,
            source,
            amount,
        } => {
            let _lent = super::hooks::lend_weapon(world, me.id, || super::weapon_of(me));
            let hurt = super::mob::living::apply_hurt_player(world, me, target, source, amount);
            // 当场落地了才读得到玩家的装备；延后的伤害带着 `post_attack`，由游戏层补跑。
            // The player's equipment is readable only when the hit landed now; a deferred hit
            // carries `post_attack` and the game layer runs it.
            if source.post_attack.runs(hurt) {
                super::post_attack::after_command_hit(
                    me,
                    world,
                    super::post_attack::Victim::Player(target),
                    &source,
                );
            }
        }
        Command::SonicBoomPlayer {
            target,
            source,
            direction,
        } => {
            if super::mob::living::apply_hurt_player(world, me, target, source, 10.0) {
                let resistance = world.player_knockback_resistance(target);
                world.push_player(
                    target,
                    super::mob::warden_ai::sonic_boom_push(direction, resistance),
                );
            }
        }
        Command::ContactPush { target, push } => world.push_player(target, push),
        Command::SonicBoomPush {
            target,
            player,
            push,
        } => {
            if player {
                world.push_player(target, push);
            } else {
                world.push_mob(target, push);
            }
        }
        Command::ExtraKnockback {
            target,
            player,
            strength,
            dx,
            dz,
        } => {
            if player {
                world.knock_back_player(target, strength, (dx, dz));
            } else {
                world.knockback_mob(target, strength, dx, dz);
            }
        }
        Command::IgnitePlayer { target, ticks } => world.ignite_player_from_mob(target, ticks),
        Command::HurtMob {
            target,
            source,
            amount,
            on_hit,
        } => {
            let _lent = super::hooks::lend_weapon(world, me.id, || super::weapon_of(me));
            let hurt = land_hurt_mob(world, target, source, amount, on_hit);
            if source.post_attack.runs(hurt) {
                super::post_attack::after_command_hit(
                    me,
                    world,
                    super::post_attack::Victim::Mob(target),
                    &source,
                );
            }
        }
        Command::AddPlayerEffect {
            target,
            effect,
            duration,
            amplifier,
            ambient,
            from_self,
        } => {
            let mut instance =
                super::mob::effects::EffectInstance::with_amplifier(effect, duration, amplifier);
            instance.ambient = ambient;
            world.give_player_effect_from(
                target,
                instance,
                from_self.then(|| super::mob::effects::EffectSource::of(me)),
            );
        }
        Command::LocateDolphinTreasure { origin } => {
            world.push_effect(crate::Effect::LocateDolphinTreasure {
                dolphin: me.id,
                origin,
            });
        }
        Command::GuardianElderEffect { target, silent } => {
            world.push_effect(crate::Effect::GuardianElderEffect { target, silent });
        }
        Command::AxolotlStopAttacking { target } => {
            super::mob::axolotl::on_stop_attacking(me, world, target);
        }
        Command::MobLevelEvent { event, pos, data } => {
            world.push_effect(crate::Effect::LevelEvent {
                event,
                pos,
                data,
                except_initiator: false,
            });
        }
        Command::GlobalLevelEvent { event, pos, data } => {
            world.push_effect(crate::Effect::GlobalLevelEvent { event, pos, data });
        }
        Command::RingBell { pos } => crate::behaviour::attached::bell::ring(
            world,
            pos,
            None,
            crate::behaviour::attached::bell::Ringer {
                entity: Some(me.id),
                player: false,
            },
        ),
        Command::SpawnFirework {
            position,
            item,
            owner,
        } => {
            world.push_effect(crate::level::Effect::Firework {
                position,
                item: item.clone(),
            });
            let _ = world.spawn_firework(&super::firework_rocket::FireworkShot {
                position,
                owner: Some(owner),
                owner_uuid: None,
                item,
                shot_at_angle: false,
                attached_to_target: None,
                shoot: None,
            });
        }
        Command::RabbitEatCarrots { pos } => super::mob::rabbit::eat_carrots(world, pos, me.id),
        Command::FoxPickUpItem {
            thrower,
            item,
            spit,
            spit_at,
        } => super::mob::fox::apply_pick_up(me, world, item, spit, spit_at, thrower),
        Command::FoxClearStates { target } => {
            world.with_entity_mut(target, &mut |entity| {
                entity.with_mob(|_, mob| mob.fox.clear_states());
            });
        }
        Command::FoxPickBerries { pos, age, took_one } => {
            super::mob::fox::apply_pick_berries(world, pos, age, took_one, me.id)
        }
        Command::FoxPickGlowBerries { pos } => {
            super::mob::fox::apply_pick_glow_berries(world, pos, me.id)
        }
        Command::DestroyProgress { pos, progress } => {
            world.push_effect(crate::Effect::DestroyProgress {
                breaker: me.id,
                pos,
                progress,
            });
        }
        Command::BreakDoor { pos } => {
            // 世界方块事件拒绝时门留着，不出破门声。 / A veto keeps the door, silently.
            let air = world.fluid_state(pos).legacy_block();
            if world.vetoes_entity_change(me.id, pos, air) {
                return;
            }
            let _ = world.remove_block(pos);
            for (event, data) in [(1021, 0), (2001, world.block_state(pos).0 as i32)] {
                world.push_effect(crate::Effect::LevelEvent {
                    event,
                    pos,
                    data,
                    except_initiator: false,
                });
            }
        }
        Command::RemoveMobBlock { pos } => {
            if !world.vetoes_entity_change(me.id, pos, world.fluid_state(pos).legacy_block()) {
                let _ = world.remove_block(pos);
            }
        }
        Command::SilverfishBreak { pos } => {
            // `level.destroyBlock(pos, true, silverfish)`：`BLOCK_DESTROY` 的来源是蠹虫。
            // `level.destroyBlock(pos, true, silverfish)`: the silverfish sources `BLOCK_DESTROY`.
            if !world.vetoes_entity_change(me.id, pos, world.fluid_state(pos).legacy_block()) {
                let _ = world.destroy_block_by(pos, true, crate::world::UPDATE_LIMIT, Some(me));
            }
        }
        Command::SilverfishReveal { pos, host } => {
            if !world.vetoes_entity_change(me.id, pos, host) {
                let _ = world.set_block_and_update(pos, host);
            }
        }
        Command::SilverfishMerge { pos } => {
            let state = world.block_state(pos);
            // 钻进方块被拒绝时蠹虫留在外面，不消失。
            // A vetoed merge leaves the silverfish outside.
            if let Some(infested) = super::mob::infested::infested_state_by_host(state)
                && !world.vetoes_entity_change(me.id, pos, infested)
            {
                let _ = world.set_block_and_update(pos, infested);
                // `PathfinderMob.spawnAnim` 发实体事件 20，然后 `discard()`。
                if let Some(mob) = me.kind.mob_mut() {
                    mob.events
                        .push(super::mob::MobEvent::EntityEvent { event: 20 });
                }
                me.discard();
            }
        }
        Command::SetBrainMemory {
            target,
            memory,
            value,
        } => {
            let mut value = value;
            world.with_entity_mut(target, &mut |entity| {
                entity.with_mob(|_, mob| {
                    if let Some(brain) = mob.brain.as_mut() {
                        brain.memories.set_or_erase(memory, value.take());
                    }
                });
            });
        }
        Command::WardenAttack { at, pitch } => {
            me.with_mob(|me, mob| {
                super::mob::warden_ai::announce_attack(world, me.id, mob, at, pitch)
            });
        }
        Command::HoglinHit(hit) => super::mob::hoglin_ai::apply_hit(me, world, hit),
        Command::HoglinAlly {
            others,
            target,
            target_position,
            retreat,
        } => super::mob::hoglin_ai::apply_ally(world, &others, target, target_position, retreat),
        Command::RamHit {
            target,
            player,
            source,
            amount,
            strength,
            dx,
            dz,
        } => super::mob::goat::apply_ram_hit(
            me,
            world,
            target,
            player,
            source,
            amount,
            (strength, dx, dz),
        ),
        Command::DropItemWithDelta { stack, delta } => {
            world.spawn_entity(Entity::ground_item_with_delta(me.position, stack, delta));
        }
        Command::DolphinToss {
            stack,
            position,
            delta,
            thrower,
        } => {
            if let Some(uid) = world.spawn_item_with_delay(position, stack, 40) {
                world.with_entity_mut(uid, &mut |e| {
                    e.delta = delta;
                    if let Some(g) = e.ground_mut() {
                        g.thrower = Some(thrower);
                    }
                });
            }
        }
        Command::AwardCustomStat {
            player,
            stat,
            amount,
        } => {
            world.push_effect(crate::Effect::AwardCustomStat {
                player,
                stat,
                amount,
            });
        }
        Command::Advancement { player, event } => {
            world.push_effect(crate::Effect::Advancement { player, event });
        }
        Command::PiglinAlert { others, alert } => {
            super::mob::piglin_ai::apply_alert(world, &others, alert);
        }
        Command::PiglinBarter { request, target } => {
            me.with_mob(|me, mob| {
                super::mob::piglin_ai::apply_barter(world, me, mob, request, target);
            });
        }
        Command::LayEgg => {
            me.with_mob(|me, mob| super::mob::chicken::lay_egg(me, mob, world));
        }
        Command::DropEntityLoot(request) => {
            let origin = request.origin;
            for stack in world.entity_loot_drops(request) {
                world.drop_from_entity(me, origin, stack);
            }
        }
        Command::DropGiftAt { request, at } => {
            for stack in world.entity_loot_drops(request) {
                world.spawn_item_with_delay(at, stack, 0);
            }
        }
        Command::AlertMobs { others, enemy } => {
            super::mob::polar_bear::apply_alert(world, &others, enemy);
        }
        Command::AlertZombies { others, enemy } => {
            super::mob::zombified_piglin::apply_alert(world, &others, enemy);
        }
        Command::PickUpItem { item, taken } => {
            super::mob::panda::apply_pick_up(world, item, &taken, me);
        }
        Command::RaiderPickUpBanner {
            kind,
            item,
            old,
            old_drop_chance,
            drop_old,
            was_leader,
            raid,
        } => {
            super::mob::raider::apply_pick_up_banner(
                world,
                me,
                item,
                kind,
                super::mob::raider::OldHelmet {
                    stack: old,
                    drop_chance: old_drop_chance,
                    drop: drop_old,
                    was_leader,
                },
                raid,
            );
        }
        Command::RaiderJoinRaid { id, wave, others } => {
            super::mob::raider::apply_join_raid(world, &others, id, wave);
        }
        Command::CatHiss { cats } => {
            for cat in cats {
                world.with_entity_mut(cat, &mut |entity| {
                    entity.with_mob(super::mob::cat::hiss);
                });
            }
        }
        Command::JumpMobs { others } => {
            for other in others {
                world.with_entity_mut(other, &mut |entity| {
                    let power = entity.kind.mob().map_or(0.0, |mob| {
                        mob.attributes
                            .value(mc_bamboo_data::registries::attribute::JUMP_STRENGTH)
                            as f32
                    });
                    if power > 1.0e-5 {
                        entity.delta.y = entity.delta.y.max(f64::from(power));
                    }
                });
            }
        }
        Command::EatBlock { pos, grass_below } => {
            super::mob::living::apply_eat_block(world, me.id, pos, grass_below);
        }
        Command::ConvertMob {
            from,
            to,
            level_event,
            zombie_attributes,
        } => {
            super::mob::conversion::apply_convert(
                me,
                &from,
                to,
                level_event,
                zombie_attributes,
                world,
            );
        }
        Command::SplitCubeMob {
            from,
            half_size,
            children,
            leash_drop,
        } => super::mob::slime::apply_split(me, &from, half_size, &children, leash_drop, world),
        Command::TrialEffect(command) => super::mob::trial_effects::apply(me, world, command),
        Command::TrampleTurtleEgg { pos, chance } => {
            super::landing::trample_turtle_egg(world, me.id, pos, chance);
        }
        Command::TrampleFarmland { pos } => {
            let context = crate::game_event::dispatch::EventContext {
                source_entity: Some(me.id),
                ..Default::default()
            };
            if world.block_state(pos).is(mc_bamboo_data::blocks::FARMLAND)
                && !world.vetoes_entity_change(me.id, pos, BlockState(mc_bamboo_data::blocks::DIRT))
            {
                super::landing::turn_farmland_to_dirt(world, pos, context, Some(me));
            }
        }
        Command::HoneySlideEffects { source } => {
            if world.random().next_int(5) == 0
                && let Some(source) = source
            {
                world.play_sound(
                    me.position,
                    mc_bamboo_data::sounds::sound_event("minecraft:block.honey_block.slide"),
                    source,
                    1.0,
                    1.0,
                    false,
                );
            }
            if world.random().next_int(5) == 0 {
                world.push_effect(crate::Effect::EntityEvent {
                    entity: me.id,
                    event: 53,
                });
            }
        }
        Command::LandOnHoney { source } => {
            world.play_sound(
                me.position,
                mc_bamboo_data::sounds::sound_event("minecraft:block.honey_block.slide"),
                source,
                1.0,
                1.0,
                false,
            );
            world.push_effect(crate::Effect::EntityEvent {
                entity: me.id,
                event: 54,
            });
        }
        Command::HitGround {
            supporting,
            fallback,
        } => {
            let state = supporting.map_or(fallback, |pos| world.block_state(pos));
            world.game_event(
                crate::game_event::GameEvent::HitGround,
                me.position,
                crate::game_event::dispatch::EventContext {
                    source_entity: Some(me.id),
                    affected_state: Some(state),
                    ..Default::default()
                },
            );
        }
        Command::TurtleEggBreakSound { pos } => {
            let pitch = 0.9 + world.random().next_float() * 0.2;
            world.play_block_sound(
                pos,
                mc_bamboo_data::sounds::sound_event("minecraft:entity.turtle.egg_break"),
                0.7,
                pitch,
            );
        }
        Command::ProjectileExtinguished { pitch } => {
            super::arrow::play_extinguished_sound(me, world, pitch);
        }
        Command::PufferSting {
            target,
            source,
            amount,
            seconds,
            position,
        } => {
            if world.hurt_mob(target, source, amount) {
                let poison = mc_bamboo_data::registries::mob_effect::POISON;
                world.give_mob_effect(
                    target,
                    super::mob::effects::EffectInstance::new(poison, seconds),
                );
                world.play_sound(
                    position,
                    mc_bamboo_data::sound_event("minecraft:entity.puffer_fish.sting"),
                    mc_bamboo_data::sounds::NEUTRAL,
                    1.0,
                    1.0,
                    false,
                );
            }
        }
        Command::SchoolFollow { leader, follower } => {
            // 当前这条鱼不在实体表中，已由群游目标直接更新。
            // The ticking fish is outside the store and has been updated by the goal.
            if follower != me.id {
                world.with_entity_mut(follower, &mut |entity| {
                    entity.with_mob(|_, mob| mob.fish.leader = Some(leader));
                });
            }
            if leader != me.id {
                world.with_entity_mut(leader, &mut |entity| {
                    entity.with_mob(|_, mob| mob.fish.school_size += 1);
                });
            }
        }
        Command::SchoolLeave { leader, follower } => {
            if follower != me.id {
                world.with_entity_mut(follower, &mut |entity| {
                    entity.with_mob(|_, mob| mob.fish.leader = None);
                });
            }
            world.with_entity_mut(leader, &mut |entity| {
                entity.with_mob(|_, mob| mob.fish.school_size -= 1);
            });
        }
        Command::MobBlockSound {
            pos,
            sound,
            source,
            volume,
            pitch,
        } => {
            world.play_sound(
                crate::world::block_center_public(pos),
                mc_bamboo_data::sounds::sound_event(sound),
                source,
                volume,
                pitch,
                false,
            );
        }
        Command::TadpoleGrowUp { from } => {
            super::mob::tadpole::apply_grow_up(me, &from, world);
        }
        Command::LayFrogspawn { pos } => {
            let state = crate::state::BlockState(mc_bamboo_data::blocks::FROGSPAWN);
            // 世界方块事件拒绝时不产卵，青蛙照样当作产过（和 Paper 一样）。
            // A vetoed change lays nothing; the frog still counts as having laid, as in Paper.
            if world.vetoes_entity_change(me.id, pos, state) {
                return;
            }
            world.set_block(pos, state, 3);
            // `TryLaySpawnOnFluidNearLand`：`setBlockAndUpdate` 后发 `BLOCK_PLACE`，
            // `Context.of(body, newState)`。
            // `TryLaySpawnOnFluidNearLand`: `BLOCK_PLACE` with `Context.of(body, newState)`
            // after `setBlockAndUpdate`.
            world.game_event_at_block(
                crate::game_event::GameEvent::BlockPlace,
                pos,
                Some(me.id),
                Some(state),
            );
        }
        Command::SetMobDelta { target, delta } => {
            world.with_listed_entity_mut(target, &mut |entity| entity.delta = delta);
        }
        Command::AddMobDelta { target, delta } => {
            world.with_listed_entity_mut(target, &mut |entity| {
                entity.delta = entity.delta.add(delta);
            });
        }
        Command::BeeEnterHive {
            hive,
            occupant,
            saved_flower,
        } => super::mob::bee_goals::apply_enter_hive(me, world, hive, *occupant, saved_flower),
        Command::BeeGrowCrop { pos, state } => {
            if !world.vetoes_entity_change(me.id, pos, state) {
                world.level_event(2011, pos, 15);
                let _ = world.set_block_and_update(pos, state);
            }
        }
        Command::BeeNectarParticles { count } => {
            for _ in 0..count {
                let _ = world.random().next_double();
                let _ = world.random().next_double();
            }
        }
        Command::FrogEat {
            target,
            source,
            amount,
        } => super::mob::frog::apply_eat(me, world, target, source, amount),
        Command::CopperGolemStatue { pos, pose, facing } => {
            super::mob::copper_golem::apply_statue(world, me, pos, pose, facing)
        }
        Command::CopperGolemPickUp { pos } => {
            super::mob::copper_golem::apply_pick_up(world, me, pos);
        }
        Command::CopperGolemPutDown { pos, held } => {
            super::mob::copper_golem::apply_put_down(world, me, pos, &held);
        }
        Command::CopperGolemChestOpen { pos, open } => {
            super::mob::copper_golem::apply_chest_open(world, me, pos, open);
        }
        Command::LayTurtleEgg {
            pos,
            sound_pos,
            eggs,
        } => {
            let pitch = 0.9 + world.random().next_float() * 0.2;
            world.play_block_sound(
                sound_pos,
                mc_bamboo_data::sounds::sound_event("minecraft:entity.turtle.lay_egg"),
                0.3,
                pitch,
            );
            // `blocks::TURTLE_EGG` 已经是默认状态 ID，不是方块注册表下标。
            // `blocks::TURTLE_EGG` is already the default state id, not a block registry index.
            let state = crate::state::BlockState(mc_bamboo_data::blocks::TURTLE_EGG)
                .with(crate::state::EGGS, eggs);
            // 世界方块事件拒绝时不放蛋，声音照放，海龟照样当作下过蛋（Paper 同样只挡放蛋）。
            // A vetoed change places no egg; the sound still plays and the turtle counts as
            // having laid, as Paper only blocks the placement.
            if world.vetoes_entity_change(me.id, pos, state) {
                return;
            }
            world.set_block(pos, state, 3);
            // `TurtleLayEggGoal.tick`：放蛋后发 `BLOCK_PLACE`，`Context.of(turtle, eggState)`。
            // `TurtleLayEggGoal.tick`: `BLOCK_PLACE` with `Context.of(turtle, eggState)`.
            world.game_event_at_block(
                crate::game_event::GameEvent::BlockPlace,
                pos,
                Some(me.id),
                Some(state),
            );
        }
        Command::PoiTake {
            pos,
            type_mask,
            memory,
            event,
        } => {
            if !world.poi_take(pos, type_mask) {
                super::mob::villager::withdraw_poi_claim(me, pos, memory, event);
            }
        }
        Command::VillagerOther { target, op } => {
            super::mob::villager::apply_other(world, target, op);
        }
        Command::VillagerBirth(birth) => {
            super::mob::villager::apply_birth(world, me, *birth);
        }
        Command::SpawnSummonedGolem(golem) => {
            super::mob::villager::apply_summoned_golem(world, me, *golem);
        }
        Command::ThrowItem {
            thrower,
            stack,
            position,
            delta,
        } => {
            world.spawn_entity(super::mob::villager::thrown_item(
                position, stack, delta, thrower,
            ));
        }
        Command::GenerateMerchantOffers { request } => {
            super::mob::villager::apply_generated_offers(world, me, &request);
        }
        Command::VillagerGift {
            thrower,
            request,
            position,
            eye_y,
            target,
        } => super::mob::villager::apply_gift(world, request, position, eye_y, target, thrower),
        Command::SetDoorOpen { pos, open } => {
            crate::behaviour::building::set_door_open(world, pos, open, me.id);
        }
        Command::ReleaseRememberedPoi(poi) => world.level_mut().release_remembered_poi(poi),
        Command::PoiRelease { pos } => {
            let _ = world.poi_release(pos);
        }
        Command::VillagerPickUpItem { item, taken, kind } => {
            super::mob::villager::apply_pick_up(world, item, &taken, kind, me);
        }
        Command::SpecialMobPickup {
            item,
            kind,
            slot,
            taken,
            chance,
        } => {
            super::mob::pickup::apply_special(world, me, item, kind, slot, taken, chance);
        }
        Command::MobPickUpItem {
            item,
            slot,
            taken,
            kind,
        } => {
            super::mob::pickup::apply_pick_up(world, item, slot, &taken, kind, me);
        }
        Command::VillagerCompostExtract { pos } => {
            super::mob::villager::apply_compost_extract(world, pos, me.id);
        }
        Command::VillagerCompostFinish {
            pos,
            level,
            success,
        } => {
            super::mob::villager::apply_compost_finish(world, pos, level, success, me.id);
        }
        Command::DestroyBlock { pos, drop } => {
            // 村民收割、劫掠兽踩叶子、凋灵破方块都是 `destroyBlock(pos, drop, this)`，
            // `BLOCK_DESTROY` 的来源是发命令的生物。
            // Villager harvesting, ravagers breaking leaves and the wither breaking blocks all
            // call `destroyBlock(pos, drop, this)`: the emitting mob sources `BLOCK_DESTROY`.
            if !world.vetoes_entity_change(me.id, pos, world.fluid_state(pos).legacy_block()) {
                let _ = world.destroy_block_by(pos, drop, 512, Some(me));
            }
        }
        Command::CauldronOnFire { pos, state } => {
            crate::behaviour::misc::handle_entity_on_fire_inside(world, me.id, pos, state);
        }
        Command::MeltPowderSnow { pos } => {
            let owner = super::physics::projectile_owner(me);
            if crate::behaviour::misc::projectile_hit::projectile_may_interact(world, owner, pos)
                && !world.vetoes_entity_change(me.id, pos, BlockState::AIR)
            {
                let _ = world.destroy_block(pos, false, 512);
            }
        }
        Command::EntityCauldronOnFire { pos, state, owner } => {
            super::physics::cauldron_on_fire(world, me.id, pos, state, owner);
        }
        Command::PlantCrop { pos, state } => {
            // 世界方块事件拒绝时不种、不发事件、不出声。
            // A vetoed change plants nothing, with no game event or sound.
            if world.vetoes_entity_change(me.id, pos, state) {
                return;
            }
            let _ = world.set_block_and_update(pos, state);
            // `HarvestFarmland.tick`：种下后、播放音效前发 `BLOCK_PLACE`，
            // `Context.of(body, place)`。
            // `HarvestFarmland.tick`: `BLOCK_PLACE` with `Context.of(body, place)` after
            // planting and before the sound.
            world.game_event_at_block(
                crate::game_event::GameEvent::BlockPlace,
                pos,
                Some(me.id),
                Some(state),
            );
            world.play_sound(
                Vec3::new(f64::from(pos.x), f64::from(pos.y), f64::from(pos.z)),
                mc_bamboo_data::sounds::sound_event("minecraft:item.crop.plant"),
                mc_bamboo_data::sounds::BLOCKS,
                1.0,
                1.0,
                false,
            );
        }
        Command::GrowCrop { pos, slot } => {
            let grew = world.fertilize(None, pos, |world| crate::item_use::grow_crop(world, pos));
            if grew == Some(true) {
                world.push_effect(crate::level::Effect::BoneMealUsed { pos });
            } else {
                // 官方 `growCrop` 只在成功时 `shrink`；计算阶段先扣了，这里补回。
                // Vanilla `growCrop` shrinks only on success; return the one compute took.
                me.with_mob(|_, mob| {
                    mob.villager
                        .inventory
                        .return_one(slot, mc_bamboo_data::items::BONE_MEAL)
                });
            }
        }
        Command::DropAtLocation { pos, stack } => {
            world.drop_from_entity(me, pos, stack);
        }
        Command::SetBedOccupied { pos, occupied } => {
            if occupied {
                let state = world.block_state(pos);
                if state.is_a(mc_bamboo_data::BlockAncestor::AbstractBedBlock) {
                    world.set_block_and_update(pos, state.with(crate::state::OCCUPIED, true));
                }
            } else {
                world.vacate_bed(pos);
            }
        }
        Command::MinecartDetectorRail { pos } => {
            crate::behaviour::machines::check_detector_rail(world, pos, Some(me));
        }
        Command::EnterEndGateway { pos, delay } => {
            use crate::portal_travel::{PortalKind, PortalState};
            if crate::behaviour::misc::end_gateway::EndGatewayBlockEntity::enter(world, pos) {
                let cooldown = if let Some(mob) = me.kind.mob_mut() {
                    &mut mob.portal_cooldown
                } else {
                    &mut me.portal_cooldown
                };
                PortalState::run(cooldown, &mut me.portal_process, |state| {
                    state.set_inside_portal(PortalKind::EndGateway, pos, delay);
                });
            }
        }
        Command::NetherPortalTransit { entry } => {
            world.push_effect(crate::Effect::NetherPortalTransit {
                entity: me.id,
                entry,
            });
        }
        Command::EndGatewayTransit { entry } => {
            world.push_effect(crate::Effect::EndGatewayTransit {
                entity: me.id,
                entry,
            });
        }
        Command::FinishFallingPortal => super::falling::finish_portal(me, world),
        Command::EndPortalTransit => {
            world.push_effect(crate::Effect::EndPortalTransit { entity: me.id });
        }
        Command::EntityInsideBlocks { cells, entity } => {
            for (pos, state) in cells {
                // `LilyPadBlock.entityInside`：船 `destroyBlock(pos, true, boat)`，船是破坏者。
                // `LilyPadBlock.entityInside`: a boat calls `destroyBlock(pos, true, boat)`.
                if entity.boat && state.is(mc_bamboo_data::blocks::LILY_PAD) {
                    if world.block_state(pos).is(mc_bamboo_data::blocks::LILY_PAD)
                        && !world.vetoes_entity_change(
                            me.id,
                            pos,
                            world.fluid_state(pos).legacy_block(),
                        )
                    {
                        world.destroy_block_by(pos, true, crate::world::UPDATE_LIMIT, Some(me));
                    }
                    continue;
                }
                crate::behaviour::entity_inside::entity_inside(world, pos, state, &entity);
            }
        }
        Command::MinecartExplode {
            center,
            radius,
            source,
            owner,
        } => world.explode_minecart(center, radius, source, owner),
        Command::MinecartHopperSuck => crate::hopper::suck_minecart(world, me),
        Command::PushMinecart { other } => {
            world.with_entity_mut(other, &mut |cart| super::minecart::push_minecart(cart, me));
        }
        Command::MinecartPushAndPickup => super::minecart::push_and_pickup(me, world),
        Command::MinecartEject { passengers } => {
            world.eject_passenger_ids(&passengers, super::hooks::RideReason::Other);
            world.dismount_events(&passengers, me.position, false);
        }
        Command::TickMinecartSpawner => super::minecart::tick_spawner(me, world),
        Command::ActivateMinecartCommand(activation) => {
            world.push_effect(crate::Effect::RunMinecartCommand(activation));
        }
        Command::MinecartPrimed => {
            world.push_effect(crate::Effect::EntityEvent {
                entity: me.id,
                event: 70,
            });
            // `primeFuse`：`isSilent()` 时不放声音。 / `primeFuse` stays quiet when silent.
            if !matches!(&me.kind, super::EntityKind::Minecart(cart) if cart.silent) {
                world.play_sound(
                    me.position,
                    mc_bamboo_data::sounds::sound_event("minecraft:entity.tnt.primed"),
                    mc_bamboo_data::sounds::BLOCKS,
                    1.0,
                    1.0,
                    false,
                );
            }
        }
    }
}

/// 精确模式的上下文：读当前世界，`emit` 立刻生效。
///
/// 和并行模式一样，实体逻辑只看得到 [`EntityCtx`]；差别只在 `emit` 的实现。
pub struct PreciseCtx<'w, 'a> {
    world: &'w mut World<'a>,
    uid: EntityUid,
    plan: ThrottlePlan,
}

impl<'w, 'a> PreciseCtx<'w, 'a> {
    pub fn new(world: &'w mut World<'a>, uid: EntityUid) -> Self {
        Self {
            world,
            uid,
            plan: ThrottlePlan::FULL,
        }
    }

    /// 只给实体驱动用：带上这一刻算好的降频计划。
    pub fn with_plan(world: &'w mut World<'a>, uid: EntityUid, plan: ThrottlePlan) -> Self {
        Self { world, uid, plan }
    }

    /// 取回世界，给驱动在 tick 之间用。
    pub fn into_world(self) -> &'w mut World<'a> {
        self.world
    }

    /// 只读地看一眼世界。 / A shared look at the world.
    pub(crate) fn world(&self) -> &World<'a> {
        self.world
    }
}

impl EntityCtx for PreciseCtx<'_, '_> {
    fn uid(&self) -> EntityUid {
        self.uid
    }

    fn throttle_plan(&self) -> ThrottlePlan {
        self.plan
    }

    fn blocks(&self) -> &dyn BlockView {
        &*self.world
    }

    fn attacking_item(&self, source: &super::mob::DamageSource) -> Option<ItemStack> {
        self.world.attacking_item(source)
    }

    fn other(&self, uid: EntityUid) -> Option<EntityPublic> {
        self.world.level().entity_public(uid)
    }

    fn with_other(&self, uid: EntityUid, visit: &mut dyn FnMut(&EntityPublic)) -> bool {
        self.world.level().with_entity_public(uid, visit)
    }

    fn registered_uid(&self, uuid: &[u8; 16]) -> Option<EntityUid> {
        self.world.level().entities_table().registered_uid(uuid)
    }

    fn job_site_stamp(&self) -> Option<u64> {
        Some(self.world.level().entities_table().job_site_stamp())
    }

    fn entity_uids(&self) -> Vec<EntityUid> {
        self.world.level().entity_uids()
    }

    fn for_each_other_in(&self, area: Aabb, visit: &mut dyn FnMut(&EntityPublic)) {
        self.world.level().for_each_entity_in(area, visit);
    }

    fn for_each_other_of_types_in(
        &self,
        area: Aabb,
        types: &[i32],
        visit: &mut dyn FnMut(&EntityPublic),
    ) {
        self.world
            .level()
            .for_each_entity_of_types_in(area, types, visit);
    }

    fn pushable_others(
        &self,
        area: Aabb,
        limit: usize,
        visit: &mut dyn FnMut(&EntityPublic) -> bool,
    ) {
        self.world.level().for_each_pushable_in(area, limit, visit);
    }

    fn for_each_other_uid_in(&self, area: Aabb, visit: &mut dyn FnMut(EntityUid)) {
        self.world
            .level()
            .for_each_entity_in(area, &mut |public| visit(public.uid));
    }

    fn any_hard_colliders(&self) -> bool {
        self.world.level().entities_table().has_hard_colliders()
    }

    fn spear_hits(
        &mut self,
        hits: super::mob::spear::Hits,
        me: &mut Entity,
        mob: &mut super::mob::Mob,
    ) -> bool {
        hits.apply(self.world, Some((me, mob)))
    }

    fn claim_caravan_tail(&mut self, me: &mut Entity, head: EntityUid) -> Option<bool> {
        Some(super::mob::equine::caravan::claim_tail(
            self.world, me.id, head,
        ))
    }

    fn reinforce_zombie(
        &mut self,
        me: &mut Entity,
        mob: &mut super::mob::Mob,
        target: EntityUid,
        valid: bool,
    ) {
        super::mob::zombie_spawn::reinforce(me, mob, self.world, target, valid);
    }

    fn emit(&mut self, command: Command, me: &mut Entity) {
        apply(command, me, self.world);
    }

    fn restore_leash_knot(&mut self, pos: BlockPos, _: &mut Entity) -> Option<EntityUid> {
        Some(super::leash_knot::get_or_create(self.world, pos))
    }

    fn merchant_offers(
        &mut self,
        request: &crate::entity::mob::villager::MerchantOffersRequest,
    ) -> Option<Vec<mc_bamboo_protocol::merchant::MerchantOffer>> {
        self.world.merchant_offers(request)
    }

    fn enter_end_gateway(
        &mut self,
        pos: BlockPos,
        _delay: crate::portal_travel::DelayKind,
    ) -> bool {
        crate::behaviour::misc::end_gateway::EndGatewayBlockEntity::enter(self.world, pos)
    }

    fn hurt_player(
        &mut self,
        target: EntityUid,
        source: crate::entity::mob::DamageSource,
        amount: f32,
        _me: &mut Entity,
        attacker: &EntityPublic,
    ) -> bool {
        // 打人的生物正被驱动拿在手里，不在表里；把它这一刻的公开数据带过去。
        self.world
            .hurt_player_from_mob(target, source, amount, Some(attacker))
    }

    fn hurt_player_blocked(
        &mut self,
        target: EntityUid,
        source: crate::entity::mob::DamageSource,
        amount: f32,
        _me: &mut Entity,
        attacker: &EntityPublic,
    ) -> (bool, Option<crate::level::ItemBlocked>) {
        self.world
            .hurt_player_blocked(target, source, amount, Some(attacker))
    }

    fn hurt_mob_now(
        &mut self,
        target: EntityUid,
        source: crate::entity::mob::DamageSource,
        amount: f32,
        on_hit: Option<super::mob::effects::EffectInstance>,
        _me: &mut Entity,
    ) -> Option<bool> {
        Some(land_hurt_mob(self.world, target, source, amount, on_hit))
    }

    fn with_world(&mut self, run: &mut dyn FnMut(&mut World<'_>)) -> bool {
        run(self.world);
        true
    }
}

/// 给受理的生物伤害施加随附效果。 / Apply the attached effect when mob damage lands.
fn land_hurt_mob(
    world: &mut World<'_>,
    target: EntityUid,
    source: crate::entity::mob::DamageSource,
    amount: f32,
    on_hit: Option<super::mob::effects::EffectInstance>,
) -> bool {
    if !world.hurt_mob(target, source, amount) {
        return false;
    }
    if let Some(effect) = on_hit {
        world.give_mob_effect(target, effect);
    }
    true
}

/// 并行模式的命令缓冲：每个实体任务一份，落地阶段按（实体顺序，实体内序号）串起来。
#[derive(Debug, Default)]
pub struct CommandBuffer {
    pub commands: Vec<Command>,
}

impl CommandBuffer {
    pub fn push(&mut self, command: Command) {
        self.commands.push(command);
    }
}
