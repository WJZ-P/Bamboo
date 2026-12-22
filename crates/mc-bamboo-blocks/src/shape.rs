//! 碰撞形状的查询和运算，对应官方的 `VoxelShape`、`Shapes`、`SupportType`。
//!
//! 形状就是若干 [`Aabb`] 的并集，运算都在坐标网格上逐格判定：把两边的坐标合并，
//! 每一格取中点看它在不在形状里。官方的体素表示和这个等价，`SHAPE_FACES` 和
//! `STATE_FACTS` 里的官方结果在测试里逐项比过。

use std::borrow::Cow;

pub use mc_bamboo_core::Aabb;
use mc_bamboo_core::{Axis, BlockPos, Direction, Vec3, mth};
use mc_bamboo_data::{Block, BlockAncestor, BlockOffset, blocks};

use crate::{
    context::BlockHit,
    state::{BOTTOM, BlockState, FACING_HOPPER, LEVEL_CAULDRON, STABILITY_DISTANCE, SupportType},
};

/// 比这更近的两个坐标算同一个。官方合并形状时用的是同一个阈值。
pub(crate) const EPSILON: f64 = 1.0e-7;
/// `VoxelShape.calculateFace` 取切片的位置：离方块的面差一点点，切在形状里面。
const FACE_NEAR: f64 = 1.0e-7;
const FACE_FAR: f64 = 0.9999999;

const FULL_BLOCK: &[Aabb] = &[Aabb::new(0.0, 0.0, 0.0, 1.0, 1.0, 1.0)];
/// `SupportType.CENTER` 要求覆盖的形状：`Block.column(2.0, 0.0, 10.0)`。
const CENTER_SUPPORT: &[Aabb] = &[Aabb::new(
    7.0 / 16.0,
    0.0,
    7.0 / 16.0,
    9.0 / 16.0,
    10.0 / 16.0,
    9.0 / 16.0,
)];
/// `SupportType.RIGID` 要求覆盖的形状：完整方块减去中间 12 格宽的柱子，剩下一圈。
const RIGID_SUPPORT: &[Aabb] = &[
    Aabb::new(0.0, 0.0, 0.0, 2.0 / 16.0, 1.0, 1.0),
    Aabb::new(14.0 / 16.0, 0.0, 0.0, 1.0, 1.0, 1.0),
    Aabb::new(2.0 / 16.0, 0.0, 0.0, 14.0 / 16.0, 1.0, 2.0 / 16.0),
    Aabb::new(2.0 / 16.0, 0.0, 14.0 / 16.0, 14.0 / 16.0, 1.0, 1.0),
];

/// 一个形状，相对方块的最小角。不跟着渲染偏移走的形状直接借用生成的表。
pub type Boxes = Cow<'static, [Aabb]>;

/// `CollisionContext`。前两种影响放置，最后一种影响实体的运动。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CollisionContext {
    /// `CollisionContext.empty()`。
    Empty,
    /// `CollisionContext.placementContext(player)`。
    Placement,
    /// `CollisionContext.of(entity)`，见 [`EntityContext`]。
    Entity(EntityContext),
}

/// 实体的碰撞上下文，对应官方的 `EntityCollisionContext` 里和运动有关的那几项。
///
/// The entity collision context: the parts of `EntityCollisionContext` that movement uses.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EntityContext {
    /// `fallDistance`。细雪靠它判断要不要托住实体。
    pub fall_distance: f64,
    /// `entityBottom`，官方的 `entity.getY()`。
    pub bottom: f64,
    /// 是不是 `FallingBlockEntity`。细雪的碰撞形状和这个有关。
    pub falling_block: bool,
    /// `isDescending()`，也就是按着潜行键。下落的方块和点燃的 TNT 不潜行。
    ///
    /// `isDescending()`, the sneak key. Falling blocks and primed TNT do not sneak.
    pub descending: bool,
    /// `isPlacement()`。`CollisionContext.withPosition` 会把它设上，细雪和脚手架因此没有碰撞。
    ///
    /// `isPlacement()`. `CollisionContext.withPosition` sets it, so powder snow and scaffolding have no collision.
    pub placement: bool,
    /// `canEntityWalkOnPowderSnow`：实体类型在 `powder_snow_walkable_mobs` 里，或者脚上
    /// 穿着皮革靴。现有三种实体都不是，玩家按脚槽的装备填。
    pub powder_snow_walkable: bool,
    /// `LivingEntity.canStandOnFluid(岩浆)`：炽足兽。岩浆源方块对它有
    /// `getLiquidCollisionShape()`（`Block.column(16, 0, 8)`）那么高的碰撞形状，
    /// 由 [`crate::world`] 的碰撞收集按上一格的流体判定。
    ///
    /// `LivingEntity.canStandOnFluid(lava)`: striders. Lava source blocks give them a
    /// collision shape as tall as `getLiquidCollisionShape()` (`Block.column(16, 0, 8)`);
    /// the collision walk in [`crate::world`] checks the fluid above.
    pub stands_on_lava: bool,
}

/// `Strider.getLiquidCollisionShape()`：`Block.column(16, 0, 8)`。
///
/// `Strider.getLiquidCollisionShape()`: `Block.column(16, 0, 8)`.
pub const LAVA_FLOOR: Aabb = Aabb::new(0.0, 0.0, 0.0, 1.0, 0.5, 1.0);

impl EntityContext {
    /// `LiquidBlock.getCollisionShape` 对能站在岩浆上的实体：岩浆源（`LEVEL == 0`）、
    /// 实体底面在 [`LAVA_FLOOR`] 顶上（`isAbove`），且上一格的流体不是岩浆
    /// （`canStandOnFluid` 的 `!above.isSame(current)`）。
    ///
    /// `LiquidBlock.getCollisionShape` for an entity that stands on lava: a lava source
    /// (`LEVEL == 0`), the entity bottom above [`LAVA_FLOOR`] (`isAbove`), and no lava
    /// in the cell above (`!above.isSame(current)` in `canStandOnFluid`).
    pub fn lava_floor(&self, state: BlockState, pos: BlockPos, above: BlockState) -> bool {
        self.stands_on_lava
            && state.is(blocks::LAVA)
            && state.fluid().is_source()
            && self.is_above(&[LAVA_FLOOR], pos)
            && !above.fluid().is_lava()
    }

