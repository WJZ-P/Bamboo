//! `StructureTemplate.updateShapeAtEdge`：对一块体素形状的每个外表面，让表面两侧的
//! 方块各做一次 `updateShape`。树（`TreeFeature.place` 的最后一步）和结构模板放置都用它。
//!
//! 方块的 `updateShape` 逻辑在 `mc-bamboo-blocks` 里，它们通过 [`Level`] 读世界。
//! [`ShapeLevel`] 把地物阶段的 [`FeatureWorld`] 包成一个 `Level`：只有读方块和写方块
//! 是真的，实体、方块实体、红石记忆这些表都是空的，世界生成阶段也确实没有它们。
//! `updateShape` 里排的计划刻（流体、含水方块、沙砾……）先落在一张临时表里，再交给
//! [`BlockAccess::schedule_generated`]，见 [`super::ticks`]。
//!
//! 树叶例外：官方给树的每片外层叶子都排一刻重算 `distance`，这里不排。`TreeFeature`
//! 刚用 `updateLeaves` 算好了同一个值，只有贴着另一棵树的叶子会变小一点，而叶子周围
//! 的方块一变就会重算。照排的话平均每个区块多近百条刻，森林里更多。
//!
//! `StructureTemplate.updateShapeAtEdge`: for every outer face of a voxel shape, the
//! blocks on both sides of the face run one `updateShape`. Trees (the last step of
//! `TreeFeature.place`) and structure template placement use it.
//!
//! The `updateShape` logic lives in `mc-bamboo-blocks` and reads the world through
//! [`Level`]. [`ShapeLevel`] wraps the feature-stage [`FeatureWorld`] as a `Level`:
//! only block reads and writes are real; the entity, block-entity and redstone tables
//! are empty, as they are during world generation. Ticks scheduled by `updateShape`
//! (fluids, waterlogged blocks, sand and gravel, ...) land in a temporary table and go to
//! [`BlockAccess::schedule_generated`], see [`super::ticks`].
//!
//! Leaves are the exception: vanilla schedules a tick for every outer leaf of a tree to
//! recompute its `distance`, and this does not. `updateLeaves` has just computed the same
//! value, only a leaf touching another tree would shrink a little, and any change next to a
//! leaf recomputes it anyway. Scheduling them would add close to a hundred ticks to the
//! average chunk and far more in a forest.

use std::collections::HashSet;

use mc_bamboo_blocks::{
    Aabb, BlockEntities, BlockEvents, BlockState, BlockTicks, EntityStore, EntityTables, Level,
    LevelRandom, LevelTables, RedstoneMemory, World,
};
use mc_bamboo_core::{BlockPos, ChunkPos, Direction, LightLayer, sign::SignContent};

use super::{
    ticks::{GeneratedTick, keep_idle_ticks},
    world::FeatureWorld,
};

type Pos = (i32, i32, i32);

/// 形状更新与结构模板放置需要的最小世界接口：读方块、写方块、构建高度。
///
/// The minimal world interface shape updates and template placement need: block reads,
/// block writes and the build height.
pub trait BlockAccess {
    fn get_block(&self, x: i32, y: i32, z: i32) -> u32;
    /// `level.setBlock(pos, state, flags)`，返回是否写下。
    ///
    /// `level.setBlock(pos, state, flags)`, returning whether the block was written.
    fn set_block(&mut self, x: i32, y: i32, z: i32, state: u32) -> bool;
    /// 带显式更新标志的写入，供实时世界的模板放置使用。
    ///
    /// Write with explicit update flags when placing templates in a live level.
    fn set_block_with_flags(&mut self, x: i32, y: i32, z: i32, state: u32, _flags: u32) -> bool {
        self.set_block(x, y, z, state)
    }

    /// 模板形状更新后的 `Level.updateNeighborsAt`。
    ///
    /// `Level.updateNeighborsAt` after template shape updates.
    fn update_neighbors(&mut self, _x: i32, _y: i32, _z: i32, _state: u32) {}

    /// `blockEntity.loadWithComponents(nbt)`：记下该位置的方块实体 nbt。默认丢弃，
    /// 只有真正在收集方块实体的调用方（`FeatureWorld`）需要实现。
    ///
    /// `blockEntity.loadWithComponents(nbt)`: record the block-entity nbt at the
    /// position. The default drops it; only `FeatureWorld` collects it.
    fn set_block_entity(&mut self, _x: i32, _y: i32, _z: i32, _nbt: &mc_bamboo_nbt::Tag) {}

