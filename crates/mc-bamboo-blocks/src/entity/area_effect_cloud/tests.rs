//! 区域效果云的单元测试。
//!
//! Unit tests for the area effect cloud.

use mc_bamboo_core::BlockPos;
use mc_bamboo_data::{blocks, items, registries::potion};
use mc_bamboo_protocol::components::{ComponentPatch, ComponentValue, PatchEntry};

use super::*;
use crate::entity::mob::MobType;
use crate::{BlockState, BlockTicks, testing::TestLevel};

pub(crate) fn potion_stack(item: i32, id: i32) -> ItemStack {
    let mut patch = ComponentPatch::new();
    patch.put(
        mc_bamboo_data::registries::data_component_type::POTION_CONTENTS,
        PatchEntry::Set(ComponentValue::PotionContents {
            potion: Some(id),
            custom_color: None,
            custom_effects: Vec::new(),
            custom_name: None,
        }),
    );
    let mut stack = ItemStack::new(item, 1);
    let (added, removed) = patch.to_opaque();
    stack.added = added;
    stack.removed = removed;
    stack
}

fn cow(world: &mut World<'_>, position: Vec3) -> EntityUid {
    let mut cow = Entity::cow(position);
    cow.with_mob(|_, mob| mob.no_ai = true);
    world.spawn_entity(cow)
}

#[test]
fn combat_section_order_decides_who_uses_up_the_cloud() {
    let at = Vec3::new(1.5, 64.0, 1.5);
    for player_first in [true, false] {
        let mut level = TestLevel::new();
        level.player_order = if player_first { 0 } else { u64::MAX };
        level
            .players
            .push(crate::entity::mob::throttle::test_player(3, at));
        let mut ticks = BlockTicks::default();
        let mut world = World::new(&mut level, &mut ticks);
        let target = cow(&mut world, at);
        let mut cloud = lingering(
            &potion_stack(items::LINGERING_POTION, potion::REGENERATION),
            None,
            None,
        );
        cloud.set_radius(0.75);
        let mut me = entity(at, cloud);
        apply(&mut me, &mut world);
        assert!(me.removed);
        let EntityKind::AreaEffectCloud(cloud) = me.kind else {
            unreachable!()
        };
        assert_eq!(cloud.victims.len(), 1);
        assert_eq!(cloud.victims[0].0, if player_first { 3 } else { target });
    }
}

/// `ThrownLingeringPotion.onHitAsPotion` 的云：半径 3、600 刻、等 10 刻、每刻缩
/// `-3 / 600`，时长倍率取滞留药水的默认 0.25。
///
/// The lingering cloud: radius 3, 600 ticks, a 10-tick wait, `-3 / 600` per tick and the
/// lingering bottle's default duration scale of 0.25.
#[test]
fn a_lingering_bottle_makes_the_vanilla_cloud() {
    let cloud = lingering(
        &potion_stack(items::LINGERING_POTION, potion::REGENERATION),
        Some(7),
        Some([3; 16]),
    );
    assert_eq!(cloud.radius, 3.0);
    assert_eq!(cloud.radius_on_use, -0.5);
    assert_eq!(cloud.duration, 600);
    assert_eq!(cloud.wait_time, 10);
    assert_eq!(cloud.radius_per_tick, -3.0_f32 / 600.0);
    assert_eq!(cloud.potion_duration_scale, 0.25);
    assert_eq!(cloud.potion, Some(potion::REGENERATION));
    assert_eq!(cloud.owner, Some(7));
    // 再生 45 秒 × 0.25 = 225 刻。
    let effects = cloud.effects();
    assert_eq!(effects.len(), 1);
    assert_eq!(effects[0].duration, 225);
}