    /// `EntityCollisionContext.isAbove`。
    fn is_above(&self, shape: &[Aabb], pos: BlockPos) -> bool {
        let max = shape
            .iter()
            .map(|bounds| bounds.max_y)
            .fold(f64::NEG_INFINITY, f64::max);
        self.bottom > f64::from(pos.y) + max - f64::from(1.0e-5_f32)
    }
}

/// `BooleanOp` 里用得到的几个。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BooleanOp {
    OnlyFirst,
    OnlySecond,
    NotSame,
    And,
}

impl BooleanOp {
    const fn apply(self, first: bool, second: bool) -> bool {
        match self {
            Self::OnlyFirst => first && !second,
            Self::OnlySecond => second && !first,
            Self::NotSame => first != second,
            Self::And => first && second,
        }
    }
}

/// `BlockState.getOffset`：这个位置上的偏移。
fn offset_at(offset: BlockOffset, pos: BlockPos) -> Vec3 {
    let seed = mth::seed(pos.x, 0, pos.z);
    let limit = f64::from(offset.max_horizontal);
    let step = |bits: i64| f64::from((bits & 15) as f32 / 15.0);
    let horizontal = |bits: i64| mth::clamp((step(bits) - 0.5) * 0.5, -limit, limit);
    let y = if offset.vertical {
        (step(seed >> 4) - 1.0) * f64::from(offset.max_vertical)
    } else {
        0.0
    };
    Vec3::new(horizontal(seed), y, horizontal(seed >> 8))
}

/// 表里存的是偏移之前的形状，这里加上这个位置的偏移。
fn at_position(shape: &'static [Aabb], block: &Block, pos: BlockPos) -> Boxes {
    match block.offset {
        Some(offset) if offset.moves_shape && !shape.is_empty() => {
            let Vec3 { x, y, z } = offset_at(offset, pos);
            Cow::Owned(moved(shape, x, y, z))
        }
        _ => Cow::Borrowed(shape),
    }
}

/// 每个盒子都平移后的形状，`VoxelShape.move`。
pub fn moved(shape: &[Aabb], dx: f64, dy: f64, dz: f64) -> Vec<Aabb> {
    shape
        .iter()
        .map(|&bounds| bounds.moved(dx, dy, dz))
        .collect()
}

/// 活塞推实体逐盒用的碰撞盒子：`PistonMovingBlockEntity.moveCollidedEntities` 走的是
/// `getCollisionShape(...).toAabbs()` 原样的盒子，见 [`mc_bamboo_data::collision_aabbs`]。
/// 只有长活塞头和 [`collision_boxes`] 不同（那里在网格线上切开过）。
///
/// The collision boxes a piston push walks one by one:
/// `PistonMovingBlockEntity.moveCollidedEntities` iterates the plain
/// `getCollisionShape(...).toAabbs()` boxes, see [`mc_bamboo_data::collision_aabbs`].
/// Only long piston heads differ from [`collision_boxes`], which cuts them at the grid lines.
pub fn push_boxes(state: BlockState, pos: BlockPos) -> Boxes {
    at_position(mc_bamboo_data::collision_aabbs(state.0), state.block(), pos)
}

/// 表里的碰撞形状，`Behaviour::collision_boxes` 的默认实现。
pub fn collision_boxes(state: BlockState, pos: BlockPos, context: CollisionContext) -> Boxes {
    match context {
        CollisionContext::Entity(entity) => entity_collision_boxes(state, pos, entity),
        CollisionContext::Empty => {
            at_position(mc_bamboo_data::collision_shape(state.0), state.block(), pos)
        }
        CollisionContext::Placement => at_position(
            mc_bamboo_data::placement_collision_shape(state.0),
            state.block(),
            pos,
        ),
    }
}

/// `BlockState.getCollisionShape`：`moving_piston` 是 `dynamicShape`，官方在这里问
/// `MovingPistonBlock.getCollisionShape`，也就是这一格的方块实体算出来的形状。
///
/// `piston` 是这一格 [`PistonMoving`](crate::PistonMoving) 的形状，`None` 表示没有
/// 方块实体：官方这时给 `Shapes.empty()`。`shulker` 是这一格潜影盒实体的包围盒，
/// `None` 表示没有实体：官方的 `ShulkerBoxBlock.getShape` 这时给 `Shapes.block()`。
/// 形状相对这一格的最小角，和 [`collision_boxes`] 的返回值一样。
pub fn block_collision_boxes(
    state: BlockState,
    pos: BlockPos,
    context: CollisionContext,
    piston: Option<&[Aabb]>,
    shulker: Option<Aabb>,
) -> Boxes {
    if state.is(blocks::MOVING_PISTON) {
        return Cow::Owned(piston.unwrap_or(&[]).to_vec());
    }
    if state.is_a(BlockAncestor::ShulkerBoxBlock) {
        return Cow::Owned(vec![shulker.unwrap_or(FULL_BLOCK[0])]);
    }
    collision_boxes(state, pos, context)
}

/// `PowderSnowBlock.FALLING_COLLISION_SHAPE`：`Shapes.box(0, 0, 0, 1, 0.9, 1)`。
const POWDER_SNOW_FALLING: Aabb = Aabb::new(0.0, 0.0, 0.0, 1.0, 0.9, 1.0);

