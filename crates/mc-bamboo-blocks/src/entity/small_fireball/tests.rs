//! 小火球的单元测试。
//!
//! Unit tests for the small fireball.

use mc_bamboo_core::BlockPos;
use mc_bamboo_data::blocks;

use super::*;
use crate::{BlockState, BlockTicks, testing::TestLevel};

fn shot(position: Vec3, direction: Vec3) -> FireballShot {
    FireballShot {
        position,
        direction,
        shoot: None,
        owner: None,
        owner_uuid: None,
        item: ItemStack::new(items::FIRE_CHARGE, 5),
        rotation: None,
    }
}

/// 构造时按归一化方向乘 0.1 定初速；每刻 `applyInertia` 先加 0.1 再乘 0.95；飞行中一直
/// 烧着（`igniteForSeconds(1)`）。
///
/// The constructor velocity is the normalized direction times 0.1; each tick `applyInertia`
/// adds 0.1 then scales by 0.95; it keeps burning in flight.
#[test]
fn a_fireball_accelerates_and_keeps_burning() {
    let mut level = TestLevel::new();
    let mut ticks = BlockTicks::default();
    let mut world = World::new(&mut level, &mut ticks);
    let id =
        world.spawn_small_fireball(&shot(Vec3::new(0.5, 100.0, 0.5), Vec3::new(3.0, 0.0, 0.0)));
    let fireball = world.entity(id).unwrap();
    assert_eq!(fireball.delta, Vec3::new(0.1, 0.0, 0.0));
    let EntityKind::SmallFireball(state) = &fireball.kind else {
        panic!("a fireball");
    };
    assert_eq!(state.item, ItemStack::new(items::FIRE_CHARGE, 1));
    world.tick_entities();
    let fireball = world.entity(id).unwrap();
    let speed = (0.1 + 0.1) * f64::from(0.95_f32);
    assert_eq!(fireball.delta, Vec3::new(speed, 0.0, 0.0));
    assert_eq!(fireball.position, Vec3::new(0.5 + speed, 100.0, 0.5));
    assert_eq!(fireball.remaining_fire_ticks, 20);
}

/// 打中方块：命中面外侧那一格是空气就放火，火球消失。
///
/// A block hit places fire in the air cell outside the struck face; the fireball goes.
#[test]
fn a_fireball_hitting_a_wall_sets_fire_outside_the_face() {
    let mut level = TestLevel::new();
    level.set(BlockPos::new(2, 64, 0), BlockState(blocks::STONE));
    level.set(BlockPos::new(1, 63, 0), BlockState(blocks::STONE));
    let mut ticks = BlockTicks::default();
    let mut world = World::new(&mut level, &mut ticks);
    let id = world.spawn_small_fireball(&FireballShot {
        shoot: Some((Vec3::new(1.0, 0.0, 0.0), 1.0, 0.0)),
        ..shot(Vec3::new(1.2, 64.4, 0.5), Vec3::new(1.0, 0.0, 0.0))
    });
    world.tick_entities();
    assert!(world.entity(id).is_none());
    assert!(
        world
            .block_state(BlockPos::new(1, 64, 0))
            .is_tagged(mc_bamboo_data::tags::block_tags::FIRE)
    );
}

/// 打中生物：先点燃 5 秒，再打 5 点 `unattributed_fireball`。
///
/// A mob hit ignites it for five seconds, then deals 5 `unattributed_fireball` damage.
#[test]
fn a_fireball_ignites_and_hurts_a_mob() {
    let mut level = TestLevel::new();
    let mut ticks = BlockTicks::default();
    let mut world = World::new(&mut level, &mut ticks);
    let mut zombie = Entity::zombie(Vec3::new(2.5, 64.0, 0.5));
    zombie.with_mob(|_, mob| mob.no_ai = true);
    let zombie = world.spawn_entity(zombie);
    let id = world.spawn_small_fireball(&FireballShot {
        shoot: Some((Vec3::new(1.0, 0.0, 0.0), 1.0, 0.0)),
        ..shot(Vec3::new(0.5, 65.0, 0.5), Vec3::new(1.0, 0.0, 0.0))
    });
    world.tick_entities();
    world.tick_entities();
    assert!(world.entity(id).is_none());
    let zombie = world.entity(zombie).unwrap();
    // 僵尸有 2 点护甲：5 × (1 - 0.4 / 25) = 4.92。
    // A zombie has 2 armour: 5 × (1 - 0.4 / 25) = 4.92.
    assert_eq!(zombie.kind.mob().unwrap().health, 20.0 - 4.92);
    assert!(zombie.remaining_fire_ticks >= 99);
}

/// 存档往返：`Item`、`acceleration_power` 和主人都留着。
///
/// A save round trip keeps `Item`, `acceleration_power` and the owner.
#[test]
fn a_fireball_round_trips_through_the_save_format() {
    let mut fireball = SmallFireball::new(&ItemStack::new(items::FIRE_CHARGE, 1));
    fireball.owner_uuid = Some([4; 16]);
    fireball.acceleration_power = 0.25;
    fireball.has_been_shot = true;
    let me = Entity::new(
        EntityKind::SmallFireball(Box::new(fireball.clone())),
        Vec3::new(1.0, 2.0, 3.0),
    );
    let tag = crate::archive::write_entity(&me.split()).expect("writes");
    let back = crate::archive::read_entity(&tag, 3)
        .expect("reads")
        .expect("known id")
        .into_entity();
    let EntityKind::SmallFireball(back) = back.kind else {
        panic!("a fireball comes back");
    };
    assert_eq!(back.item, fireball.item);
    assert_eq!(back.acceleration_power, 0.25);
    assert_eq!(back.owner_uuid, Some([4; 16]));
    assert!(back.has_been_shot);
}