/// 等待期里只同步等待标志；过了等待期半径按 `RadiusPerTick` 缩，每 5 刻给半径内的牛挂一次
/// 效果、半径加 `RadiusOnUse`，同一头牛在 `ReapplicationDelay` 内不再挂。
///
/// During the wait only the flag syncs; afterwards the radius shrinks per tick and every five
/// ticks a cow within the radius gets the effects and the radius takes `RadiusOnUse`; the
/// same cow is skipped within `ReapplicationDelay`.
#[test]
fn the_cloud_waits_shrinks_and_applies_its_effects() {
    let mut level = TestLevel::new();
    level.set(BlockPos::new(0, 63, 0), BlockState(blocks::STONE));
    let mut ticks = BlockTicks::default();
    let mut world = World::new(&mut level, &mut ticks);
    let target = cow(&mut world, Vec3::new(1.5, 64.0, 0.5));
    let cloud = lingering(
        &potion_stack(items::LINGERING_POTION, potion::REGENERATION),
        None,
        None,
    );
    let id = world.spawn_entity(entity(Vec3::new(0.5, 64.0, 0.5), cloud));
    for _ in 0..9 {
        world.tick_entities();
    }
    let EntityKind::AreaEffectCloud(cloud) = &world.entity(id).unwrap().kind else {
        panic!("still a cloud");
    };
    assert!(cloud.waiting);
    assert_eq!(cloud.radius, 3.0);
    let effects = |world: &World<'_>| {
        world
            .entity(target)
            .unwrap()
            .kind
            .mob()
            .unwrap()
            .effects
            .iter()
            .map(|effect| (effect.effect, effect.duration))
            .collect::<Vec<_>>()
    };
    assert!(effects(&world).is_empty());
    // 第 10 刻：等待结束，半径先缩一刻，`tickCount % 5 == 0` 挂效果（牛先 tick，所以时长是
    // 满的 225），半径再加 -0.5。
    // Tick 10: the wait ends, the radius shrinks once, `tickCount % 5 == 0` applies the
    // effect (the cow ticked first, so the duration is the full 225), then -0.5.
    world.tick_entities();
    assert_eq!(
        effects(&world),
        vec![(mc_bamboo_data::registries::mob_effect::REGENERATION, 225)]
    );
    let EntityKind::AreaEffectCloud(cloud) = &world.entity(id).unwrap().kind else {
        panic!("still a cloud");
    };
    assert!(!cloud.waiting);
    assert_eq!(cloud.victims, vec![(target, 30)]);
    assert_eq!(cloud.radius, 3.0 - 3.0 / 600.0 - 0.5);
    // 第 15 刻还在 `ReapplicationDelay` 里，不再挂、不再缩 0.5。
    // Tick 15 is still within `ReapplicationDelay`: no new application or -0.5.
    for _ in 0..5 {
        world.tick_entities();
    }
    let EntityKind::AreaEffectCloud(cloud) = &world.entity(id).unwrap().kind else {
        panic!("still a cloud");
    };
    let mut expected = 3.0 - 3.0 / 600.0 - 0.5;
    for _ in 0..5 {
        expected -= 3.0 / 600.0;
    }
    assert_eq!(cloud.radius, expected);
}

/// 云的存档往返：`Age` 回到 `tickCount`，效果、时长倍率和粒子都留着。
///
/// A cloud's save round trip keeps `Age` as `tickCount`, the effects, scale and particle.
#[test]
fn a_cloud_round_trips_through_the_save_format() {
    let mut cloud = creeper(&[EffectInstance::with_amplifier(
        mc_bamboo_data::registries::mob_effect::POISON,
        400,
        1,
    )]);
    cloud.custom_particle = Some(Tag::Compound(vec![(
        "type".to_owned(),
        Tag::String("minecraft:flame".to_owned()),
    )]));
    cloud.owner_uuid = Some([5; 16]);
    let mut me = entity(Vec3::new(1.0, 2.0, 3.0), cloud.clone());
    me.tick_count = 42;
    let tag = crate::archive::write_entity(&me.clone().split()).expect("writes");
    let row = crate::archive::read_entity(&tag, 9)
        .expect("reads")
        .expect("known id");
    let back = row.into_entity();
    assert_eq!(back.tick_count, 42);
    assert_eq!(back.dimensions, (5.0, HEIGHT));
    let EntityKind::AreaEffectCloud(back) = back.kind else {
        panic!("a cloud comes back");
    };
    assert_eq!(back.radius, 2.5);
    assert_eq!(back.duration, 300);
    assert_eq!(back.potion_duration_scale, 0.25);
    assert_eq!(back.custom_effects, cloud.custom_effects);
    assert_eq!(back.custom_particle, cloud.custom_particle);
    assert_eq!(back.owner_uuid, Some([5; 16]));
}