/// `ScaffoldingBlock.SHAPE_STABLE`：上面一整块加四根角柱。
const SCAFFOLDING_STABLE: &[Aabb] = &[
    Aabb::new(0.0, 14.0 / 16.0, 0.0, 1.0, 1.0, 1.0),
    Aabb::new(0.0, 0.0, 0.0, 2.0 / 16.0, 1.0, 2.0 / 16.0),
    Aabb::new(14.0 / 16.0, 0.0, 0.0, 1.0, 1.0, 2.0 / 16.0),
    Aabb::new(14.0 / 16.0, 0.0, 14.0 / 16.0, 1.0, 1.0, 1.0),
    Aabb::new(0.0, 0.0, 14.0 / 16.0, 2.0 / 16.0, 1.0, 1.0),
];

/// `ScaffoldingBlock.SHAPE_UNSTABLE_BOTTOM`：`Block.column(16.0, 0.0, 2.0)`。
const SCAFFOLDING_UNSTABLE_BOTTOM: Aabb = Aabb::new(0.0, 0.0, 0.0, 1.0, 2.0 / 16.0, 1.0);

/// 实体上下文下的碰撞形状。只有细雪和脚手架按实体改形状，别的方块和空上下文一样。
fn entity_collision_boxes(state: BlockState, pos: BlockPos, entity: EntityContext) -> Boxes {
    if state.is_a(BlockAncestor::PowderSnowBlock) {
        // `isPlacement()` 时官方直接返回空形状，连 `fallDistance > 2.5` 也不托。
        //
        // With `isPlacement()`, vanilla returns an empty shape, even when `fallDistance > 2.5`.
        if entity.placement {
            return Cow::Borrowed(&[]);
        }
        // `fallDistance > 2.5` 时整块都托住；下落的方块永远拿 `super.getCollisionShape`，
        // 也就是整格。生物穿皮革靴子的那个分支走不到这里。
        if entity.fall_distance > 2.5 {
            return at_position(&[POWDER_SNOW_FALLING], state.block(), pos);
        }
        if entity.falling_block
            || (entity.powder_snow_walkable
                && entity.is_above(FULL_BLOCK, pos)
                && !entity.descending)
        {
            return outline_boxes(state, pos);
        }
        return Cow::Borrowed(&[]);
    }
    if state.is_a(BlockAncestor::ScaffoldingBlock) {
        if entity.placement {
            return Cow::Borrowed(&[]);
        }
        if entity.is_above(FULL_BLOCK, pos) && !entity.descending {
            return at_position(SCAFFOLDING_STABLE, state.block(), pos);
        }
        let bottom = state.get(BOTTOM);
        let dangling = state.get(STABILITY_DISTANCE) != 0 && bottom;
        // `isAbove(SHAPE_BELOW_BLOCK, pos, true)`：下面那格的顶面是 `pos.y`。
        let above_below = entity.bottom > f64::from(pos.y) - f64::from(1.0e-5_f32);
        if dangling && above_below {
            return at_position(&[SCAFFOLDING_UNSTABLE_BOTTOM], state.block(), pos);
        }
        return Cow::Borrowed(&[]);
    }
    at_position(mc_bamboo_data::collision_shape(state.0), state.block(), pos)
}

/// `BlockState.hasLargeCollisionShape`：碰撞形状伸出 0 到 1 以外。
///
/// 官方的 `BlockCollisions` 只在实体盒子碰到搜索范围边界时才看这个：没有伸出格的形状
/// 不可能碰到边上的方块。`dynamicShape` 方块没有形状缓存，官方这时一律返回真，
/// 因为形状要按位置现算；表里那份恒定的形状（移动活塞是空）不代表真实结果。
pub fn has_large_collision_shape(state: BlockState) -> bool {
    state.block().dynamic_shape
        || mc_bamboo_data::collision_shape(state.0)
            .iter()
            .any(|bounds| {
                [Axis::X, Axis::Y, Axis::Z]
                    .into_iter()
                    .any(|axis| bounds.min(axis) < 0.0 || bounds.max(axis) > 1.0)
            })
}

/// `BlockState.getEntityInsideCollisionShape`：判断实体“在这一格里”用的形状。
///
/// 官方的 `BlockBehaviour` 默认返回整格，和碰撞形状无关；只有五个类改了它。
/// `moving_piston` 也因此是整格，不读方块实体的动画形状。
pub fn entity_inside_boxes(state: BlockState, pos: BlockPos, entity: EntityContext) -> Boxes {
    if state.is_a(BlockAncestor::PowderSnowBlock) {
        let boxes = collision_boxes(state, pos, CollisionContext::Entity(entity));
        return if boxes.is_empty() {
            Cow::Borrowed(FULL_BLOCK)
        } else {
            boxes
        };
    }
    if state.is_a(BlockAncestor::TripWireBlock) || state.is_a(BlockAncestor::EndPortalBlock) {
        return outline_boxes(state, pos);
    }
    if state.is_a(BlockAncestor::LavaCauldronBlock) {
        let lava = sixteenths(2.0, 4.0, 2.0, 14.0, 15.0, 14.0);
        return Cow::Owned([cauldron_shell().to_vec(), vec![lava]].concat());
    }
    if state.is_a(BlockAncestor::LayeredCauldronBlock) {
        let level = state.try_get(LEVEL_CAULDRON).unwrap_or(1);
        let height = 6.0 + 3.0 * f64::from(level.clamp(1, 3));
        let filled = sixteenths(2.0, 4.0, 2.0, 14.0, height, 14.0);
        return Cow::Owned([cauldron_shell().to_vec(), vec![filled]].concat());
    }
    // 默认返回静态的 `Shapes.block()`，不调用 `getShape`，也不带渲染偏移。
    Cow::Borrowed(FULL_BLOCK)
}

/// `getShape`，也就是选中框。
pub fn outline_boxes(state: BlockState, pos: BlockPos) -> Boxes {
    at_position(mc_bamboo_data::outline_shape(state.0), state.block(), pos)
}

/// `getVisualShape`：视线 clip 用的形状，透明的方块没有形状。
pub fn visual_boxes(state: BlockState, pos: BlockPos) -> Boxes {
    at_position(mc_bamboo_data::visual_shape(state.0), state.block(), pos)
}

