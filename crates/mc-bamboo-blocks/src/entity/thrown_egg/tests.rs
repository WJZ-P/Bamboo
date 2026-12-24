use mc_bamboo_core::BlockPos;
use mc_bamboo_data::{blocks, items};

use super::*;
use crate::BlockState;
use crate::entity::JavaRandom;

fn shot(position: Vec3) -> EggShot {
    EggShot {
        position,
        direction: Vec3::new(1.0, 0.0, 0.0),
        power: 1.5,
        uncertainty: 0.0,
        source_movement: None,
        owner: None,
        owner_uuid: None,
        item: ItemStack::new(items::EGG, 16),
        projectile: ThrowableKind::Egg,
    }
}

/// 一枚带玩家主人的末影珍珠。
fn pearl_shot(position: Vec3, owner: u32) -> EggShot {
    EggShot {
        position,
        direction: Vec3::new(0.0, -1.0, 0.0),
        power: 1.0,
        uncertainty: 0.0,
        source_movement: None,
        owner: Some(owner as i32),
        owner_uuid: Some([1; 16]),
        item: ItemStack::new(items::ENDER_PEARL, 1),
        projectile: ThrowableKind::EnderPearl,
    }
}

fn player(uid: u32, position: Vec3, yaw: f32) -> crate::entity::ctx::PlayerView {
    crate::entity::ctx::PlayerView {
        main_arm_right: true,
        fall_flying: false,
        shoulder_left: None,
        shoulder_right: None,
        uid: uid as i32,
        uuid: Some([1; 16]),
        position,
        delta: Vec3::default(),
        width: 0.6,
        height: 1.8,
        eye_height: 1.62,
        health: 20.0,
        look_direction: Vec3::default(),
        gaze_disguise: false,
        piglin_safe_armor: false,
        alive: true,
        spectator: false,
        game_mode: 0,
        mining_fatigue: None,
        creative: false,
        flying: false,
        explosion_knockback_resistance: 0.0,
        sneaking: false,
        sprinting: false,
        swimming: false,
        invisible: false,
        armor_cover: 0.0,
        main_hand: 0,
        off_hand: 0,
        team: None,
        combat: Default::default(),
        effects: Default::default(),
        yaw,
        pitch: 12.5,
    }
}

/// 命中时按珍珠自己的随机源取完 32 组传送门粒子的数之后，`nextFloat() < 0.05` 的种子。
fn mite_seed() -> i64 {
    (0..)
        .find(|&seed| {
            let mut random = JavaRandom::new(seed);
            for _ in 0..32 {
                let _ = random.next_double();
                let _ = random.next_gaussian();
                let _ = random.next_gaussian();
            }
            random.next_float() < 0.05
        })
        .unwrap()
}

/// 同样取完 96 个数之后 `nextFloat() >= 0.05` 的种子。
fn no_mite_seed() -> i64 {
    (0..)
        .find(|&seed| {
            let mut random = JavaRandom::new(seed);
            for _ in 0..32 {
                let _ = random.next_double();
                let _ = random.next_gaussian();
                let _ = random.next_gaussian();
            }
            random.next_float() >= 0.05
        })
        .unwrap()
}

