//! 生物自己发出去的粒子：喂幼崽、金蒲公英、僵尸踩海龟蛋。
//!
//! The particles mobs send themselves: feeding a baby, golden dandelions and zombies trampling
//! turtle eggs.

use mc_bamboo_core::{BlockPos, Vec3};
use mc_bamboo_data::{blocks, items, registries::particle_type};

use super::{Mob, MobEvent, MobType};
use crate::{
    BlockTicks, World,
    entity::{Entity, EntityUid, ctx::PreciseCtx},
    state::BlockState,
    testing::TestLevel,
};

/// 一颗粒子的种类、物品、位置、偏移、速度和数量。
/// One particle packet: kind, item, position, offset, speed and count.
type Sent = (i32, Option<i32>, Vec3, Vec3, f32, i32);

/// 宽和高。 / Width and height.
type Size = (f32, f32);

fn particles(events: &[MobEvent]) -> Vec<Sent> {
    events
        .iter()
        .filter_map(|event| match event {
            MobEvent::Particles {
                particle,
                item,
                position,
                offset,
                speed,
                count,
            } => Some((*particle, *item, *position, *offset, *speed, *count)),
            _ => None,
        })
        .collect()
}

/// 站在石头上的一只幼崽，`setup` 改完状态后跑 `ticks` 刻，返回每刻发的粒子和那一刻的位置。
///
/// One baby standing on stone: `setup` changes it, then `ticks` ticks run. Returns the particles
/// of each tick with the position at that time.
fn baby_particles(
    kind: MobType,
    ticks: usize,
    setup: impl Fn(&mut Mob),
) -> (Vec<(Vec<Sent>, Vec3)>, Size) {
    let mut level = TestLevel::new();
    for x in -8..=8 {
        for z in -8..=8 {
            level.set(BlockPos::new(x, 63, z), BlockState(blocks::STONE));
        }
    }
    let mut schedule = BlockTicks::new();
    let mut world = World::new(&mut level, &mut schedule);
    let mut baby = Entity::by_mob_type(kind, Vec3::new(0.5, 64.0, 0.5));
    baby.with_mob(|_, mob| {
        mob.no_ai = true;
        mob.age = -24000;
        setup(mob);
    });
    let uid: EntityUid = world.spawn_entity(baby);
    let mut sent = Vec::new();
    for _ in 0..ticks {
        world.tick_entities();
        let position = world.entity(uid).expect("baby").position;
        let events: Vec<MobEvent> = world
            .level_mut()
            .entities_table_mut()
            .take_mob_events()
            .into_iter()
            .flat_map(|(_, events)| events)
            .collect();
        sent.push((particles(&events), position));
    }
    let size = world.entity(uid).expect("baby").dimensions;
    (sent, (size.0, size.1))
}

/// `AgeableMob.aiStep`：喂过的幼崽每 4 刻冒一颗绿色星星，落在自己身上往上半格的范围里。
///
/// `AgeableMob.aiStep`: a fed baby shows one green star every 4 ticks, half a block above
/// somewhere on its body.
#[test]
fn a_fed_baby_shows_green_stars() {
    let (sent, (width, height)) = baby_particles(MobType::Cow, 42, |mob| mob.forced_age_timer = 40);
    let mut stars = 0;
    for (tick, (sent, at)) in sent.into_iter().enumerate() {
        assert_eq!(
            sent.len(),
            usize::from(tick < 40 && tick % 4 == 0),
            "{tick}"
        );
        for (particle, item, position, offset, speed, count) in sent {
            assert_eq!(particle, particle_type::HAPPY_VILLAGER);
            assert_eq!(
                (item, offset, speed, count),
                (None, Vec3::default(), 0.0, 1)
            );
            assert!((position.x - at.x).abs() <= f64::from(width));
            assert!((position.z - at.z).abs() <= f64::from(width));
            let up = position.y - at.y;
            assert!((0.5..=f64::from(height) + 0.5).contains(&up), "{up}");
            stars += 1;
        }
    }
    assert_eq!(stars, 10);
}