/// `getBlockSupportShape`。
pub fn support_boxes(state: BlockState, pos: BlockPos) -> Boxes {
    at_position(mc_bamboo_data::support_shape(state.0), state.block(), pos)
}

/// `Block.box`：以十六分之一格为单位的盒子。
const fn sixteenths(
    min_x: f64,
    min_y: f64,
    min_z: f64,
    max_x: f64,
    max_y: f64,
    max_z: f64,
) -> Aabb {
    Aabb::new(
        min_x / 16.0,
        min_y / 16.0,
        min_z / 16.0,
        max_x / 16.0,
        max_y / 16.0,
        max_z / 16.0,
    )
}

/// `AbstractCauldronBlock.SHAPE_INSIDE`：`Block.column(12.0, 4.0, 16.0)`。
const CAULDRON_INSIDE: Aabb = sixteenths(2.0, 4.0, 2.0, 14.0, 16.0, 14.0);
/// 漏斗构造函数里的 `inside`：`Block.column(12.0, 11.0, 16.0)`。
const HOPPER_INSIDE: Aabb = sixteenths(2.0, 11.0, 2.0, 14.0, 16.0, 14.0);

/// `AbstractCauldronBlock.SHAPE` 的外壳，和炼药锅的碰撞形状是同一组盒子。
fn cauldron_shell() -> &'static [Aabb] {
    mc_bamboo_data::collision_shape(blocks::WATER_CAULDRON)
}

/// `getInteractionShape`：射线碰到选中框后，再碰到这个形状更近时报告它的面。
///
/// 只有炼药锅、堆肥桶、漏斗和脚手架覆盖了它，形状是这几个类的常量。
pub fn interaction_boxes(state: BlockState) -> Vec<Aabb> {
    if state.is_a(BlockAncestor::AbstractCauldronBlock) {
        return vec![CAULDRON_INSIDE];
    }
    if state.is_a(BlockAncestor::ComposterBlock) || state.is_a(BlockAncestor::ScaffoldingBlock) {
        return FULL_BLOCK.to_vec();
    }
    if state.is_a(BlockAncestor::HopperBlock) {
        // 朝北的出口上面那段是 `Block.boxZ(4.0, 8.0, 10.0, 0.0, 4.0)`，别的朝向绕方块中心转过去。
        let spout = match state.get(FACING_HOPPER) {
            Direction::North => sixteenths(6.0, 8.0, 0.0, 10.0, 10.0, 4.0),
            Direction::East => sixteenths(12.0, 8.0, 6.0, 16.0, 10.0, 10.0),
            Direction::South => sixteenths(6.0, 8.0, 12.0, 10.0, 10.0, 16.0),
            Direction::West => sixteenths(0.0, 8.0, 6.0, 4.0, 10.0, 10.0),
            Direction::Down | Direction::Up => return vec![HOPPER_INSIDE],
        };
        return vec![HOPPER_INSIDE, spout];
    }
    Vec::new()
}

/// `SupportType.isSupporting`：`shape` 是方块的支撑形状。
pub fn is_supporting(shape: &[Aabb], face: Direction, support: SupportType) -> bool {
    let required = match support {
        SupportType::Full => return is_face_full(shape, face),
        SupportType::Center => CENTER_SUPPORT,
        SupportType::Rigid => RIGID_SUPPORT,
    };
    !join_is_not_empty(&face_shape(shape, face), required, BooleanOp::OnlySecond)
}

/// 形状就是那一格整块，`blockShape == Shapes.block()`。
///
/// 状态表里的整块形状都是同一个盒子，按值比和官方的按引用比等价。
pub fn is_unit_cube(shape: &[Aabb]) -> bool {
    shape == FULL_BLOCK
}

/// `Block.isShapeFullBlock`。
pub fn is_full_block(shape: &[Aabb]) -> bool {
    !join_is_not_empty(FULL_BLOCK, shape, BooleanOp::NotSame)
}

/// `Block.isFaceFull`。
pub fn is_face_full(shape: &[Aabb], face: Direction) -> bool {
    is_full_block(&face_shape(shape, face))
}

/// `VoxelShape.getFaceShape`：形状贴着这个面的那一层，沿着面的法线拉成一格厚。
pub fn face_shape(shape: &[Aabb], face: Direction) -> Vec<Aabb> {
    let axis = face.axis();
    let plane = if face.is_positive() {
        FACE_FAR
    } else {
        FACE_NEAR
    };
    shape
        .iter()
        .filter(|bounds| bounds.min(axis) <= plane && plane < bounds.max(axis))
        .map(|&bounds| stretched(bounds, axis))
        .collect()
}

/// `Shapes.mergedFaceOccludes`：`shape` 朝 `direction` 的面和 `occluder` 朝回来的面合起来盖满了整个面。
///
/// 官方比的是“整格减去两个面还剩不剩”，不是“和整格一样”：墙和栅栏的碰撞盒比一格高，伸出去的部分不算。
///
/// 整格自己就盖满；两边都空就什么也盖不住。这两种最常见，不用真的合并。
///
/// A full block covers the face by itself and two empty shapes cover nothing; those are
/// the common cases and need no merging.
pub fn merged_face_occludes(shape: &[Aabb], occluder: &[Aabb], direction: Direction) -> bool {
    if shape.is_empty() && occluder.is_empty() {
        return false;
    }
    if is_unit_cube(shape) || is_unit_cube(occluder) {
        return true;
    }
    let mut faces = face_shape(shape, direction);
    faces.extend(face_shape(occluder, direction.opposite()));
    !join_is_not_empty(FULL_BLOCK, &faces, BooleanOp::OnlyFirst)
}