    /// `addFreshEntityWithPassengers`：结构件生成期放下的生物（海底废墟的溺尸）。默认丢弃，
    /// 只有收集生成期实体的调用方（`FeatureWorld`）需要实现。
    ///
    /// `addFreshEntityWithPassengers`: a mob a structure piece adds during
    /// generation (ocean ruin drowned). The default drops it; only `FeatureWorld`
    /// collects them.
    fn add_generated_entity(&mut self, _entity: super::GeneratedEntity) {}

    /// `level.scheduleTick`：形状更新和灌水排下的计划刻。默认丢弃，只有记生成期计划刻的
    /// 调用方（`FeatureWorld`）需要实现；实时世界的写入自己会排。
    ///
    /// `level.scheduleTick`: a tick scheduled by a shape update or by waterlogging. The
    /// default drops it; only `FeatureWorld` records generation ticks, and live writes
    /// schedule their own.
    fn schedule_generated(&mut self, _tick: GeneratedTick) {}

    /// 实时世界自己跑 `updateShapeAtEdge` 的一个面（真的方块行为、真的计划刻、
    /// `level.getRandom()`），返回 `true`；别的实现返回 `false`，由这里的假世界跑。
    ///
    /// A live level runs one face of `updateShapeAtEdge` itself (real block behaviour,
    /// real scheduled ticks, `level.getRandom()`) and returns `true`; other
    /// implementations return `false` and the stand-in level here runs it.
    fn live_update_face(&mut self, _cell: Pos, _direction: Direction) -> bool {
        false
    }

    fn min_y(&self) -> i32;
    fn max_y(&self) -> i32;
}

impl BlockAccess for FeatureWorld<'_> {
    fn get_block(&self, x: i32, y: i32, z: i32) -> u32 {
        FeatureWorld::get_block(self, x, y, z)
    }

    fn set_block(&mut self, x: i32, y: i32, z: i32, state: u32) -> bool {
        self.set_block_with_heightmaps(x, y, z, state)
    }

    fn set_block_entity(&mut self, x: i32, y: i32, z: i32, nbt: &mc_bamboo_nbt::Tag) {
        FeatureWorld::set_block_entity(self, x, y, z, nbt);
    }

    fn add_generated_entity(&mut self, entity: super::GeneratedEntity) {
        self.entities.push(entity);
    }

    fn schedule_generated(&mut self, tick: GeneratedTick) {
        self.record_tick(tick);
    }

    fn live_update_face(&mut self, cell: Pos, direction: Direction) -> bool {
        let Some(live) = self.live_level() else {
            return false;
        };
        live.update_face(cell, direction);
        true
    }

    fn min_y(&self) -> i32 {
        self.min_y
    }

    fn max_y(&self) -> i32 {
        self.min_y + self.height - 1
    }
}

/// 把 [`BlockAccess`] 包成方块行为能读的 [`Level`]。
///
/// Wraps a [`BlockAccess`] as a [`Level`] block behaviours can read.
struct ShapeLevel<'w> {
    world: &'w mut dyn BlockAccess,
    block_entities: BlockEntities,
    block_events: BlockEvents,
    redstone: RedstoneMemory,
    entities: EntityStore,
    random: LevelRandom,
    /// 这次更新写下的方块，供调用方记写入日志（对拍用）。
    ///
    /// Blocks written by this update, so the caller can log them (oracle only).
    writes: Vec<(i32, i32, i32, u32)>,
}

impl LevelTables for ShapeLevel<'_> {
    fn block_entities_table(&self) -> &BlockEntities {
        &self.block_entities
    }

    fn block_entities_table_mut(&mut self) -> &mut BlockEntities {
        &mut self.block_entities
    }

    fn block_events_table(&self) -> &BlockEvents {
        &self.block_events
    }

    fn block_events_table_mut(&mut self) -> &mut BlockEvents {
        &mut self.block_events
    }

    fn redstone_table(&self) -> &RedstoneMemory {
        &self.redstone
    }

    fn redstone_table_mut(&mut self) -> &mut RedstoneMemory {
        &mut self.redstone
    }
}

impl EntityTables for ShapeLevel<'_> {
    fn entities_table(&self) -> &EntityStore {
        &self.entities
    }

    fn entities_table_mut(&mut self) -> &mut EntityStore {
        &mut self.entities
    }
}

