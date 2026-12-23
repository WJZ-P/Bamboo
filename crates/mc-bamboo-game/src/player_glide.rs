//! 玩家滑翔的开始条件与每刻更新。
//! Player glide eligibility and tick updates.

use mc_bamboo_blocks::entity::hooks::{self, EntityEvent};
use mc_bamboo_blocks::{
    World,
    durability::{EquipmentDamage, next_damage_will_break},
    game_event::{GameEvent, dispatch::EventContext},
};
use mc_bamboo_core::BlockPos;
use mc_bamboo_data::{
    items,
    registries::{data_component_type as components, mob_effect},
    tags::fluid_tags,
};
use mc_bamboo_protocol::{
    components::{ComponentPatch, ComponentValue, defaults},
    item::ItemStack,
    packet::play::{EquipmentSlot, GameMode},
};

use crate::{
    entity_sync::EQUIPMENT_SLOTS, inbound::PlayerId, player::Player, player_move::PlayerBlocks,
    region::Region,
};

/// 检查装备组件和剩余耐久，对应 `LivingEntity.canGlideUsing`。
/// Check the equipment components and remaining durability.
fn can_glide_using(stack: &ItemStack, slot: EquipmentSlot) -> bool {
    if stack.is_empty() {
        return false;
    }
    let Ok(patch) = ComponentPatch::from_opaque(stack) else {
        return false;
    };
    defaults::resolve(stack.item, &patch, components::GLIDER).is_some()
        && worn_in(stack, &patch, slot)
        && !next_damage_will_break(stack)
}

/// `equippable` 组件的槽位就是 `slot`。
///
/// Whether the `equippable` component names `slot`.
pub(crate) fn worn_in(stack: &ItemStack, patch: &ComponentPatch, slot: EquipmentSlot) -> bool {
    // 装备组件用 EquipmentSlot.id，装备包用 ordinal。
    // The component uses EquipmentSlot.id, while the equipment packet uses its ordinal.
    let slot_id = match slot {
        EquipmentSlot::MainHand => 0,
        EquipmentSlot::Feet => 1,
        EquipmentSlot::Legs => 2,
        EquipmentSlot::Chest => 3,
        EquipmentSlot::Head => 4,
        EquipmentSlot::OffHand => 5,
        EquipmentSlot::Body => 6,
        EquipmentSlot::Saddle => 7,
    };
    matches!(
        defaults::resolve(stack.item, patch, components::EQUIPPABLE),
        Some(ComponentValue::Equippable(equippable)) if equippable.slot == slot_id
    )
}

/// `Player.canGlide`：不在能力飞行，加上 `LivingEntity.canGlide` 的不在地上、不是乘客、
/// 没有飘浮，并且有能滑翔的装备。官方这里不看梯子，也不看水和岩浆；梯子由客户端的
/// `travelFallFlying` 处理，液体只在开始滑翔时由 `tryToStartFallFlying` 拦。
///
/// `Player.canGlide`: not ability-flying, plus `LivingEntity.canGlide` (not on the
/// ground, not a passenger, no levitation) and a usable glider. Vanilla checks neither
/// ladders nor liquids here: ladders are the client's `travelFallFlying`, and liquids
/// only block starting in `tryToStartFallFlying`.
fn can_glide(player: &Player) -> bool {
    !player.dead
        && player.spawn_pending.is_none()
        && !player.on_ground
        && !player.riding.is_passenger()
        && !player.sync.flying
        && !player.effects.has(mob_effect::LEVITATION)
        && gliders(player).next().is_some()
}

/// `Entity.isInLiquid`：碰到水或岩浆。
///
/// `Entity.isInLiquid`: touching water or lava.
fn in_liquid(player: &Player, blocks: &PlayerBlocks<'_>) -> bool {
    crate::player_move::touches_fluid(player, blocks, fluid_tags::WATER)
        || crate::player_move::touches_fluid(player, blocks, fluid_tags::LAVA)
}

fn gliders(player: &Player) -> impl Iterator<Item = EquipmentSlot> + '_ {
    EQUIPMENT_SLOTS.into_iter().filter(|&slot| {
        player
            .inventory
            .equipment(slot)
            .is_some_and(|stack| can_glide_using(stack, slot))
    })
}

/// 玩家脚下有可攀爬方块，或方向相同的梯子延伸到打开的活板门。
/// The player's feet are in a climbable block or an open trapdoor above a matching ladder.
pub(crate) fn on_climbable(player: &Player, blocks: &PlayerBlocks<'_>) -> bool {
    climbable_at_feet(player, blocks, |pos| {
        let state = blocks.state(pos);
        let _ = player.in_block_state.set(state);
        state
    })
}

/// 推挤候选复用本刻移动读过的脚部方块。
/// Reuse the feet block read during movement when checking push candidates.
pub(crate) fn on_climbable_for_push(player: &Player, blocks: &PlayerBlocks<'_>) -> bool {
    climbable_at_feet(player, blocks, |pos| {
        *player.in_block_state.get_or_init(|| blocks.state(pos))
    })
}

fn climbable_at_feet(
    player: &Player,
    blocks: &PlayerBlocks<'_>,
    feet: impl FnOnce(BlockPos) -> mc_bamboo_blocks::BlockState,
) -> bool {
    if player.sync.flying || player.game_mode == GameMode::Spectator {
        return false;
    }
    let pos = BlockPos::containing(player.position());
    mc_bamboo_blocks::entity::mob::living::climbable_block(
        feet(pos),
        player.sync.is_fall_flying(),
        || blocks.state(pos.below()),
    )
}

