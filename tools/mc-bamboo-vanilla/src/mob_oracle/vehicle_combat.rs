//! 载具（船、运输船、矿车、TNT 矿车）受爆炸与箭 / 三叉戟命中的对拍。官方侧场景见
//! `MobOracle.playVehicleCombat`；两侧都只滤掉 `projectile_shoot`。
//!
//! Oracle replays for vehicles (boats, chest boats, minecarts, TNT minecarts) hit by
//! TNT explosions, arrows (weak, strong, flaming) and tridents. The reference scene is
//! `MobOracle.playVehicleCombat`; both sides drop only `projectile_shoot`.

use super::*;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct VehicleCombatCase {
    name: String,
    target_alive: bool,
    projectile_alive: bool,
    vehicle_damage_bits: i32,
    tnt_fuse: i32,
    vehicle_delta: [i64; 3],
    drops: Vec<i32>,
    sounds: Vec<i32>,
    events: Vec<String>,
}

impl Report {
    /// 载具受爆炸与箭 / 三叉戟命中对拍。
    ///
    /// Replay explosions, arrows and tridents hitting boats and minecarts.
    pub(super) fn replay_vehicle_combat(&mut self, case: &VehicleCombatCase) {
        use mc_bamboo_blocks::{
            BlockState, BlockTicks, Effect, World,
            entity::{Entity, EntityKind, JavaRandom, minecart::MinecartKind},
        };
        use mc_bamboo_core::{BlockPos, Vec3};
        use mc_bamboo_data::{blocks, items, registries::entity_type as ids};
        use mc_bamboo_protocol::item::ItemStack;

        self.cases += 1;
        let name = case.name.as_str();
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
        for x in -4..=14 {
            for z in -4..=4 {
                level
                    .blocks
                    .insert(BlockPos::new(x, 63, z), BlockState(blocks::OBSIDIAN));
            }
        }
        level.game_event_listeners.observed = Some(Vec::new());
        let mut ticks = BlockTicks::default();
        ticks.set_time(1000);

        let vehicle_uid = {
            let mut world = World::new(&mut level, &mut ticks);
            let vehicle = if name.contains("_chest_boat") {
                let mut cb = Entity::boat(ids::OAK_CHEST_BOAT, Vec3::new(5.5, 64.0, 0.5));
                if let EntityKind::Boat(boat) = &mut cb.kind
                    && let Some(chest) = boat.chest.as_mut()
                {
                    chest.items[0] = ItemStack::new(items::DIAMOND, 1);
                }
                cb
            } else if name.contains("_boat") {
                let mut boat = Entity::boat(ids::OAK_BOAT, Vec3::new(5.5, 64.0, 0.5));
                if name.contains("_invulnerable_")
                    && let EntityKind::Boat(data) = &mut boat.kind
                {
                    data.invulnerable = true;
                }
                boat
            } else if name.contains("_minecart_tnt") {
                Entity::minecart(MinecartKind::Tnt, Vec3::new(5.5, 64.0, 0.5))
            } else {
                Entity::minecart(MinecartKind::Rideable, Vec3::new(5.5, 64.0, 0.5))
            };
            let uid = world.spawn_entity(vehicle);
            // `spawn_entity` 重新播种，和官方 `setRandom` 一样放进表之后再换。
            // `spawn_entity` reseeds; swap the random afterwards like the reference `setRandom`.
            world.with_entity_mut(uid, &mut |entity| entity.random = JavaRandom::new(77));
            uid
        };

        let mut sounds = Vec::new();
        let projectile_uid = if name.starts_with("vehicle_combat_tnt_") {
            let mut world = World::new(&mut level, &mut ticks);
            let tnt_uid = world.spawn_entity(Entity::primed_tnt(Vec3::new(3.5, 64.0, 0.5), 0.0));
            let source = Box::new(world.entity(tnt_uid).expect("tnt").split().public);
            world.remove_entity(tnt_uid);
            world.explode_tnt(
                Vec3::new(3.5, 64.0 + f64::from(0.98_f32) * 0.0625, 0.5),
                4.0,
                source,
                None,
            );
            for eff in world.drain_effects() {
                if let Effect::Sound { sound, .. } = eff {
                    sounds.push(sound);
                }
            }
            None
        } else if name == "vehicle_combat_trident_boat_break" {
            let uid = {
                let mut world = World::new(&mut level, &mut ticks);
                let mut trident = Entity::trident(Vec3::new(2.5, 64.3, 0.5));
                trident.delta = Vec3::new(1.5, 0.0, 0.0);
                let uid = world.spawn_entity(trident);
                world.with_entity_mut(uid, &mut |entity| entity.random = JavaRandom::new(13));
                uid
            };
            for step in 1..=8_i64 {
                ticks.set_time(1000 + step);
                let mut world = World::new(&mut level, &mut ticks);
                world.tick_entities();
                for eff in world.drain_effects() {
                    if let Effect::Sound { sound, .. } = eff {
                        sounds.push(sound);
                    }
                }
            }
            Some(uid)
        } else {
            let uid = {
                let mut world = World::new(&mut level, &mut ticks);
                let mut arrow = Entity::arrow(Vec3::new(2.5, 64.3, 0.5));
                if name == "vehicle_combat_arrow_boat_hit" {
                    if let EntityKind::Arrow(data) = &mut arrow.kind {
                        data.base_damage = 2.0;
                    }
                    arrow.delta = Vec3::new(1.0, 0.0, 0.0);
                } else {
                    if let EntityKind::Arrow(data) = &mut arrow.kind {
                        data.base_damage = 5.0;
                    }
                    arrow.delta = Vec3::new(1.5, 0.0, 0.0);
                }
                if name == "vehicle_combat_flaming_arrow_minecart_tnt" {
                    arrow.remaining_fire_ticks = 100;
                }
                let uid = world.spawn_entity(arrow);
                world.with_entity_mut(uid, &mut |entity| entity.random = JavaRandom::new(13));
                uid
            };
            for step in 1..=8_i64 {
                ticks.set_time(1000 + step);
                let mut world = World::new(&mut level, &mut ticks);
                world.tick_entities();
                for eff in world.drain_effects() {
                    if let Effect::Sound { sound, .. } = eff {
                        sounds.push(sound);
                    }
                }
            }
            Some(uid)
        };

        let target_entity = level.entities.get(vehicle_uid);
        let ours_target_alive = target_entity.as_ref().is_some_and(|e| !e.removed);
        let ours_projectile_alive = projectile_uid
            .and_then(|uid| level.entities.get(uid))
            .is_some_and(|e| !e.removed);
        let ours_damage: f32 = target_entity
            .as_ref()
            .map(|e| match &e.kind {
                EntityKind::Boat(b) => b.damage,
                EntityKind::Minecart(m) => m.damage,
                _ => 0.0,
            })
            .unwrap_or(0.0);
        let ours_fuse = target_entity
            .as_ref()
            .and_then(|e| match &e.kind {
                EntityKind::Minecart(m) if m.kind() == MinecartKind::Tnt => Some(m.fuse),
                _ => None,
            })
            .unwrap_or(-1);
        let ours_delta = target_entity.as_ref().map_or([0; 3], |e| {
            [
                e.delta.x.to_bits() as i64,
                e.delta.y.to_bits() as i64,
                e.delta.z.to_bits() as i64,
            ]
        });
        let mut ours_drops: Vec<i32> = level
            .entities
            .iter()
            .filter(|e| !e.removed)
            .filter_map(|e| Some(e.ground()?.stack.item))
            .collect();
        ours_drops.sort_unstable();
        let ours_events: Vec<String> = level
            .game_event_listeners
            .observed
            .take()
            .unwrap_or_default()
            .into_iter()
            .filter(|(ev, _, _)| *ev != mc_bamboo_blocks::game_event::GameEvent::ProjectileShoot)
            .map(|(ev, _, _)| format!("minecraft:{}", ev.name()))
            .collect();

        if ours_target_alive != case.target_alive {
            self.mismatch(format!(
                "{name} targetAlive: official {}, bamboo {ours_target_alive}",
                case.target_alive
            ));
        }
        self.steps += 1;
        if ours_projectile_alive != case.projectile_alive {
            self.mismatch(format!(
                "{name} projectileAlive: official {}, bamboo {ours_projectile_alive}",
                case.projectile_alive
            ));
        }
        self.steps += 1;
        if ours_target_alive && ours_damage.to_bits() as i32 != case.vehicle_damage_bits {
            self.mismatch(format!(
                "{name} vehicleDamage: official {}, bamboo {ours_damage}",
                f32::from_bits(case.vehicle_damage_bits as u32)
            ));
        }
        self.steps += 1;
        if ours_target_alive && ours_fuse != case.tnt_fuse {
            self.mismatch(format!(
                "{name} tntFuse: official {}, bamboo {ours_fuse}",
                case.tnt_fuse
            ));
        }
        self.steps += 1;
        if ours_target_alive && ours_delta != case.vehicle_delta {
            let show = |bits: [i64; 3]| bits.map(|b| f64::from_bits(b as u64));
            self.mismatch(format!(
                "{name} vehicleDelta: official {:?}, bamboo {:?}",
                show(case.vehicle_delta),
                show(ours_delta)
            ));
        }
        self.steps += 1;
        if ours_drops != case.drops {
            self.mismatch(format!(
                "{name} drops: official {:?}, bamboo {ours_drops:?}",
                case.drops
            ));
        }
        self.steps += 1;
        if sounds != case.sounds {
            self.mismatch(format!(
                "{name} sounds: official {:?}, bamboo {sounds:?}",
                case.sounds
            ));
        }
        self.steps += 1;
        if ours_events != case.events {
            self.mismatch(format!(
                "{name} events: official {:?}, bamboo {ours_events:?}",
                case.events
            ));
        }
        self.steps += 1;
    }
}
