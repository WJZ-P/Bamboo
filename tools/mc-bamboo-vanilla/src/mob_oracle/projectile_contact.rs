//! 投射物命中逐刻对拍。目标保持静止，只推进飞来的投射物。
//! Tick the incoming projectile and observe both entities across each contact.

use super::{Report, arrow_deflect::projectile_level};
use mc_bamboo_blocks::{
    BlockTicks, World,
    entity::{Entity, EntityKind, JavaRandom, mob::MobType},
};
use mc_bamboo_core::Vec3;
use serde::Deserialize;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Case {
    name: String,
    first_id: i32,
    frames: Vec<Vec<i64>>,
}

impl Report {
    pub(super) fn projectile_contact(&mut self, case: &Case) {
        self.cases += 1;
        let mut level = projectile_level(case.first_id);
        let mut ticks = BlockTicks::default();
        let mut world = World::new(&mut level, &mut ticks);
        let shooter = world.spawn_entity(Entity::by_mob_type(
            MobType::Cow,
            Vec3::new(-4.5, 64.0, 0.5),
        ));
        world.with_entity_mut(shooter, &mut |entity| {
            entity.y_rot = -60.0;
            entity.with_mob(|_, mob| mob.x_rot = 30.0);
        });
        let uuid = world.entity(shooter).unwrap().kind.mob().unwrap().uuid;
        let z = if case.name.ends_with("_miss") {
            2.5
        } else {
            0.5
        };
        let mut target = Entity::new(
            EntityKind::LargeFireball(Box::default()),
            Vec3::new(2.5, 64.0, z),
        );
        target.delta = Vec3::new(0.0, 0.0, -0.25);
        let target = world.spawn_entity(target);
        let mut shot = Entity::arrow(Vec3::new(0.5, 64.5, 0.5));
        shot.delta = Vec3::new(0.8, 0.0, 0.0);
        if case.name.ends_with("_owned")
            && let EntityKind::Arrow(arrow) = &mut shot.kind
        {
            arrow.owner = Some(shooter);
            arrow.owner_uuid = Some(uuid);
        }
        let shot = world.spawn_entity(shot);
        world.with_entity_mut(shot, &mut |entity| entity.random = JavaRandom::new(11));
        let mut last = world.entity(shot).unwrap();
        let expected_hit = !case.name.ends_with("_miss");
        for (tick, expected) in case.frames.iter().enumerate() {
            if tick > 0
                && let Some(entity) = world.tick_one_entity_kept(shot)
            {
                last = entity;
            }
            let target_state = world.entity(target).unwrap();
            let EntityKind::LargeFireball(fireball) = &target_state.kind else {
                unreachable!()
            };
            let pickable = world.level().entity_public(target).unwrap().is_pickable();
            let bits = |d: f64| d.to_bits() as i64;
            let actual = [
                bits(last.position.x),
                bits(last.position.y),
                bits(last.position.z),
                bits(last.delta.x),
                bits(last.delta.y),
                bits(last.delta.z),
                i64::from(last.removed),
                i64::from(pickable),
                i64::from(target_state.removed),
                bits(target_state.delta.x),
                bits(target_state.delta.y),
                bits(target_state.delta.z),
                i64::from(fireball.core.owner == Some(shooter)),
                i64::from(fireball.core.needs_sync),
                bits(fireball.core.acceleration_power),
            ];
            if expected.as_slice() != actual {
                self.mismatch(format!(
                    "{} tick {tick}: official {expected:?}, bamboo {actual:?}",
                    case.name
                ));
            }
            self.steps += 1;
        }
        if (last.delta.x < 0.0) != expected_hit {
            self.mismatch(format!(
                "{} failed to exercise the expected arrow contact",
                case.name
            ));
        }
        println!("{}: {} frames", case.name, case.frames.len());
    }
}
