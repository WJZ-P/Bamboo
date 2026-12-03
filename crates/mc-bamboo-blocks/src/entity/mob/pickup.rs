//! `Mob.aiStep` 的通用捡东西（`looting`）：`canPickUpLoot` 的生物把脚边
//! （碰撞盒外扩 1, 0, 1）没有拾取延迟的掉落物逐个过 `wantsToPickUp`，想要的走
//! `Mob.pickUpItem` → `equipItemIfPossible` 比较换装。
//!
//! 熊猫、狐狸、村民、猪灵、悦灵有自己的一套，在 `living::ai_step` 里各自处理；海豚和
//! 硫磺方块怪覆写了 `pickUpItem`，掠夺者的 `pickUpItem` 不给非旗帜的东西走 `Mob` 那条，
//! 这三种不走这里。
//!
//! The generic pickup (`looting`) of `Mob.aiStep`: a mob with `canPickUpLoot` checks each
//! item next to it (its box inflated by 1, 0, 1) without a pickup delay against
//! `wantsToPickUp`, and the wanted ones go through `Mob.pickUpItem` →
//! `equipItemIfPossible`, comparing against what it wears.
//!
//! Pandas, foxes, villagers, piglins and allays have their own handling in
//! `living::ai_step`; dolphins and sulfur cubes override `pickUpItem`, and the pillager's
//! `pickUpItem` never sends non-banner items down the `Mob` path, so those three skip
//! this one.

use mc_bamboo_data::{items, registries::entity_type, tags::item_tags};
use mc_bamboo_protocol::{item::ItemStack, packet::play::EquipmentSlot};

use super::{Mob, MobType};
use crate::{
    entity::{
        Entity, EntityKind, EntityUid, KindPublic,
        ctx::{Command, EntityCtx},
    },
    state::item_is_tagged,
    world::World,
};

/// 走通用 `Mob.pickUpItem` 的种类：有自己捡法的那几种之外都是。
///
/// Kinds that use the generic `Mob.pickUpItem`: everything but those with their own.
pub(super) const fn uses_generic_pickup(kind: MobType) -> bool {
    !matches!(
        kind,
        MobType::Panda
            | MobType::Fox
            | MobType::Villager
            | MobType::Piglin
            | MobType::PiglinBrute
            | MobType::Allay
            | MobType::Dolphin
            | MobType::SulfurCube
            | MobType::Pillager
    )
}

/// `Mob.wantsToPickUp(level, stack)` 和子类的覆写。
///
/// - 僵尸一支（`Zombie.wantsToPickUp`）：不要发光墨囊；溺尸另外不要 `#spears`；
///   僵尸猪灵直接是 `canHoldItem`。
/// - 骷髅一支（`AbstractSkeleton.wantsToPickUp`）：不要 `#spears`。
/// - `canHoldItem`：僵尸一支骑在别的东西上的幼崽不拿 `#eggs`，其余见
///   [`super::equipment::can_hold_item`]。
///
/// `Mob.wantsToPickUp(level, stack)` with the subclass overrides: zombies refuse glow ink
/// sacs, the drowned also `#spears`, zombified piglins only ask `canHoldItem`; skeletons
/// refuse `#spears`. In `canHoldItem`, a riding baby of the zombie kind refuses `#eggs`.
pub(super) fn wants_to_pick_up(mob: &Mob, passenger: bool, stack: &ItemStack) -> bool {
    let kind = mob.mob_type;
    let spear = item_is_tagged(stack.item, item_tags::SPEARS);
    let wants = if kind == MobType::ZombifiedPiglin {
        true
    } else if kind.is_zombie() {
        !(kind == MobType::Drowned && spear) && stack.item != items::GLOW_INK_SAC
    } else if kind.is_skeleton() {
        !spear
    } else {
        true
    };
    wants && can_hold_item(mob, passenger, stack)
}

/// `Mob.canHoldItem` 加上 `Zombie.canHoldItem` 的那一条。
///
/// `Mob.canHoldItem` plus the `Zombie.canHoldItem` rule.
fn can_hold_item(mob: &Mob, passenger: bool, stack: &ItemStack) -> bool {
    if mob.mob_type.is_zombie()
        && mob.is_baby()
        && passenger
        && item_is_tagged(stack.item, item_tags::EGGS)
    {
        return false;
    }
    super::equipment::can_hold_item(mob, stack)
}

