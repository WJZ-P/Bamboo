//! 试炼刷怪笼完整流程逐刻对拍：等玩家 → 激活刷怪 → 怪被打死 → 等待弹奖励 → 弹出 →
//! 冷却。逐刻比状态机（state/ominous）、`registered_players` / `current_mobs` 数量、
//! 冷却计时、刷出的怪（类型 + 精确位置）、弹出的奖励物品、世界事件（3011/3012/3013/
//! 3014）、展示用的下一份生成数据和世界随机源。
//!
//! Full-flow trial spawner parity: wait for players → spawn → kill the mob → wait for
//! reward ejection → eject → cooldown. Each tick compares the state machine
//! (state/ominous), the `registered_players` / `current_mobs` counts, cooldown timers,
//! the mobs spawned (type + exact position), the ejected items, the level events and
//! the next spawn data used for the display and the level random.

use std::collections::HashMap;

use mc_bamboo_blocks::{
    BlockEntities, BlockEvents, BlockState, BlockTicks, EntityStore, KindPublic, LevelRandom,
    World,
    behaviour::trial_spawner::{
        Config, FullConfig, StateData, TrialSpawner, TrialSpawnerBlockEntity, Weighted,
    },
    entity::ctx::PlayerView,
    state::TrialSpawnerState,
};
use mc_bamboo_core::{BlockPos, Vec3};
use mc_bamboo_nbt::Tag;
use serde::Deserialize;

use super::*;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct TrialSpawnerCase {
    name: String,
    pos: [i32; 3],
    other_pos: Option<[i32; 3]>,
    blocks: Vec<[i32; 4]>,
    player: [f64; 3],
    difficulty: i32,
    #[serde(deserialize_with = "super::spawner::read_entity_tag")]
    entity: Tag,
    total_mobs: i32,
    simultaneous_mobs: i32,
    #[serde(default)]
    added_per_player: i32,
    cooldown_length: i32,
    player_range: i32,
    #[serde(default = "default_item_spawner_ticks")]
    ticks_between_item_spawners: i64,
    #[serde(default)]
    bad_omen_tick: i32,
    kill_tick: i32,
    second_kill: i32,
    normal_key: Option<String>,
    ominous_key: Option<String>,
    #[serde(default)]
    mode_test: bool,
    inactive: bool,
    empty: bool,
    #[serde(default)]
    ominous_test: bool,
    #[serde(default)]
    multi_test: bool,
    frames: Vec<TrialSpawnerFrame>,
}

fn default_item_spawner_ticks() -> i64 {
    160
}

#[derive(Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
struct SecondSpawner {
    state: i32,
    ominous: bool,
    registered: i32,
    cooldown_ends_at: i64,
    next_mob_spawns_at: i64,
}

#[derive(Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
struct TrialSpawnerFrame {
    second: Option<SecondSpawner>,
    conversions: Vec<i32>,
    state: i32,
    next_entity: Option<String>,
    ominous: bool,
    registered: i32,
    mobs: i32,
    cooldown_ends_at: i64,
    next_mob_spawns_at: i64,
    total_mobs_spawned: i32,
    /// 本刻刷出的实体类型、精确位置、朝向和载具类型。
    ///
    /// Type, exact position, yaw and vehicle type of each new entity.
    spawned: Vec<[i64; 6]>,
    /// 这一刻生成的不祥物品生成器：`[item, x 位, y 位, z 位]`。
    ///
    /// The ominous item spawners created this tick as `[item, x bits, y bits, z bits]`.
    #[serde(default)]
    ominous_items: Vec<[i64; 4]>,
    /// 这一刻弹出的奖励：`[item, count]`。
    ///
    /// The rewards ejected this tick as `[item, count]`.
    ejected: Vec<[i32; 2]>,
    /// 世界事件：`[type, x, y, z, data]`。
    events: Vec<[i32; 5]>,
    /// 这一刻发出的游戏事件。
    ///
    /// Game events emitted this tick.
    #[serde(default)]
    game_events: Vec<String>,
    seed: i64,
}

fn state_ordinal(state: TrialSpawnerState) -> i32 {
    match state {
        TrialSpawnerState::Inactive => 0,
        TrialSpawnerState::WaitingForPlayers => 1,
        TrialSpawnerState::Active => 2,
        TrialSpawnerState::WaitingForRewardEjection => 3,
        TrialSpawnerState::EjectingReward => 4,
        TrialSpawnerState::Cooldown => 5,
    }
}

