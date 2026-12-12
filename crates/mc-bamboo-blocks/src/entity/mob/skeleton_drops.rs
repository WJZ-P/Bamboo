use mc_bamboo_data::registries::data_component_type as kinds;
use mc_bamboo_protocol::{
    components::{ComponentValue, PatchEntry, defaults},
    item::ItemStack,
    packet::play::EquipmentSlot,
};

use super::{
    DamageSource, Mob,
    equipment::{MobEquipment, SLOTS},
};
use crate::entity::{
    Entity, JavaRandom,
    ctx::{Command, EntityCtx},
};

pub(super) fn drop_on_death(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    source: DamageSource,
    player_kill: bool,
) {
    if !ctx.blocks().block_game_rules().mob_drops {
        return;
    }
    ctx.emit(
        Command::DropMobLoot(super::MobDeathLoot::new(me, mob, source)),
        me,
    );
    drop_equipment(me, mob, ctx, source, player_kill);
    if player_kill {
        let (base, roll) = super::living::experience_formula(mob);
        ctx.emit(
            Command::AwardDeathExperience {
                base,
                roll,
                ignore_consumed: false,
                killer: source.mob_experience,
            },
            me,
        );
    }
}

/// `Mob.dropCustomDeathLoot` 的装备那一段：按槽位顺序各抽一次，掉了的槽位当场清空，
/// 所以之后算经验时不再计入。骷髅一支清空槽位时还会 `reassessWeaponGoal`。
///
/// The equipment part of `Mob.dropCustomDeathLoot`: one draw per slot in order, and a
/// dropped slot is cleared at once, so the experience computed afterwards no longer counts
/// it. On the skeleton branch clearing a slot also runs `reassessWeaponGoal`.
pub(super) fn drop_equipment(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    source: DamageSource,
    player_kill: bool,
) {
    for slot in SLOTS {
        if let Some(stack) = drop_slot(
            &mut mob.equipment,
            slot,
            player_kill,
            &source,
            ctx,
            &mut me.random,
        ) {
            drop_worn_stack(me, ctx, stack);
            mob.on_item_slot_set(me, ctx);
        }
    }
}

/// `Mob.dropCustomDeathLoot` 掉出一件装备：`spawnAtLocation` 之后 `setItemSlot(slot, EMPTY)`，
/// `onEquipItem` 发 `UNEQUIP`（槽位已经由 [`drop_slot`] 清空）。
///
/// One equipment drop of `Mob.dropCustomDeathLoot`: `spawnAtLocation`, then
/// `setItemSlot(slot, EMPTY)`, whose `onEquipItem` sends `UNEQUIP` (the slot was already
/// cleared by [`drop_slot`]).
pub(super) fn drop_worn_stack(me: &mut Entity, ctx: &mut dyn EntityCtx, stack: ItemStack) {
    let unequip = super::living::equip_event_kind(me, &stack, &ItemStack::empty());
    ctx.emit(Command::DropItem { stack }, me);
    if let Some(event) = unequip {
        super::living::own_game_event(me, ctx, event);
    }
}

/// 一个槽按 `Mob.dropCustomDeathLoot` 掉不掉：几率不是 0 时先过攻击者装备上的
/// `equipment_drops`（`processEquipmentDropChance`，原版抢夺每级加 0.01，`remove_binomial` 取
/// 攻击者的随机源），再看物品、消失诅咒和是不是玩家击杀，最后用死者的随机源抽一次。
///
/// Whether one slot drops per `Mob.dropCustomDeathLoot`: a non-zero chance first passes the
/// attacker's `equipment_drops` (`processEquipmentDropChance`; vanilla Looting adds 0.01 per
/// level, `remove_binomial` draws from the attacker's random), then the stack, Curse of Vanishing
/// and the player-kill test, and finally one draw from the dying mob's random.
pub(super) fn drop_slot(
    equipment: &mut MobEquipment,
    slot: EquipmentSlot,
    player_kill: bool,
    source: &DamageSource,
    ctx: &mut dyn EntityCtx,
    random: &mut JavaRandom,
) -> Option<ItemStack> {
    roll_slot(
        equipment,
        slot,
        player_kill,
        |base| {
            if source.drop_chance.is_empty() {
                return base;
            }
            let attacker = source.attacker;
            source.drop_chance.apply(base, &mut || {
                let mut value = None;
                if let Some(uid) = attacker {
                    ctx.with_world(&mut |world| value = world.player_random_float_now(uid));
                }
                value.unwrap_or(0.0)
            })
        },
        random,
    )
}