/// 珍珠落地：落点是命中前的 `oldPosition()`，不是方块命中的 `location`；再传主人、扣 5 点、
/// 发传送声。
#[test]
fn a_pearl_lands_at_old_position_and_teleports_its_owner() {
    use crate::level::Effect;

    let mut level = crate::testing::TestLevel::new();
    level.set(BlockPos::new(0, 63, 0), BlockState(blocks::STONE));
    let owner = player(7, Vec3::new(3.5, 64.0, 0.5), 30.0);
    level.players.push(owner);
    let mut ticks = crate::BlockTicks::default();
    let mut world = World::new(&mut level, &mut ticks);
    let mut pearl = Entity::thrown_egg(&pearl_shot(Vec3::new(0.5, 65.0, 0.5), owner.uid as u32));
    pearl.delta = Vec3::new(0.0, -2.0, 0.0);
    let id = world.spawn_entity(pearl);
    world.with_entity_mut(id, &mut |pearl| {
        pearl.random = JavaRandom::new(no_mite_seed())
    });
    world.tick_entities();
    assert!(world.entity(id).is_none(), "命中后消失");
    let effects = world.drain_effects();
    let teleport = effects
        .iter()
        .find_map(|effect| match effect {
            Effect::EnderPearlTeleport { target, position } => Some((*target, *position)),
            _ => None,
        })
        .expect("传送效果");
    assert_eq!(teleport.0, owner.uid);
    // 命中点是 64.0，落点用的是命中前的 65.0。
    assert_eq!(teleport.1, Vec3::new(0.5, 65.0, 0.5));
    let hurt = effects
        .iter()
        .find_map(|effect| match effect {
            Effect::HurtPlayer {
                target,
                source,
                amount,
            } => Some((*target, *source, *amount)),
            _ => None,
        })
        .expect("5 点伤害");
    assert_eq!(hurt.0, owner.uid);
    assert_eq!(hurt.1.kind, DamageKind::EnderPearl);
    assert_eq!(hurt.2, 5.0);
    assert!(
        effects.iter().any(|effect| matches!(
            effect,
            Effect::Sound { sound, .. }
                if *sound == i32::from(mc_bamboo_data::sounds::sound_event(
                    "minecraft:entity.player.teleport"
                ))
        )),
        "传送声"
    );
    assert!(
        !world
            .entity_ids()
            .into_iter()
            .any(|uid| world.entity(uid).is_some_and(|entity| entity
                .kind
                .mob()
                .is_some_and(|mob| mob.mob_type == MobType::Endermite))),
        "这个种子不刷末影螨"
    );
}

/// 主人睡觉时不传送、不扣血、不放传送声，珍珠照样消失。
#[test]
fn a_sleeping_owner_is_not_teleported() {
    use crate::level::Effect;

    let mut level = crate::testing::TestLevel::new();
    level.set(BlockPos::new(0, 63, 0), BlockState(blocks::STONE));
    let owner = player(7, Vec3::new(3.5, 64.0, 0.5), 30.0);
    level.players.push(owner);
    level.sleeping.push(owner.uid);
    let mut ticks = crate::BlockTicks::default();
    let mut world = World::new(&mut level, &mut ticks);
    let mut pearl = Entity::thrown_egg(&pearl_shot(Vec3::new(0.5, 65.0, 0.5), owner.uid as u32));
    pearl.delta = Vec3::new(0.0, -2.0, 0.0);
    let id = world.spawn_entity(pearl);
    world.with_entity_mut(id, &mut |pearl| {
        pearl.random = JavaRandom::new(no_mite_seed())
    });
    world.tick_entities();
    assert!(world.entity(id).is_none());
    let effects = world.drain_effects();
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, Effect::EnderPearlTeleport { .. }))
    );
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, Effect::HurtPlayer { .. }))
    );
}

/// `nextFloat() < 0.05` 且刷怪规则开着时，在主人脚下刷一只末影螨，朝向照主人。
#[test]
fn a_pearl_roll_spawns_an_endermite_at_the_owner() {
    let mut level = crate::testing::TestLevel::new();
    level.set(BlockPos::new(0, 63, 0), BlockState(blocks::STONE));
    let owner = player(7, Vec3::new(3.5, 64.0, -2.5), 30.0);
    level.players.push(owner);
    let mut ticks = crate::BlockTicks::default();
    let mut world = World::new(&mut level, &mut ticks);
    let mut pearl = Entity::thrown_egg(&pearl_shot(Vec3::new(0.5, 65.0, 0.5), owner.uid as u32));
    pearl.delta = Vec3::new(0.0, -2.0, 0.0);
    let id = world.spawn_entity(pearl);
    world.with_entity_mut(id, &mut |pearl| pearl.random = JavaRandom::new(mite_seed()));
    world.tick_entities();
    let mites: Vec<_> = world
        .entity_ids()
        .into_iter()
        .filter_map(|uid| world.entity(uid))
        .filter(|entity| {
            entity
                .kind
                .mob()
                .is_some_and(|mob| mob.mob_type == MobType::Endermite)
        })
        .collect();
    assert_eq!(mites.len(), 1);
    let mite = &mites[0];
    assert_eq!(mite.position, owner.position);
    assert_eq!(mite.y_rot, owner.yaw);
    assert_eq!(mite.kind.mob().unwrap().x_rot, owner.pitch);
}