/// 没有自定义粒子时，同步的是药水颜色（不透明）的 `entity_effect`；空药水是基础色。
///
/// Without a custom particle the synced value is `entity_effect` in the opaque potion
/// colour; an empty potion uses the base colour.
#[test]
fn the_particle_follows_the_potion_colour() {
    let empty = AreaEffectCloud::default();
    assert_eq!(empty.particle(), CloudParticle::Effect(-13_083_194));
    let cloud = lingering(
        &potion_stack(items::LINGERING_POTION, potion::POISON),
        None,
        None,
    );
    let color = mc_bamboo_data::potions::EFFECT_COLORS
        [mc_bamboo_data::registries::mob_effect::POISON as usize];
    assert_eq!(
        cloud.particle(),
        CloudParticle::Effect(color | (0xff00_0000_u32 as i32))
    );
    assert!(MobType::Cow.entity_type() > 0);
}

fn thrown(world: &mut World<'_>, item: ItemStack, position: Vec3) -> EntityUid {
    let mut potion = Entity::thrown_splash_potion(&crate::entity::splash_potion::SplashShot {
        position,
        direction: Vec3::new(0.0, -1.0, 0.0),
        power: 1.0,
        uncertainty: 0.0,
        source_movement: None,
        owner: None,
        owner_uuid: None,
        item,
    });
    potion.delta = Vec3::new(0.0, -1.0, 0.0);
    world.spawn_entity(potion)
}

/// 滞留药水落地：药水消失，在落点留一朵云（`ThrownLingeringPotion`），发 2002 / 1053。
///
/// A lingering potion landing disappears and leaves a cloud at the landing spot, with level
/// events 2002 and 1053.
#[test]
fn a_lingering_potion_leaves_a_cloud_where_it_lands() {
    let mut level = TestLevel::new();
    level.set(BlockPos::new(0, 63, 0), BlockState(blocks::STONE));
    let mut ticks = BlockTicks::default();
    let mut world = World::new(&mut level, &mut ticks);
    let id = thrown(
        &mut world,
        potion_stack(items::LINGERING_POTION, potion::POISON),
        Vec3::new(0.5, 64.5, 0.5),
    );
    assert_eq!(
        world.entity(id).unwrap().kind.entity_type(),
        mc_bamboo_data::registries::entity_type::LINGERING_POTION
    );
    world.tick_entities();
    assert!(world.entity(id).is_none());
    let clouds: Vec<_> = world
        .entity_ids()
        .into_iter()
        .filter_map(|uid| world.entity(uid))
        .filter(|entity| matches!(entity.kind, EntityKind::AreaEffectCloud(_)))
        .collect();
    assert_eq!(clouds.len(), 1);
    assert_eq!(clouds[0].position, Vec3::new(0.5, 64.0, 0.5));
    let events: Vec<_> = world
        .drain_effects()
        .into_iter()
        .filter_map(|effect| match effect {
            crate::Effect::LevelEvent { event, .. } => Some(event),
            _ => None,
        })
        .collect();
    assert_eq!(events, vec![2002, 1053]);
}

