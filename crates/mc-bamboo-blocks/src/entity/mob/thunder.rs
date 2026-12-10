//! 被闪电劈中的生物，官方 `Entity.thunderHit` 的覆盖层。
//!
//! 哞菇、苦力怕、海龟和铜傀儡各有覆盖；非和平难度时猪变成僵尸猪灵、村民变成女巫。
//! 其余走基类（着火 + 5 点雷击伤害）。

use mc_bamboo_core::Vec3;
use mc_bamboo_protocol::{item::ItemStack, packet::play::EquipmentSlot};

use super::{
    MobType,
    conversion::{self, ConversionParams},
    mooshroom,
    spawn::{self, SpawnReason},
    villager,
};
use crate::{
    entity::{Entity, ctx::PreciseCtx},
    world::World,
};

/// `Pig.thunderHit` 的转化：`convertTo(ZOMBIFIED_PIGLIN, ConversionParams.single(this, false,
/// true), ...)`。新的一只照 `/summon` 构造，`SINGLE.convert` 抄状态（不带装备，保留捡东西），
/// 然后 `AfterConversion` 用**猪的**随机源 `populateDefaultEquipmentSlots`（`nextInt(20)` 选金矛 /
/// 金剑）、`setPersistenceRequired`，放进世界，最后丢掉猪。猪已经被移除时返回假（官方
/// `convertTo` 返回 null，再走父类）。
///
/// The `Pig.thunderHit` conversion: `convertTo(ZOMBIFIED_PIGLIN, ConversionParams.single(this,
/// false, true), ...)`. The new mob is built like `/summon`, `SINGLE.convert` copies the state
/// (no equipment, loot pickup kept), then the `AfterConversion` runs
/// `populateDefaultEquipmentSlots` on the **pig's** random (`nextInt(20)` picks the golden spear
/// or sword) and `setPersistenceRequired`; it joins the world and the pig is discarded. A
/// removed pig returns false (vanilla `convertTo` returns null and the parent runs).
pub fn pig_to_zombified_piglin(world: &mut World, uid: i32) -> bool {
    let Some(mut pig) = world.entities_mut().take_entity(uid) else {
        return false;
    };
    if pig.removed {
        world.depart_taken_entity(&pig);
        return false;
    }
    let mut piglin = world.prepare_entity(Entity::by_mob_type(
        MobType::ZombifiedPiglin,
        Vec3::default(),
    ));
    conversion::convert_single(
        &pig,
        &mut piglin,
        ConversionParams {
            keep_equipment: false,
            preserve_can_pick_up_loot: true,
        },
    );
    conversion::transfer_single_links(world, &mut pig, &mut piglin);
    let spear = pig.random.next_int_bounded(20) == 0;
    piglin.with_mob(|_, mob| {
        let item = if spear {
            mc_bamboo_data::items::GOLDEN_SPEAR
        } else {
            mc_bamboo_data::items::GOLDEN_SWORD
        };
        mob.equipment
            .set(EquipmentSlot::MainHand, ItemStack::new(item, 1));
        mob.persistence_required = true;
    });
    world.add_prepared_entity_with_reason(piglin, crate::entity::hooks::SpawnReason::Conversion);
    pig.discard();
    world.depart_taken_entity(&pig);
    true
}

/// `Villager.thunderHit`：女巫完成转化生成后标为持久，同时归还村民登记的 POI 票。
///
/// `Villager.thunderHit`: finalize the converted witch, make her persistent and release the
/// villager's POI tickets.
pub(in crate::entity) fn villager_to_witch(world: &mut World, uid: i32) -> bool {
    let Some(mut villager) = world.entities_mut().take_entity(uid) else {
        return false;
    };
    if villager.removed {
        world.depart_taken_entity(&villager);
        return false;
    }
    let mut witch = world.prepare_entity(Entity::by_mob_type(MobType::Witch, Vec3::default()));
    conversion::convert_single(
        &villager,
        &mut witch,
        ConversionParams {
            keep_equipment: false,
            preserve_can_pick_up_loot: false,
        },
    );
    conversion::transfer_single_links(world, &mut villager, &mut witch);
    spawn::finalize_spawn(world, MobType::Witch, &mut witch, SpawnReason::Conversion);
    witch.with_mob(|_, mob| mob.persistence_required = true);

    let mut ctx = PreciseCtx::new(world, uid);
    villager.with_mob(|me, mob| villager::release_all_pois(me, mob, &mut ctx));
    world.add_prepared_entity_with_reason(witch, crate::entity::hooks::SpawnReason::Conversion);
    villager.discard();
    world.depart_taken_entity(&villager);
    true
}