/// `spawnMobs` 关掉时这颗种子不刷末影螨。
#[test]
fn a_pearl_roll_respects_the_spawn_mobs_rule() {
    let mut level = crate::testing::TestLevel::new();
    level.set(BlockPos::new(0, 63, 0), BlockState(blocks::STONE));
    level.rules.spawn_mobs = false;
    let owner = player(7, Vec3::new(3.5, 64.0, 0.5), 0.0);
    level.players.push(owner);
    let mut ticks = crate::BlockTicks::default();
    let mut world = World::new(&mut level, &mut ticks);
    let mut pearl = Entity::thrown_egg(&pearl_shot(Vec3::new(0.5, 65.0, 0.5), owner.uid as u32));
    pearl.delta = Vec3::new(0.0, -2.0, 0.0);
    let id = world.spawn_entity(pearl);
    world.with_entity_mut(id, &mut |pearl| pearl.random = JavaRandom::new(mite_seed()));
    world.tick_entities();
    assert!(
        !world
            .entity_ids()
            .into_iter()
            .any(|uid| world.entity(uid).is_some_and(|entity| entity
                .kind
                .mob()
                .is_some_and(|mob| mob.mob_type == MobType::Endermite))),
        "关掉刷怪规则后不刷末影螨"
    );
}

/// 第一个让 `nextInt(8) == 0`、但 `nextInt(32) != 0` 的种子：孵一只。
///
/// The first seed whose `nextInt(8)` is 0 and `nextInt(32)` is not: one chick.
fn hatching_seed() -> i64 {
    (0..)
        .find(|&seed| {
            let mut random = JavaRandom::new(seed);
            random.next_int_bounded(8) == 0 && random.next_int_bounded(32) != 0
        })
        .unwrap()
}

#[test]
fn the_egg_keeps_a_single_item_and_the_throw_sets_its_angles() {
    let mut egg = Entity::thrown_egg(&shot(Vec3::new(0.5, 100.0, 0.5)));
    egg.shoot_egg(&shot(Vec3::new(0.5, 100.0, 0.5)));
    let EntityKind::Egg(data) = &egg.kind else {
        unreachable!()
    };
    assert_eq!(data.item.count, 1);
    assert_eq!(egg.delta, Vec3::new(1.5, 0.0, 0.0));
    // 乘折叠常量 `57.295776F`，正东是 89.99999 而不是 90（mob-oracle 对过）。
    // Multiplying by the folded `57.295776F` gives 89.99999 due east, not 90.
    assert_eq!(egg.y_rot, 89.99999);
    assert_eq!(data.x_rot, 0.0);
}

#[test]
fn gravity_comes_before_drag_and_the_egg_moves_by_the_new_velocity() {
    let mut level = crate::testing::TestLevel::new();
    let mut ticks = crate::BlockTicks::default();
    let mut world = World::new(&mut level, &mut ticks);
    let mut egg = Entity::thrown_egg(&shot(Vec3::new(0.5, 100.0, 0.5)));
    egg.delta = Vec3::new(1.0, 0.0, 0.0);
    let id = world.spawn_entity(egg);
    world.tick_entities();
    let egg = world.entity(id).unwrap();
    let drag = f64::from(0.99_f32);
    let delta = Vec3::new(1.0 * drag, -0.03 * drag, 0.0);
    assert_eq!(egg.delta, delta);
    assert_eq!(egg.position, Vec3::new(0.5, 100.0, 0.5).add(delta));
}

