//! `EquipmentDispenseItemBehavior`。
//!
//! 前方一格的盒子里，第一个能穿的生物拿走一件。玩家的格子写进物品栏，并发给本人。
//! 附近的人靠原有的装备同步看到。穿不上时 `execute` 抛一次。南瓜和凋灵头只调用
//! [`equip`]，失败不抛。
//!
//! `EquipmentDispenseItemBehavior`.
//!
//! The first living entity in the cell in front that can wear the item takes one.
//! A player's slot is written into the inventory and sent to that player. Nearby viewers
//! see it through the existing equipment sync. `execute` throws once when nothing can wear it.
//! Pumpkins and wither skulls call [`equip`] only. A miss does not throw.

use mc_bamboo_core::{BlockPos, Direction};
use mc_bamboo_data::registries::data_component_type as kinds;
use mc_bamboo_protocol::{
    components::{ComponentValue, cursor::HolderSet, defaults},
    item::ItemStack,
};

use super::{Shot, throw_one};
use crate::{
    container::copy_with_count,
    dispenser::without_one,
    level::{Effect, EquipTarget},
    shape::Aabb,
    world::World,
};

pub(super) fn is_equippable(stack: &ItemStack) -> bool {
    equippable(stack).is_some()
}

/// `execute`：穿不上就 `super.execute`。
///
/// `execute`: a miss is `super.execute`.
pub(super) fn execute(
    world: &mut World,
    pos: BlockPos,
    facing: Direction,
    mut stack: ItemStack,
) -> Shot {
    if equip(world, pos, facing, &mut stack) {
        Shot::plain(stack)
    } else {
        Shot::plain(throw_one(world, pos, facing, stack))
    }
}

/// `dispenseEquipment`。成功时 `stack` 已经少了一个。
///
/// `dispenseEquipment`. On success `stack` has already lost one.
pub(super) fn equip(
    world: &mut World,
    pos: BlockPos,
    facing: Direction,
    stack: &mut ItemStack,
) -> bool {
    let Some(equippable) = equippable(stack) else {
        return false;
    };
    let target_pos = pos.relative(facing);
    let cell = block_box(target_pos);
    for target in world.level().dispenser_targets_in(cell) {
        if !can_equip(&target, &equippable) {
            continue;
        }
        // 世界方块事件（Paper 的 `BlockDispenseArmorEvent`）拒绝时照 Paper 当成穿不上：
        // 不再试别的实体，调用方走官方穿不上的路（多数是把物品扔出去）。
        //
        // A vetoed equip counts as a miss, as in Paper: no other target is tried and the
        // caller takes vanilla's miss path (usually throwing the item).
        let slot = u8::try_from(equippable.slot).unwrap_or(u8::MAX);
        if world.vetoes_equip(pos, target.entity_id, stack.item, slot) {
            return false;
        }
        let piece = copy_with_count(stack, 1);
        let Some(menu) = world.set_dispenser_equipment(target.entity_id, equippable.slot, piece)
        else {
            continue;
        };
        if equippable.slot == 7 {
            saddle_effects(world, target.entity_id);
        }
        world.push_effect(Effect::DispenserEquipped {
            entity_id: target.entity_id,
            menu_slot: menu,
        });
        *stack = without_one(stack);
        return true;
    }
    false
}

fn saddle_effects(world: &mut World, uid: i32) {
    use crate::{
        entity::mob::{MobType, nautilus},
        game_event::{GameEvent, dispatch::EventContext},
    };
    use mc_bamboo_data::sounds;
    let mut event = None;
    world.with_entity_mut(uid, &mut |entity| {
        let Some(mob) = entity.kind.mob() else { return };
        if entity.first_tick {
            return;
        }
        let name = match mob.mob_type {
            MobType::Pig => "minecraft:entity.pig.saddle",
            MobType::Strider => "minecraft:entity.strider.saddle",
            MobType::Camel => "minecraft:entity.camel.saddle",
            MobType::CamelHusk => "minecraft:entity.camel_husk.saddle",
            MobType::Nautilus | MobType::ZombieNautilus => {
                nautilus::saddle_equip_sound(entity.in_water && mob.was_eye_in_water)
            }
            kind if kind.is_equine() => "minecraft:entity.horse.saddle",
            _ => return,
        };
        let sound = (!mob.silent).then(|| (sounds::sound_event(name), entity.random.next_long()));
        event = Some((entity.position, sound));
    });
    if let Some((pos, sound)) = event {
        if let Some((id, seed)) = sound {
            world.play_seeded_sound(pos, id, sounds::NEUTRAL, 1.0, 1.0, seed);
        }
        world.game_event(
            GameEvent::Equip,
            pos,
            EventContext {
                source_entity: Some(uid),
                ..Default::default()
            },
        );
    }
}

fn block_box(pos: BlockPos) -> Aabb {
    Aabb::new(
        f64::from(pos.x),
        f64::from(pos.y),
        f64::from(pos.z),
        f64::from(pos.x) + 1.0,
        f64::from(pos.y) + 1.0,
        f64::from(pos.z) + 1.0,
    )
}

fn equippable(stack: &ItemStack) -> Option<mc_bamboo_protocol::components::value::Equippable> {
    match defaults::resolve(stack.item, &stack.patch(), kinds::EQUIPPABLE) {
        Some(ComponentValue::Equippable(value)) => Some(value.clone()),
        _ => None,
    }
}

/// `LivingEntity.canEquipWithDispenser`。`canUseSlot` 对玩家是真，没有这一格的实体除外。
///
/// `LivingEntity.canEquipWithDispenser`. `canUseSlot` is true for a player, except a slot
/// the entity does not have.
pub(super) fn can_equip(
    target: &EquipTarget,
    equippable: &mc_bamboo_protocol::components::value::Equippable,
) -> bool {
    if target.spectator || !equippable.dispensable {
        return false;
    }
    // `HappyGhast.canUseSlot(BODY)`：幼年快乐恶魂不能穿挽具。
    // `HappyGhast.canUseSlot(BODY)`: baby happy ghasts cannot wear a harness.
    if target.baby && target.entity_type == mc_bamboo_data::registries::entity_type::HAPPY_GHAST {
        return false;
    }
    let Some(slot) = usize::try_from(equippable.slot).ok() else {
        return false;
    };
    let Some(worn) = target.equipment.get(slot).and_then(Option::as_ref) else {
        return false;
    };
    if !worn.is_empty() {
        return false;
    }
    allowed(equippable.allowed_entities.as_ref(), target.entity_type)
}

/// `Equippable.canBeEquippedBy`。允许名单空着就是谁都能穿。
///
/// `Equippable.canBeEquippedBy`. An empty allow-list means every entity type.
pub(crate) fn allowed(set: Option<&HolderSet>, entity_type: i32) -> bool {
    let Some(set) = set else {
        return true;
    };
    match set {
        HolderSet::Ids(ids) => ids.contains(&entity_type),
        HolderSet::Tag(name) => mc_bamboo_data::in_tag("minecraft:entity_type", name, entity_type),
    }
}
