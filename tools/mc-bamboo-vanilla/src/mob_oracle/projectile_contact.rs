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
        let uuid = world.entity(shooter).unwrap().uuid;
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

/// 玩家左键可改向的投射物：`melee_deflect_<路径>`，路径见
/// [`mc_bamboo_game::replay_melee_projectile`]。
///
/// A player punching a redirectable projectile: `melee_deflect_<path>`, with the paths of
/// [`mc_bamboo_game::replay_melee_projectile`].
#[derive(Debug, Deserialize)]
pub(super) struct MeleeCase {
    name: String,
    values: Vec<i64>,
}

impl Report {
    pub(super) fn melee_deflect(&mut self, case: &MeleeCase) {
        self.cases += 1;
        let path = case.name.strip_prefix("melee_deflect_").unwrap();
        let actual = mc_bamboo_game::replay_melee_projectile(path);
        if case.values != actual {
            self.mismatch(format!(
                "{} official {:?}, bamboo {actual:?}",
                case.name, case.values
            ));
        }
        // 刚出手的玩家风弹和拿矛的那一下打不回去，别的都要打回去（主人换成玩家）。
        // A fresh player wind charge and a spear hit are not sent back; every other path is
        // (the player becomes the owner).
        let refused = path.starts_with("wind_charge_fresh") || path.ends_with("_spear");
        if (actual[0] != 0) == refused {
            self.mismatch(format!(
                "{} did not exercise the intended deflection",
                case.name
            ));
        }
        self.steps += 1;
        println!("{}: 1 attack", case.name);
    }
}

#[derive(Debug, Deserialize)]
pub(super) struct BulletCase {
    name: String,
    frames: Vec<Vec<i64>>,
}