#[test]
fn an_egg_hitting_the_floor_breaks_and_hatches_one_baby_on_top() {
    let mut level = crate::testing::TestLevel::new();
    level.set(BlockPos::new(0, 63, 0), BlockState(blocks::STONE));
    let mut ticks = crate::BlockTicks::default();
    let mut world = World::new(&mut level, &mut ticks);
    let mut egg = Entity::thrown_egg(&shot(Vec3::new(0.5, 64.5, 0.5)));
    egg.delta = Vec3::new(0.0, -1.0, 0.0);
    let id = world.spawn_entity(egg);
    let seed = hatching_seed();
    world.with_entity_mut(id, &mut |egg| egg.random = JavaRandom::new(seed));
    world.tick_entities();
    assert!(world.entity(id).is_none());
    let chicks: Vec<_> = world
        .entity_ids()
        .into_iter()
        .filter_map(|uid| world.entity(uid))
        .filter(|entity| entity.kind.mob().is_some())
        .collect();
    assert_eq!(chicks.len(), 1);
    let chick = &chicks[0];
    let mob = chick.kind.mob().unwrap();
    assert_eq!(mob.mob_type, MobType::Chicken);
    assert_eq!(mob.age, -24000);
    assert_eq!(
        super::super::mob::farm_variant::coat_name(MobType::Chicken, mob.variant),
        "minecraft:temperate"
    );
    assert!(
        (chick.position.y - 64.0).abs() < 1.0e-5,
        "{:?}",
        chick.position
    );
    assert!(chick.position.y >= 64.0 - 1.0e-7);
}

#[test]
fn burning_egg_extinguishes_when_crossing_water_into_dry_air() {
    let mut level = crate::testing::TestLevel::new();
    level.set(BlockPos::new(2, 65, 0), BlockState(blocks::WATER));
    let mut ticks = crate::BlockTicks::default();
    let mut world = World::new(&mut level, &mut ticks);
    let mut egg = Entity::thrown_egg(&shot(Vec3::new(0.5, 65.25, 0.5)));
    egg.delta = Vec3::new(5.0, 0.0, 0.0);
    egg.remaining_fire_ticks = 200;
    let id = world.spawn_entity(egg);
    let mut expected = world.entity(id).unwrap().random;
    expected.next_float();
    expected.next_float();
    world.tick_entities();
    let egg = world.entity(id).unwrap();
    assert!(egg.position.x > 5.0 && !egg.in_water);
    assert_eq!(egg.remaining_fire_ticks, 0);
    assert_eq!(egg.random.state(), expected.state());
}

/// 雪球打中标靶走 `BlockState.onProjectileHit`：正中面心出 15 级信号、排 8 刻的复位；之后
/// 发一条 `PROJECTILE_LAND`（这里没有监听者，只看信号）。
///
/// A snowball hitting a target goes through `BlockState.onProjectileHit`: a dead-centre
/// hit gives a signal of 15 and schedules the reset 8 ticks later.
#[test]
fn a_snowball_hitting_a_target_powers_it() {
    let target = BlockPos::new(0, 63, 0);
    let mut level = crate::testing::TestLevel::new();
    level.set(target, BlockState(blocks::TARGET));
    let mut ticks = crate::BlockTicks::default();
    let mut world = World::new(&mut level, &mut ticks);
    let mut snowball = Entity::thrown_egg(&EggShot {
        item: ItemStack::new(items::SNOWBALL, 16),
        projectile: ThrowableKind::Snowball,
        ..shot(Vec3::new(0.5, 64.5, 0.5))
    });
    snowball.delta = Vec3::new(0.0, -1.0, 0.0);
    let id = world.spawn_entity(snowball);
    world.tick_entities();
    assert!(
        world.entity(id).is_none(),
        "the snowball breaks on the target"
    );
    assert_eq!(world.block_state(target).get(crate::state::POWER), 15);
    assert!(world.has_scheduled_tick(target, BlockState(blocks::TARGET).block()));
}