impl Level for ShapeLevel<'_> {
    fn block_state(&self, pos: BlockPos) -> BlockState {
        BlockState(self.world.get_block(pos.x, pos.y, pos.z))
    }

    fn write_block(&mut self, pos: BlockPos, state: BlockState, _flags: u32) -> bool {
        let written = self.world.set_block(pos.x, pos.y, pos.z, state.0);
        if written {
            self.writes.push((pos.x, pos.y, pos.z, state.0));
        }
        written
    }

    fn is_unobstructed(&self, _boxes: &[Aabb]) -> bool {
        true
    }

    fn min_y(&self) -> i32 {
        self.world.min_y()
    }

    fn max_y(&self) -> i32 {
        self.world.max_y()
    }

    fn random(&self) -> &LevelRandom {
        &self.random
    }

    /// 形状更新从不问群系；按平原回答。
    ///
    /// Shape updates never ask for biomes; answer plains.
    fn biome_id(&self, _pos: BlockPos) -> i32 {
        mc_bamboo_data::registries::biome::PLAINS
    }

    fn noise_biome_id(&self, _pos: BlockPos) -> i32 {
        mc_bamboo_data::registries::biome::PLAINS
    }

    fn is_randomly_ticking_section(&self, _chunk: ChunkPos, _section_y: i32) -> bool {
        false
    }

    fn any_player_close_enough_to(&self, _pos: BlockPos, _max_distance: i32) -> bool {
        false
    }

    /// FEATURES 阶段的区块还没到 `INITIALIZE_LIGHT`，天空光存储里没有这一列，
    /// `SkyLightSectionStorage.getLightValue` 返回 15；方块光没有数据，返回 0。
    /// 蘑菇的 `canSurvive` 读的就是它。
    ///
    /// A FEATURES-stage chunk has not reached `INITIALIZE_LIGHT`, so the sky light
    /// storage has no entry for the column and `SkyLightSectionStorage.getLightValue`
    /// returns 15; block light has no data and reads 0. Mushroom `canSurvive` reads this.
    fn brightness(&self, layer: LightLayer, _pos: BlockPos) -> i32 {
        match layer {
            LightLayer::Sky => 15,
            LightLayer::Block => 0,
        }
    }

    fn sign(&self, _pos: BlockPos) -> Option<SignContent> {
        None
    }

    fn set_sign(&mut self, _pos: BlockPos, _content: SignContent) -> bool {
        false
    }

    fn note_block_sound(&self, _pos: BlockPos) -> Option<String> {
        None
    }
}

impl ShapeLevel<'_> {
    /// 跑一次形状更新，把它排下的计划刻交给世界；`ticks` 交回时是空的，可以接着用。
    ///
    /// Run one shape update and hand the ticks it scheduled to the world; `ticks` comes back
    /// empty for the next one.
    fn update_shape(
        &mut self,
        ticks: &mut BlockTicks,
        state: BlockState,
        pos: BlockPos,
        direction: Direction,
        neighbor_pos: BlockPos,
        neighbor: BlockState,
    ) -> BlockState {
        let updated = state.update_shape(
            &mut World::new(self, ticks),
            pos,
            direction,
            neighbor_pos,
            neighbor,
        );
        if !ticks.touched_chunks().is_empty() {
            for tick in GeneratedTick::queued(ticks) {
                self.world.schedule_generated(tick);
            }
            *ticks = BlockTicks::default();
        }
        updated
    }
}

/// `AxisCycle`：坐标轴的轮换。
///
/// `AxisCycle`: a rotation of the coordinate axes.
#[derive(Clone, Copy)]
enum AxisCycle {
    None,
    Forward,
    Backward,
}

impl AxisCycle {
    fn inverse(self) -> Self {
        match self {
            Self::None => Self::None,
            Self::Forward => Self::Backward,
            Self::Backward => Self::Forward,
        }
    }

    /// `cycle(x, y, z, axis)` 对 X、Y、Z 三个轴各取一次，得到轮换后的坐标。
    ///
    /// `cycle(x, y, z, axis)` evaluated for X, Y and Z: the cycled coordinates.
    fn coords(self, (x, y, z): Pos) -> Pos {
        match self {
            Self::None => (x, y, z),
            Self::Forward => (z, x, y),
            Self::Backward => (y, z, x),
        }
    }

    /// `cycle(axis)`，轴用 0、1、2 表示 X、Y、Z。
    ///
    /// `cycle(axis)` with axes X, Y, Z as 0, 1, 2.
    fn axis(self, axis: usize) -> usize {
        match self {
            Self::None => axis,
            Self::Forward => (axis + 1) % 3,
            Self::Backward => (axis + 2) % 3,
        }
    }
}

