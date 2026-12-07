//! 风弹打中实体后主人记下的上一个攻击目标（`AbstractWindCharge.onHitEntity` 里的
//! `LivingEntity.setLastHurtMob`）。官方侧场景见 `MobOracle.playWindChargeLastHurt`。
//!
//! The owner's last hurt mob after a wind charge hits (`LivingEntity.setLastHurtMob` in
//! `AbstractWindCharge.onHitEntity`). The reference scene is `MobOracle.playWindChargeLastHurt`.

use super::*;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct WindChargeLastHurtCase {
    name: String,
    projectile_alive: bool,
    target_alive: bool,
    target_health_bits: i32,
    last_hurt: i32,
    last_hurt_age: i32,
}

impl Report {
    /// 风弹命中后主人的 `lastHurtMob` 对拍。
    ///
    /// Replay the owner's `lastHurtMob` after a wind charge hit.
    pub(super) fn replay_wind_charge_last_hurt(&mut self, case: &WindChargeLastHurtCase) {
        use mc_bamboo_blocks::{
            BlockState, BlockTicks, World,
            entity::{
                Entity,
                mob::MobType,
                wind_charge::{WindChargeShot, WindChargeVariant},
            },
        };
        use mc_bamboo_core::{BlockPos, Direction, Vec3};
        use mc_bamboo_data::blocks;

        self.cases += 1;
        let name = case.name.as_str();
        let painting = name.ends_with("_painting");
        let mut level = MobLevel {
            raid: None,
            blocks: Default::default(),
            random: LevelRandom::new(1),
            loot_sequences: mc_bamboo_loot::RandomSequences::new(0),
            looting: Vec::new(),
            rules: mc_bamboo_blocks::BlockGameRules::vanilla(),
            facts: ZombieFacts {
                difficulty: 2,
                clock: 1000,
                ..ZombieFacts::default()
            },
            natural_spawn: None,
            biome: None,
            redstone: mc_bamboo_blocks::RedstoneMemory::default(),
            block_entities: BlockEntities::default(),
            block_events: BlockEvents::default(),
            game_event_listeners: Default::default(),
            warden_warnings: Default::default(),
            darkness_ticks: 0,
            containers: Default::default(),
            container_open_counts: Default::default(),
            explosion_break: 0,
            shoulder: Default::default(),
            poi: mc_bamboo_world::poi::PoiStore::new(),
            entities: Entities::with_next_id(1),
            players: Vec::new(),
            game: None,
            inhabited: Default::default(),
            mob_teams: Default::default(),
            ignore_bed_monsters: false,
            short_hunger: false,
            wrong_was_hurt: false,
        };
        for x in 0..=10 {
            for z in -7..=8 {
                level
                    .blocks
                    .insert(BlockPos::new(x, 63, z), BlockState(blocks::OBSIDIAN));
            }
        }
        if painting {
            level
                .blocks
                .insert(BlockPos::new(4, 64, 0), BlockState(blocks::OBSIDIAN));
        }
        let mut ticks = BlockTicks::default();
        ticks.set_time(1000);

        let still_cow = |world: &mut World<'_>, position: Vec3| {
            let uid = world.spawn_entity(Entity::by_mob_type(MobType::Cow, position));
            world.with_entity_mut(uid, &mut |e| {
                if let Some(mob) = e.kind.mob_mut() {
                    mob.no_ai = true;
                }
            });
            uid
        };
        let (target_uid, owner_uid, other_uid, charge_uid) = {
            let mut world = World::new(&mut level, &mut ticks);
            let target_uid = if painting {
                world.spawn_entity(Entity::painting(
                    BlockPos::new(4, 64, 1),
                    Direction::South,
                    mc_bamboo_data::painting::DEFAULT_VARIANT,
                ))
            } else {
                still_cow(&mut world, Vec3::new(4.5, 64.0, 1.5))
            };
            let owner_uid = still_cow(&mut world, Vec3::new(4.5, 64.0, 7.5));
            let other_uid = painting.then(|| {
                let other = still_cow(&mut world, Vec3::new(8.5, 64.0, -4.5));
                // 官方 `owner.setLastHurtMob(other)`：时间戳是主人此刻的 `tickCount`。
                // Vanilla `owner.setLastHurtMob(other)`, stamped with the owner's `tickCount`.
                world.with_entity_mut(owner_uid, &mut |e| {
                    e.last_hurt_mob = Some((other, e.tick_count));
                });
                other
            });
            let owner_uuid = world.entity(owner_uid).map(|e| e.uuid);
            let charge_uid = world.spawn_wind_charge_shot(&WindChargeShot {
                position: Vec3::new(4.5, 64.5, 3.5),
                direction: Vec3::new(0.0, 0.0, -1.0),
                power: 1.0,
                uncertainty: 0.0,
                variant: WindChargeVariant::Player,
                owner: Some(owner_uid),
                owner_uuid,
            });
            world.with_entity_mut(charge_uid, &mut |e| {
                e.delta = Vec3::new(0.0, 0.0, -1.0);
            });
            (target_uid, owner_uid, other_uid, charge_uid)
        };

        for step in 1..=5_i64 {
            ticks.set_time(1000 + step);
            let mut world = World::new(&mut level, &mut ticks);
            world.tick_entities();
            let _ = world.drain_effects();
        }

        let ours_projectile_alive = level.entities.get(charge_uid).is_some_and(|e| !e.removed);
        let target = level.entities.get(target_uid);
        let ours_target_alive = target.as_ref().is_some_and(|e| !e.removed);
        let ours_health_bits = target
            .as_ref()
            .and_then(|e| e.kind.mob().map(|m| m.health.to_bits() as i32))
            .unwrap_or(0);
        let owner = level.entities.get(owner_uid);
        let remembered = owner.as_ref().and_then(|e| e.last_hurt_mob);
        let ours_last_hurt = match remembered {
            None => 0,
            Some((uid, _)) if uid == target_uid => 1,
            Some((uid, _)) if Some(uid) == other_uid => 2,
            Some(_) => 3,
        };
        let ours_age = match (remembered, owner.as_ref()) {
            (Some((_, stamp)), Some(owner)) => owner.tick_count - stamp,
            _ => -1,
        };

        let mut check = |field: &str, official: String, ours: String| {
            if official != ours {
                self.mismatch(format!(
                    "{name} {field}: official {official}, bamboo {ours}"
                ));
            }
            self.steps += 1;
        };
        check(
            "projectileAlive",
            case.projectile_alive.to_string(),
            ours_projectile_alive.to_string(),
        );
        check(
            "targetAlive",
            case.target_alive.to_string(),
            ours_target_alive.to_string(),
        );
        check(
            "targetHealth",
            f32::from_bits(case.target_health_bits as u32).to_string(),
            f32::from_bits(ours_health_bits as u32).to_string(),
        );
        check(
            "lastHurt",
            case.last_hurt.to_string(),
            ours_last_hurt.to_string(),
        );
        check(
            "lastHurtAge",
            case.last_hurt_age.to_string(),
            ours_age.to_string(),
        );
    }
}