/// 附魔之瓶：重力 0.07；打到地面撒出 `3 + nextInt(5) + nextInt(5)` 点经验（瓶子自己的随机源），
/// 球从命中点沿方块面法线推开 0.25，发 2002（-13083194）和 1053，不发事件 3。
///
/// A bottle o' enchanting: gravity 0.07; hitting the floor scatters `3 + nextInt(5) +
/// nextInt(5)` experience from the bottle's own random, the orbs pushed 0.25 along the face
/// normal, with level events 2002 (-13083194) and 1053 and no entity event 3.
#[test]
fn an_experience_bottle_scatters_orbs_from_its_own_random() {
    let mut level = crate::testing::TestLevel::new();
    level.set(BlockPos::new(0, 63, 0), BlockState(blocks::STONE));
    let mut ticks = crate::BlockTicks::default();
    let mut world = World::new(&mut level, &mut ticks);
    let mut bottle = Entity::thrown_egg(&EggShot {
        item: ItemStack::new(items::EXPERIENCE_BOTTLE, 1),
        projectile: ThrowableKind::ExperienceBottle,
        ..shot(Vec3::new(0.5, 64.5, 0.5))
    });
    bottle.delta = Vec3::new(0.0, -1.0, 0.0);
    let id = world.spawn_entity(bottle);
    let mut random = world.entity(id).unwrap().random;
    let amount = 3 + random.next_int_bounded(5) + random.next_int_bounded(5);
    world.tick_entities();
    assert!(world.entity(id).is_none());
    let orbs: Vec<_> = world
        .entity_ids()
        .into_iter()
        .filter_map(|uid| world.entity(uid))
        .filter_map(|entity| match &entity.kind {
            EntityKind::ExperienceOrb(orb) => Some((entity.position, orb.value * orb.count)),
            _ => None,
        })
        .collect();
    assert_eq!(orbs.iter().map(|(_, value)| value).sum::<i32>(), amount);
    for (position, _) in &orbs {
        assert_eq!(position.y, 64.25);
    }
    let events: Vec<_> = world
        .drain_effects()
        .into_iter()
        .filter_map(|effect| match effect {
            crate::Effect::LevelEvent { event, data, .. } => Some((event, data)),
            _ => None,
        })
        .collect();
    assert_eq!(events, vec![(2002, -13_083_194), (1053, 0)]);
    assert_eq!(ThrowableKind::ExperienceBottle.gravity(), 0.07);
}

/// `ExperienceOrb.tryMergeToExisting`：1×1×1 盒子里 ID 余数对得上、同值的旧球吃下新的一颗，
/// `count + 1`、`age` 归零，不生成新球。
///
/// `ExperienceOrb.tryMergeToExisting`: an old orb of the same value in the 1×1×1 box whose
/// id matches modulo 40 takes the new one (`count + 1`, `age` reset), and no orb spawns.
#[test]
fn awarding_merges_into_a_matching_orb() {
    let mut level = crate::testing::TestLevel::new();
    let mut ticks = crate::BlockTicks::default();
    let mut world = World::new(&mut level, &mut ticks);
    let at = Vec3::new(0.5, 70.0, 0.5);
    let old = world.spawn_entity(Entity::experience_orb(at, 3));
    world.with_entity_mut(old, &mut |entity| {
        entity.position = at;
        if let EntityKind::ExperienceOrb(orb) = &mut entity.kind {
            orb.age = 99;
        }
    });
    // 让下一次 `nextInt(40)` 恰好对上旧球的 ID。
    // Pick a level seed whose next `nextInt(40)` matches the old orb's id.
    let seed = (0..)
        .find(|&seed| {
            world.set_level_random_seed(seed);
            (old - world.random().next_int(40)) % 40 == 0
        })
        .unwrap();
    world.set_level_random_seed(seed);
    let before = world.entity_ids().len();
    crate::entity::award(&mut world, at, 3);
    assert_eq!(world.entity_ids().len(), before);
    let EntityKind::ExperienceOrb(orb) = &world.entity(old).unwrap().kind else {
        panic!("an orb");
    };
    assert_eq!((orb.count, orb.age), (2, 0));
}

