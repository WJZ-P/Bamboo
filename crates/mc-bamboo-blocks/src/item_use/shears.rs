//! `ShearsItem.useOn`：剪掉还在长的植物头，让它停止生长。
//!
//! 剪南瓜、给蜂巢取蜜脾这些在方块自己的 `useItemOn` 里。

use mc_bamboo_data::{BlockAncestor, sounds::sound_event};

use crate::{context::UseContext, interact::InteractionResult, state::AGE_25, world::World};

/// `GrowingPlantHeadBlock.MAX_AGE`。
const MAX_AGE: i32 = 25;

/// 点中的不是还在长的 `GrowingPlantHeadBlock` 时返回 `None`，官方接着走 `Item.useOn`。
pub(super) fn use_on(world: &mut World, ctx: &UseContext) -> Option<InteractionResult> {
    let pos = ctx.clicked_pos();
    let state = world.block_state(pos);
    if !state.is_a(BlockAncestor::GrowingPlantHeadBlock) || state.get(AGE_25) == MAX_AGE {
        return None;
    }
    // `useOn`：剪的声音在写方块之前，跳过动手的玩家。
    world.play_block_sound_except(
        pos,
        sound_event("minecraft:block.growing_plant.crop"),
        1.0,
        1.0,
    );
    let stopped = state.with(AGE_25, MAX_AGE);
    world.set_block_and_update(pos, stopped);
    // `gameEvent(BLOCK_CHANGE, pos, Context.of(player, getMaxAgeState(state)))`，在写方块之后。
    //
    // `gameEvent(BLOCK_CHANGE, ...)` with the player and the stopped state, after the write.
    world.game_event(
        crate::game_event::GameEvent::BlockChange,
        crate::world::block_center_public(pos),
        crate::game_event::dispatch::EventContext::for_actor(ctx.actor, Some(stopped)),
    );
    // `player != null` 时 `hurtAndBreak(1)`，在写方块和游戏事件之后。
    //
    // `hurtAndBreak(1)` when `player != null`, after the block write and the game event.
    crate::durability::hurt_hand(world, ctx.hand, 1);
    Some(InteractionResult::Success)
}

#[cfg(test)]
mod tests {
    use mc_bamboo_core::BlockPos;
    use mc_bamboo_data::{blocks, items};

    use super::*;
    use crate::{
        BlockState,
        testing::{TestLevel, actor_holding, top_hit, use_item},
    };

    const POS: BlockPos = BlockPos::new(0, 64, 0);

    #[test]
    fn shears_stop_a_growing_vine() {
        let mut level = TestLevel::new();
        level.set(POS.below(), BlockState(blocks::NETHERRACK));
        let vine = BlockState(blocks::TWISTING_VINES).with(AGE_25, 3);
        level.set(POS, vine);
        let shears = actor_holding(items::SHEARS);
        level.enable_game_event_log();
        let outcome = use_item(&mut level, &shears, top_hit(POS));
        assert_eq!(outcome.result, InteractionResult::Success);
        assert_eq!(level.get(POS), vine.with(AGE_25, MAX_AGE));
        // 写方块之后发一次 `BLOCK_CHANGE`。 / One `BLOCK_CHANGE` after the write.
        let events: Vec<_> = level
            .take_game_event_log()
            .into_iter()
            .map(|(event, ..)| event)
            .collect();
        assert!(
            events.contains(&crate::game_event::GameEvent::BlockChange),
            "{events:?}"
        );

        let again = use_item(&mut level, &shears, top_hit(POS));
        assert_eq!(again.result, InteractionResult::Pass);
    }
}