/// [`drop_slot`] 去掉伤害来源之后的部分：`chance` 把非零的基础几率换成最终几率。
///
/// [`drop_slot`] without the damage source: `chance` turns a non-zero base chance into the final
/// one.
fn roll_slot(
    equipment: &mut MobEquipment,
    slot: EquipmentSlot,
    player_kill: bool,
    chance: impl FnOnce(f32) -> f32,
    random: &mut JavaRandom,
) -> Option<ItemStack> {
    let base = equipment.drop_chance(slot);
    if base == 0.0 {
        return None;
    }
    let chance = chance(base);
    let stack = equipment.get(slot);
    let preserve = equipment.is_preserved(slot);
    if stack.is_empty()
        || crate::enchantment::item::prevents_equipment_drop(stack)
        || (!player_kill && !preserve)
        || random.next_float() >= chance
    {
        return None;
    }
    let mut stack = stack.clone();
    if !preserve {
        damage_drop(&mut stack, random);
    }
    equipment.set(slot, ItemStack::empty());
    Some(stack)
}

fn damage_drop(stack: &mut ItemStack, random: &mut JavaRandom) {
    let mut patch = stack.patch();
    let resolve = |kind| defaults::resolve(stack.item, &patch, kind);
    let Some(ComponentValue::MaxDamage(max)) = resolve(kinds::MAX_DAMAGE) else {
        return;
    };
    if resolve(kinds::UNBREAKABLE).is_some() || resolve(kinds::DAMAGE).is_none() {
        return;
    }
    let max = *max;
    let bound = 1 + random.next_int_bounded((max - 3).max(1));
    let damage = (max - random.next_int_bounded(bound)).clamp(0, max);
    patch.put(
        kinds::DAMAGE,
        PatchEntry::Set(ComponentValue::Damage(damage)),
    );
    (stack.added, stack.removed) = patch.to_opaque();
}

/// `Mob.getBaseExperienceReward` 在 `xpReward > 0` 时统计还穿着、掉落概率不超过 1 的
/// 装备件数，供 `ExperienceRoll::Equipment` 在消费经验时逐件加 `1 + nextInt(3)`。
///
/// Count worn equipment slots with drop chance `<= 1.0` for `ExperienceRoll::Equipment`
/// to add `1 + nextInt(3)` per slot when experience is consumed.
pub(super) fn equipment_experience_slots(mob: &Mob) -> u8 {
    let equipment = &mob.equipment;
    let mut count = 0_u8;
    for slot in SLOTS {
        if !equipment.get(slot).is_empty() && equipment.drop_chance(slot) <= 1.0 {
            count += 1;
        }
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;
    use mc_bamboo_data::items::BOW;

    #[test]
    fn environmental_death_keeps_recent_player_separate_from_fatal_source() {
        use crate::entity::mob::{DamageKind, MobDeathLoot, MobType};
        let me = Entity::by_mob_type(MobType::Skeleton, mc_bamboo_core::Vec3::default());
        let mut mob = Mob::new(MobType::Skeleton);
        mob.last_hurt_by_player_ref = Some([3; 16]);
        mob.last_hurt_by_player_memory_time = 1;
        let source = DamageSource::environment(DamageKind::Fall);
        let loot = MobDeathLoot::new(&me, &mut mob, source);
        assert_eq!(loot.source.attacker, None);
        assert_eq!(loot.source.direct, None);
        assert_eq!(loot.recent_player, Some([3; 16]));
        mob.last_hurt_by_player_memory_time = 0;
        assert_eq!(MobDeathLoot::new(&me, &mut mob, source).recent_player, None);
    }

    #[test]
    fn preserved_gear_drops_unchanged_without_a_player_kill() {
        let slot = EquipmentSlot::MainHand;
        let mut equipment = MobEquipment::default();
        let bow = ItemStack::new(BOW, 1);
        equipment.set(slot, bow.clone());
        let mut rng = JavaRandom::new(12);
        let seed = rng.state();
        assert!(roll_slot(&mut equipment, slot, false, |base| base, &mut rng).is_none());
        assert_eq!(rng.state(), seed);
        equipment.set_drop_chance(slot, 2.0);
        assert_eq!(
            roll_slot(&mut equipment, slot, false, |base| base, &mut rng),
            Some(bow)
        );
        assert!(equipment.get(slot).is_empty());
        let mut expected = JavaRandom::new(12);
        expected.next_float();
        assert_eq!(rng.state(), expected.state());
    }
}
