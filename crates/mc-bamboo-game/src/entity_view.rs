//! 实体算阶段用的只读方块视图：只借 `&ChunkStore` 和几样算阶段需要的只读事实。
//!
//! `RegionLevel` 独占借着区块表（要记方块改动），落地阶段才需要它；算阶段不能
//! 同时借出一个可变世界和一个只读世界，所以这里单独做一份 `BlockView + Sync`。
//! 它和精确模式的 `World` 共用 `mc_bamboo_blocks::entity::view` 的查询实现。
//!
//! 方块实体表不是 `Sync`（里面是 `Box<dyn BlockEntity>`），所以算阶段只带
//! 「哪些格子的潜影盒是开着的」和「移动中活塞的碰撞形状」这两份按位置拷出来的
//! 只读事实，不借整张表。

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
    MIN_Y, SECTION_SIZE, light::SectionPos, palette::PaletteView, poi::PoiStore, store::ChunkStore,
};

use crate::tick_levels::TickLevels;

/// 算阶段只读的世界事实。字段都在 tick 开始时按值拷进来，不借用 `Region` 的可变部分。
pub(crate) struct ReadOnlyWorld<'a> {
    pub(crate) chunks: &'a ChunkStore,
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
    /// 盖子开着的潜影盒位置。`isFaceSturdy` 要读，别的方块实体数据算阶段用不到。
    pub(crate) open_shulker_boxes: BTreeSet<BlockPos>,
    /// 移动中活塞的碰撞形状。`isFaceSturdy` 读它，和精确驱动从方块实体表里
    /// 读到的形状必须一致。
    pub(crate) moving_piston_shapes: BTreeMap<BlockPos, Vec<Aabb>>,
    /// 潜影盒按开盖进度算出的碰撞形状。`collect_block_collisions` 用它让两种驱动
    /// 读到同一份方块实体事实。
    pub(crate) shulker_box_shapes: BTreeMap<BlockPos, Aabb>,
    /// 世界里漏斗方块的位置。没有漏斗时物品不发 `SuckIntoHopper` 命令。
    pub(crate) hopper_positions: BTreeSet<BlockPos>,
    /// 算阶段开始时拷下来的容器槽位快照（位置升序）。铜傀儡的只读查询读这一份；
    /// 精确驱动读当前容器表，两种驱动在「同一刻两只傀儡碰同一个箱子」时可能不同。
    ///
    /// Start-of-tick container snapshot for the copper golem's read-only queries.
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
}