/// 这个盒子在 `axis` 上撑满 0 到 1。
const fn stretched(bounds: Aabb, axis: Axis) -> Aabb {
    let mut result = bounds;
    match axis {
        Axis::X => (result.min_x, result.max_x) = (0.0, 1.0),
        Axis::Y => (result.min_y, result.max_y) = (0.0, 1.0),
        Axis::Z => (result.min_z, result.max_z) = (0.0, 1.0),
    }
    result
}

// 单个查询盒和某个小盒相交，等价于三轴各有一个共用的网格中点。所有小盒
// 一起合并坐标（包括已排除的盒），否则贴面处的舍入会变。
// A query box meets a cell of a given box iff each axis has a common midpoint.
// Even rejected boxes contribute coordinates to the shared epsilon grid.
fn intersects_box(shape: &[Aabb], query: Aabb) -> bool {
    if !shape.iter().any(|&bounds| query.intersects(bounds)) {
        return false;
    }
    let mut candidates = u16::MAX;
    for axis in [Axis::X, Axis::Y, Axis::Z] {
        let mut pairs = [[0.0; 2]; u16::BITS as usize + 1];
        let pairs = &mut pairs[..=shape.len()];
        for (pair, bounds) in pairs.iter_mut().zip(shape.iter().chain([&query])) {
            *pair = [bounds.min(axis), bounds.max(axis)];
        }
        let coords = pairs.as_flattened_mut();
        coords.sort_unstable_by(f64::total_cmp);
        let mut kept = coords[0];
        let mut hits = 0;
        for &next in &coords[1..] {
            if next - kept < EPSILON {
                continue;
            }
            let mid = (kept + next) / 2.0;
            kept = next;
            if query.min(axis) <= mid && mid < query.max(axis) {
                for (i, bounds) in shape.iter().enumerate() {
                    if bounds.min(axis) <= mid && mid < bounds.max(axis) {
                        hits |= 1 << i;
                    }
                }
            }
        }
        candidates &= hits;
        if candidates == 0 {
            return false;
        }
    }
    true
}

/// `Shapes.joinIsNotEmpty`：两个形状按 `op` 合并后还有没有东西。
pub fn join_is_not_empty(first: &[Aabb], second: &[Aabb], op: BooleanOp) -> bool {
    if first.is_empty() || second.is_empty() {
        return op.apply(!first.is_empty(), !second.is_empty());
    }
    if op == BooleanOp::And
        && let [query] = second
        && first.len() <= u16::BITS as usize
    {
        return intersects_box(first, *query);
    }
    // 求交时外包盒分开（或只贴着）就不会有共同的点：下面逐格取的中点要同时落进两边的盒子，
    // 而 [`contains`] 不含上界。和逐格算的答案相同，只是省了三次排序和分配。
    // For an intersection, bounds that are apart (or only touching) share no point:
    // the cell midpoints below would have to fall inside boxes of both shapes, and
    // [`contains`] excludes the upper bound. Same answer as the cell walk, minus three
    // sorts and allocations.
    if matches!(op, BooleanOp::And) && bounds_apart(first, second) {
        return false;
    }
    let xs = merged_coordinates(first, second, Axis::X);
    let ys = merged_coordinates(first, second, Axis::Y);
    let zs = merged_coordinates(first, second, Axis::Z);
    xs.windows(2).any(|x| {
        ys.windows(2).any(|y| {
            zs.windows(2).any(|z| {
                let point = Vec3::new(middle(x), middle(y), middle(z));
                op.apply(contains(first, point), contains(second, point))
            })
        })
    })
}

/// `Shapes.joinUnoptimized`：按 `op` 合并两个形状，返回结果里全部非空小盒。
///
/// `Shapes.joinUnoptimized`: combine two shapes under `op` and return all occupied cells.
pub fn join_boxes(first: &[Aabb], second: &[Aabb], op: BooleanOp) -> Vec<Aabb> {
    if first.is_empty() {
        return match op {
            BooleanOp::OnlySecond | BooleanOp::NotSame => second.to_vec(),
            BooleanOp::OnlyFirst | BooleanOp::And => Vec::new(),
        };
    }
    if second.is_empty() {
        return match op {
            BooleanOp::OnlyFirst | BooleanOp::NotSame => first.to_vec(),
            BooleanOp::OnlySecond | BooleanOp::And => Vec::new(),
        };
    }
    let xs = merged_coordinates(first, second, Axis::X);
    let ys = merged_coordinates(first, second, Axis::Y);
    let zs = merged_coordinates(first, second, Axis::Z);
    let mut out = Vec::new();
    for x in xs.windows(2) {
        for y in ys.windows(2) {
            for z in zs.windows(2) {
                let point = Vec3::new(middle(x), middle(y), middle(z));
                if op.apply(contains(first, point), contains(second, point)) {
                    out.push(Aabb::new(x[0], y[0], z[0], x[1], y[1], z[1]));
                }
            }
        }
    }
    out
}

/// 两组盒子的外包盒在某一轴上分开或贴着。坐标里有 NaN 时比较为假，回到逐格计算。
///
/// The bounds of two box lists are apart or touching on some axis. A NaN compares
/// false and falls back to the cell walk.
fn bounds_apart(first: &[Aabb], second: &[Aabb]) -> bool {
    let extent = |shape: &[Aabb], axis: Axis| {
        shape
            .iter()
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), bounds| {
                (low.min(bounds.min(axis)), high.max(bounds.max(axis)))
            })
    };
    [Axis::X, Axis::Y, Axis::Z].into_iter().any(|axis| {
        let (first_min, first_max) = extent(first, axis);
        let (second_min, second_max) = extent(second, axis);
        first_max <= second_min || second_max <= first_min
    })
}

fn middle(pair: &[f64]) -> f64 {
    (pair[0] + pair[1]) / 2.0
}

fn merged_coordinates(first: &[Aabb], second: &[Aabb], axis: Axis) -> Vec<f64> {
    let mut coordinates: Vec<f64> = first
        .iter()
        .chain(second)
        .flat_map(|bounds| [bounds.min(axis), bounds.max(axis)])
        .collect();
    coordinates.sort_by(f64::total_cmp);
    coordinates.dedup_by(|next, kept| *next - *kept < EPSILON);
    coordinates
}