#[test]
fn thrown_items_hit_a_cushion_and_respect_the_throwers_game_mode() {
    use crate::{BlockTicks, testing::TestLevel};
    for (kind, mode, breaks, drops) in [
        (ThrowableKind::Egg, 0, true, true),
        (ThrowableKind::Snowball, 0, true, true),
        (ThrowableKind::Snowball, 2, false, false),
        (ThrowableKind::Egg, 1, true, false),
        (ThrowableKind::ExperienceBottle, 0, false, false),
    ] {
        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::default();
        let mut thrower = player(1, Vec3::new(-3.0, 64.0, 0.5), 0.0);
        thrower.game_mode = mode;
        thrower.creative = mode == 1;
        level.players.push(thrower);
        let mut world = World::new(&mut level, &mut ticks);
        let seat = world.spawn_entity(Entity::cushion(Vec3::new(1.5, 64.0, 0.5), 14));
        let mut projectile = shot(Vec3::new(0.0, 64.18, 0.5));
        projectile.owner = Some(1);
        projectile.projectile = kind;
        projectile.item = ItemStack::new(kind.default_item(), 1);
        let thrown = world.spawn_egg_shot(&projectile);
        world.tick_entities();
        assert!(world.entity(thrown).is_none_or(|e| e.removed));
        assert_eq!(world.entity(seat).is_none_or(|e| e.removed), breaks);
        assert_eq!(
            world.live_entities().iter().any(|e| e
                .ground()
                .is_some_and(|i| i.stack.item == items::RED_CUSHION)),
            drops
        );
    }
}