impl BlockSource for ReadOnlyWorld<'_> {
    fn block_state(&self, pos: BlockPos) -> BlockState {
        BlockState(self.chunks.block(pos).unwrap_or(blocks::VOID_AIR))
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

    fn any_hopper_in(&self, min: BlockPos, max: BlockPos) -> bool {
        ReadOnlyWorld::any_hopper_in(self, min, max)
    }

    fn chunk_ticks_entities(&self, chunk: ChunkPos) -> bool {
        self.tick_levels.chunk_ticks_entities(chunk)
    }

    fn chunk_has_entity_ticking_status(&self, chunk: ChunkPos) -> bool {
        self.tick_levels.has_entity_ticking_status(chunk)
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

    fn world_border(&self) -> WorldBorder {
        self.world_border.clone()
    }

    /// 算阶段不借方块实体表，但高度图和群系调色板都在这份只读区块表里。
    /// 和精确 `RegionLevel` 的两个方法给同一份答案。
    fn heightmap_y(&self, pos: BlockPos) -> i32 {
        self.chunks
            .heightmap_y(pos)
            .unwrap_or(mc_bamboo_world::MIN_Y - 1)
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

impl ReadOnlyWorld<'_> {
    /// 这片格子里有没有漏斗。和精确模式一致地按方块表逐格判定，位置集合只作为
    /// 「这一刻开始时漏斗在哪」的短路；模板共用一份内容，也按 (0,0) 登记了。
    fn any_hopper_in(&self, min: BlockPos, max: BlockPos) -> bool {
        let is_hopper = |pos: BlockPos| {
            let cached = self.hopper_positions.contains(&pos)
                || self.hopper_positions.contains(&BlockPos::new(
                    pos.x.rem_euclid(SECTION_SIZE),
                    pos.y,
                    pos.z.rem_euclid(SECTION_SIZE),
                ));
            cached || self.block_state(pos).is_a(BlockAncestor::HopperBlock)
        };
        (min.y..=max.y).any(|y| {
            (min.z..=max.z).any(|z| (min.x..=max.x).any(|x| is_hopper(BlockPos::new(x, y, z))))
        })
    }
}

/// 给算阶段用的只读视图。
pub(crate) type EntityBlockView<'a> = SourceView<ReadOnlyWorld<'a>>;

/// 构造只读视图时借的字段和 `RegionLevel` 借的字段不相交，所以调用方按字段拆借即可。
/// 这个断言钉住区块表是 `Sync` 的：算阶段的线程会共享同一个引用。
const _: () = {
    const fn assert_sync<T: Sync>() {}
    assert_sync::<ChunkStore>();
};

/// 算阶段开头从改过的区块里拷出漏斗方块的位置：先看段调色板，段里根本没有
/// 漏斗状态就跳过整段。没有漏斗时物品不会发 `SuckIntoHopper` 命令；精确模式
/// 仍然逐格扫，但判定结果和这里一致。
pub(crate) fn hopper_positions(chunks: &ChunkStore) -> BTreeSet<BlockPos> {
    let mut found = BTreeSet::new();
    let mut scan = |chunk_pos: mc_bamboo_core::ChunkPos, chunk: &mc_bamboo_world::chunk::Chunk| {
        for (section_index, section) in chunk.sections().iter().enumerate() {
            let has_hopper = match section.blocks().palette() {
                // 全局调色板里存的是全局状态 ID，没法只看表就排除，逐格扫。
                PaletteView::Global => true,
                PaletteView::Single(state) => BlockState(state).is_a(BlockAncestor::HopperBlock),
                PaletteView::Indirect(table) => table
                    .iter()
                    .any(|&state| BlockState(state).is_a(BlockAncestor::HopperBlock)),
            };
            if !has_hopper {
                continue;
            }
            let base_y = MIN_Y + section_index as i32 * SECTION_SIZE;
            let origin_x = chunk_pos.x * SECTION_SIZE;
            let origin_z = chunk_pos.z * SECTION_SIZE;
            for y in 0..SECTION_SIZE {
                for z in 0..SECTION_SIZE {
                    for x in 0..SECTION_SIZE {
                        let index = ((y as usize) << 8) | ((z as usize) << 4) | x as usize;
                        let state = section.blocks().get(index);
                        if BlockState(state).is_a(BlockAncestor::HopperBlock) {
                            found.insert(BlockPos::new(origin_x + x, base_y + y, origin_z + z));
                        }
                    }
                }
            }
        }
    };
    // 模板是所有没改过的区块共用的内容，也要查一遍：按 (0,0) 登记，其余
    // 未改区块由 `any_hopper_in` 的逐格兜底覆盖。
    scan(mc_bamboo_core::ChunkPos::new(0, 0), chunks.template());
    for (pos, chunk) in chunks.edited_chunks() {
        scan(pos, chunk);
    }
    found
}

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
            let world = ReadOnlyWorld {
                chunks: &region.chunks,
                biomes: crate::biome_lookup::LevelBiomes::new(
                    &region.chunks,
                    &region.global.world_gen,
                ),
                poi: &region.poi,
                tick_levels: &region.tick_levels,
                facts: ViewFacts {
                    sea_level,
                    ..ViewFacts::default()
                },
                dimension: region.facts,
                open_shulker_boxes: BTreeSet::new(),
                moving_piston_shapes: BTreeMap::new(),
                shulker_box_shapes: BTreeMap::new(),
                hopper_positions: BTreeSet::new(),
                container_snapshot: Vec::new(),
                container_open_counts: Vec::new(),
                world_border: region.global.world_border.clone(),
                players: Vec::new(),
                block_change_stamp: 0,
                scoreboard: &region.global.scoreboard,
                pvp: true,
                raids: Vec::new(),
            };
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
            let world = ReadOnlyWorld {
                chunks: &region.chunks,
                biomes: crate::biome_lookup::LevelBiomes::new(
                    &region.chunks,
                    &region.global.world_gen,
                ),
                poi: &region.poi,
                tick_levels: &region.tick_levels,
                dimension: region.facts,
                facts: ViewFacts::default(),
                open_shulker_boxes: BTreeSet::new(),
                moving_piston_shapes: BTreeMap::new(),
                shulker_box_shapes: BTreeMap::new(),
                hopper_positions: BTreeSet::new(),
                container_snapshot: Vec::new(),
                container_open_counts: Vec::new(),
                world_border: region.global.world_border.clone(),
                players: Vec::new(),
                block_change_stamp: 0,
                scoreboard: &region.global.scoreboard,
                pvp: true,
                raids,
            };
            let view = SourceView::new(world);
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