/// 这个点在形状里。下界算在里面，上界不算，和官方的 `findIndex` 一致。
pub fn contains(shape: &[Aabb], point: Vec3) -> bool {
    shape.iter().any(|bounds| {
        bounds.min_x <= point.x
            && point.x < bounds.max_x
            && bounds.min_y <= point.y
            && point.y < bounds.max_y
            && bounds.min_z <= point.z
            && point.z < bounds.max_z
    })
}

/// `VoxelShape.clip`：从 `from` 到 `to` 的线段碰到 `pos` 这一格里的形状时，返回碰撞点。
pub fn clip(shape: &[Aabb], from: Vec3, to: Vec3, pos: BlockPos) -> Option<BlockHit> {
    if shape.is_empty() {
        return None;
    }
    let delta = to.subtract(from);
    if delta.distance_to_sqr(Vec3::default()) < EPSILON {
        return None;
    }
    let test_point = from.add(delta.scale(0.001));
    if contains(shape, test_point.subtract(pos.corner())) {
        let face = Direction::nearest_to(delta.x, delta.y, delta.z).opposite();
        return Some(BlockHit {
            pos,
            face,
            location: test_point,
            inside: true,
        });
    }
    clip_boxes(shape, from, delta, pos)
}

/// `AABB.clip`：线段穿过的最近的盒子表面。
fn clip_boxes(shape: &[Aabb], from: Vec3, delta: Vec3, pos: BlockPos) -> Option<BlockHit> {
    let mut nearest = Nearest {
        scale: 1.0,
        face: None,
    };
    for bounds in shape {
        nearest.check_box(bounds.at(pos), from, delta);
    }
    let face = nearest.face?;
    Some(BlockHit {
        pos,
        face,
        location: from.add(delta.scale(nearest.scale)),
        inside: false,
    })
}

/// `AABB.getDirection` 的累积状态：目前最近的碰撞点在线段的哪个比例上，碰到了哪个面。
struct Nearest {
    scale: f64,
    face: Option<Direction>,
}

impl Nearest {
    fn check_box(&mut self, bounds: Aabb, from: Vec3, delta: Vec3) {
        let (x, y, z) = (Axis::X, Axis::Y, Axis::Z);
        self.check_axis(bounds, from, delta, x, y, z);
        self.check_axis(bounds, from, delta, y, z, x);
        self.check_axis(bounds, from, delta, z, x, y);
    }

    /// 线段朝 `axis` 的正方向走，只可能穿过这根轴上较小的那个面。
    fn check_axis(&mut self, bounds: Aabb, from: Vec3, delta: Vec3, axis: Axis, b: Axis, c: Axis) {
        let step = component(delta, axis);
        if step > EPSILON {
            self.check_face(
                bounds,
                from,
                delta,
                bounds.min(axis),
                axis.negative(),
                [axis, b, c],
            );
        } else if step < -EPSILON {
            self.check_face(
                bounds,
                from,
                delta,
                bounds.max(axis),
                axis.positive(),
                [axis, b, c],
            );
        }
    }

    /// `AABB.clipPoint`。
    fn check_face(
        &mut self,
        bounds: Aabb,
        from: Vec3,
        delta: Vec3,
        plane: f64,
        face: Direction,
        [a, b, c]: [Axis; 3],
    ) {
        let scale = (plane - component(from, a)) / component(delta, a);
        let point_b = component(from, b) + scale * component(delta, b);
        let point_c = component(from, c) + scale * component(delta, c);
        if 0.0 < scale
            && scale < self.scale
            && bounds.min(b) - EPSILON < point_b
            && point_b < bounds.max(b) + EPSILON
            && bounds.min(c) - EPSILON < point_c
            && point_c < bounds.max(c) + EPSILON
        {
            self.scale = scale;
            self.face = Some(face);
        }
    }
}

const fn component(vector: Vec3, axis: Axis) -> f64 {
    match axis {
        Axis::X => vector.x,
        Axis::Y => vector.y,
        Axis::Z => vector.z,
    }
}

#[cfg(test)]
mod tests {
    use mc_bamboo_data::{blocks, facts, shapes, state_facts};

    use super::*;

    const SUPPORT_TYPES: [SupportType; 3] =
        [SupportType::Full, SupportType::Center, SupportType::Rigid];

    fn sturdy_bits(shape: &[Aabb]) -> u64 {
        let mut bits = 0;
        for (index, support) in SUPPORT_TYPES.into_iter().enumerate() {
            for face in Direction::ALL {
                if is_supporting(shape, face, support) {
                    bits |= 1 << (index as u32 * 6 + face.id() as u32);
                }
            }
        }
        bits
    }

    /// 官方的 `isFaceFull` 和 `getFaceShape` 在全部形状上的结果。
    #[test]
    fn face_queries_match_the_official_table() {
        for (index, shape) in shapes::SHAPES.iter().enumerate() {
            let official = shapes::SHAPE_FACES[index];
            for face in Direction::ALL {
                let id = face.id() as u32;
                assert_eq!(
                    is_face_full(shape, face),
                    official & (1 << id) != 0,
                    "第 {index} 个形状的 {face:?} 面"
                );
                assert_eq!(
                    !face_shape(shape, face).is_empty(),
                    official & (1 << (6 + id)) != 0,
                    "第 {index} 个形状的 {face:?} 切片"
                );
            }
        }
    }

    /// 全部状态的 18 个 `isFaceSturdy` 位都能从支撑形状算出来。
    #[test]
    fn sturdy_facts_match_the_support_shapes() {
        for id in 0..blocks::TOTAL_STATES {
            let state = BlockState(id);
            if state
                .block()
                .offset
                .is_some_and(|offset| offset.moves_shape)
            {
                continue;
            }
            let shape = mc_bamboo_data::support_shape(id);
            assert_eq!(
                sturdy_bits(shape),
                state_facts(id) & facts::STURDY_MASK,
                "{} ({id})",
                state.block().name
            );
        }
    }