/// `Cushion.hurtServer`：`DamageSource.getEntity()` 是玩家时，不能建造的、或者那一格在他的出生点
/// 保护范围里的都打不掉，箭、三叉戟、潜影弹和扔的东西一样。没有主人的照样打掉。
///
/// `Cushion.hurtServer`: with a player as `DamageSource.getEntity()`, one who may not build or
/// for whom the cell is spawn protected cannot break it, whether by arrow, trident, shulker
/// bullet or thrown item. Without an owner it still breaks.
#[test]
fn projectiles_break_a_cushion_only_for_players_who_may_build_there() {
    use crate::{
        BlockTicks,
        entity::{
            arrow::{ArrowShot, Pickup, TridentShot},
            shulker_bullet::{self, BulletHit, BulletShot},
        },
        testing::TestLevel,
    };
    let start = Vec3::new(0.0, 64.18, 0.5);
    let direction = Vec3::new(1.0, 0.0, 0.0);
    for kind in ["arrow", "trident", "bullet", "snowball"] {
        for (owner, mode, protected, breaks) in [
            (Some(1), 0, false, true),
            (Some(1), 1, false, true),
            (Some(1), 2, false, false),
            (Some(1), 0, true, false),
            (Some(1), 1, true, false),
            (None, 2, true, true),
        ] {
            if kind == "bullet" && owner.is_none() {
                continue;
            }
            let what = format!("{kind} {owner:?} mode {mode} protected {protected}");
            let mut level = TestLevel::new();
            let mut ticks = BlockTicks::default();
            let mut thrower = player(1, Vec3::new(-3.0, 64.0, 0.5), 0.0);
            thrower.game_mode = mode;
            thrower.creative = mode == 1;
            level.players.push(thrower);
            if protected {
                level.spawn_protected.insert(BlockPos::new(1, 64, 0));
            }
            let mut world = World::new(&mut level, &mut ticks);
            let seat = world.spawn_entity(Entity::cushion(Vec3::new(1.5, 64.0, 0.5), 14));
            let owner_uuid = owner.map(|_| [1; 16]);
            match kind {
                "arrow" => {
                    world.spawn_arrow_shot(ArrowShot {
                        position: start,
                        direction,
                        power: 2.0,
                        uncertainty: 0.0,
                        source_movement: None,
                        owner,
                        owner_uuid,
                        ammo: ItemStack::new(items::ARROW, 1),
                        weapon: None,
                        critical: false,
                        pickup: Pickup::Allowed,
                    });
                }
                "trident" => {
                    world.spawn_trident_shot(TridentShot {
                        position: start,
                        direction,
                        power: 2.0,
                        uncertainty: 0.0,
                        source_movement: None,
                        owner,
                        owner_uuid,
                        item: ItemStack::new(items::TRIDENT, 1),
                        pickup: Pickup::Allowed,
                    });
                }
                "bullet" => {
                    let uid = shulker_bullet::spawn(
                        &mut world,
                        &BulletShot {
                            owner: 1,
                            owner_uuid: [1; 16],
                            owner_box: crate::shape::Aabb::new(0.0, 66.0, 0.0, 1.0, 67.0, 1.0),
                            target: seat,
                            axis: mc_bamboo_core::Axis::Y,
                        },
                    );
                    let bullet = world.entity(uid).unwrap().clone();
                    shulker_bullet::hit(
                        &bullet,
                        &mut world,
                        BulletHit {
                            location: Vec3::new(1.5, 64.1, 0.5),
                            target: Some((seat, false)),
                            block: None,
                        },
                    );
                }
                _ => {
                    let mut ball = shot(start);
                    ball.owner = owner;
                    ball.owner_uuid = owner_uuid;
                    ball.projectile = ThrowableKind::Snowball;
                    world.spawn_egg_shot(&ball);
                }
            }
            if kind != "bullet" {
                world.tick_entities();
            }
            assert_eq!(
                world.entity(seat).is_none_or(|seat| seat.removed),
                breaks,
                "{what}"
            );
        }
    }
}

/// `ArmorStand.hurtServer` 也看 `mayBuild`：冒险模式玩家射的箭打不碎盔甲架。
///
/// `ArmorStand.hurtServer` checks `mayBuild` too: an adventure player's arrow leaves an armour
/// stand alone.
#[test]
fn an_adventure_players_arrow_leaves_an_armor_stand_alone() {
    use crate::{
        BlockTicks,
        entity::{
            arrow::{ArrowShot, Pickup},
            mob::MobType,
        },
        testing::TestLevel,
    };
    for (mode, breaks) in [(0, true), (2, false)] {
        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::default();
        let mut shooter = player(1, Vec3::new(-3.0, 64.0, 0.5), 0.0);
        shooter.game_mode = mode;
        level.players.push(shooter);
        let mut world = World::new(&mut level, &mut ticks);
        let stand = world.spawn_entity(Entity::by_mob_type(
            MobType::ArmorStand,
            Vec3::new(1.5, 64.0, 0.5),
        ));
        world.spawn_arrow_shot(ArrowShot {
            position: Vec3::new(0.0, 65.0, 0.5),
            direction: Vec3::new(1.0, 0.0, 0.0),
            power: 2.0,
            uncertainty: 0.0,
            source_movement: None,
            owner: Some(1),
            owner_uuid: Some([1; 16]),
            ammo: ItemStack::new(items::ARROW, 1),
            weapon: None,
            critical: false,
            pickup: Pickup::Allowed,
        });
        for _ in 0..3 {
            world.tick_entities();
        }
        let broken = world.entity(stand).is_none_or(|stand| {
            stand.removed || stand.kind.mob().is_some_and(|mob| mob.health <= 0.0)
        });
        assert_eq!(broken, breaks, "mode {mode}");
    }
}