/// `Mob.aiStep` 的 `looting` 段，调用方已经查过 `canPickUpLoot && isAlive && !dead &&
/// mobGriefing`。每捡一件，生物自己的装备当场就换，下一件按换过的装备再比；旧装备
/// 按掉落几率先掉出来，再落地拿走地上那堆。
///
/// The `looting` part of `Mob.aiStep`; the caller already checked `canPickUpLoot &&
/// isAlive && !dead && mobGriefing`. Each pickup changes the mob's own equipment at once,
/// so the next item compares against it; the replaced piece drops by chance first, then
/// the commit takes the ground stack.
pub(super) fn pick_up_items(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
    let passenger = me.vehicle.is_some();
    let raider = mob.mob_type.is_raider();
    let mut items = Vec::new();
    // `getPickupReach()` 是 (1, 0, 1)。
    // `getPickupReach()` is (1, 0, 1).
    let area = me.bounding_box().inflate(1.0, 0.0, 1.0);
    ctx.for_each_other_of_types_in(area, &[entity_type::ITEM], &mut |other| {
        if other.removed {
            return;
        }
        if let KindPublic::Item {
            stack,
            pickup_delay,
            ..
        } = &other.kind
            && !stack.is_empty()
            && *pickup_delay <= 0
        {
            items.push((other.uid, stack.clone()));
        }
    });
    for (item, stack) in items {
        // 袭击者的灾厄旗帜走 `ObtainRaidLeaderBannerGoal` 那条（`Raider.pickUpItem` 的
        // 队长分支），这里不碰。
        // A raider's ominous banner belongs to `ObtainRaidLeaderBannerGoal` (the captain
        // branch of `Raider.pickUpItem`); leave it alone here.
        if raider && stack.matches(&super::raider::ominous_banner()) {
            continue;
        }
        if !wants_to_pick_up(mob, passenger, &stack) {
            continue;
        }
        let previous = mob.equipment.clone();
        let Some((slot, taken, dropped)) = mob.equip_item_if_possible_in(&mut me.random, stack)
        else {
            continue;
        };
        if let Some(old) = dropped {
            let pos = me.position;
            ctx.emit(Command::DropAtLocation { pos, stack: old }, me);
        }
        on_equip_item(me, mob, ctx, slot, previous.get(slot), &taken);
        if taken.is_empty() {
            continue;
        }
        ctx.emit(Command::MobPickUpItem { item, slot, taken }, me);
    }
}

/// `LivingEntity.onEquipItem`（`setItemSlot` 里）：新旧不是同一物品同一组件时，新物品的
/// `equippable` 正好指向这一格、生物不静音就用自己的随机源取 `nextLong` 当种子放装备声；
/// 然后发 `EQUIP`（新物品没有 `equippable` 时是 `UNEQUIP`）游戏事件。
///
/// `LivingEntity.onEquipItem` (inside `setItemSlot`): when the stacks differ, a new stack
/// whose `equippable` names this slot plays its equip sound on a `nextLong` seed from the
/// mob's random unless silent; then the `EQUIP` game event (`UNEQUIP` without
/// `equippable`).
fn on_equip_item(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    slot: EquipmentSlot,
    old: &ItemStack,
    new: &ItemStack,
) {
    if old.is_same_item_same_components(new) {
        return;
    }
    let equippable = super::equine::interact::equippable(new);
    if !mob.silent
        && let Some(equippable) = &equippable
        && super::equipment::equipment_slot_from_registry(equippable.slot) == slot
    {
        let seed = me.random.next_long();
        if let Some(sound) = sound_name(&equippable.equip_sound) {
            mob.events.push(super::MobEvent::Sound {
                sound,
                volume: 1.0,
                pitch: 1.0,
                position: me.position,
                hostile: mob.mob_type.sound_is_hostile(),
                seed: Some(seed),
            });
        }
    }
    let event = if equippable.is_some() {
        crate::game_event::GameEvent::Equip
    } else {
        crate::game_event::GameEvent::Unequip
    };
    ctx.emit(
        Command::GameEvent {
            event,
            position: me.position,
            context: crate::game_event::dispatch::EventContext {
                source_entity: Some(me.id),
                ..Default::default()
            },
        },
        me,
    );
}

/// 注册表里的音效名；内联的音效没有名字。
///
/// The registered sound name; inline sounds have none.
fn sound_name(
    sound: &mc_bamboo_protocol::components::cursor::Holder<
        mc_bamboo_protocol::components::value::SoundEvent,
    >,
) -> Option<&'static str> {
    match sound {
        mc_bamboo_protocol::components::cursor::Holder::Id(id) => usize::try_from(*id)
            .ok()
            .and_then(|id| mc_bamboo_data::sounds::SOUND_EVENTS.get(id))
            .map(|sound| sound.name),
        mc_bamboo_protocol::components::cursor::Holder::Inline(_) => None,
    }
}