/// `AgeableMob.makeAgeLockedParticle`：金蒲公英锁住和解开各是一种粒子，40 刻里每 2 刻一颗，
/// 在头顶附近；锁住的那种再高 0.2。蝌蚪也一样。
///
/// `AgeableMob.makeAgeLockedParticle`: locking and unlocking use different particles, one every
/// 2 ticks for 40 ticks around the head, 0.2 higher when locking. Tadpoles do the same.
#[test]
fn a_golden_dandelion_shows_its_particles() {
    for kind in [MobType::Cow, MobType::Tadpole] {
        for (locked, wanted, lift) in [
            (true, particle_type::PAUSE_MOB_GROWTH, f64::from(0.2_f32)),
            (false, particle_type::RESET_MOB_GROWTH, 0.0),
        ] {
            let (sent, (_, height)) = baby_particles(kind, 42, |mob| {
                mob.age_locked = locked;
                mob.age_lock_particle_timer = 40;
            });
            for (tick, (sent, at)) in sent.into_iter().enumerate() {
                assert_eq!(
                    sent.len(),
                    usize::from(tick < 40 && tick % 2 == 0),
                    "{tick}"
                );
                for (particle, _, position, ..) in sent {
                    assert_eq!(particle, wanted);
                    let up = position.y - at.y - f64::from(height) - lift;
                    assert!(up.abs() <= 0.2 * f64::from(height) + 1e-6, "{kind:?} {up}");
                }
            }
        }
    }
}

/// `RemoveBlockGoal.tick`：僵尸踩在蛋上时每刻撒 3 片蛋的物品碎屑，踩掉那一刻冒 20 团烟。
///
/// `RemoveBlockGoal.tick`: 3 egg item crumbs a tick while a zombie tramples the egg, and 20
/// puffs of smoke when it is gone.
#[test]
fn trampling_a_turtle_egg_scatters_shells() {
    use super::goals::{Goal, tick_goal};
    let egg = BlockPos::new(0, 63, 0);
    let mut level = TestLevel::new();
    level.set(egg, BlockState(blocks::TURTLE_EGG));
    let mut schedule = BlockTicks::new();
    let mut world = World::new(&mut level, &mut schedule);
    let mut zombie = Entity::by_mob_type(MobType::Zombie, Vec3::new(0.5, 64.0, 0.5));
    let mut goal = Goal::TurtleEgg { speed: 1.0 };
    let mut run = |since: i32| {
        zombie
            .with_mob(|me, mob| {
                mob.events.clear();
                mob.turtle_egg_pos = Some(egg);
                mob.turtle_egg_ticks_since_reached = since;
                let mut ctx = PreciseCtx::new(&mut world, me.id);
                tick_goal(&mut goal, me, mob, &mut ctx);
                particles(&mob.events)
            })
            .expect("zombie row")
    };
    assert!(run(0).is_empty());
    let shells = run(7);
    let [(particle, item, position, offset, speed, count)] = shells[..] else {
        panic!("{shells:?}");
    };
    assert_eq!((particle, item), (particle_type::ITEM, Some(items::EGG)));
    assert_eq!(position, Vec3::new(0.5, 63.7, 0.5));
    assert!(
        [offset.x, offset.y, offset.z]
            .iter()
            .all(|o| o.abs() <= 0.04)
    );
    assert_eq!((speed, count), (0.15, 3));
    let last = run(61);
    assert_eq!(last[0].0, particle_type::ITEM);
    assert_eq!(last.len(), 21);
    for (particle, item, position, _, speed, count) in &last[1..] {
        assert_eq!((*particle, *item), (particle_type::POOF, None));
        assert_eq!(*position, Vec3::new(0.5, 63.0, 0.5));
        assert_eq!((*speed, *count), (0.15, 1));
    }
}