/// `Block.updateFromNeighbourShapes(state, level, pos)`：按 `UPDATE_SHAPE_ORDER`
/// （WEST、EAST、NORTH、SOUTH、DOWN、UP）依次 `updateShape`，返回最终状态。
///
/// 结构模板放置写完所有方块后对每个写入位置调一次；结果与官方相同，因为每一步都只读
/// 前一状态和当前世界。
///
/// `Block.updateFromNeighbourShapes(state, level, pos)`: `updateShape` in
/// `UPDATE_SHAPE_ORDER` (WEST, EAST, NORTH, SOUTH, DOWN, UP), returning the final state.
/// Template placement runs it once per written position after all writes; the result
/// matches vanilla because every step reads only the previous state and the world.
pub fn update_from_neighbour_shapes(world: &mut dyn BlockAccess, pos: Pos) -> u32 {
    const ORDER: [Direction; 6] = [
        Direction::West,
        Direction::East,
        Direction::North,
        Direction::South,
        Direction::Down,
        Direction::Up,
    ];
    let mut level = ShapeLevel {
        world,
        block_entities: BlockEntities::default(),
        block_events: BlockEvents::default(),
        redstone: RedstoneMemory::default(),
        entities: EntityStore::default(),
        random: LevelRandom::new(0),
        writes: Vec::new(),
    };
    let block_pos = BlockPos::new(pos.0, pos.1, pos.2);
    let mut state = level.block_state(block_pos);
    let mut ticks = BlockTicks::default();
    for direction in ORDER {
        let neighbour_pos = block_pos.relative(direction);
        let neighbour = level.block_state(neighbour_pos);
        state = level.update_shape(
            &mut ticks,
            state,
            block_pos,
            direction,
            neighbour_pos,
            neighbour,
        );
    }
    state.0
}

/// 官方 `StructureTemplate.updateShapeAtEdge(level, 3, shape, minX, minY, minZ)`。
/// `shape` 里是已填充格子的世界坐标，`min` / `max` 是形状的闭区间包围盒。
///
/// Official `StructureTemplate.updateShapeAtEdge(level, 3, shape, minX, minY, minZ)`.
/// `shape` holds the world positions of filled cells; `min` / `max` are the shape's
/// inclusive bounds.
pub fn update_shape_at_edge(
    world: &mut dyn BlockAccess,
    shape: &HashSet<Pos>,
    min: Pos,
    max: Pos,
) -> Vec<(i32, i32, i32, u32)> {
    let size = [max.0 - min.0 + 1, max.1 - min.1 + 1, max.2 - min.2 + 1];
    let mut level = ShapeLevel {
        world,
        block_entities: BlockEntities::default(),
        block_events: BlockEvents::default(),
        redstone: RedstoneMemory::default(),
        entities: EntityStore::default(),
        random: LevelRandom::new(0),
        writes: Vec::new(),
    };
    let cells = ShapeCells::new(shape, min, size);
    let filled = |cell: Pos| match &cells {
        Some(cells) => cells.contains(cell),
        None => shape.contains(&cell),
    };
    let mut ticks = BlockTicks::default();
    for_all_faces(filled, min, size, |cell, direction| {
        if !level.world.live_update_face(cell, direction) {
            update_face(&mut level, &mut ticks, cell, direction);
        }
    });
    level.writes
}

/// 形状落在包围盒里的那部分，一格一个标记。扫面时每一格要问三遍「在不在形状里」，
/// 查这张表比查哈希集合便宜。
///
/// The part of a shape inside its bounding box, one flag per cell. The face sweeps
/// ask three times per cell whether it belongs to the shape, and this table is
/// cheaper to ask than the hash set.
struct ShapeCells {
    filled: Vec<bool>,
    min: Pos,
    size: [i32; 3],
}

impl ShapeCells {
    /// 包围盒大到这么多格以上就不建表，直接查集合。
    /// Boxes above this many cells get no table and query the set instead.
    const MAX_CELLS: usize = 1 << 22;

    fn new(shape: &HashSet<Pos>, min: Pos, size: [i32; 3]) -> Option<Self> {
        let volume = size.iter().try_fold(1_usize, |volume, &side| {
            volume.checked_mul(usize::try_from(side).ok()?)
        })?;
        if volume > Self::MAX_CELLS {
            return None;
        }
        let mut cells = Self {
            filled: vec![false; volume],
            min,
            size,
        };
        for &cell in shape {
            if let Some(index) = cells.index(cell) {
                cells.filled[index] = true;
            }
        }
        Some(cells)
    }

