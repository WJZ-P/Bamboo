//! `Mob.aiStep` 的通用捡东西（`looting`）：`canPickUpLoot` 的生物把脚边
//! （碰撞盒外扩 1, 0, 1）没有拾取延迟的掉落物逐个过 `wantsToPickUp`，想要的走
//! `Mob.pickUpItem` → `equipItemIfPossible` 比较换装。
//!
//! The generic pickup (`looting`) of `Mob.aiStep`: a mob with `canPickUpLoot` checks each
//! item next to it (its box inflated by 1, 0, 1) without a pickup delay against
//! `wantsToPickUp`, and the wanted ones go through `Mob.pickUpItem` →
//! `equipItemIfPossible`, comparing against what it wears.
//!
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
const fn uses_generic_pickup(kind: MobType) -> bool {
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

/// `Mob.aiStep` 脚边拾取的开关。硫磺方块怪覆写了 canPickUpLoot。
/// Sulfur cubes override the pickup flag with an empty BODY check.
pub(super) fn checks_ground(mob: &Mob) -> bool {
    match mob.mob_type {
        MobType::SulfurCube => !super::sulfur_cube::has_body_item(mob),
        MobType::Dolphin | MobType::Pillager => mob.can_pick_up_loot,
        kind => mob.can_pick_up_loot && uses_generic_pickup(kind),
    }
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
        if !wants_to_pick_up(mob, passenger, &stack) {
            continue;
        }
        // 插件事件（Paper 的 `EntityPickupItemEvent`）：拒绝时这一堆跳过。
        // The plugin event: a refusal skips this stack.
        if crate::entity::hooks::rejects_pickup(me, mob.mob_type.entity_type(), item, &stack) {
            continue;
        }
        if matches!(mob.mob_type, MobType::Dolphin | MobType::SulfurCube) {
            collect_special(me, mob, ctx, item, stack);
            continue;
        }
        let banner = item_is_tagged(stack.item, item_tags::BANNERS);
        if mob.mob_type == MobType::Pillager && !banner {
            continue;
        }
        if raider && banner && super::raider::pick_up_leader_banner(me, mob, ctx, item, &stack) {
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
        super::living::on_equip_item(me, mob, ctx, slot, previous.get(slot), &taken);
        mob.on_item_slot_set(me, ctx);
        if taken.is_empty() {
            continue;
        }
        ctx.emit(
            Command::MobPickUpItem {
                item,
                slot,
                taken,
                kind: mob.mob_type,
            },
            me,
        );
    }
}

fn collect_special(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    item: EntityUid,
    mut taken: ItemStack,
) {
    let slot = match mob.mob_type {
        MobType::Dolphin if mob.equipment.get(EquipmentSlot::MainHand).is_empty() => {
            EquipmentSlot::MainHand
        }
        MobType::SulfurCube
            if mob.sulfur_cube.pickup_timer <= 0
                && !mob.is_baby()
                && !super::sulfur_cube::has_body_item(mob)
                && super::sulfur_cube::is_swallowable(&taken) =>
        {
            taken.count = 1;
            EquipmentSlot::Body
        }
        _ => return,
    };
    let chance = mob.equipment.drop_chance(slot);
    if slot == EquipmentSlot::Body {
        super::sulfur_cube::collect_equipment_changes(mob, taken.clone());
    } else {
        mob.equipment.set(slot, taken.clone());
    }
    super::living::on_equip_item(me, mob, ctx, slot, &ItemStack::empty(), &taken);
    if slot == EquipmentSlot::Body {
        super::living::play_sound(me, mob, super::sulfur_cube::ABSORB_SOUND, 1.0, 1.0);
    }
    mob.equipment.set_drop_chance(slot, 2.0);
    ctx.emit(
        Command::SpecialMobPickup {
            item,
            kind: mob.mob_type,
            slot,
            taken,
            chance,
        },
        me,
    );
}

/// 并行落地时，脚下的物品可能已被先落地的生物拿走。
/// Restore an empty hand or body if another mob committed its pickup first.
pub(crate) fn apply_special(
    world: &mut World,
    me: &mut Entity,
    item: EntityUid,
    kind: MobType,
    slot: EquipmentSlot,
    taken: ItemStack,
    chance: f32,
) {
    let granted = take_ground(world, item, taken.count, me.id, kind);
    if granted == taken.count {
        return;
    }
    me.with_mob(|_, mob| {
        if granted == 0 {
            mob.equipment.set_drop_chance(slot, chance);
        }
        if slot == EquipmentSlot::Body {
            super::sulfur_cube::collect_equipment_changes(mob, ItemStack::empty());
        } else {
            let mut actual = taken;
            actual.count = granted;
            mob.equipment.set(
                slot,
                if granted == 0 {
                    ItemStack::empty()
                } else {
                    actual
                },
            );
        }
    });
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
    kind: super::MobType,
    me: &mut Entity,
) {
    let granted = take_ground(world, item, taken.count, me.id, kind);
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

/// 按落地时剩余数量结算一次拾取。只有硫磺方块怪把空堆留给掉落物自己的 tick。
/// Commit against the remaining count. Only a sulfur cube leaves an empty item to tick.
pub(super) fn take_ground(
    world: &mut World,
    item: EntityUid,
    count: i32,
    taker: EntityUid,
    kind: MobType,
) -> i32 {
    let mut granted = 0;
    let mut award = None;
    let mut discard = false;
    world.with_entity_mut(item, &mut |entity| {
        if let EntityKind::Item(ground) = &mut entity.kind
            && !entity.removed
            && !ground.stack.is_empty()
            && count > 0
        {
            granted = count.min(ground.stack.count);
            award = ground.thrower.map(|uuid| (uuid, ground.stack.clone()));
            ground.stack.count -= granted;
            discard = ground.stack.is_empty() && kind != MobType::SulfurCube;
        }
    });
    if granted > 0 {
        if let Some((uuid, stack)) = award {
            on_item_pickup(world, Some(uuid), stack, taker, kind);
        }
        world.push_effect(crate::Effect::TakeItemEntity {
            item,
            taker,
            amount: granted,
        });
        if discard {
            world.remove_entity(item);
        }
    }
    granted
}

/// `LivingEntity.onItemPickup`：掉落物的 `getOwner()`（`thrower`）是这一层里的玩家时，
/// 给他触发 `THROWN_ITEM_PICKED_UP_BY_ENTITY`，物品是 `stack`（调用处那一刻地上那堆），
/// 实体是捡起的生物。玩家不多、捡东西也不频繁，逐个比 UUID 就够了。
///
/// `LivingEntity.onItemPickup`: when the item's `getOwner()` (`thrower`) is a player in
/// this level, award them `THROWN_ITEM_PICKED_UP_BY_ENTITY` with `stack` (the ground
/// stack at the call site) and the mob that picked it up. Players are few and pickups
/// rare, so a UUID scan is enough.
pub(crate) fn on_item_pickup(
    world: &mut World,
    thrower: Option<[u8; 16]>,
    stack: ItemStack,
    taker: EntityUid,
    kind: MobType,
) {
    let Some(thrower) = thrower else {
        return;
    };
    let mut player = None;
    world.level().for_each_player(&mut |view| {
        if player.is_none() && view.uuid == Some(thrower) {
            player = Some(view.uid);
        }
    });
    let Some(player) = player else {
        world.push_effect(crate::Effect::ResolveThrownPickup {
            thrower,
            stack,
            entity: (taker, kind.entity_type()),
        });
        return;
    };
    world.push_effect(crate::Effect::Advancement {
        player,
        event: crate::level::AdvancementEvent::ThrownItemPickedUpByEntity {
            stack,
            entity: (taker, kind.entity_type()),
        },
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

    #[test]
    fn special_pickups_use_their_own_slots_and_counts() {
        for (kind, item_id, slot, taken) in [
            (
                MobType::Dolphin,
                items::IRON_INGOT,
                EquipmentSlot::MainHand,
                3,
            ),
            (MobType::SulfurCube, items::TNT, EquipmentSlot::Body, 1),
            (
                MobType::Pillager,
                items::RED_BANNER,
                EquipmentSlot::MainHand,
                3,
            ),
        ] {
            let (mut level, mut mob, stack) = pickup_world(item_id, 3, kind);
            if kind == MobType::Pillager {
                mob.with_mob(|_, mob| mob.can_pick_up_loot = true);
            }
            let mut ticks = crate::BlockTicks::default();
            let mut world = World::new(&mut level, &mut ticks);
            let uid = world.spawn_entity(mob);
            let item = spawn_ground(&mut world, stack.clone(), Some(THROWER));
            world.tick_entities();
            let all = world.live_entities();
            let mob = all
                .iter()
                .find(|e| e.id == uid)
                .unwrap()
                .kind
                .mob()
                .unwrap();
            assert_eq!(
                mob.equipment.get(slot),
                &ItemStack::new(item_id, taken),
                "{kind:?}"
            );
            assert_eq!(mob.equipment.drop_chance(slot), 2.0);
            assert_eq!(
                all.iter()
                    .find(|e| e.id == item)
                    .and_then(|e| e.ground())
                    .map_or(0, |g| g.stack.count),
                3 - taken
            );
            let effects = world.into_effects();
            assert!(effects.contains(&award(stack, (uid, kind.entity_type()))));
            assert!(effects.contains(&crate::Effect::TakeItemEntity {
                item,
                taker: uid,
                amount: taken
            }));
        }
    }

    #[test]
    fn dolphin_tosses_its_entire_stack_with_a_pickup_delay() {
        let mut level = crate::testing::TestLevel::new();
        let mut ticks = crate::BlockTicks::default();
        let mut world = World::new(&mut level, &mut ticks);
        let mut me = Entity::by_mob_type(MobType::Dolphin, mc_bamboo_core::Vec3::default());
        let held = ItemStack::new(items::COD, 3);
        me.set_uuid(THROWER);
        me.with_mob(|me, mob| {
            let mut ctx = crate::entity::ctx::PreciseCtx::new(&mut world, me.id);
            let mut goal = super::super::dolphin_goals::DolphinGoal::PlayWithItems;
            mob.equipment.set(EquipmentSlot::MainHand, held.clone());
            assert!(goal.can_use(me, mob, &mut ctx));
            goal.tick(me, mob, &mut ctx);
            assert!(mob.equipment.get(EquipmentSlot::MainHand).is_empty());
        });
        let all = world.live_entities();
        let ground = all[0].ground().unwrap();
        assert_eq!(
            (&ground.stack, ground.thrower, ground.pickup_delay),
            (&held, Some(THROWER), 40)
        );
    }

    const THROWER: [u8; 16] = [5; 16];

    /// 一层里站着 uid 3、UUID 是 [`THROWER`] 的玩家；一只没进世界、id 900 的 `kind`
    /// 当捡东西的那只；地上那堆是 `count` 个 `item`。
    fn pickup_world(
        item: i32,
        count: i32,
        kind: MobType,
    ) -> (crate::testing::TestLevel, Entity, ItemStack) {
        let mut level = crate::testing::TestLevel::new();
        let mut player = super::super::throttle::test_player(3, mc_bamboo_core::Vec3::default());
        player.uuid = Some(THROWER);
        level.players.push(player);
        let mut me = Entity::by_mob_type(kind, mc_bamboo_core::Vec3::default());
        me.id = 900;
        (level, me, ItemStack::new(item, count))
    }

    fn spawn_ground(world: &mut World, stack: ItemStack, thrower: Option<[u8; 16]>) -> EntityUid {
        let mut entity = Entity::ground_item(mc_bamboo_core::Vec3::default(), stack);
        if let EntityKind::Item(ground) = &mut entity.kind {
            ground.thrower = thrower;
        }
        world.spawn_entity(entity)
    }

    fn award(stack: ItemStack, entity: (EntityUid, i32)) -> crate::Effect {
        crate::Effect::Advancement {
            player: 3,
            event: crate::level::AdvancementEvent::ThrownItemPickedUpByEntity { stack, entity },
        }
    }

    fn take(item: EntityUid, amount: i32) -> crate::Effect {
        crate::Effect::TakeItemEntity {
            item,
            taker: 900,
            amount,
        }
    }

    /// `Mob.pickUpItem`：扔出者是这一层的玩家时先给他进度（整堆），再发 `take`；
    /// 没有扔出者或扔出者不在这一层时只发 `take`。
    #[test]
    fn a_generic_pickup_awards_the_thrower_then_takes() {
        for (thrower, awarded) in [(Some(THROWER), true), (Some([6; 16]), false), (None, false)] {
            let (mut level, mut me, ground) = pickup_world(items::IRON_SWORD, 1, MobType::Zombie);
            let mut ticks = crate::BlockTicks::default();
            let mut world = World::new(&mut level, &mut ticks);
            let item = spawn_ground(&mut world, ground.clone(), thrower);
            apply_pick_up(
                &mut world,
                item,
                EquipmentSlot::MainHand,
                &ground,
                MobType::Zombie,
                &mut me,
            );
            let mut expected = Vec::new();
            if awarded {
                expected.push(award(ground.clone(), (900, entity_type::ZOMBIE)));
            }
            expected.push(take(item, 1));
            let effects: Vec<_> = world
                .into_effects()
                .into_iter()
                .filter(|effect| {
                    matches!(
                        effect,
                        crate::Effect::Advancement { .. } | crate::Effect::TakeItemEntity { .. }
                    )
                })
                .collect();
            assert_eq!(effects, expected, "{thrower:?}");
        }
    }

    #[test]
    fn piglin_and_allay_pick_up_through_the_entity_tick() {
        for (kind, gold, count) in [
            (MobType::Piglin, items::GOLD_INGOT, 1),
            (MobType::Allay, items::GOLD_INGOT, 4),
        ] {
            let (mut level, mut mob, stack) = pickup_world(gold, 4, kind);
            if kind == MobType::Allay {
                mob.with_mob(|_, m| {
                    m.equipment
                        .set(EquipmentSlot::MainHand, ItemStack::new(gold, 1))
                });
            }
            let mut ticks = crate::BlockTicks::default();
            let mut world = World::new(&mut level, &mut ticks);
            let uid = world.spawn_entity(mob);
            let item = spawn_ground(&mut world, stack.clone(), Some(THROWER));
            world.tick_entities();
            let effects = world.into_effects();
            assert!(
                effects.contains(&award(stack, (uid, kind.entity_type()))),
                "{kind:?}"
            );
            assert!(
                effects.contains(&crate::Effect::TakeItemEntity {
                    item,
                    taker: uid,
                    amount: count
                }),
                "{kind:?}"
            );
        }
    }

    /// 生物捡物品事件：精确驱动绑定了监听位、监听方拒绝时，僵尸、猪灵、悦灵都不捡（没有
    /// `take`，地上那堆还在，僵尸手里还空着）；放行时照常捡。
    ///
    /// The mob pickup event: with the precise drive binding the bits and a refusing listener,
    /// a zombie, a piglin and an allay pick nothing up (no `take`, the stack stays, the
    /// zombie's hand stays empty); allowed they pick up as usual.
    #[test]
    fn a_refused_mob_pickup_leaves_the_item() {
        use crate::entity::hooks::{PICKUP, testing};
        for refuse in [true, false] {
            for (kind, held, ground_item) in [
                (MobType::Zombie, None, items::IRON_SWORD),
                (MobType::Piglin, None, items::GOLD_INGOT),
                (MobType::Allay, Some(items::GOLD_INGOT), items::GOLD_INGOT),
            ] {
                let (mut level, mut mob, stack) = pickup_world(ground_item, 1, kind);
                mob.with_mob(|_, m| {
                    m.can_pick_up_loot = true;
                    if let Some(held) = held {
                        m.equipment
                            .set(EquipmentSlot::MainHand, ItemStack::new(held, 1));
                    }
                });
                let sink = testing::listen(&mut level, PICKUP, refuse);
                let mut ticks = crate::BlockTicks::default();
                let mut world = World::new(&mut level, &mut ticks);
                let uid = world.spawn_entity(mob);
                let item = spawn_ground(&mut world, stack, None);
                let hooks = world.level().entity_hooks().clone();
                hooks.scope(|| world.tick_entities());
                let took = world.drain_effects().iter().any(|effect| {
                    matches!(effect, crate::Effect::TakeItemEntity { taker, .. } if *taker == uid)
                });
                assert_eq!(took, !refuse, "{kind:?} refuse={refuse}");
                assert_eq!(world.entity(item).is_some(), refuse, "{kind:?}");
                drop(world);
                assert_eq!(testing::seen(&sink), vec!["pickup"], "{kind:?}");
                assert_eq!(testing::kinds(&sink), vec![kind.entity_type()], "{kind:?}");
            }
        }
    }

    /// 熊猫整堆拿走，`take` 是整堆个数；狐狸先把多的放回地上，进度里只剩嘴里那一件，
    /// `take` 的个数是 0；村民 / 猪灵 / 悦灵进度是整堆，`take` 是放进背包的个数。
    #[test]
    fn own_pickups_award_the_thrower_and_take() {
        let effects_of = |world: World| -> Vec<crate::Effect> {
            world
                .into_effects()
                .into_iter()
                .filter(|effect| {
                    matches!(
                        effect,
                        crate::Effect::Advancement { .. } | crate::Effect::TakeItemEntity { .. }
                    )
                })
                .collect()
        };
        // 熊猫。
        let (mut level, mut me, ground) = pickup_world(items::BAMBOO, 4, MobType::Panda);
        let mut ticks = crate::BlockTicks::default();
        let mut world = World::new(&mut level, &mut ticks);
        let item = spawn_ground(&mut world, ground.clone(), Some(THROWER));
        super::super::panda::apply_pick_up(&mut world, item, &ground, &mut me);
        assert_eq!(
            effects_of(world),
            vec![
                award(ground.clone(), (900, entity_type::PANDA)),
                take(item, 4)
            ]
        );
        // 狐狸。
        let (mut level, mut me, ground) = pickup_world(items::SWEET_BERRIES, 5, MobType::Fox);
        let mut ticks = crate::BlockTicks::default();
        let mut world = World::new(&mut level, &mut ticks);
        let item = spawn_ground(&mut world, ground.clone(), Some(THROWER));
        super::super::fox::apply_pick_up(
            &mut me,
            &mut world,
            item,
            None,
            mc_bamboo_core::Vec3::default(),
            [0; 16],
        );
        assert_eq!(
            effects_of(world),
            vec![
                award(stack(items::SWEET_BERRIES), (900, entity_type::FOX)),
                take(item, 0)
            ]
        );
        // 村民拿了 3 个里的 2 个（背包只放得下 2 个）。
        let (mut level, mut me, ground) = pickup_world(items::BREAD, 3, MobType::Villager);
        let mut ticks = crate::BlockTicks::default();
        let mut world = World::new(&mut level, &mut ticks);
        let item = spawn_ground(&mut world, ground.clone(), Some(THROWER));
        let taken = ItemStack::new(items::BREAD, 2);
        super::super::villager::apply_pick_up(&mut world, item, &taken, MobType::Villager, &mut me);
        assert_eq!(
            effects_of(world),
            vec![
                award(ground.clone(), (900, entity_type::VILLAGER)),
                take(item, 2)
            ]
        );
        // 背包放不下：什么都不发。
        let (mut level, mut me, ground) = pickup_world(items::BREAD, 3, MobType::Villager);
        let mut ticks = crate::BlockTicks::default();
        let mut world = World::new(&mut level, &mut ticks);
        let item = spawn_ground(&mut world, ground, Some(THROWER));
        let none = ItemStack::new(items::BREAD, 0);
        super::super::villager::apply_pick_up(&mut world, item, &none, MobType::Villager, &mut me);
        assert!(effects_of(world).is_empty());
    }
}