#[test]
fn lingering_bottle_copies_base_components_to_the_saved_cloud() {
    use mc_bamboo_data::registries::data_component_type as kinds;
    use mc_bamboo_protocol::components::text::component_from_checked_tag;

    let mut level = TestLevel::new();
    level.set(BlockPos::new(0, 63, 0), BlockState(blocks::STONE));
    let mut ticks = BlockTicks::default();
    let mut world = World::new(&mut level, &mut ticks);
    let mut stack = potion_stack(items::LINGERING_POTION, potion::POISON);
    let mut patch = stack.patch();
    let name = Tag::String("Mist".into());
    let data = vec![("sample".into(), Tag::Int(12))];
    patch.put(
        kinds::CUSTOM_NAME,
        PatchEntry::Set(ComponentValue::CustomName(component_from_checked_tag(
            name.clone(),
        ))),
    );
    patch.put(
        kinds::CUSTOM_DATA,
        PatchEntry::Set(ComponentValue::CustomData(data.clone())),
    );
    (stack.added, stack.removed) = patch.to_opaque();
    thrown(&mut world, stack, Vec3::new(0.5, 64.5, 0.5));
    world.tick_entities();
    let cloud = world
        .entity_ids()
        .into_iter()
        .filter_map(|uid| world.entity(uid))
        .find(|entity| matches!(entity.kind, EntityKind::AreaEffectCloud(_)))
        .unwrap();
    let saved = crate::archive::write_entity(&cloud.split()).unwrap();
    let restored = crate::archive::read_entity(&saved, 10).unwrap().unwrap();
    let again = crate::archive::write_entity(&restored).unwrap();
    for tag in [&saved, &again] {
        assert_eq!(crate::archive::tag::field(tag, "CustomName"), Some(&name));
        assert_eq!(
            crate::archive::tag::field(tag, "data"),
            Some(&Tag::Compound(data.clone()))
        );
    }
}

/// 喷溅水瓶：末影人挨 1 点（`hurtWithCleanWater`），着火的僵尸被浇灭，美西螈补 1800 空气，
/// 落点旁边的火被浇掉。
///
/// A splash water bottle hurts an enderman by one (`hurtWithCleanWater`), puts out a burning
/// zombie, gives an axolotl 1800 air and douses the fire beside the landing spot.
#[test]
fn a_splash_water_bottle_hurts_extinguishes_rehydrates_and_douses() {
    let mut level = TestLevel::new();
    for x in -3..=3 {
        for z in -3..=3 {
            level.set(BlockPos::new(x, 63, z), BlockState(blocks::STONE));
        }
    }
    level.set(BlockPos::new(1, 64, 0), BlockState(blocks::FIRE));
    let mut ticks = BlockTicks::default();
    let mut world = World::new(&mut level, &mut ticks);
    let mut enderman = Entity::by_mob_type(MobType::Enderman, Vec3::new(-1.5, 64.0, 0.5));
    enderman.with_mob(|_, mob| mob.no_ai = true);
    let enderman = world.spawn_entity(enderman);
    let mut zombie = Entity::zombie(Vec3::new(0.5, 64.0, 2.5));
    zombie.with_mob(|_, mob| mob.no_ai = true);
    zombie.remaining_fire_ticks = 100;
    let zombie = world.spawn_entity(zombie);
    let mut axolotl = Entity::by_mob_type(MobType::Axolotl, Vec3::new(0.5, 64.0, -2.5));
    axolotl.with_mob(|_, mob| {
        mob.no_ai = true;
        mob.air_supply = 1000;
    });
    let axolotl = world.spawn_entity(axolotl);
    thrown(
        &mut world,
        potion_stack(items::SPLASH_POTION, potion::WATER),
        Vec3::new(0.5, 64.5, 0.5),
    );
    world.tick_entities();
    let health = world
        .entity(enderman)
        .map(|entity| entity.kind.mob().unwrap().health);
    assert_eq!(health, Some(39.0));
    assert!(world.entity(zombie).unwrap().remaining_fire_ticks <= 0);
    let air = world
        .entity(axolotl)
        .unwrap()
        .kind
        .mob()
        .unwrap()
        .air_supply;
    assert!(air > 2700, "rehydrated to {air}");
    assert!(world.block_state(BlockPos::new(1, 64, 0)).is_air());
}