    /// 包围盒外的格子没有下标。
    /// Cells outside the box have no index.
    fn index(&self, cell: Pos) -> Option<usize> {
        let along = |value: i32, min: i32, size: i32| {
            let offset = i64::from(value) - i64::from(min);
            (0..i64::from(size))
                .contains(&offset)
                .then_some(offset as usize)
        };
        let x = along(cell.0, self.min.0, self.size[0])?;
        let y = along(cell.1, self.min.1, self.size[1])?;
        let z = along(cell.2, self.min.2, self.size[2])?;
        Some((x * self.size[1] as usize + y) * self.size[2] as usize + z)
    }

    fn contains(&self, cell: Pos) -> bool {
        self.index(cell).is_some_and(|index| self.filled[index])
    }
}

/// `DiscreteVoxelShape.forAllFaces`：三个轴各扫一遍，形状的每个外表面按官方的先后
/// 报给 `face`（表面所在的那一格和朝外的方向）。`filled` 只会被问到包围盒里的格子。
///
/// `DiscreteVoxelShape.forAllFaces`: one sweep per axis, reporting every outer face
/// of the shape to `face` in the official order (the cell owning the face and the
/// outward direction). `filled` is only asked about cells inside the box.
fn for_all_faces(
    filled: impl Fn(Pos) -> bool,
    min: Pos,
    size: [i32; 3],
    mut face: impl FnMut(Pos, Direction),
) {
    for cycle in [AxisCycle::None, AxisCycle::Forward, AxisCycle::Backward] {
        let inverse = cycle.inverse();
        let c_axis = inverse.axis(2);
        let (a_size, b_size, c_size) = (size[inverse.axis(0)], size[inverse.axis(1)], size[c_axis]);
        let (negative, positive) = match c_axis {
            0 => (Direction::West, Direction::East),
            1 => (Direction::Down, Direction::Up),
            _ => (Direction::North, Direction::South),
        };
        for a in 0..a_size {
            for b in 0..b_size {
                let mut last_full = false;
                for c in 0..=c_size {
                    let cell = |c: i32| {
                        let (x, y, z) = inverse.coords((a, b, c));
                        (min.0 + x, min.1 + y, min.2 + z)
                    };
                    let full = c != c_size && filled(cell(c));
                    if !last_full && full {
                        face(cell(c), negative);
                    }
                    if last_full && !full {
                        face(cell(c - 1), positive);
                    }
                    last_full = full;
                }
            }
        }
    }
}

/// 不含水的树叶：形状更新返回原状态，只排一条这里不要的树叶刻（见文件头），整个跳过。
///
/// A leaf without water: its shape update returns the same state and only schedules the
/// leaf tick this file leaves out (see the top), so skip it altogether.
fn is_inert_leaf(state: BlockState) -> bool {
    state.is_a(mc_bamboo_data::BlockAncestor::LeavesBlock)
        && state.fluid().is_empty()
        && !keep_idle_ticks()
}

/// `updateShapeAtEdge` 里对一个面的处理：先更新形状内的这一格，再更新面对面的邻居。
///
/// One face of `updateShapeAtEdge`: update the cell inside the shape, then the
/// neighbour across the face.
fn update_face(
    level: &mut ShapeLevel<'_>,
    ticks: &mut BlockTicks,
    cell: Pos,
    direction: Direction,
) {
    let pos = BlockPos::new(cell.0, cell.1, cell.2);
    let neighbor_pos = pos.relative(direction);
    let state = level.block_state(pos);
    let neighbor = level.block_state(neighbor_pos);
    let new_state = if is_inert_leaf(state) {
        state
    } else {
        let updated = level.update_shape(ticks, state, pos, direction, neighbor_pos, neighbor);
        if updated != state {
            level.write_block(pos, updated, 2);
        }
        updated
    };
    if is_inert_leaf(neighbor) {
        return;
    }
    let new_neighbor = level.update_shape(
        ticks,
        neighbor,
        neighbor_pos,
        direction.opposite(),
        pos,
        new_state,
    );
    if new_neighbor != neighbor {
        level.write_block(neighbor_pos, new_neighbor, 2);
    }
}

