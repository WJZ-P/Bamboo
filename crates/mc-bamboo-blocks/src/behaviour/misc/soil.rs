//! `FarmlandBlock`、`PathBlock`：上面压着东西时变回泥土。耕地还会随着附近有没有水变湿变干。
//! `RootedDirtBlock` 只有骨粉。`BonemealableFeaturePlacerBlock`（苔藓块、苍白苔藓块）也只有骨粉：
//! 当场在上面一格放它的地物。

use mc_bamboo_core::{BlockPos, Direction};
use mc_bamboo_data::{Block, BlockAncestor, blocks, tags::block_tags};

use crate::{
    behaviour::{
        Behaviour, Plain,
        common::{default_state, field_block},
    },
    context::PlaceContext,
    features,
    state::{BlockState, MOISTURE},
    world::{UPDATE_CLIENTS, World},
};

/// 耕地最湿是 7。
const MAX_MOISTURE: i32 = 7;
/// 耕地找水的水平范围。
const WATER_SEARCH_RADIUS: i32 = 4;

/// `FarmlandBlock`。
pub(super) struct Farmland;

/// `PathBlock`。
pub(super) struct DirtPath;

/// 两个类的 `updateShape`：上面被压住时下一刻再变回去。
fn update_shape_under_pressure(
    state: BlockState,
    world: &mut World,
    pos: BlockPos,
    direction: Direction,
    neighbor_pos: BlockPos,
    neighbor: BlockState,
) -> BlockState {
    if direction == Direction::Up && !state.can_survive(world, pos) {
        world.schedule_tick(pos, state.block(), 1);
    }
    Plain.update_shape(state, world, pos, direction, neighbor_pos, neighbor)
}

/// 两个类的 `turnToBaseBlock(null, ...)`：`pushEntitiesUp` 把站在上面的实体抬到泥土顶面，写方块，
/// 再发无源的 `BLOCK_CHANGE`，受影响状态是新状态。
///
/// Both classes' `turnToBaseBlock(null, ...)`: `pushEntitiesUp` lifts entities onto the dirt,
/// the block is written, then a sourceless `BLOCK_CHANGE` carries the new state.
fn turn_to_base_block(state: BlockState, world: &mut World, pos: BlockPos) {
    let base = default_state(field_block(state.block(), "baseBlock"));
    world.push_entities_up(pos, state, base);
    world.set_block_and_update(pos, base);
    world.game_event_at_block(
        crate::game_event::GameEvent::BlockChange,
        pos,
        None,
        Some(base),
    );
}

impl Behaviour for Farmland {
    fn state_for_placement(
        &self,
        block: &'static Block,
        ctx: &PlaceContext,
        world: &World,
    ) -> Option<BlockState> {
        let state = default_state(block);
        Some(if state.can_survive(world, ctx.clicked_pos()) {
            state
        } else {
            default_state(field_block(block, "baseBlock"))
        })
    }

    fn can_survive(&self, _state: BlockState, world: &World, pos: BlockPos) -> bool {
        let above = world.block_state(pos.above());
        !above.is_solid() || above.is_tagged(block_tags::MAINTAINS_FARMLAND)
    }

    fn update_shape(
        &self,
        state: BlockState,
        world: &mut World,
        pos: BlockPos,
        direction: Direction,
        neighbor_pos: BlockPos,
        neighbor: BlockState,
    ) -> BlockState {
        update_shape_under_pressure(state, world, pos, direction, neighbor_pos, neighbor)
    }

    fn tick(&self, state: BlockState, world: &mut World, pos: BlockPos) {
        if !state.can_survive(world, pos) {
            turn_to_base_block(state, world, pos);
        }
    }

    /// 附近有水时湿透；没水又不下雨时一点点变干，干透了上面又没有庄稼就变回泥土。
    fn random_tick(&self, state: BlockState, world: &mut World, pos: BlockPos) {
        let moisture = state.get(MOISTURE);
        if is_near_water(world, pos) || world.is_raining_at(pos.above()) {
            if moisture < MAX_MOISTURE {
                set_moisture(world, pos, state, MAX_MOISTURE);
            }
        } else if moisture > 0 {
            set_moisture(world, pos, state, moisture - 1);
        } else if !world
            .block_state(pos.above())
            .is_tagged(block_tags::MAINTAINS_FARMLAND)
            && !world.vetoes_fade(pos, default_state(field_block(state.block(), "baseBlock")))
        {
            turn_to_base_block(state, world, pos);
        }
    }
}

