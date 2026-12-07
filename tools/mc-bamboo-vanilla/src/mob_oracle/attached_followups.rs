//! 依附实体与载具后续对拍：投射物命中依附实体、载具 / 盔甲架 `ENTITY_DIE`、
//! 幽匿催发体与嘎吱之心 `serverTick` 立即拆解。
//!
//! Follow-up oracle checks for block-attached entities and vehicles: projectile hits on
//! block-attached entities, `ENTITY_DIE` on vehicles and armour stands, sculk catalyst
//! reaction and immediate `tearDown` in `CreakingHeartBlockEntity.serverTick`.

use super::*;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AttachedProjectileCase {
    name: String,
    blocks: Vec<[i32; 4]>,
    target_alive: bool,
    target_fire_ticks: i32,
    projectile_alive: bool,
    owner_health_bits: i32,
    cow_leashed: bool,
    drops: Vec<i32>,
    sounds: Vec<i32>,
    events: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct VehicleDieCase {
    name: String,
    blocks: Vec<[i32; 4]>,
    target_alive: bool,
    drops: Vec<i32>,
    sounds: Vec<i32>,
    events: Vec<String>,
    sensor_frames: Vec<[i32; 3]>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CatalystAttachedCase {
    name: String,
    bloom: bool,
    bloom_sounds: usize,
    cursors: Vec<[i32; 7]>,
    sculk_blocks: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CreakingHeartTickFrame {
    heart_state: String,
    bound: bool,
    present: bool,
    tearing_down: bool,
    crumble_particles: Vec<i32>,
    death_sounds: usize,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CreakingHeartTickCase {
    name: String,
    frames: Vec<CreakingHeartTickFrame>,
}

pub(super) fn oracle_player_view(uid: i32, position: Vec3, adventure: bool) -> PlayerView {
    PlayerView {
        main_arm_right: true,
        fall_flying: false,
        uid,
        uuid: Some(((1_u128 << 64) | 2).to_be_bytes()),
        position,
        delta: Vec3::default(),
        width: 0.6,
        height: 1.8,
        eye_height: 1.62,
        health: 20.0,
        look_direction: Vec3::view_vector(0.0, 0.0),
        gaze_disguise: false,
        piglin_safe_armor: false,
        alive: true,
        spectator: false,
        creative: false,
        game_mode: if adventure { 2 } else { 0 },
        mining_fatigue: None,
        sneaking: false,
        sprinting: false,
        swimming: false,
        flying: false,
        invisible: false,
        explosion_knockback_resistance: 0.0,
        armor_cover: 0.0,
        main_hand: 0,
        off_hand: 0,
        team: None,
        yaw: 0.0,
        pitch: 0.0,
        combat: Default::default(),
        effects: Default::default(),
        shoulder_left: None,
        shoulder_right: None,
    }
}

impl Report {
    /// 投射物命中依附实体对拍：小火球、大火球、凋灵之首、风弹、旋风人风弹与羊驼口水。
    ///
    /// Replay projectile hits on block-attached entities: small/large fireballs, wither
    /// skulls, player/breeze wind charges and llama spit.
    pub(super) fn replay_attached_projectile(&mut self, case: &AttachedProjectileCase) {
        use mc_bamboo_blocks::{
            Effect,
            entity::{
                Entity, EntityKind,
                large_fireball::DEFAULT_EXPLOSION_POWER,
                mob::{
                    MobType,
                    leash::{LeashData, LeashDelayed},
                },
                small_fireball::FireballShot,
                wind_charge::{WindChargeShot, WindChargeVariant},
                wither_skull::WitherSkullShot,
            },
        };
        use mc_bamboo_core::Direction;
        use mc_bamboo_data::items;
        use mc_bamboo_protocol::item::ItemStack;

        self.cases += 1;
        let name = case.name.as_str();
        let no_grief = name.ends_with("_no_grief");
        let is_knot = name.contains("_knot");
        let is_frame = name.contains("_frame_");
        let is_cushion = name.contains("_cushion_");
        let is_painting = !is_knot && !is_frame && !is_cushion;

        let anchor = BlockPos::new(4, 64, 0);
        let mut rules = mc_bamboo_blocks::BlockGameRules::vanilla();
        if no_grief {
            rules.mob_griefing = false;
        }
        let mut players = Vec::new();
        let mut owner_player_id = None;
        if name.starts_with("attached_projectile_wind_charge_") {
            let pid = 1025;
            players.push(oracle_player_view(
                pid,
                Vec3::new(4.5, 64.0, 5.5),
                name.ends_with("_adventure"),
            ));
            owner_player_id = Some(pid);
        }

        let mut level = MobLevel {
            raid: None,
            blocks: case
                .blocks
                .iter()
                .map(|&[x, y, z, state]| (BlockPos::new(x, y, z), BlockState(state as u32)))
                .collect(),
            random: LevelRandom::new(1),
            loot_sequences: mc_bamboo_loot::RandomSequences::new(0),
            looting: Vec::new(),
            rules,
            facts: ZombieFacts {
                difficulty: 2,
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
            players,
            game: None,
            inhabited: Default::default(),
            mob_teams: Default::default(),
            ignore_bed_monsters: false,
            short_hunger: false,
            wrong_was_hurt: false,
        };
        let mut ticks = BlockTicks::default();
        ticks.set_time(1000);

        let (target_uid, cow_uid, owner_mob_uid, proj_uid);
        {
            let mut world = World::new(&mut level, &mut ticks);
            if is_knot {
                let knot_uid = world.spawn_entity(Entity::leash_knot(anchor));
                let cow = world.spawn_entity(Entity::by_mob_type(
                    MobType::Cow,
                    Vec3::new(4.5, 64.0, -5.5),
                ));
                world.with_entity_mut(cow, &mut |e| {
                    e.set_uuid(1_u128.to_be_bytes());
                    if let Some(mob) = e.kind.mob_mut() {
                        mob.no_ai = true;
                        mob.leash = Some(LeashData::new(knot_uid, LeashDelayed::Knot(anchor)));
                    }
                });
                target_uid = knot_uid;
                cow_uid = Some(cow);
            } else if is_painting {
                target_uid = world.spawn_entity(Entity::painting(
                    BlockPos::new(4, 64, 1),
                    Direction::South,
                    mc_bamboo_data::painting::DEFAULT_VARIANT,
                ));
                cow_uid = None;
            } else if is_frame {
                let mut frame =
                    Entity::item_frame(BlockPos::new(4, 64, 1), Direction::South, false);
                if let EntityKind::ItemFrame(f) = &mut frame.kind {
                    f.item = ItemStack::new(items::DIAMOND, 1);
                }
                target_uid = world.spawn_entity(frame);
                cow_uid = None;
            } else {
                target_uid = world.spawn_entity(Entity::cushion(Vec3::new(4.5, 64.0, 1.5), 0));
                cow_uid = None;
            }

            owner_mob_uid = if name.contains("_blaze_") {
                let uid = world.spawn_entity(Entity::by_mob_type(
                    MobType::Blaze,
                    Vec3::new(4.5, 64.0, 5.5),
                ));
                world.with_entity_mut(uid, &mut |e| {
                    if let Some(mob) = e.kind.mob_mut() {
                        mob.no_ai = true;
                    }
                });
                Some(uid)
            } else if name.contains("_wither_skull_") {
                let uid = world.spawn_entity(Entity::by_mob_type(
                    MobType::Wither,
                    Vec3::new(4.5, 64.0, 5.5),
                ));
                world.with_entity_mut(uid, &mut |e| {
                    if let Some(mob) = e.kind.mob_mut() {
                        mob.no_ai = true;
                        mob.health = 100.0;
                    }
                });
                Some(uid)
            } else if name.contains("_breeze_") {
                let uid = world.spawn_entity(Entity::by_mob_type(
                    MobType::Breeze,
                    Vec3::new(4.5, 64.0, 5.5),
                ));
                world.with_entity_mut(uid, &mut |e| {
                    if let Some(mob) = e.kind.mob_mut() {
                        mob.no_ai = true;
                    }
                });
                Some(uid)
            } else if name == "attached_projectile_llama_spit_painting" {
                let uid = world.spawn_entity(Entity::by_mob_type(
                    MobType::Llama,
                    Vec3::new(4.5, 64.0, 5.5),
                ));
                world.with_entity_mut(uid, &mut |e| {
                    if let Some(mob) = e.kind.mob_mut() {
                        mob.no_ai = true;
                    }
                });
                Some(uid)
            } else {
                None
            };

            let py = if is_cushion { 64.2 } else { 64.5 };
            let pos = Vec3::new(4.5, py, 2.5);
            let owner = owner_mob_uid.or(owner_player_id);
            let owner_uuid = owner.and_then(|uid| {
                world
                    .entity(uid)
                    .map(|e| e.uuid)
                    .or_else(|| world.level().player_view(uid).and_then(|p| p.uuid))
            });

            proj_uid = if name.starts_with("attached_projectile_small_fireball_") {
                world.spawn_small_fireball(&FireballShot {
                    position: pos,
                    direction: Vec3::new(0.0, 0.0, -1.0),
                    shoot: None,
                    owner,
                    owner_uuid,
                    item: ItemStack::empty(),
                    rotation: None,
                })
            } else if name.starts_with("attached_projectile_large_fireball_") {
                world.spawn_large_fireball(
                    &FireballShot {
                        position: pos,
                        direction: Vec3::new(0.0, 0.0, -1.0),
                        shoot: None,
                        owner,
                        owner_uuid,
                        item: ItemStack::empty(),
                        rotation: None,
                    },
                    DEFAULT_EXPLOSION_POWER,
                )
            } else if name.starts_with("attached_projectile_wither_skull_") {
                world.spawn_wither_skull_shot(&WitherSkullShot {
                    position: pos,
                    direction: Vec3::new(0.0, 0.0, -1.0),
                    dangerous: false,
                    owner,
                    owner_uuid,
                    owner_y_rot: 0.0,
                    owner_x_rot: 0.0,
                })
            } else if name.starts_with("attached_projectile_breeze_wind_charge_")
                || name.starts_with("attached_projectile_wind_charge_")
            {
                let variant = if name.starts_with("attached_projectile_breeze_") {
                    WindChargeVariant::Breeze
                } else {
                    WindChargeVariant::Player
                };
                let uid = world.spawn_wind_charge_shot(&WindChargeShot {
                    position: pos,
                    direction: Vec3::new(0.0, 0.0, -1.0),
                    power: 1.0,
                    uncertainty: 0.0,
                    variant,
                    owner,
                    owner_uuid,
                });
                world.with_entity_mut(uid, &mut |e| {
                    e.delta = Vec3::new(0.0, 0.0, -1.0);
                });
                uid
            } else {
                let mut spit = Entity::new(EntityKind::LlamaSpit(Box::default()), pos);
                spit.delta = Vec3::new(0.0, 0.0, -1.5);
                if let EntityKind::LlamaSpit(data) = &mut spit.kind {
                    data.owner = owner;
                    data.owner_uuid = owner_uuid;
                }
                world.spawn_entity(spit)
            };
        }

        level.game_event_listeners.observed = Some(Vec::new());
        let mut ours_sounds = Vec::new();
        for tick in 1..=10 {
            ticks.set_time(1000 + tick);
            let mut world = World::new(&mut level, &mut ticks);
            world.tick_entities();
            for eff in world.drain_effects() {
                if let Effect::Sound { sound, .. } = eff {
                    ours_sounds.push(sound);
                }
            }
        }

        let target_entity = level.entities.get(target_uid);
        let ours_target_alive = target_entity.as_ref().is_some_and(|e| !e.removed);
        let ours_fire_ticks = target_entity
            .as_ref()
            .filter(|e| !e.removed)
            .map_or(0, |e| e.remaining_fire_ticks);
        let ours_proj_alive = level.entities.get(proj_uid).is_some_and(|e| !e.removed);
        let ours_owner_health_bits = owner_mob_uid
            .and_then(|uid| level.entities.get(uid))
            .and_then(|e| e.kind.mob().map(|m| m.health.to_bits() as i32))
            .unwrap_or(0);
        let ours_cow_leashed = cow_uid.is_some_and(|uid| {
            level
                .entities
                .get(uid)
                .is_some_and(|e| e.kind.mob().is_some_and(|m| m.leash.is_some()))
        });

        let mut ours_drops: Vec<i32> = World::new(&mut level, &mut ticks)
            .live_entities()
            .into_iter()
            .filter_map(|e| match &e.kind {
                EntityKind::Item(item) => Some(item.stack.item),
                _ => None,
            })
            .collect();
        ours_drops.sort_unstable();

        let ours_events: Vec<String> = level
            .game_event_listeners
            .observed
            .take()
            .unwrap_or_default()
            .into_iter()
            .map(|(event, at, _)| {
                format!(
                    "{}@{},{},{}",
                    event.full_name(),
                    egg::SpawnEggDataCase::java_double(at.x),
                    egg::SpawnEggDataCase::java_double(at.y),
                    egg::SpawnEggDataCase::java_double(at.z),
                )
            })
            // Java 侧跳过 `PROJECTILE_SHOOT` 和 `EXPLODE`（爆炸事件由爆炸题比），这里照样跳过。
            // The Java side skips `PROJECTILE_SHOOT` and `EXPLODE` (explosion cases compare
            // those), so skip them here as well.
            .filter(|event| {
                !event.starts_with("minecraft:projectile_shoot@")
                    && !event.starts_with("minecraft:explode@")
            })
            .collect();

        if ours_target_alive != case.target_alive {
            self.mismatch(format!(
                "{name} targetAlive: official {}, bamboo {ours_target_alive}",
                case.target_alive
            ));
        }
        self.steps += 1;

        if ours_fire_ticks != case.target_fire_ticks {
            self.mismatch(format!(
                "{name} targetFireTicks: official {}, bamboo {ours_fire_ticks}",
                case.target_fire_ticks
            ));
        }
        self.steps += 1;

        if ours_proj_alive != case.projectile_alive {
            self.mismatch(format!(
                "{name} projectileAlive: official {}, bamboo {ours_proj_alive}",
                case.projectile_alive
            ));
        }
        self.steps += 1;

        if ours_owner_health_bits != case.owner_health_bits {
            self.mismatch(format!(
                "{name} ownerHealth: official {}, bamboo {}",
                f32::from_bits(case.owner_health_bits as u32),
                f32::from_bits(ours_owner_health_bits as u32),
            ));
        }
        self.steps += 1;

        if ours_cow_leashed != case.cow_leashed {
            self.mismatch(format!(
                "{name} cowLeashed: official {}, bamboo {ours_cow_leashed}",
                case.cow_leashed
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

        if ours_sounds != case.sounds {
            self.mismatch(format!(
                "{name} sounds: official {:?}, bamboo {ours_sounds:?}",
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

        println!("{name}: target_alive={ours_target_alive} proj_alive={ours_proj_alive}");
    }

    /// 船、矿车与盔甲架摧毁时的 `ENTITY_DAMAGE` / `ENTITY_DIE` 对拍。
    ///
    /// Replay vehicle (boat/minecart) and armour-stand destruction against vanilla
    /// `ENTITY_DAMAGE` / `ENTITY_DIE` game events and sculk sensor frames.
    pub(super) fn replay_vehicle_die(&mut self, case: &VehicleDieCase) {
        use mc_bamboo_blocks::{
            Effect,
            behaviour::misc::sculk_entity::{SculkSensorEntity, create_block_entity},
            entity::{
                Entity, EntityKind,
                mob::{DamageKind, DamageSource, MobEvent, MobType},
            },
            state::{POWER, SCULK_SENSOR_PHASE, SculkSensorPhase},
        };
        use mc_bamboo_data::{registries::entity_type, sounds};

        self.cases += 1;
        let name = case.name.as_str();
        let creative = name.ends_with("_creative");
        let (ours_target_alive, ours_drops, ours_sounds, ours_events, ours_sensor_frames) = if matches!(
            name,
            "vehicle_die_boat_survival"
                | "vehicle_die_boat_creative"
                | "vehicle_die_minecart_survival"
                | "vehicle_die_minecart_creative"
        ) {
            let sample = mc_bamboo_game::boat_facts::replay_vehicle_attack(
                name.starts_with("vehicle_die_boat_"),
                creative,
                5.0,
            );
            let events: Vec<String> = sample
                .events
                .into_iter()
                .map(|(event, at)| {
                    format!(
                        "{}@{},{},{}",
                        event.full_name(),
                        egg::SpawnEggDataCase::java_double(at.x),
                        egg::SpawnEggDataCase::java_double(at.y),
                        egg::SpawnEggDataCase::java_double(at.z),
                    )
                })
                .collect();
            (
                sample.target_alive,
                sample.drops,
                Vec::new(),
                events,
                sample.sensor_frames,
            )
        } else {
            let sensor = BlockPos::new(10, 64, 0);
            let player_id = 1025;
            let mut pview = oracle_player_view(player_id, Vec3::new(3.0, 64.0, 0.5), false);
            pview.creative = creative;
            pview.game_mode = if creative { 1 } else { 0 };
            let mut level = MobLevel {
                raid: None,
                blocks: case
                    .blocks
                    .iter()
                    .map(|&[x, y, z, state]| (BlockPos::new(x, y, z), BlockState(state as u32)))
                    .collect(),
                random: LevelRandom::new(1),
                loot_sequences: mc_bamboo_loot::RandomSequences::new(0),
                looting: Vec::new(),
                rules: mc_bamboo_blocks::BlockGameRules::vanilla(),
                facts: ZombieFacts {
                    difficulty: 2,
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
                players: vec![pview],
                game: None,
                inhabited: Default::default(),
                mob_teams: Default::default(),
                ignore_bed_monsters: false,
                short_hunger: false,
                wrong_was_hurt: false,
            };
            let mut ticks = BlockTicks::default();
            ticks.set_time(1000);
            let target_uid = {
                let mut world = World::new(&mut level, &mut ticks);
                world.set_block_entity(create_block_entity(sensor, false));
                if name == "vehicle_die_boat_lava" {
                    world.spawn_entity(Entity::boat(
                        entity_type::OAK_BOAT,
                        Vec3::new(4.5, 64.0, 0.5),
                    ))
                } else {
                    world.spawn_entity(Entity::by_mob_type(
                        MobType::ArmorStand,
                        Vec3::new(4.5, 64.0, 0.5),
                    ))
                }
            };
            level.game_event_listeners.observed = Some(Vec::new());
            let mut ours_sounds = Vec::new();
            if name == "vehicle_die_boat_lava" {
                for t in 1..=2 {
                    ticks.set_time(1000 + t);
                    let mut world = World::new(&mut level, &mut ticks);
                    // Java 一侧只 tick 船本身（`target.tick()`），掉出来的船物品不 tick，
                    // 所以这里也只 tick 船：物品在岩浆里烧的 `ENTITY_DAMAGE` 两边都不比。
                    // The Java side ticks only the boat (`target.tick()`), never the dropped
                    // boat item, so tick only the boat here too: neither side compares the
                    // item's `ENTITY_DAMAGE` from burning in lava.
                    let _ = world.tick_one_entity_kept(target_uid);
                    // 和 Java 一侧一样滤掉岩浆烧船的 `GENERIC_BURN`（`Entity.lavaHurt` 的，
                    // 另有 `boat_environment_*` 专门比）。
                    // Filter the lava `GENERIC_BURN` (from `Entity.lavaHurt`) like the Java
                    // side; `boat_environment_*` compares it on its own.
                    let burn = i32::from(sounds::sound_event("minecraft:entity.generic.burn"));
                    for eff in world.drain_effects() {
                        if let Effect::Sound { sound, .. } = eff
                            && sound != burn
                        {
                            ours_sounds.push(sound);
                        }
                    }
                }
            } else {
                let mut world = World::new(&mut level, &mut ticks);
                match name {
                    "vehicle_die_armor_stand_survival" => {
                        let src = DamageSource::player(player_id, Vec3::new(3.0, 64.0, 0.5), false);
                        world.hurt_mob(target_uid, src, 1.0);
                        world.hurt_mob(target_uid, src, 1.0);
                    }
                    "vehicle_die_armor_stand_creative" => {
                        let src = DamageSource::player(player_id, Vec3::new(3.0, 64.0, 0.5), true);
                        world.hurt_mob(target_uid, src, 1.0);
                    }
                    "vehicle_die_armor_stand_explosion" => {
                        let src = DamageSource::environment(DamageKind::Explosion);
                        world.hurt_mob(target_uid, src, 10.0);
                    }
                    _ => {
                        let src = DamageSource::environment(DamageKind::Arrow);
                        world.hurt_mob(target_uid, src, 2.0);
                    }
                }
                for eff in world.drain_effects() {
                    if let Effect::Sound { sound, .. } = eff {
                        ours_sounds.push(sound);
                    }
                }
                for (_, events) in level.entities.take_mob_events() {
                    for event in events {
                        if let MobEvent::Sound { sound, .. } = event {
                            ours_sounds.push(i32::from(sounds::sound_event(sound)));
                        }
                    }
                }
            }
            let target_alive = level
                .entities
                .public_at(target_uid)
                .is_some_and(|p| !p.removed);
            let mut drops: Vec<i32> = World::new(&mut level, &mut ticks)
                .live_entities()
                .into_iter()
                .filter_map(|e| match &e.kind {
                    EntityKind::Item(item) => Some(item.stack.item),
                    _ => None,
                })
                .collect();
            drops.sort_unstable();
            let events: Vec<String> = level
                .game_event_listeners
                .observed
                .take()
                .unwrap_or_default()
                .into_iter()
                .map(|(event, at, _)| {
                    format!(
                        "{}@{},{},{}",
                        event.full_name(),
                        egg::SpawnEggDataCase::java_double(at.x),
                        egg::SpawnEggDataCase::java_double(at.y),
                        egg::SpawnEggDataCase::java_double(at.z),
                    )
                })
                .collect();
            let base_time = if name == "vehicle_die_boat_lava" {
                1002
            } else {
                1000
            };
            let mut sensor_frames = Vec::with_capacity(12);
            for i in 1..=12_i64 {
                let now = base_time + i;
                ticks.set_time(now);
                let _ = mc_bamboo_blocks::run_due_ticks(&mut level, &mut ticks, now);
                let _ = mc_bamboo_blocks::run_block_entity_tick(&mut level, &mut ticks);
                let world = World::new(&mut level, &mut ticks);
                let state = world.block_state(sensor);
                let phase = match state.get(SCULK_SENSOR_PHASE) {
                    SculkSensorPhase::Inactive => 0,
                    SculkSensorPhase::Active => 1,
                    SculkSensorPhase::Cooldown => 2,
                };
                let power = state.get(POWER);
                let freq = world
                    .block_entity::<SculkSensorEntity>(sensor)
                    .map(|entity| entity.last_frequency())
                    .unwrap_or(0);
                sensor_frames.push([phase, power, freq]);
            }
            (target_alive, drops, ours_sounds, events, sensor_frames)
        };

        if ours_target_alive != case.target_alive {
            self.mismatch(format!(
                "{name} targetAlive: official {}, bamboo {ours_target_alive}",
                case.target_alive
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

        if ours_sounds != case.sounds {
            self.mismatch(format!(
                "{name} sounds: official {:?}, bamboo {ours_sounds:?}",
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

        for (i, expected) in case.sensor_frames.iter().enumerate() {
            if ours_sensor_frames[i] != *expected {
                self.mismatch(format!(
                    "{name} sensor tick {}: official {expected:?}, bamboo {:?}",
                    i + 1,
                    ours_sensor_frames[i]
                ));
            }
            self.steps += 1;
        }
        println!("{name}: {} sensor ticks", case.sensor_frames.len());
    }

    /// 依附实体与盔甲架在幽匿催发体旁边被摧毁的对拍。
    ///
    /// Replay block-attached and armour-stand destruction beside a sculk catalyst.
    pub(super) fn replay_catalyst_attached(&mut self, case: &CatalystAttachedCase) {
        self.cases += 1;
        let name = case.name.as_str();
        let sample = mc_bamboo_game::boat_facts::replay_catalyst_attached(name);
        if sample.bloom != case.bloom {
            self.mismatch(format!(
                "{name} bloom: official {}, bamboo {}",
                case.bloom, sample.bloom
            ));
        }
        self.steps += 1;
        if sample.bloom_sounds != case.bloom_sounds {
            self.mismatch(format!(
                "{name} bloomSounds: official {}, bamboo {}",
                case.bloom_sounds, sample.bloom_sounds
            ));
        }
        self.steps += 1;
        if sample.cursors != case.cursors {
            self.mismatch(format!(
                "{name} cursors: official {:?}, bamboo {:?}",
                case.cursors, sample.cursors
            ));
        }
        self.steps += 1;
        // 8 刻后是否有幽匿方块蔓延（精确方块分布看随机源，这里验证有/无蔓延一致）。
        // Check whether sculk actually spread (exact layout depends on random seed).
        let official_spread = case.sculk_blocks > 0;
        let ours_spread = sample.sculk_blocks > 0;
        if ours_spread != official_spread {
            self.mismatch(format!(
                "{name} sculkSpread: official {} ({} blocks), bamboo {} ({} blocks)",
                official_spread, case.sculk_blocks, ours_spread, sample.sculk_blocks
            ));
        }
        self.steps += 1;
        println!(
            "{name}: bloom={} sounds={} cursors={} sculk_blocks={}",
            sample.bloom,
            sample.bloom_sounds,
            sample.cursors.len(),
            sample.sculk_blocks
        );
    }

    /// 嘎吱之心 `serverTick` 的白天 / `PersistenceRequired` / 距离超 34 格 / 玩家卡住对拍。
    ///
    /// Replay `CreakingHeartBlockEntity.serverTick` daytime, persistence, >34 distance,
    /// and `playerIsStuckInYou` branches.
    pub(super) fn replay_creaking_heart_tick(&mut self, case: &CreakingHeartTickCase) {
        use mc_bamboo_blocks::{
            BlockState,
            behaviour::misc::creaking_heart_entity::CreakingHeartEntity,
            entity::{
                Entity,
                mob::{MobEvent, MobType, creaking as mob_creaking},
            },
            state::{AXIS, CREAKING_HEART_STATE, CreakingHeartState},
        };
        use mc_bamboo_core::{Axis, BlockPos, Vec3};
        use mc_bamboo_data::{blocks, registries::particle_type};

        self.cases += 1;
        let name = case.name.as_str();
        let daytime = name.starts_with("creaking_heart_tick_daytime");
        let persistent = name == "creaking_heart_tick_daytime_persistent";
        let far = name == "creaking_heart_tick_far";
        let stuck = name.starts_with("creaking_heart_tick_player_stuck");
        let stuck_reset = name == "creaking_heart_tick_player_stuck_reset";

        let mut level = MobLevel {
            raid: None,
            blocks: Default::default(),
            random: LevelRandom::new(1),
            loot_sequences: mc_bamboo_loot::RandomSequences::new(0),
            looting: Vec::new(),
            rules: mc_bamboo_blocks::BlockGameRules::vanilla(),
            facts: ZombieFacts {
                difficulty: 2,
                clock: if daytime { 1000 } else { 12600 },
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
        for x in -2..=6 {
            for z in -2..=2 {
                level
                    .blocks
                    .insert(BlockPos::new(x, 60, z), BlockState(blocks::STONE));
            }
        }
        if far {
            for x in 33..=37 {
                for z in -2..=2 {
                    level
                        .blocks
                        .insert(BlockPos::new(x, 60, z), BlockState(blocks::STONE));
                }
            }
        }
        if stuck {
            for y in 61..=63 {
                level
                    .blocks
                    .insert(BlockPos::new(2, y, 0), BlockState(blocks::STONE));
                level
                    .blocks
                    .insert(BlockPos::new(4, y, 0), BlockState(blocks::STONE));
                level
                    .blocks
                    .insert(BlockPos::new(3, y, -1), BlockState(blocks::STONE));
                level
                    .blocks
                    .insert(BlockPos::new(3, y, 1), BlockState(blocks::STONE));
            }
        }
        let home = BlockPos::new(0, 64, 0);
        let heart_state = BlockState(blocks::CREAKING_HEART)
            .with(AXIS, Axis::Y)
            .with(CREAKING_HEART_STATE, CreakingHeartState::Awake);
        let log = BlockState(blocks::PALE_OAK_LOG).with(AXIS, Axis::Y);
        level.blocks.insert(home, heart_state);
        level.blocks.insert(home.above(), log);
        level.blocks.insert(home.below(), log);

        let mut heart = CreakingHeartEntity::new(home);
        let creaking_id = 1;
        let mut entity = Entity::by_mob_type(
            MobType::Creaking,
            Vec3::new(if far { 35.5 } else { 3.5 }, 61.0, 0.5),
        );
        entity.id = creaking_id;
        entity.random = JavaRandom::new(0x5EED_5EED);
        entity.y_rot = 0.0;
        entity.set_uuid(1_u128.to_be_bytes());
        entity.with_mob(|me, mob| {
            mob.y_head_rot = 0.0;
            mob.y_body_rot = 0.0;
            mob.persistence_required = persistent;
            mob_creaking::bind(mob, home);
            if let Some(brain) = mob.brain.as_mut() {
                brain.randomly_delay_start(&mut me.random);
                brain.seed_shuffles(me.random.state());
                for sensor in &mut brain.sensors {
                    sensor.time_to_tick = 1;
                }
            }
        });
        heart.set_creaking_info([0, 0, 0, 1], false);
        assert!(level.entities.admit_row(entity.split()));
        let _ = level.entities.take_spawn_snapshots();
        level.block_entities.insert(Box::new(heart));

        if stuck {
            let mut player = oracle_player_view(1025, Vec3::new(3.5, 61.0, 0.5), false);
            player.creative = true;
            player.game_mode = 1;
            player.look_direction = Vec3::view_vector(0.0, 90.0);
            level.players.push(player);
        }

        let mut ticks = BlockTicks::default();
        ticks.set_time(1000);
        for (i, expected) in case.frames.iter().enumerate() {
            let tick = i + 1;
            ticks.set_time(1000 + tick as i64);
            if stuck_reset {
                level.players[0].position = if (45..=70).contains(&tick) {
                    Vec3::new(8.5, 61.0, 0.5)
                } else {
                    Vec3::new(3.5, 61.0, 0.5)
                };
            }
            {
                let mut world = World::new(&mut level, &mut ticks);
                world.tick_entities();
                let _ = world.with_block_entity::<CreakingHeartEntity, _>(home, |be, world| {
                    be.server_tick(world)
                });
                let _ = world.drain_effects();
            }
            let mut crumble_particles = Vec::new();
            let mut death_sounds = 0;
            for (_, events) in level.entities.take_mob_events() {
                for ev in events {
                    match ev {
                        MobEvent::Particles {
                            particle, count, ..
                        } if particle == particle_type::BLOCK_CRUMBLE => {
                            crumble_particles.push(count);
                        }
                        MobEvent::Sound {
                            sound: "minecraft:entity.creaking.death",
                            ..
                        } => {
                            death_sounds += 1;
                        }
                        _ => {}
                    }
                }
            }

            let world = World::new(&mut level, &mut ticks);
            let heart_state_name = world
                .block_state(home)
                .try_get(CREAKING_HEART_STATE)
                .map(|v| v.name().to_owned())
                .unwrap_or_else(|| "air".to_owned());
            let bound = world
                .block_entity::<CreakingHeartEntity>(home)
                .is_some_and(|be| be.creaking_uuid().is_some());
            drop(world);
            let (present, tearing_down) = level
                .entities
                .get(creaking_id)
                .map(|e| {
                    let mob = e.kind.mob().expect("creaking");
                    (!e.removed, !e.removed && mob.creaking.tearing_down)
                })
                .unwrap_or((false, false));

            let ours = CreakingHeartTickFrame {
                heart_state: heart_state_name,
                bound,
                present,
                tearing_down,
                crumble_particles,
                death_sounds,
            };
            if ours != *expected {
                self.mismatch(format!(
                    "{name} tick {tick}: official {expected:?}, bamboo {ours:?}"
                ));
            }
            self.steps += 1;
        }
        println!("{name}: {} ticks", case.frames.len());
    }
}