/// `Creeper.thunderHit` 的第二半：走完父类伤害之后 `DATA_IS_POWERED` 置真。
pub fn set_creeper_powered(world: &mut World, uid: i32) {
    world.with_entity_mut(uid, &mut |entity| {
        entity.with_mob(|_, mob| {
            mob.creeper.powered = true;
            mob.needs_sync = true;
        });
    });
}

/// `MushroomCow.thunderHit`：同一道闪电只换一次色。
pub fn mooshroom_hit(world: &mut World, uid: i32, bolt: [u8; 16]) {
    world.with_entity_mut(uid, &mut |entity| {
        entity.with_mob(|me, mob| mooshroom::thunder_hit(me, mob, bolt));
    });
}

/// `CopperGolem.thunderHit`：非 `UNAFFECTED` 时退一级氧化，同一道闪电只处理一次。
pub fn copper_golem_hit(world: &mut World, uid: i32, bolt: [u8; 16]) {
    world.with_entity_mut(uid, &mut |entity| {
        entity.with_mob(|_, mob| super::copper_golem::thunder_hit(mob, bolt));
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        BlockTicks,
        entity::{JavaRandom, mob::living},
        testing::TestLevel,
    };

    /// 小猪被劈：猪没了，原地多出一只持久的小僵尸猪灵；手上拿什么由猪自己的随机源
    /// `nextInt(20)` 决定，朝向、位置照抄。
    ///
    /// A struck piglet: the pig is gone and a persistent baby zombified piglin stands in its
    /// place; the pig's own `nextInt(20)` picks the weapon, and position and yaw are copied.
    #[test]
    fn lightning_turns_a_piglet_into_a_baby_zombified_piglin() {
        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        let pig = world.spawn_entity(Entity::by_mob_type(
            MobType::Pig,
            Vec3::new(3.5, 64.0, -2.5),
        ));
        // 生成时会重设种子和朝向，放进世界之后再改。
        // Spawning reseeds the random and the yaw, so adjust them once it is in the world.
        world.with_entity_mut(pig, &mut |entity| {
            entity.random = JavaRandom::new(11);
            entity.y_rot = 75.0;
            entity.with_mob(|me, mob| living::set_age(me, mob, -24000));
        });
        let mut reference = JavaRandom::new(11);
        let spear = reference.next_int_bounded(20) == 0;

        assert!(pig_to_zombified_piglin(&mut world, pig));
        assert!(world.entity(pig).is_none_or(|entity| entity.removed));
        let piglin = world
            .entity(pig + 1)
            .expect("the zombified piglin joined the world");
        assert_eq!(piglin.position, Vec3::new(3.5, 64.0, -2.5));
        assert_eq!(piglin.y_rot, 75.0);
        let mob = piglin.kind.mob().expect("a zombified piglin is a mob");
        assert_eq!(mob.mob_type, MobType::ZombifiedPiglin);
        assert!(mob.is_baby() && mob.persistence_required);
        assert_eq!(piglin.dimensions, mob.dimensions());
        let weapon = if spear {
            mc_bamboo_data::items::GOLDEN_SPEAR
        } else {
            mc_bamboo_data::items::GOLDEN_SWORD
        };
        assert_eq!(mob.equipment.get(EquipmentSlot::MainHand).item, weapon);
        // 猪已经没了：第二道闪电不再转化，走父类。
        // The pig is gone: a second strike does not convert and falls back to the parent.
        assert!(!pig_to_zombified_piglin(&mut world, pig));
    }
}