impl TrialSpawnerCase {
    fn level(&self, broken: &str) -> MobLevel {
        let mut player = PlayerView {
            main_arm_right: true,
            fall_flying: false,
            uuid: Some(((1_u128 << 64) | 2).to_be_bytes()),
            uid: (1 << 24) + 1024,
            yaw: 0.0,
            pitch: 0.0,
            position: Vec3::new(self.player[0], self.player[1], self.player[2]),
            delta: Vec3::default(),
            eye_height: 1.62,
            width: 0.6,
            height: 1.8,
            health: 20.0,
            look_direction: Vec3::view_vector(0.0, 0.0),
            gaze_disguise: false,
            piglin_safe_armor: false,
            alive: true,
            spectator: false,
            game_mode: if self.mode_test { 1 } else { 0 },
            mining_fatigue: None,
            creative: self.mode_test,
            sneaking: false,
            sprinting: false,
            swimming: false,
            invisible: false,
            flying: false,
            explosion_knockback_resistance: 0.0,
            armor_cover: 0.0,
            main_hand: 0,
            off_hand: 0,
            combat: Default::default(),
            effects: Default::default(),
            team: None,
            shoulder_left: None,
            shoulder_right: None,
        };
        if broken == "trial_spawner_far_player" {
            player.position = Vec3::new(self.player[0] + 30.0, self.player[1], self.player[2]);
        }
        let mut players = vec![player];
        if self.multi_test {
            let mut second = players[0];
            second.uuid = Some(((1_u128 << 64) | 3).to_be_bytes());
            second.uid = (1 << 24) + 1025;
            second.position = Vec3::new(1.5, 64.0, 0.5);
            players.push(second);
        }
        MobLevel {
            raid: None,
            blocks: self
                .blocks
                .iter()
                .map(|&[x, y, z, state]| (BlockPos::new(x, y, z), BlockState(state as u32)))
                .collect(),
            random: LevelRandom::new(1),
            loot_sequences: mc_bamboo_loot::RandomSequences::new(0),
            looting: Vec::new(),
            rules: mc_bamboo_blocks::BlockGameRules::vanilla(),
            facts: ZombieFacts {
                difficulty: self.difficulty,
                can_see_sky: true,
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
            poi: mc_bamboo_world::poi::PoiStore::new(),
            entities: EntityStore::new(),
            players,
            game: None,
            wrong_was_hurt: false,
            inhabited: HashMap::new(),
            mob_teams: HashMap::new(),
            short_hunger: false,
            ignore_bed_monsters: false,
            containers: Default::default(),
            container_open_counts: Default::default(),
            explosion_break: 0,
            shoulder: Default::default(),
        }
    }

    fn spawner(&self, broken: &str) -> TrialSpawner {
        if let (Some(normal), Some(ominous)) = (&self.normal_key, &self.ominous_key) {
            let tag = Tag::Compound(vec![
                ("normal_config".into(), Tag::String(normal.clone())),
                ("ominous_config".into(), Tag::String(ominous.clone())),
            ]);
            let mut spawner = TrialSpawner::read(&tag, TrialSpawnerState::Inactive, false);
            if broken == "trial_spawner_missing_registry" {
                spawner.config = FullConfig::default();
            }
            return spawner;
        }
        let mut entity = self.entity.clone();
        if broken == "trial_spawner_wrong_entity" {
            entity.merge_from(&Tag::Compound(vec![(
                "id".into(),
                Tag::String("minecraft:skeleton".into()),
            )]));
        }
        if broken == "trial_spawner_passengers"
            && let Tag::Compound(fields) = &mut entity
        {
            fields.retain(|(key, _)| key != "Passengers");
        }
        let spawn_data = Tag::Compound(vec![("entity".to_owned(), entity)]);
        let loot_tables_to_eject = if self.ominous_test {
            vec![
                Weighted::new("minecraft:spawners/trial_chamber/consumables".to_owned(), 1),
                Weighted::new("minecraft:spawners/trial_chamber/key".to_owned(), 1),
            ]
        } else {
            vec![Weighted::new(
                "minecraft:spawners/trial_chamber/key".to_owned(),
                1,
            )]
        };
        let normal = Config {
            spawn_range: 4,
            total_mobs: self.total_mobs as f32,
            simultaneous_mobs: self.simultaneous_mobs as f32,
            total_mobs_added_per_player: self.added_per_player as f32,
            simultaneous_mobs_added_per_player: self.added_per_player as f32,
            ticks_between_spawn: 40,
            spawn_potentials: if self.empty {
                Vec::new()
            } else {
                vec![Weighted::new(spawn_data, 1)]
            },
            loot_tables_to_eject,
            items_to_drop_when_ominous:
                "minecraft:spawners/trial_chamber/items_to_drop_when_ominous".to_owned(),
            ticks_between_item_spawners: self.ticks_between_item_spawners,
            raw: Tag::Compound(Vec::new()),
        };
        let config = FullConfig {
            normal: normal.clone(),
            ominous: normal,
            target_cooldown_length: if broken == "trial_spawner_long_cooldown" {
                self.cooldown_length + 1
            } else {
                self.cooldown_length
            },
            required_player_range: self.player_range,
            normal_raw: None,
            ominous_raw: None,
            pending_references: false,
        };
        TrialSpawner {
            state: if self.inactive {
                TrialSpawnerState::Inactive
            } else {
                TrialSpawnerState::WaitingForPlayers
            },
            ominous: false,
            config,
            data: StateData::default(),
        }
    }
}

impl Report {
    pub(super) fn replay_trial_spawner(&mut self, case: &TrialSpawnerCase) {
        let before = self.mismatches.len();
        self.cases += 1;
        let broken = self.break_test.clone().unwrap_or_default();
        let pos = BlockPos::new(case.pos[0], case.pos[1], case.pos[2]);
        let other = case.other_pos.map(|[x, y, z]| BlockPos::new(x, y, z));
        let mut level = case.level(&broken);
        let mut ticks = BlockTicks::default();
        ticks.set_time(1000);
        {
            let mut world = World::new(&mut level, &mut ticks);
            let spawner = case.spawner(&broken);
            world.set_block_entity(Box::new(TrialSpawnerBlockEntity::new(pos, spawner)));
            if let Some(pos) = other {
                world.set_block_entity(Box::new(TrialSpawnerBlockEntity::new(
                    pos,
                    case.spawner(&broken),
                )));
            }
        }
        let _ = level.entities.take_spawn_snapshots();

        for (index, expected) in case.frames.iter().enumerate() {
            let mut conversions = Vec::new();
            let mut ours_events: Vec<[i32; 5]> = Vec::new();
            let mut ours_game_events: Vec<String> = Vec::new();
            if index > 0 {
                ticks.set_time(1000 + index as i64);
                level.game_event_listeners.observed = Some(Vec::new());
                if case.mode_test {
                    if index == 41 {
                        level.players[0].creative = false;
                        level.players[0].spectator = true;
                        level.players[0].game_mode = 3;
                    } else if index == 81 {
                        level.players[0].creative = false;
                        level.players[0].spectator = false;
                        level.players[0].game_mode = 0;
                    }
                }
                if case.bad_omen_tick > 0 && index == case.bad_omen_tick as usize {
                    level.facts.trial_spawner_omen.1 = Some(1);
                }
                // 到点把已刷出的怪全部清掉，模拟被打死。
                // 改坏确认 `trial_spawner_no_kill`：故意不清怪，让状态机永远停在 active。
                if [case.kill_tick, case.second_kill].contains(&(index as i32))
                    && broken != "trial_spawner_no_kill"
                {
                    let doomed: Vec<i32> = level
                        .entities
                        .iter_public()
                        .filter(|public| {
                            matches!(&public.kind, KindPublic::Mob(_) | KindPublic::Boat(_))
                        })
                        .map(|public| public.uid)
                        .collect();
                    let mut world = World::new(&mut level, &mut ticks);
                    for uid in doomed {
                        world.remove_entity(uid);
                    }
                }
                {
                    let mut world = World::new(&mut level, &mut ticks);
                    world.tick_block_entities();
                    let effects = world.into_effects();
                    for effect in effects {
                        match effect {
                            mc_bamboo_blocks::Effect::LevelEvent {
                                event, pos, data, ..
                            } => {
                                ours_events.push([event, pos.x, pos.y, pos.z, data]);
                            }
                            mc_bamboo_blocks::Effect::TrialSpawnerTransformBadOmen {
                                duration,
                                ..
                            } => {
                                conversions.push(duration);
                                if other.is_some() && broken == "trial_spawner_double_omen" {
                                    conversions.push(duration);
                                }
                                level.facts.trial_spawner_omen = (true, None);
                            }
                            _ => {}
                        }
                    }
                }
                ours_game_events = level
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
            }
            let spawned_now = level.entities.take_spawn_snapshots();
            let mut spawned: Vec<[i64; 6]> = Vec::new();
            let mut ominous_items: Vec<[i64; 4]> = Vec::new();
            let mut ejected: Vec<[i32; 2]> = Vec::new();
            for public in &spawned_now {
                match &public.kind {
                    KindPublic::Mob(_) | KindPublic::Boat(_) => spawned.push([
                        i64::from(public.kind.entity_type()),
                        public.position.x.to_bits() as i64,
                        public.position.y.to_bits() as i64,
                        public.position.z.to_bits() as i64,
                        i64::from(public.yaw.to_bits() as i32),
                        public
                            .vehicle
                            .and_then(|uid| level.entities.public_at(uid))
                            .map_or(-1, |mount| i64::from(mount.kind.entity_type())),
                    ]),
                    KindPublic::OminousItemSpawner(stack) => ominous_items.push([
                        i64::from(stack.item),
                        public.position.x.to_bits() as i64,
                        public.position.y.to_bits() as i64,
                        public.position.z.to_bits() as i64,
                    ]),
                    KindPublic::Item { stack, .. } => ejected.push([stack.item, stack.count]),
                    _ => {}
                }
            }
            let spawner = level
                .block_entities
                .get::<TrialSpawnerBlockEntity>(pos)
                .map(|be| be.trial_spawner().clone())
                .unwrap_or_default();
            let second = other.and_then(|pos| {
                let spawner = level
                    .block_entities
                    .get::<TrialSpawnerBlockEntity>(pos)?
                    .trial_spawner();
                Some(SecondSpawner {
                    state: state_ordinal(spawner.state),
                    ominous: spawner.ominous,
                    registered: spawner.data.detected_players.len() as i32,
                    cooldown_ends_at: spawner.data.cooldown_ends_at,
                    next_mob_spawns_at: spawner.data.next_mob_spawns_at,
                })
            });
            let ours = TrialSpawnerFrame {
                second,
                conversions,
                state: state_ordinal(spawner.state),
                next_entity: spawner.data.next_spawn_data.as_ref().map(|data| {
                    use mc_bamboo_blocks::archive::field;
                    match field(data, "entity").and_then(|tag| field(tag, "id")) {
                        Some(Tag::String(id)) => id.clone(),
                        _ => String::new(),
                    }
                }),
                ominous: spawner.ominous,
                registered: spawner.data.detected_players.len() as i32,
                mobs: spawner.data.current_mobs.len() as i32,
                cooldown_ends_at: spawner.data.cooldown_ends_at,
                next_mob_spawns_at: spawner.data.next_mob_spawns_at,
                total_mobs_spawned: spawner.data.total_mobs_spawned,
                spawned,
                ominous_items,
                ejected,
                events: ours_events,
                game_events: ours_game_events,
                seed: level.random.source().seed(),
            };
            if ours != *expected {
                let mismatch = format!(
                    "{} tick {index}: official {expected:?}, bamboo {ours:?}",
                    case.name
                );
                self.mismatch(if broken.is_empty() {
                    mismatch
                } else {
                    format!("{broken}: {mismatch}")
                });
            }
            self.steps += 1;
        }
        self.label_break(
            before,
            &[
                ("trial_spawner_double_omen", "trial_spawner_shared_omen"),
                ("trial_spawner_missing_registry", "trial_spawner_registry_"),
                ("trial_spawner_far_player", "trial_spawner_"),
                ("trial_spawner_no_kill", "trial_spawner_"),
                ("trial_spawner_wrong_entity", "trial_spawner_"),
                ("trial_spawner_long_cooldown", "trial_spawner_"),
            ],
            &case.name,
        );
        println!("{}: {} ticks", case.name, case.frames.len());
    }
}
