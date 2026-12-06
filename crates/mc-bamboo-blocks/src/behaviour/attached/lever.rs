//! `LeverBlock`。

use mc_bamboo_core::{BlockPos, Direction};
use mc_bamboo_data::{Block, sounds::sound_event};

use super::{attached_direct_signal, attached_own_signal, update_attached_neighbours};
use crate::{
    behaviour::{Behaviour, common::FaceAttached},
    context::{PlaceContext, UseContext},
    game_event::{GameEvent, dispatch::EventContext},
    interact::InteractionResult,
    state::{BlockState, POWERED},
    world::World,
};

/// `LeverBlock` 的 `pull(state, level, pos, null)`：切换 `powered`、更新自己和附着方块周围、
/// 放点击音效（拉下 0.6 / 弹回 0.5，音量 0.3），发 `BLOCK_ACTIVATE` / `BLOCK_DEACTIVATE`。
/// 官方 `useWithoutItem` 和 `onExplosionHit` 在服务端都传 `player = null`。
///
/// `LeverBlock.pull(state, level, pos, null)`: flip `powered`, update neighbours around the
/// lever and its support, play the click (0.6 on / 0.5 off, volume 0.3) and post
/// `BLOCK_ACTIVATE` / `BLOCK_DEACTIVATE`. Both `useWithoutItem` and `onExplosionHit` pass
/// `null` on the server in vanilla.
pub(crate) fn pull(state: BlockState, world: &mut World, pos: BlockPos) {
    let pulled = state.cycle(POWERED);
    world.set_block_and_update(pos, pulled);
    update_attached_neighbours(pulled, world, pos);
    let powered = pulled.get(POWERED);
    let pitch = if powered { 0.6 } else { 0.5 };
    world.play_block_sound(pos, sound_event("minecraft:block.lever.click"), 0.3, pitch);
    let event = if powered {
        GameEvent::BlockActivate
    } else {
        GameEvent::BlockDeactivate
    };
    world.game_event(
        event,
        crate::world::block_center_public(pos),
        EventContext::default(),
    );
}

/// `LeverBlock`。
pub(super) struct Lever;

impl Behaviour for Lever {
    fn state_for_placement(
        &self,
        block: &'static Block,
        ctx: &PlaceContext,
        world: &World,
    ) -> Option<BlockState> {
        FaceAttached.state_for_placement(block, ctx, world)
    }

    fn can_survive(&self, state: BlockState, world: &World, pos: BlockPos) -> bool {
        FaceAttached.can_survive(state, world, pos)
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
        FaceAttached.update_shape(state, world, pos, direction, neighbor_pos, neighbor)
    }

    fn affect_neighbors_after_removal(&self, state: BlockState, world: &mut World, pos: BlockPos) {
        if state.get(POWERED) {
            update_attached_neighbours(state, world, pos);
        }
    }

    fn use_without_item(
        &self,
        state: BlockState,
        world: &mut World,
        ctx: &UseContext,
    ) -> InteractionResult {
        pull(state, world, ctx.clicked_pos());
        InteractionResult::Success
    }

    fn own_signal(&self, state: BlockState, _world: &World, _pos: BlockPos) -> i32 {
        attached_own_signal(state)
    }

    fn direct_signal(
        &self,
        state: BlockState,
        _world: &World,
        _pos: BlockPos,
        direction: Direction,
    ) -> i32 {
        attached_direct_signal(state, direction)
    }
}
