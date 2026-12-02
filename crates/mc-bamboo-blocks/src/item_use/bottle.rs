//! 官方 `BottleItem.use`：玻璃瓶先装身边的龙息云（装成龙息），没有就对着水用、装成一瓶水。
//!
//! Official `BottleItem.use`: a glass bottle first scoops a nearby dragon-breath cloud
//! into dragon's breath, otherwise it fills with water when used at water.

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
    // 龙息：玩家碰撞盒膨胀 2 格里第一朵活着的龙息云，半径缩 0.5，对所有人播
    // `BOTTLE_FILL_DRAGONBREATH`，在玩家脚下发 `FLUID_PICKUP`，交还一瓶龙息。
    // Dragon's breath: the first live dragon-breath cloud within the player's box
    // inflated by 2 shrinks by 0.5; the sound goes to everyone.
    if let Some(cloud) = world.dragon_breath_cloud_in(player_box(actor).inflated(2.0)) {
        world.shrink_cloud(cloud, 0.5);
        world.play_sound(
            actor.position,
            mc_bamboo_data::sound_event("minecraft:item.bottle.fill_dragonbreath"),
            sounds::NEUTRAL,
            1.0,
            1.0,
            false,
        );
        world.game_event(
            GameEvent::FluidPickup,
            actor.position,
            EventContext {
                source_player: Some(actor.uid),
                source_entity: Some(actor.uid),
                ..Default::default()
            },
        );
        world.set_item_exchange(ItemExchange::Fill {
            replacement: mc_bamboo_protocol::item::ItemStack::new(items::DRAGON_BREATH, 1),
            limit_creative: true,
        });
        return Some(InteractionResult::Success);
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

/// 玩家的碰撞盒：宽 0.6，高按眼高认姿势（站 1.8、蹲 1.5、游泳 / 滑翔 0.6）。
///
/// The player's box: 0.6 wide, the height inferred from the eye height.
fn player_box(actor: &Actor) -> mc_bamboo_core::Aabb {
    let height = if actor.eye_height >= 1.6 {
        1.8
    } else if actor.eye_height >= 1.2 {
        1.5
    } else {
        0.6
    };
    let half = f64::from(0.6_f32 / 2.0);
    mc_bamboo_core::Aabb::new(
        actor.position.x - half,
        actor.position.y,
        actor.position.z - half,
        actor.position.x + half,
        actor.position.y + height,
        actor.position.z + half,
    )
}