    /// 形状跟着偏移走的方块，官方在几个位置上的结果。
    #[test]
    fn offset_shapes_match_the_official_samples() {
        for &(id, x, y, z, bits) in shapes::OFFSET_STURDY_SAMPLES {
            let state = BlockState(id);
            let pos = BlockPos::new(x, y, z);
            assert_eq!(
                sturdy_bits(&support_boxes(state, pos)),
                u64::from(bits),
                "{} ({id}) 在 {pos:?}",
                state.block().name
            );
        }
    }

    #[test]
    fn full_block_is_only_the_exact_cube() {
        assert!(is_full_block(FULL_BLOCK));
        assert!(!is_full_block(&[]));
        assert!(!is_full_block(&[Aabb::new(0.0, 0.0, 0.0, 1.0, 0.5, 1.0)]));
        // 栅栏的碰撞盒比一格高，所以不算完整方块。
        assert!(!is_full_block(&[Aabb::new(0.0, 0.0, 0.0, 1.0, 1.5, 1.0)]));
    }

    /// 官方 `getEntityInsideCollisionShape` 默认整格，五个覆盖类各按自己的形状。
    #[test]
    fn entity_inside_shapes_follow_the_block_class() {
        let entity = EntityContext {
            fall_distance: 0.0,
            bottom: 0.0,
            falling_block: false,
            descending: false,
            placement: false,
            powder_snow_walkable: false,
            stands_on_lava: false,
        };
        let pos = BlockPos::new(3, 4, 5);
        let inside = |state: u32| entity_inside_boxes(BlockState(state), pos, entity);
        // 没有碰撞形状的方块在这一项里仍是整格。
        for state in [blocks::MOVING_PISTON, blocks::COBWEB, blocks::AIR] {
            assert_eq!(inside(state), FULL_BLOCK, "state {state}");
        }
        // 细雪空碰撞时整格；下落超过 2.5 格时是 0.9 高的碰撞盒。
        let powder = inside(blocks::POWDER_SNOW);
        assert_eq!(powder, FULL_BLOCK);
        let falling = EntityContext {
            fall_distance: 3.0,
            ..entity
        };
        assert_eq!(
            entity_inside_boxes(BlockState(blocks::POWDER_SNOW), pos, falling),
            [POWDER_SNOW_FALLING].as_slice()
        );
        // 绊线和末地传送门按选中框，炼药锅按水位。
        assert_eq!(
            inside(blocks::END_PORTAL),
            outline_boxes(BlockState(blocks::END_PORTAL), pos)
        );
        assert_eq!(
            inside(blocks::TRIPWIRE),
            outline_boxes(BlockState(blocks::TRIPWIRE), pos)
        );
        for (level, height) in [(1, 9.0), (2, 12.0), (3, 15.0)] {
            let state = BlockState(blocks::WATER_CAULDRON).with(LEVEL_CAULDRON, level);
            let boxes = entity_inside_boxes(state, pos, entity);
            assert_eq!(boxes.len(), cauldron_shell().len() + 1, "水位 {level}");
            assert_eq!(
                boxes.last().copied(),
                Some(sixteenths(2.0, 4.0, 2.0, 14.0, height, 14.0))
            );
        }
        let lava = inside(blocks::LAVA_CAULDRON);
        assert_eq!(lava.len(), cauldron_shell().len() + 1);
        assert_eq!(
            lava.last().copied(),
            Some(sixteenths(2.0, 4.0, 2.0, 14.0, 15.0, 14.0))
        );
    }

    #[test]
    fn collision_follows_the_context() {
        let scaffolding = BlockState(blocks::SCAFFOLDING);
        let pos = BlockPos::new(3, 4, 5);
        assert!(!collision_boxes(scaffolding, pos, CollisionContext::Empty).is_empty());
        assert!(collision_boxes(scaffolding, pos, CollisionContext::Placement).is_empty());
    }

    #[test]
    fn offset_shapes_move_with_the_position() {
        let bamboo = BlockState(blocks::BAMBOO);
        let first = collision_boxes(bamboo, BlockPos::new(1, 0, 1), CollisionContext::Empty);
        let second = collision_boxes(bamboo, BlockPos::new(5, 0, -7), CollisionContext::Empty);
        assert_ne!(first, second);

        // 高草只有渲染偏移，形状不动。
        let grass = BlockState(blocks::TALL_GRASS);
        let shape = outline_boxes(grass, BlockPos::new(1, 0, 1));
        assert_eq!(shape, outline_boxes(grass, BlockPos::new(5, 0, -7)));
    }

