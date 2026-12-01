//! `CandleBlock` 和父类 `AbstractCandleBlock`。

use mc_bamboo_core::{BlockPos, Direction};
use mc_bamboo_data::{Block, registries, sounds::sound_event};

use crate::{
    behaviour::{
        Behaviour, Plain,
        common::{can_support_center, default_state, is_water_source, tick_water_if_waterlogged},
    },
    context::{PlaceContext, UseContext},
    interact::InteractionResult,
    state::{BlockState, CANDLES, FluidState, LIT, WATERLOGGED},
    world::{UPDATE_ALL_IMMEDIATE, World},
};

/// `CandleBlock`。
pub(super) struct Candle;

/// `MAX_CANDLES`。
const MAX_CANDLES: i32 = 4;

/// `AbstractCandleBlock.extinguish(player, ...)`：熄灭、出声（声音不排除谁），最后以
/// `player` 为源发 `BLOCK_CHANGE`。
///
/// `AbstractCandleBlock.extinguish(player, ...)`: put out, play the sound (excluding nobody),
/// then post `BLOCK_CHANGE` with `player` as the source.
pub(crate) fn extinguish(
    state: BlockState,
    world: &mut World,
    pos: BlockPos,
    player: Option<crate::entity::EntityUid>,
) {
    world.set_block(pos, state.with(LIT, false), UPDATE_ALL_IMMEDIATE);
    world.play_block_sound(
        pos,
        sound_event("minecraft:block.candle.extinguish"),
        1.0,
        1.0,
    );
    world.game_event(
        crate::game_event::GameEvent::BlockChange,
        crate::world::block_center_public(pos),
        crate::game_event::dispatch::EventContext {
            source_player: player,
            source_entity: player,
            ..Default::default()
        },
    );
}

/// `AbstractCandleBlock.isLit`：有 `lit` 属性、是蜡烛或蜡烛蛋糕、正点着。
///
/// `AbstractCandleBlock.isLit`: has `lit`, is a candle or candle cake, and is lit.
pub(crate) fn is_lit(state: BlockState) -> bool {
    use mc_bamboo_data::tags::block_tags;

    state.has(LIT)
        && (state.is_tagged(block_tags::CANDLES) || state.is_tagged(block_tags::CANDLE_CAKES))
        && state.get(LIT)
}

impl Behaviour for Candle {
    fn state_for_placement(
        &self,
        block: &'static Block,
        ctx: &PlaceContext,
        world: &World,
    ) -> Option<BlockState> {
        let state = ctx.replaced_state(world);
        if state.is(block.default_state) {
            return Some(state.cycle(CANDLES));
        }
        let waterlogged = is_water_source(world, ctx.clicked_pos());
        Some(default_state(block).with(WATERLOGGED, waterlogged))
    }

    fn can_be_replaced(&self, state: BlockState, ctx: &PlaceContext, world: &World) -> bool {
        let adds_a_candle = !ctx.is_secondary_use_active()
            && ctx.item == state.block().item
            && state.get(CANDLES) < MAX_CANDLES;
        adds_a_candle || Plain.can_be_replaced(state, ctx, world)
    }

    fn can_survive(&self, _state: BlockState, world: &World, pos: BlockPos) -> bool {
        can_support_center(world, pos.below(), Direction::Up)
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
        tick_water_if_waterlogged(state, world, pos);
        Plain.update_shape(state, world, pos, direction, neighbor_pos, neighbor)
    }

    fn use_item_on(
        &self,
        state: BlockState,
        world: &mut World,
        ctx: &UseContext,
    ) -> InteractionResult {
        if ctx.hand_is_empty() && state.get(LIT) {
            extinguish(state, world, ctx.clicked_pos(), Some(ctx.actor.uid));
            return InteractionResult::Success;
        }
        Plain.use_item_on(state, world, ctx)
    }

    /// 点着的蜡烛进水时熄灭。
    fn place_liquid(
        &self,
        state: BlockState,
        world: &mut World,
        pos: BlockPos,
        fluid: FluidState,
    ) -> bool {
        if state.get(WATERLOGGED) || !fluid.is(registries::fluid::WATER) {
            return false;
        }
        let wet = state.with(WATERLOGGED, true);
        if state.get(LIT) {
            extinguish(wet, world, pos, None);
        } else {
            world.set_block_and_update(pos, wet);
        }
        world.schedule_fluid_tick(pos, fluid.fluid());
        true
    }
}