/// 改耕地湿度，先问世界方块事件（Paper 的 `MoistureChangeEvent`），拒绝时不改。
///
/// Change farmland moisture after asking listeners (`MoistureChangeEvent`).
fn set_moisture(world: &mut World, pos: BlockPos, state: BlockState, moisture: i32) {
    let proposed = state.with(MOISTURE, moisture);
    if world.watches(crate::block_hooks::MOISTURE)
        && world.vetoes(crate::block_hooks::BlockChange::Moisture {
            pos,
            previous: state,
            proposed,
        })
    {
        return;
    }
    world.set_block(pos, proposed, UPDATE_CLIENTS);
}

/// `FarmlandBlock.isNearWater`：水平 4 格、同层和上面一层里有水。
fn is_near_water(world: &World, pos: BlockPos) -> bool {
    (-WATER_SEARCH_RADIUS..=WATER_SEARCH_RADIUS).any(|x| {
        (0..=1).any(|y| {
            (-WATER_SEARCH_RADIUS..=WATER_SEARCH_RADIUS)
                .any(|z| world.fluid_state(pos.offset(x, y, z)).is_water())
        })
    })
}

/// `RootedDirtBlock`：骨粉在下面长出垂根。
pub(super) struct RootedDirt;

impl Behaviour for RootedDirt {
    fn is_valid_bonemeal_target(&self, _state: BlockState, world: &World, pos: BlockPos) -> bool {
        let below = pos.below();
        world.block_state(below).is_air() && world.is_inside_build_height(below.y)
    }

    fn perform_bonemeal(&self, _state: BlockState, world: &mut World, pos: BlockPos) {
        world.set_block_and_update(pos.below(), BlockState(blocks::HANGING_ROOTS));
    }
}

/// `BonemealableFeaturePlacerBlock`：苔藓块和苍白苔藓块，骨粉在上面一格放构造时给的地物。
///
/// `BonemealableFeaturePlacerBlock`: moss and pale moss blocks; bone meal places the
/// feature they were built with on the cell above.
pub(super) struct BonemealFeaturePlacer;

impl BonemealFeaturePlacer {
    /// `Blocks` 里构造时传进去的地物。
    ///
    /// The feature each block is constructed with in `Blocks`.
    fn feature(state: BlockState) -> Option<&'static str> {
        match state.block().name {
            "minecraft:moss_block" => Some("minecraft:moss_patch_bonemeal"),
            "minecraft:pale_moss_block" => Some("minecraft:pale_moss_patch_bonemeal"),
            _ => None,
        }
    }
}

impl Behaviour for BonemealFeaturePlacer {
    /// 上面是空气。
    ///
    /// The cell above is air.
    fn is_valid_bonemeal_target(&self, _state: BlockState, world: &World, pos: BlockPos) -> bool {
        world.block_state(pos.above()).is_air()
    }

    /// 注册表里有这个地物时在上面一格 `Feature.place`。
    ///
    /// `Feature.place` on the cell above when the registry holds the feature.
    fn perform_bonemeal(&self, state: BlockState, world: &mut World, pos: BlockPos) {
        if let Some(feature) = Self::feature(state).filter(|&name| features::has_feature(name)) {
            features::place_feature(world, feature, pos.above());
        }
    }
}

impl Behaviour for DirtPath {
    fn state_for_placement(
        &self,
        block: &'static Block,
        ctx: &PlaceContext,
        world: &World,
    ) -> Option<BlockState> {
        let state = default_state(block);
        Some(if state.can_survive(world, ctx.clicked_pos()) {
            state
        } else {
            BlockState(blocks::DIRT)
        })
    }

    fn can_survive(&self, _state: BlockState, world: &World, pos: BlockPos) -> bool {
        let above = world.block_state(pos.above());
        !above.is_solid() || above.is_a(BlockAncestor::FenceGateBlock)
    }

    fn update_shape(
        &self,
        state: BlockState,
        world: &mut World,
        pos: BlockPos,
        direction: Direction,
        neighbor_pos: BlockPos,
        neighbor: BlockState,
    ) -> BlockState {
        update_shape_under_pressure(state, world, pos, direction, neighbor_pos, neighbor)
    }

    fn tick(&self, state: BlockState, world: &mut World, pos: BlockPos) {
        turn_to_base_block(state, world, pos);
    }
}
