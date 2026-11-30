//! 官方 `BottleItem.use`：玻璃瓶对着水用，装成一瓶水。
//!
//! 龙息的那一支要找玩家身边的 `AreaEffectCloud`，Bamboo 还没有这种实体，所以这里只有装水。
//!
//! Official `BottleItem.use`: a glass bottle used at water becomes a water bottle. The
//! dragon's-breath branch looks for an `AreaEffectCloud` around the player; Bamboo has
//! no such entity yet, so only the water branch is here.

use mc_bamboo_data::{items, sounds};

use crate::{
    context::Actor,
    game_event::{GameEvent, dispatch::EventContext},
    interact::InteractionResult,
    item_exchange::{ItemExchange, water_potion_stack},
    world::{ClipFluid, World, block_center_public},
};

/// `BottleItem.use`。手里不是玻璃瓶时返回 `None`。视线只停在流体源头上：没碰到东西是
/// `PASS`；`level.mayInteract(player, pos)`（出生点保护和世界边界）不过也是 `PASS`；碰到的
/// 是水就在玩家位置播 `BOTTLE_FILL`（跳过这名玩家）、发 `FLUID_PICKUP`，交还一瓶水
/// （`turnBottleIntoItem` → `ItemUtils.createFilledResult`，并记 `ITEM_USED`）。
///
/// `BottleItem.use`. `None` when the hand does not hold a glass bottle. The view stops
/// only on fluid sources: nothing hit is `PASS`; failing `level.mayInteract(player, pos)`
/// (spawn protection and the world border) is `PASS` too; on water it plays `BOTTLE_FILL`
/// at the player (skipping that player), emits `FLUID_PICKUP` and hands back a water
/// bottle (`turnBottleIntoItem` → `ItemUtils.createFilledResult`, awarding `ITEM_USED`).
pub(crate) fn use_in_air(
    world: &mut World,
    actor: &Actor,
    hand: mc_bamboo_core::Hand,
) -> Option<InteractionResult> {
    if actor.item_in(hand) != items::GLASS_BOTTLE {
        return None;
    }
    let (from, to) = actor.view_segment();
    let Some(hit) = world.clip(from, to, ClipFluid::SourceOnly, actor.main_hand) else {
        return Some(InteractionResult::Pass);
    };
    let pos = hit.pos;
    if !world.player_may_interact(actor.uid, pos) {
        return Some(InteractionResult::Pass);
    }
    if !world.fluid_state(pos).is_water() {
        return Some(InteractionResult::Pass);
    }
    world.play_sound(
        actor.position,
        mc_bamboo_data::sound_event("minecraft:item.bottle.fill"),
        sounds::NEUTRAL,
        1.0,
        1.0,
        true,
    );
    world.game_event(
        GameEvent::FluidPickup,
        block_center_public(pos),
        EventContext {
            source_player: Some(actor.uid),
            source_entity: Some(actor.uid),
            ..Default::default()
        },
    );
    world.set_item_exchange(ItemExchange::Fill {
        replacement: water_potion_stack(),
        limit_creative: true,
    });
    Some(InteractionResult::Success)
}
