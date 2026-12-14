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

#[test]
fn blaze_fireball_combust_veto_preserves_damage_and_freeze() {
    use crate::entity::{
        hooks::{COMBUST, CombustCause, testing},
        mob::MobType,
    };
    let mut level = TestLevel::new();
    let sink = testing::listen(&mut level, COMBUST, true);
    let mut ticks = BlockTicks::new();
    let mut world = World::new(&mut level, &mut ticks);
    let at = Vec3::new(0.5, 65.0, 0.5);
    let blaze = world.spawn_entity(Entity::by_mob_type(MobType::Blaze, at));
    let mut cow = Entity::cow(at);
    cow.with_mob(|_, m| m.ticks_frozen = 8);
    let victim = world.spawn_entity(cow);
    let fireball = world.spawn_small_fireball(&FireballShot {
        owner: Some(blaze),
        ..shot(at, Vec3::new(1.0, 0.0, 0.0))
    });
    let mut fire = world.entity(fireball).unwrap();
    hit_entity(&mut fire, &mut world, victim, false, Some(blaze));
    let target = world.entity(victim).unwrap();
    let mob = target.kind.mob().unwrap();
    assert_eq!(
        (mob.health, mob.ticks_frozen, target.remaining_fire_ticks),
        (5.0, 8, 0)
    );
    assert_eq!(
        *sink.ignitions.lock().unwrap(),
        [(victim, CombustCause::Fireball, Some(fireball), 100)]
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

/// `AbstractHurtingProjectile.canHitEntity` 不打 `noPhysics` 的生物：同一头牛开着
/// `noPhysics` 时火球穿过去，关着时打中。
///
/// `AbstractHurtingProjectile.canHitEntity` skips `noPhysics` mobs: the fireball passes the
/// same cow with `noPhysics` on and hits it with it off.
#[test]
fn a_fireball_passes_no_physics_mobs() {
    let mut level = TestLevel::new();
    let mut ticks = BlockTicks::default();
    let mut world = World::new(&mut level, &mut ticks);
    let cow = world.spawn_entity(Entity::by_mob_type(
        crate::entity::mob::MobType::Cow,
        Vec3::new(2.5, 100.0, 0.5),
    ));
    let id =
        world.spawn_small_fireball(&shot(Vec3::new(0.5, 100.5, 0.5), Vec3::new(1.0, 0.0, 0.0)));
    let mut fireball = world.entity(id).unwrap();
    fireball.delta = Vec3::new(4.0, 0.0, 0.0);
    fireball.tick_count = 2;
    let target = |world: &mut World<'_>| {
        let ctx = crate::entity::ctx::PreciseCtx::new(world, id);
        find_hit(&fireball, &ctx, None, true).and_then(|hit| hit.target)
    };
    assert_eq!(target(&mut world), Some((cow, false)));
    world.with_entity_mut(cow, &mut |e| {
        if let Some(mob) = e.kind.mob_mut() {
            mob.no_physics = true;
        }
    });
    assert_eq!(target(&mut world), None);
}

/// 末影龙 `noPhysics` 且不可拾取，火球打中的是它的分体（编号接在龙后面）。
///
/// The ender dragon is `noPhysics` and not pickable, so a fireball hits one of its parts
/// (ids right after the dragon's).
#[test]
fn a_fireball_hits_dragon_parts_instead_of_the_dragon() {
    let mut level = TestLevel::new();
    let mut ticks = BlockTicks::default();
    let mut world = World::new(&mut level, &mut ticks);
    // 没 tick 过的龙的分体都在原点，龙也放在原点，让它的盒子罩住分体。
    // An untouched dragon keeps its parts at the origin, so the dragon stands there too and
    // its box covers them.
    let dragon = world.spawn_entity(Entity::by_mob_type(
        crate::entity::mob::MobType::EnderDragon,
        Vec3::default(),
    ));
    let parts = world
        .level()
        .entity_public(dragon)
        .and_then(|public| match &public.kind {
            KindPublic::Mob(mob) => mob.dragon_parts.as_deref().copied(),
            _ => None,
        })
        .expect("dragon parts");
    let aim = parts[0];
    let centre = Vec3::new(
        (aim.min_x + aim.max_x) / 2.0,
        (aim.min_y + aim.max_y) / 2.0,
        (aim.min_z + aim.max_z) / 2.0,
    );
    let start = centre.add(Vec3::new(0.0, 0.0, -12.0));
    let id = world.spawn_small_fireball(&shot(start, Vec3::new(0.0, 0.0, 1.0)));
    let mut fireball = world.entity(id).unwrap();
    fireball.delta = Vec3::new(0.0, 0.0, 24.0);
    fireball.tick_count = 2;
    let ctx = crate::entity::ctx::PreciseCtx::new(&mut world, id);
    let (uid, player) = find_hit(&fireball, &ctx, None, true)
        .and_then(|hit| hit.target)
        .expect("a part is hit");
    assert!(!player);
    assert!(
        (dragon + 1..=dragon + 8).contains(&uid),
        "hit {uid}, dragon {dragon}"
    );
}