#[test]
fn water_bottle_hurts_blazes_and_striders_once_within_four_blocks() {
    for kind in [MobType::Blaze, MobType::Strider] {
        let mut level = TestLevel::new();
        for x in 0..=4 {
            level.set(BlockPos::new(x, 63, 0), BlockState(blocks::STONE));
        }
        let mut ticks = BlockTicks::default();
        let mut world = World::new(&mut level, &mut ticks);
        let targets = [1.0, 4.0].map(|x| {
            let mut mob = Entity::by_mob_type(kind, Vec3::new(x, 64.0, 0.0));
            mob.with_mob(|_, mob| mob.no_ai = true);
            world.spawn_entity(mob)
        });
        thrown(
            &mut world,
            potion_stack(items::SPLASH_POTION, potion::WATER),
            Vec3::new(0.0, 64.5, 0.0),
        );
        world.tick_entities();
        for (uid, expected) in targets.into_iter().zip([19.0, 20.0]) {
            assert_eq!(
                world.entity(uid).unwrap().kind.mob().unwrap().health,
                expected,
                "{kind:?}"
            );
        }
    }
}

#[test]
fn landing_veto_suppresses_potion_payloads_but_keeps_the_break() {
    use crate::entity::hooks::{LINGERING, SPLASH, testing};
    for (item, bit, label) in [
        (items::SPLASH_POTION, SPLASH, "splash"),
        (items::LINGERING_POTION, LINGERING, "lingering"),
    ] {
        let mut level = TestLevel::new();
        level.set(BlockPos::new(0, 63, 0), BlockState(blocks::STONE));
        let sink = testing::listen(&mut level, bit, true);
        let mut ticks = BlockTicks::default();
        let mut world = World::new(&mut level, &mut ticks);
        let target = cow(&mut world, Vec3::new(1.5, 64., 0.5));
        thrown(
            &mut world,
            potion_stack(item, potion::POISON),
            Vec3::new(0.5, 64.5, 0.5),
        );
        world.tick_entities();
        assert_eq!(testing::seen(&sink), [label]);
        assert_eq!(world.entity_ids(), [target]);
        assert!(
            world
                .entity(target)
                .unwrap()
                .kind
                .mob()
                .unwrap()
                .effects
                .iter()
                .next()
                .is_none()
        );
        assert!(
            world
                .drain_effects()
                .iter()
                .any(|e| matches!(e, crate::Effect::LevelEvent { event: 2002, .. }))
        );
    }
}

#[test]
fn landing_veto_leaves_cloud_delay_and_radius_available() {
    use crate::entity::hooks::{CLOUD, testing};
    let mut level = TestLevel::new();
    level.set(BlockPos::new(0, 63, 0), BlockState(blocks::STONE));
    let sink = testing::listen(&mut level, CLOUD, true);
    let mut ticks = BlockTicks::default();
    let mut world = World::new(&mut level, &mut ticks);
    cow(&mut world, Vec3::new(1.5, 64., 0.5));
    let cloud = lingering(
        &potion_stack(items::LINGERING_POTION, potion::REGENERATION),
        None,
        None,
    );
    let id = world.spawn_entity(entity(Vec3::new(0.5, 64., 0.5), cloud));
    for _ in 0..10 {
        world.tick_entities();
    }
    let EntityKind::AreaEffectCloud(cloud) = &world.entity(id).unwrap().kind else {
        panic!()
    };
    assert_eq!(cloud.radius, 3. - 3. / 600.);
    assert!(cloud.victims.is_empty());
    assert_eq!(testing::seen(&sink), ["cloud"]);
    for _ in 0..5 {
        world.tick_entities();
    }
    assert_eq!(testing::seen(&sink), ["cloud", "cloud"]);
}