/// 在 `world` 上真的执行一条计划刻，返回它写的方块加上它新排的刻的条数；只给对拍用。
///
/// Really run one tick against `world`, returning how many blocks it wrote plus how many
/// ticks it scheduled; for the oracles only.
#[cfg(feature = "perf")]
pub fn run_tick(world: &mut dyn BlockAccess, tick: GeneratedTick) -> usize {
    use mc_bamboo_blocks::{TickPriority, run_scheduled_ticks};
    let mut level = ShapeLevel {
        world,
        block_entities: BlockEntities::default(),
        block_events: BlockEvents::default(),
        redstone: RedstoneMemory::default(),
        entities: EntityStore::default(),
        random: LevelRandom::new(0),
        writes: Vec::new(),
    };
    let pos = BlockPos::new(tick.pos.0, tick.pos.1, tick.pos.2);
    let mut ticks = BlockTicks::default();
    match tick.kind {
        super::ticks::TickKind::Block(block) => {
            ticks.schedule(pos, block as usize, 0, TickPriority::Normal);
        }
        super::ticks::TickKind::Fluid(fluid) => {
            ticks.schedule_fluid(pos, fluid, 0, TickPriority::Normal);
        }
    }
    run_scheduled_ticks(&mut level, &mut ticks, 0);
    level.writes.len() + ticks.pending().count() + ticks.pending_fluids().count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use mc_bamboo_data::blocks;

    struct Column([u32; 2]);

    impl BlockAccess for Column {
        fn get_block(&self, x: i32, y: i32, z: i32) -> u32 {
            match (x, y, z) {
                (0, 0..=1, 0) => self.0[y as usize],
                _ => blocks::AIR,
            }
        }
        fn set_block(&mut self, x: i32, y: i32, z: i32, state: u32) -> bool {
            assert_eq!((x, z), (0, 0));
            self.0[y as usize] = state;
            true
        }
        fn min_y(&self) -> i32 {
            -64
        }
        fn max_y(&self) -> i32 {
            319
        }
    }

    /// 查表和查集合报出同样的表面、同样的先后；形状里有包围盒外的格子也一样。
    /// The table and the set report the same faces in the same order, also when
    /// the shape has cells outside the box.
    #[test]
    fn the_cell_table_reports_the_faces_of_the_set() {
        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        let mut next = |bound: i32| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % bound as u64) as i32
        };
        let mut reported = 0;
        for round in 0..400 {
            let min = (next(40) - 20, next(40) - 20, next(40) - 20);
            let size = [1 + next(7), 1 + next(9), 1 + next(5)];
            let mut shape = HashSet::new();
            for _ in 0..next(size[0] * size[1] * size[2] + 8) {
                // 各轴多取两格，让一部分格子落在包围盒外。
                // Two extra cells per axis put some of them outside the box.
                shape.insert((
                    min.0 - 1 + next(size[0] + 2),
                    min.1 - 1 + next(size[1] + 2),
                    min.2 - 1 + next(size[2] + 2),
                ));
            }
            let cells = ShapeCells::new(&shape, min, size).expect("small box");
            let faces = |filled: &dyn Fn(Pos) -> bool| {
                let mut faces = Vec::new();
                for_all_faces(filled, min, size, |cell, direction| {
                    faces.push((cell, direction));
                });
                faces
            };
            let from_table = faces(&|cell| cells.contains(cell));
            let from_set = faces(&|cell| shape.contains(&cell));
            assert_eq!(from_table, from_set, "round {round}: {min:?} {size:?}");
            reported += from_table.len();
        }
        assert!(reported > 10_000, "{reported}");
        // 尺寸不是正数、或者大到不建表时没有表，调用方改查集合。
        // No table for a non-positive size or a box too large; callers ask the set.
        assert!(ShapeCells::new(&HashSet::new(), (0, 0, 0), [0, 4, 4]).is_some());
        assert!(ShapeCells::new(&HashSet::new(), (0, 0, 0), [-1, 4, 4]).is_none());
        assert!(ShapeCells::new(&HashSet::new(), (0, 0, 0), [1 << 12, 1 << 12, 2]).is_none());
    }

    #[test]
    fn a_leaf_face_still_updates_the_other_block_in_both_directions() {
        for y in [0, 1] {
            let cell = (0, y, 0);
            let mut column = Column([blocks::OAK_LEAVES, blocks::WHEAT]);
            let writes = update_shape_at_edge(&mut column, &HashSet::from([cell]), cell, cell);
            assert_eq!(column.0, [blocks::OAK_LEAVES, blocks::AIR]);
            assert_eq!(writes, [(0, 1, 0, blocks::AIR)]);
        }
    }
}