/// 落地 [`Command::MobPickUpItem`]：`take`（拾取动画）、地上那堆扣掉拿走的数量，扣空就
/// `discard`。
///
/// 装备在 tick 里已经换上。精确驱动当场落地，地上永远够；并行驱动里别的生物先拿走了一部分
/// 或全部时，只给得到的那么多，槽里多出来的退掉，同一堆东西不会各拿一份。
///
/// Applies [`Command::MobPickUpItem`]: `take` (the pickup animation), then shrink the
/// ground stack by what was taken, discarding it once empty.
///
/// The tick already changed the equipment. The precise driver commits at once, so the
/// ground stack always covers it; when another mob took some or all of it first in the
/// parallel driver, only what is left is granted and the slot gives back the rest, so one
/// stack is never handed out twice.
pub(crate) fn apply_pick_up(
    world: &mut World,
    item: EntityUid,
    slot: EquipmentSlot,
    taken: &ItemStack,
    me: &mut Entity,
) {
    let mut granted = 0;
    world.with_entity_mut(item, &mut |entity| {
        if entity.removed {
            return;
        }
        let EntityKind::Item(ground) = &mut entity.kind else {
            return;
        };
        granted = taken.count.min(ground.stack.count);
        let remaining = ground.stack.count - granted;
        if remaining <= 0 {
            entity.discard();
        } else {
            ground.stack.count = remaining;
        }
    });
    if granted > 0 {
        world.push_effect(crate::Effect::TakeItemEntity {
            item,
            taker: me.id,
            amount: granted,
        });
    }
    let excess = taken.count - granted;
    if excess <= 0 {
        return;
    }
    me.with_mob(|_, mob| {
        let mut held = mob.equipment.get(slot).clone();
        if held.item == taken.item {
            held.count -= excess;
            if held.count <= 0 {
                held = ItemStack::empty();
            }
            mob.equipment.set(slot, held);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stack(item: i32) -> ItemStack {
        ItemStack::new(item, 1)
    }

    #[test]
    fn subclass_overrides_of_wants_to_pick_up() {
        let zombie = Mob::new(MobType::Zombie);
        assert!(wants_to_pick_up(&zombie, false, &stack(items::IRON_SWORD)));
        assert!(!wants_to_pick_up(
            &zombie,
            false,
            &stack(items::GLOW_INK_SAC)
        ));
        // 僵尸猪灵跳过 `Zombie.wantsToPickUp`，发光墨囊照拿。
        let zombified = Mob::new(MobType::ZombifiedPiglin);
        assert!(wants_to_pick_up(
            &zombified,
            false,
            &stack(items::GLOW_INK_SAC)
        ));
        let drowned = Mob::new(MobType::Drowned);
        assert!(!wants_to_pick_up(
            &drowned,
            false,
            &stack(items::IRON_SPEAR)
        ));
        assert!(wants_to_pick_up(&zombie, false, &stack(items::IRON_SPEAR)));
        let skeleton = Mob::new(MobType::Skeleton);
        assert!(!wants_to_pick_up(
            &skeleton,
            false,
            &stack(items::IRON_SPEAR)
        ));
        assert!(wants_to_pick_up(
            &skeleton,
            false,
            &stack(items::GLOW_INK_SAC)
        ));
        // 凋灵骷髅不拿弓。
        let wither = Mob::new(MobType::WitherSkeleton);
        assert!(!wants_to_pick_up(&wither, false, &stack(items::BOW)));
    }

    #[test]
    fn riding_baby_zombies_refuse_eggs() {
        let mut baby = Mob::new(MobType::Zombie);
        baby.zombie_baby = true;
        assert!(baby.is_baby());
        assert!(!wants_to_pick_up(&baby, true, &stack(items::EGG)));
        assert!(wants_to_pick_up(&baby, false, &stack(items::EGG)));
        let adult = Mob::new(MobType::Zombie);
        assert!(wants_to_pick_up(&adult, true, &stack(items::EGG)));
    }

    #[test]
    fn kinds_with_their_own_pickup_skip_the_generic_one() {
        for kind in [
            MobType::Panda,
            MobType::Fox,
            MobType::Villager,
            MobType::Piglin,
            MobType::PiglinBrute,
            MobType::Allay,
            MobType::Dolphin,
            MobType::SulfurCube,
            MobType::Pillager,
        ] {
            assert!(!uses_generic_pickup(kind), "{kind:?}");
        }
        for kind in [
            MobType::Zombie,
            MobType::Husk,
            MobType::Drowned,
            MobType::Skeleton,
            MobType::Vindicator,
        ] {
            assert!(uses_generic_pickup(kind), "{kind:?}");
        }
    }
}
