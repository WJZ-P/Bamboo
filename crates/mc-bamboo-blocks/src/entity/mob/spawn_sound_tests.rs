//! 刚生成的生物 `playAmbientSound` 那一声：音效名和来源。
//!
//! 刷怪蛋和生物桶生成生物以后都调一次 `Mob.playAmbientSound`。音效名来自各自的
//! `getAmbientSound`，来源来自 `getSoundSource`（`Monster` 一支是 HOSTILE，其余缺省 NEUTRAL）。
//!
//! The one call a just-spawned mob makes through `playAmbientSound`: the sound name and the
//! source. Spawn eggs and mob buckets both call `Mob.playAmbientSound` once; the name comes from
//! each `getAmbientSound` and the source from `getSoundSource` (HOSTILE for `Monster`
//! subclasses, NEUTRAL by default).

use mc_bamboo_core::Vec3;

use super::{MobEvent, MobType, living};
use crate::entity::Entity;

/// 在空地上（不在水里）生成一只成年生物，叫一声，返回 (音效名, 是不是 HOSTILE)。
///
/// Spawn an adult on dry land, let it call once, and return (sound name, HOSTILE or not).
fn spawn_call(kind: MobType) -> Vec<(&'static str, bool)> {
    let mut entity = Entity::by_mob_type(kind, Vec3::new(0.5, 64.0, 0.5));
    entity
        .with_mob(|me, mob| {
            living::play_ambient_sound(me, mob);
            mob.events
                .iter()
                .filter_map(|event| match event {
                    MobEvent::Sound { sound, hostile, .. } => Some((*sound, *hostile)),
                    _ => None,
                })
                .collect()
        })
        .expect("mob row")
}

/// `Nautilus.getAmbientSound`：成年、不在水下时是 `entity.nautilus.ambient_land`。
#[test]
fn a_nautilus_on_land_calls_its_land_ambient() {
    assert_eq!(
        spawn_call(MobType::Nautilus),
        [("minecraft:entity.nautilus.ambient_land", false)]
    );
}

/// `ZombieNautilus` 是 `AbstractNautilus`（`TamableAnimal`），不是 `Monster`：来源是 NEUTRAL。
#[test]
fn a_zombie_nautilus_on_land_calls_its_land_ambient_as_neutral() {
    assert_eq!(
        spawn_call(MobType::ZombieNautilus),
        [("minecraft:entity.zombie_nautilus.ambient_land", false)]
    );
}

/// `CamelHusk extends Camel`：自己的叫声，来源是 NEUTRAL。
#[test]
fn a_camel_husk_calls_its_own_ambient_as_neutral() {
    assert_eq!(
        spawn_call(MobType::CamelHusk),
        [("minecraft:entity.camel_husk.ambient", false)]
    );
}

/// 骆驼、骷髅马、僵尸马各有自己的叫声，不是羊驼的。
#[test]
fn camels_and_undead_horses_call_their_own_ambient() {
    assert_eq!(
        spawn_call(MobType::Camel),
        [("minecraft:entity.camel.ambient", false)]
    );
    assert_eq!(
        spawn_call(MobType::SkeletonHorse),
        [("minecraft:entity.skeleton_horse.ambient", false)]
    );
    assert_eq!(
        spawn_call(MobType::ZombieHorse),
        [("minecraft:entity.zombie_horse.ambient", false)]
    );
}

/// `Creaking.getAmbientSound`：没激活时是 `entity.creaking.ambient`；嘎枝是 `Monster`。
#[test]
fn an_inactive_creaking_calls_its_ambient_as_hostile() {
    assert_eq!(
        spawn_call(MobType::Creaking),
        [("minecraft:entity.creaking.ambient", true)]
    );
}

/// `Villager.getAmbientSound`：睡着不出声，交易中换成交易声。
///
/// `Villager.getAmbientSound`: silent asleep, the trading sound while trading.
#[test]
fn a_trading_villager_calls_the_trade_sound() {
    let call = |sleeping: bool, player: Option<i32>| {
        let mut villager = Entity::by_mob_type(MobType::Villager, Vec3::new(0.5, 64.0, 0.5));
        villager
            .with_mob(|me, mob| {
                mob.villager.sleeping = sleeping;
                mob.villager.trading_player = player;
                living::play_ambient_sound(me, mob);
                mob.events
                    .iter()
                    .filter_map(|event| match event {
                        MobEvent::Sound { sound, .. } => Some(*sound),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
            })
            .expect("villager row")
    };
    assert_eq!(call(false, None), ["minecraft:entity.villager.ambient"]);
    assert_eq!(call(false, Some(7)), ["minecraft:entity.villager.trade"]);
    assert!(call(true, Some(7)).is_empty());
}

/// `getSwimSound`：`Monster` 和疣猪兽是敌对生物的游泳声，溺尸有自己的，其余照旧。
///
/// `getSwimSound`: `Monster`s and hoglins use the hostile sound, drowned their own, the rest are
/// unchanged.
#[test]
fn monsters_swim_with_the_hostile_sound() {
    for kind in [
        MobType::Zombie,
        MobType::Skeleton,
        MobType::Creeper,
        MobType::Spider,
        MobType::Enderman,
        MobType::Witch,
        MobType::Hoglin,
        MobType::Zoglin,
        MobType::Guardian,
    ] {
        assert_eq!(
            kind.swim_sound(),
            "minecraft:entity.hostile.swim",
            "{kind:?}"
        );
    }
    assert_eq!(
        MobType::Drowned.swim_sound(),
        "minecraft:entity.drowned.swim"
    );
    for kind in [
        MobType::Cow,
        MobType::Slime,
        MobType::Villager,
        MobType::Horse,
    ] {
        assert_eq!(
            kind.swim_sound(),
            "minecraft:entity.generic.swim",
            "{kind:?}"
        );
    }
}