impl Report {
    pub(super) fn bullet_contact(&mut self, case: &BulletCase) {
        use mc_bamboo_blocks::{BlockState, Effect, entity::minecart::MinecartKind};
        use mc_bamboo_core::{BlockPos, Direction};
        use mc_bamboo_data::{blocks, registries::entity_type};
        self.cases += 1;
        let path = case.name.strip_prefix("bullet_contact_").unwrap();
        if path.starts_with("player") {
            let actual = mc_bamboo_game::replay_bullet_attack(path.ends_with("far"));
            if case.frames.len() != 1 || case.frames[0] != actual {
                self.mismatch(format!(
                    "{} official {:?}, bamboo {actual:?}",
                    case.name, case.frames
                ));
            }
            if (actual[0] != 0) == path.ends_with("far") {
                self.mismatch(format!(
                    "{} did not exercise the intended attack range",
                    case.name
                ));
            }
            self.steps += 1;
            println!("{}: 1 attack", case.name);
            return;
        }
        let mut level = projectile_level(1 << 24);
        let kind = path.split('_').next().unwrap_or(path);
        let cell = BlockPos::new(2, 64, if path == "target_miss" { 2 } else { 0 });
        let at = Vec3::new(2.5, 64.25, if path.ends_with("_miss") { 2.5 } else { 0.5 });
        if kind == "target" {
            level.blocks.insert(cell, BlockState(blocks::TARGET));
        }
        let mut ticks = BlockTicks::default();
        let mut world = World::new(&mut level, &mut ticks);
        let target = match kind {
            "target" => None,
            "breeze" => Some(Entity::by_mob_type(MobType::Breeze, at)),
            "fireball" => Some(Entity::new(EntityKind::LargeFireball(Box::default()), at)),
            "boat" => Some(Entity::boat(entity_type::OAK_BOAT, at)),
            "cart" => Some(Entity::minecart(MinecartKind::Rideable, at)),
            "frame" => {
                let mut frame = Entity::item_frame(cell, Direction::West, false);
                if let EntityKind::ItemFrame(f) = &mut frame.kind {
                    f.fixed = path.ends_with("fixed");
                }
                Some(frame)
            }
            _ => Some(Entity::new(EntityKind::ShulkerBullet(Box::default()), at)),
        }
        .map(|mut target| {
            if path.ends_with("_immune") {
                match &mut target.kind {
                    EntityKind::Boat(boat) => boat.invulnerable = true,
                    EntityKind::Minecart(cart) => cart.invulnerable = true,
                    _ => unreachable!("only vehicles in the immunity fixtures"),
                }
                let saved = mc_bamboo_blocks::archive::write_entity(&target.split()).unwrap();
                target = mc_bamboo_blocks::archive::read_entity(&saved, 0)
                    .unwrap()
                    .expect("saved vehicle")
                    .into_entity();
            }
            world.spawn_entity(target)
        });
        let start = Vec3::new(
            if path.starts_with("blast") { -5.5 } else { 0.5 },
            64.65,
            0.5,
        );
        let mut shot = if path.starts_with("arrow") {
            Entity::arrow(start)
        } else {
            Entity::new(EntityKind::ShulkerBullet(Box::default()), start)
        };
        shot.delta = Vec3::new(0.8, 0.0, 0.0);
        let shot_id = world.spawn_entity(shot);
        world.with_entity_mut(shot_id, &mut |p| p.random = JavaRandom::new(11));
        let mut shot = world.entity(shot_id).unwrap();
        for (tick, expected) in case.frames.iter().enumerate() {
            if tick > 0 {
                if path.starts_with("blast") {
                    if tick == 1 {
                        let center =
                            Vec3::new(if path.ends_with("far") { 16.5 } else { 2.0 }, 64.25, 0.5);
                        let source = Entity::primed_tnt(center, 0.0).split().public;
                        world.explode_tnt(center, 1.0, Box::new(source), None);
                    }
                } else if let Some(entity) = world.tick_one_entity_kept(shot_id) {
                    shot = entity;
                }
            }
            let target_state = target.and_then(|id| world.entity(id));
            let (damage, time, dir) = match target_state.as_ref().map(|e| &e.kind) {
                Some(EntityKind::Boat(v)) => (v.damage, v.hurt_time, v.hurt_dir),
                Some(EntityKind::Minecart(v)) => (v.damage, v.hurt_time, v.hurt_dir),
                _ => (0.0, 0, 0),
            };
            let velocity = target_state
                .as_ref()
                .filter(|e| matches!(e.kind, EntityKind::LargeFireball(_)))
                .map_or(Vec3::default(), |e| e.delta);
            let removed = target.is_some() && target_state.as_ref().is_none_or(|e| e.removed);
            let pitch = match &shot.kind {
                EntityKind::Arrow(p) => p.pitch,
                EntityKind::ShulkerBullet(p) => p.pitch,
                _ => 0.0,
            };
            let float = |v: f32| i64::from(v.to_bits() as i32);
            let double = |v: f64| v.to_bits() as i64;
            let mut row = vec![
                double(shot.position.x),
                double(shot.position.y),
                double(shot.position.z),
                double(shot.delta.x),
                double(shot.delta.y),
                double(shot.delta.z),
                float(shot.y_rot),
                float(pitch),
                i64::from(shot.removed),
                i64::from(removed),
                float(damage),
                i64::from(time),
                i64::from(dir),
                double(velocity.x),
                double(velocity.y),
                double(velocity.z),
                i64::from(world.block_state(cell).0),
                i64::from(world.has_scheduled_tick(cell, BlockState(blocks::TARGET).block())),
            ];
            let effects = world.drain_effects();
            let mut sounds: Vec<_> = effects
                .iter()
                .filter_map(|e| match e {
                    Effect::Sound { sound, .. } => Some([i64::from(*sound), 0]),
                    Effect::EntitySound(s) => Some([
                        i64::from(s.sound),
                        if Some(s.entity) == target { 1 } else { -1 },
                    ]),
                    _ => None,
                })
                .collect();
            if let Some(id) = target {
                world.with_entity_mut(id, &mut |entity| {
                    if let Some(mob) = entity.kind.mob_mut() {
                        sounds.extend(mob.events.drain(..).filter_map(|event| {
                            let (sound, ..) = event.heard()?;
                            use mc_bamboo_blocks::entity::mob::MobEvent;
                            let attached = match event {
                                MobEvent::EntitySound(e) if e.entity == id => 1,
                                MobEvent::EntitySound(_) => -1,
                                _ => 0,
                            };
                            Some([
                                i64::from(mc_bamboo_data::sounds::sound_event(sound)),
                                attached,
                            ])
                        }));
                    }
                });
            }
            row.push(sounds.len() as i64);
            row.extend(sounds.into_iter().flatten());
            row.extend(effects.iter().filter_map(|e| {
                if let Effect::Particles { count, .. } = e {
                    Some(i64::from(*count))
                } else {
                    None
                }
            }));
            if tick + 1 == case.frames.len() {
                let exercised = match path {
                    "arrow" => shot.removed && removed,
                    "arrow_miss" | "no_physics" | "breeze_miss" | "fireball_miss" | "boat_miss"
                    | "cart_miss" | "target_miss" => {
                        !shot.removed
                            && !removed
                            && shot.delta.x > 0.0
                            && damage == 0.0
                            && velocity == Vec3::default()
                            && !world.has_scheduled_tick(cell, BlockState(blocks::TARGET).block())
                    }
                    "blast" | "blast_far" => removed == (path == "blast"),
                    "breeze" => !shot.removed && shot.delta.x < 0.0,
                    "fireball" => shot.removed && velocity.x > 0.0,
                    "boat" | "cart" => shot.removed && !removed && damage == 40.0 && time == 10,
                    "boat_immune" | "cart_immune" => {
                        shot.removed && !removed && damage == 0.0 && time == 0
                    }
                    "frame" | "frame_fixed" => shot.removed && removed == (path == "frame"),
                    "target" => {
                        shot.removed
                            && world.has_scheduled_tick(cell, BlockState(blocks::TARGET).block())
                    }
                    _ => false,
                };
                if !exercised {
                    self.mismatch(format!(
                        "{} did not exercise its intended contact: {row:?}",
                        case.name
                    ));
                }
            }
            if *expected != row {
                self.mismatch(format!(
                    "{} tick {tick}: official {expected:?}, bamboo {row:?}",
                    case.name
                ));
            }
            self.steps += 1;
        }
        println!("{}: {} frames", case.name, case.frames.len());
    }
}