    #[test]
    fn single_query_matches_the_complete_shape_grid() {
        for origin in [0.0, -64.0, 29_999_999.0] {
            let mut boxes = Vec::new();
            for i in 0..17 {
                let x = origin + f64::from(i) * 0.125;
                let y = f64::from(i % 2);
                boxes.push(Aabb::new(x, y, 0.0, x + 0.125, y + 1.0, 1.0));
                for delta in [-2.0, -1.0, -0.9, 0.0, 0.9, 1.0, 2.0] {
                    for bottom in [0.0, 1.0] {
                        let end = x + delta * EPSILON;
                        let query = [Aabb::new(x - 0.12, bottom, 0.0, end, bottom + 0.5, 0.5)];
                        assert_eq!(
                            join_is_not_empty(&boxes, &query, BooleanOp::And),
                            !join_boxes(&boxes, &query, BooleanOp::And).is_empty(),
                            "{boxes:?} {query:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn join_handles_empty_shapes_like_the_game() {
        assert!(join_is_not_empty(FULL_BLOCK, &[], BooleanOp::OnlyFirst));
        assert!(!join_is_not_empty(&[], FULL_BLOCK, BooleanOp::OnlyFirst));
        assert!(join_is_not_empty(&[], FULL_BLOCK, BooleanOp::OnlySecond));
        assert!(!join_is_not_empty(&[], &[], BooleanOp::And));
    }

    /// 外包盒先判的快速否定和逐格计算的答案一致：随机的一到两个盒子，坐标取在
    /// 四分之一格上，分开、贴着、重叠都会出现。
    /// The bounds shortcut agrees with the cell walk on random one- or two-box
    /// shapes whose coordinates sit on quarter blocks, so apart, touching and
    /// overlapping all occur.
    #[test]
    fn intersection_shortcut_matches_the_cell_walk() {
        let mut seed = 0x2545_f491_4f6c_dd1d_u64;
        let mut next = |span: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % span) as f64 / 4.0
        };
        let mut boxes = |count: usize| -> Vec<Aabb> {
            (0..count)
                .map(|_| {
                    let (x, y, z) = (next(12), next(12), next(12));
                    Aabb::new(
                        x,
                        y,
                        z,
                        x + 0.25 + next(8),
                        y + 0.25 + next(8),
                        z + 0.25 + next(8),
                    )
                })
                .collect()
        };
        let (mut apart, mut hits) = (0, 0);
        for round in 0..4000 {
            let first = boxes(1 + round % 2);
            let second = boxes(1 + round / 2 % 2);
            let walked = {
                let xs = merged_coordinates(&first, &second, Axis::X);
                let ys = merged_coordinates(&first, &second, Axis::Y);
                let zs = merged_coordinates(&first, &second, Axis::Z);
                xs.windows(2).any(|x| {
                    ys.windows(2).any(|y| {
                        zs.windows(2).any(|z| {
                            let point = Vec3::new(middle(x), middle(y), middle(z));
                            contains(&first, point) && contains(&second, point)
                        })
                    })
                })
            };
            assert_eq!(
                join_is_not_empty(&first, &second, BooleanOp::And),
                walked,
                "{first:?} {second:?}"
            );
            apart += usize::from(bounds_apart(&first, &second));
            hits += usize::from(walked);
        }
        assert!(apart > 500 && hits > 500, "apart {apart} hits {hits}");
    }

    #[test]
    fn clip_finds_the_nearest_face() {
        let pos = BlockPos::new(2, 0, 0);
        let from = Vec3::new(0.5, 0.5, 0.5);
        let hit = clip(FULL_BLOCK, from, Vec3::new(5.5, 0.5, 0.5), pos).expect("线段穿过这个方块");
        assert_eq!(hit.face, Direction::West);
        assert_eq!(hit.location, Vec3::new(2.0, 0.5, 0.5));
        assert!(!hit.inside);

        assert_eq!(clip(FULL_BLOCK, from, Vec3::new(0.5, 5.5, 0.5), pos), None);
    }

    #[test]
    fn clip_from_inside_reports_the_start() {
        let pos = BlockPos::new(0, 0, 0);
        let from = Vec3::new(0.5, 0.5, 0.5);
        let hit = clip(FULL_BLOCK, from, Vec3::new(0.5, 3.5, 0.5), pos).expect("起点在方块里");
        assert!(hit.inside);
        assert_eq!(hit.face, Direction::Down);
    }

    #[test]
    fn merged_faces_occlude_when_together_they_cover_the_face() {
        let bottom_slab = [Aabb::new(0.0, 0.0, 0.0, 1.0, 0.5, 1.0)];
        let top_slab = [Aabb::new(0.0, 0.5, 0.0, 1.0, 1.0, 1.0)];
        let west_half = [Aabb::new(0.0, 0.0, 0.0, 0.5, 1.0, 1.0)];
        // 下半台阶的顶面不贴着上面一格。
        assert!(!merged_face_occludes(&bottom_slab, &[], Direction::Up));
        assert!(merged_face_occludes(&bottom_slab, &[], Direction::Down));
        assert!(merged_face_occludes(&[], &top_slab, Direction::Down));
        // 一边盖住西半，另一边盖住东半，合起来就堵死了。
        let east_half = [Aabb::new(0.5, 0.0, 0.0, 1.0, 1.0, 1.0)];
        assert!(!merged_face_occludes(&west_half, &[], Direction::North));
        assert!(merged_face_occludes(
            &west_half,
            &east_half,
            Direction::North
        ));
        assert!(merged_face_occludes(FULL_BLOCK, &[], Direction::East));
        assert!(!merged_face_occludes(&[], &[], Direction::East));
        // 墙伸向东边的那段比一格高，挨着一个西面是整面的方块，照样堵死。
        let wall_arm = [Aabb::new(0.5, 0.0, 5.0 / 16.0, 1.0, 1.5, 11.0 / 16.0)];
        assert!(merged_face_occludes(&wall_arm, FULL_BLOCK, Direction::East));
    }

    #[test]
    fn interaction_shapes_belong_to_four_classes() {
        assert_eq!(
            interaction_boxes(BlockState(blocks::CAULDRON)),
            [CAULDRON_INSIDE]
        );
        assert_eq!(interaction_boxes(BlockState(blocks::COMPOSTER)), FULL_BLOCK);
        assert_eq!(
            interaction_boxes(BlockState(blocks::HOPPER)),
            [HOPPER_INSIDE]
        );
        let east = BlockState(blocks::HOPPER).with(FACING_HOPPER, Direction::East);
        assert_eq!(interaction_boxes(east).len(), 2);
        assert!(interaction_boxes(BlockState(blocks::STONE)).is_empty());
    }

    #[test]
    fn render_offset_is_limited_by_the_block() {
        let bamboo = BlockState(blocks::BAMBOO).block();
        let offset = offset_at(
            bamboo.offset.expect("bamboo is offset"),
            BlockPos::new(0, 0, 0),
        );
        assert_eq!(offset, Vec3::new(-0.25, 0.0, -0.25));
    }
}