/// 处理开始滑翔请求，成功时设置共享标志。
/// Handle a glide request and set the shared flag on success.
pub(crate) fn try_start(region: &mut Region, id: PlayerId) -> bool {
    let Some(player) = region.players.get_mut(&id) else {
        return false;
    };
    let blocks = PlayerBlocks::new(&region.chunks, &region.block_entities);
    // `Player.tryToStartFallFlying`：`!isFallFlying() && canGlide() && !isInLiquid()`。
    if player.sync.is_fall_flying() || !can_glide(player) || in_liquid(player, &blocks) {
        return false;
    }
    let hooks = &region.entities.hooks;
    if hooks.mask & hooks::GLIDE != 0
        && hooks.notify(player.entity_subject(), EntityEvent::Glide(true))
    {
        return false;
    }
    player.sync.set_fall_flying(true);
    true
}

/// 更新所有玩家的滑翔状态，对应 `LivingEntity.updateFallFlying`。
/// Update player gliding, matching `LivingEntity.updateFallFlying`.
pub(crate) fn tick(region: &mut Region) {
    let ids: Vec<_> = region
        .players
        .values()
        .filter(|player| {
            player.spawn_pending.is_none()
                && (player.sync.is_fall_flying() || player.fall_fly_ticks != 0)
        })
        .map(|player| player.id)
        .collect();
    for id in ids {
        if !update_fall_flying(region, id) {
            continue;
        }
        // `ServerGamePacketListenerImpl.tickPlayer`：`resetPosition` 先记下 `firstGood`，
        // `player.doTick()`（滑翔的 `travel`）之后 `absSnapTo(firstGood…)` 拉回去。
        // 速度、落地和撞墙伤害留下，位置只跟着客户端的移动包走。
        //
        // `ServerGamePacketListenerImpl.tickPlayer`: `resetPosition` records `firstGood`
        // and `absSnapTo(firstGood…)` after `player.doTick()` (the glide `travel`) puts the
        // player back. Velocity, ground state and wall damage stay; the position only
        // follows the client's move packets.
        let Some(first_good) = region.players.get(&id).map(|player| player.position()) else {
            continue;
        };
        crate::player_move::travel_fall_flying(region, id);
        let Region {
            players,
            player_grid,
            ..
        } = region;
        if let Some(player) = players.get_mut(&id) {
            player.set_position(player_grid, first_good);
        }
    }
}

fn update_fall_flying(region: &mut Region, id: PlayerId) -> bool {
    let Some(player) = region.players.get_mut(&id) else {
        return false;
    };
    if player.sync.is_fall_flying() && player.motion.delta.y > -0.5 {
        player.motion.fall_distance = player.motion.fall_distance.min(1.0);
    }
    // `LivingEntity.updateFallFlying` 服务端只看 `canGlide()`。
    // Server-side `LivingEntity.updateFallFlying` only checks `canGlide()`.
    let hooks = &region.entities.hooks;
    if !player.sync.is_fall_flying()
        || (!can_glide(player)
            && !(hooks.mask & hooks::GLIDE != 0
                && hooks.notify(player.entity_subject(), EntityEvent::Glide(false))))
    {
        player.sync.set_fall_flying(false);
        player.fall_fly_ticks = 0;
        return false;
    }
    player.fall_fly_ticks = player.fall_fly_ticks.wrapping_add(1);
    if player.fall_fly_ticks % 10 != 0 {
        return true;
    }
    let position = player.position();
    let context = EventContext {
        sneaking: player.sync.shift_key_down,
        spectator: player.game_mode == GameMode::Spectator,
        source_player: Some(id.0),
        source_entity: Some(id.0),
        ..Default::default()
    };
    if player.fall_fly_ticks % 20 == 0 {
        damage_glider(region, id);
    }
    let (mut level, ticks) = region.block_level();
    let mut world = World::new(&mut level, ticks);
    world.game_event(GameEvent::ElytraGlide, position, context);
    let effects = world.into_effects();
    crate::interaction::send_effects(region, Some(id), &effects);
    true
}

fn damage_glider(region: &mut Region, id: PlayerId) {
    let Some(player) = region.players.get_mut(&id) else {
        return;
    };
    let slots: Vec<_> = gliders(player).collect();
    if slots.is_empty() {
        return;
    }
    let equipment = slots[player.random.next_int_bounded(slots.len() as i32) as usize];
    if player.game_mode == GameMode::Creative {
        return;
    }
    let menu_slot = player.inventory.equipment_index(equipment);
    let Some(EquipmentDamage {
        before,
        after,
        broke,
    }) = crate::durability::hurt_equipped(
        player,
        equipment,
        1,
        None,
        &region.random,
        region.hook_mask,
        &region.plugins,
    )
    else {
        return;
    };
    let Some(stack) = player.inventory.equipment_mut(equipment) else {
        return;
    };
    let item = items::ITEMS.get(stack.item as usize).map(|item| item.name);
    let broken_item = stack.item;
    if stack.is_empty() {
        *stack = ItemStack::empty();
    }
    if let Some(slot) = menu_slot {
        crate::player_weapon::sync_slots(region, id, [slot]);
    }
    if before != after {
        crate::advancement_triggers::record(
            region,
            id,
            "minecraft:item_durability_changed",
            serde_json::json!({
                "item": item,
                "durability": after,
                "delta": after - before,
            }),
        );
    }
    if broke {
        crate::durability::broadcast_equipment_break(region, id, equipment);
        crate::durability::award_broken(region, id, broken_item);
    }
}
