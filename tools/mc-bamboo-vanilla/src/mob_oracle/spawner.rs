//! 刷怪笼对拍：逐刻比 `SpawnerBlockEntity.serverTick` 之后的倒计时、当前 `SpawnData` 的
//! 实体、这一轮刷出的实体（类型 + 位置）和世界随机源。场景覆盖玩家在范围内外、倒数、
//! `MaxNearbyEntities` 封顶、光照规则挡住、刷怪蛋改实体。
//!
//! Spawner comparison: each tick compares the countdown, the current `SpawnData`
//! entity, the mobs spawned this tick (type + position) and the level random after
//! `SpawnerBlockEntity.serverTick`.

use std::collections::HashMap;

use mc_bamboo_blocks::{
    BlockEntities, BlockEvents, BlockState, BlockTicks, EntityStore, LevelRandom, World,
    behaviour::machines::spawner::SpawnerBlockEntity,
    entity::{Entity, ctx::PlayerView, mob::MobType},
};
use mc_bamboo_core::{BlockPos, Vec3};
use mc_bamboo_nbt::Tag;

use super::*;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SpawnerCase {
    name: String,
    pos: [i32; 3],
    blocks: Vec<[i32; 4]>,
    player: [f64; 3],
    difficulty: i32,
    entity: String,
    delay: i32,
    pre_place: i32,
    nearby_type: i32,
    #[serde(deserialize_with = "read_entity_tag")]
    riders: Tag,
    block_light: i32,
    egg: bool,
    frames: Vec<SpawnerFrame>,
}

#[derive(Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
struct SpawnerFrame {
    delay: i32,
    entity: String,
    spawned: Vec<[i64; 6]>,
    level_seed: i64,
}

pub(super) fn read_entity_tag<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Tag, D::Error> {
    let raw = String::deserialize(input)?;
    mc_bamboo_nbt::parse_snbt(&raw).map_err(serde::de::Error::custom)
}

impl SpawnerCase {
    fn level(&self, broken: &str) -> MobLevel {
        MobLevel {
            raid: None,
            blocks: self
                .blocks
                .iter()
                .map(|&[x, y, z, state]| (BlockPos::new(x, y, z), BlockState(state as u32)))
                .collect::<HashMap<_, _>>(),
            random: LevelRandom::new(1),
            loot_sequences: mc_bamboo_loot::RandomSequences::new(0),
            looting: Vec::new(),
            rules: mc_bamboo_blocks::BlockGameRules::vanilla(),
            facts: ZombieFacts {
                difficulty: self.difficulty,
                // 地下刷怪笼：天空光 0、方块光按场景给；暗度 15 让怪物认为够黑。
                // An underground spawner: sky 0, the scene's block light; darken 15.
                sky_darken: 15,
                spawner_light: Some((
                    0,
                    if broken == "spawner_lit" {
                        0
                    } else {
                        self.block_light.max(0)
                    },
                )),
                ..ZombieFacts::default()
            },
            natural_spawn: None,
            biome: None,
            redstone: mc_bamboo_blocks::RedstoneMemory::default(),
            block_entities: BlockEntities::default(),
            block_events: BlockEvents::default(),
            poi: mc_bamboo_world::poi::PoiStore::new(),
            game_event_listeners: Default::default(),
            warden_warnings: Default::default(),
            darkness_ticks: 0,
            entities: EntityStore::new(),
            players: vec![PlayerView {
                main_arm_right: true,
                fall_flying: false,
                shoulder_left: None,
                shoulder_right: None,
                uuid: Some(((1_u128 << 64) | 2).to_be_bytes()),
                uid: (1 << 24) + 1024,
                yaw: 0.0,
                pitch: 0.0,
                position: Vec3::new(self.player[0], self.player[1], self.player[2]),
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
                combat: Default::default(),
                effects: Default::default(),
                team: None,
            }],
            game: None,
            wrong_was_hurt: false,
            containers: Default::default(),
            container_open_counts: Default::default(),
            explosion_break: 0,
            shoulder: Default::default(),
            inhabited: HashMap::new(),
            mob_teams: HashMap::new(),
            short_hunger: false,
            ignore_bed_monsters: false,
        }
    }
}

impl Report {
    pub(super) fn replay_spawner(&mut self, case: &SpawnerCase) {
        self.cases += 1;
        let broken = match self.break_test.as_deref() {
            Some("spawner_passengers") => "spawner_passengers",
            Some("spawner_boat") => "spawner_boat",
            Some("spawner_delay") => "spawner_delay",
            Some("spawner_lit") => "spawner_lit",
            Some("spawner_entity") => "spawner_entity",
            _ => "",
        };
        let pos = BlockPos::new(case.pos[0], case.pos[1], case.pos[2]);
        let mut level = case.level(broken);
        let mut ticks = BlockTicks::default();
        ticks.set_time(1000);
        {
            let mut world = World::new(&mut level, &mut ticks);
            let mut spawner = if broken != "spawner_passengers"
                && matches!(&case.riders, Tag::Compound(fields) if !fields.is_empty())
            {
                let raw = Tag::Compound(vec![
                    (
                        "SpawnData".into(),
                        Tag::Compound(vec![("entity".into(), case.riders.clone())]),
                    ),
                    ("SpawnPotentials".into(), Tag::List(Vec::new())),
                ]);
                SpawnerBlockEntity::read(pos, &raw)
            } else {
                SpawnerBlockEntity::new(pos)
            };
            // `spawner_entity` 改坏确认：故意把实体换成僵尸，让非僵尸场景的 `entity` /
            // `spawned` 类型对不上。
            let name = if broken == "spawner_entity" {
                MobType::Zombie.name()
            } else {
                case.entity.as_str()
            };
            spawner.set_entity_name(name, &world);
            spawner.set_delay_for_test(if broken == "spawner_delay" {
                case.delay + 1
            } else {
                case.delay
            });
            world.set_block_entity(Box::new(spawner));
            // 船与筏只参与计数，不与落点相交。
            // Boats and rafts count toward the limit without obstructing spawn boxes.
            for i in 0..case.pre_place {
                let x = 1.5 + f64::from(i % 3);
                let z = 1.5 + f64::from(i / 3);
                use mc_bamboo_data::registries::entity_type as types;
                let entity = match case.nearby_type {
                    types::ZOMBIE => Entity::by_mob_type(MobType::Zombie, Vec3::new(x, 64.0, z)),
                    kind => Entity::boat(
                        if broken == "spawner_boat" {
                            types::BAMBOO_RAFT
                        } else {
                            kind
                        },
                        Vec3::new(x, 68.0, z),
                    ),
                };
                world.spawn_entity(entity);
            }
        }
        // 预置的封顶实体不是「这一轮刷出来的」：官方放进 `tracked`，这里清掉出生快照。
        // The pre-filled cap entities are not spawned this tick: the official side puts
        // them in `tracked`, so drop their spawn snapshots here.
        let _ = level.entities.take_spawn_snapshots();
        for (index, expected) in case.frames.iter().enumerate() {
            if index > 0 {
                ticks.set_time(1000 + index as i64);
                let mut world = World::new(&mut level, &mut ticks);
                if case.egg && index == 1 {
                    let new_kind = MobType::Skeleton;
                    let _ =
                        world.with_block_entity::<SpawnerBlockEntity, _>(pos, |spawner, world| {
                            spawner.set_entity_id(new_kind, world);
                        });
                }
                world.tick_block_entities();
            }
            let added = level.entities.take_spawn_snapshots();
            let spawned = added
                .iter()
                .map(|public| {
                    let vehicle = public
                        .vehicle
                        .and_then(|uid| added.iter().position(|other| other.uid == uid));
                    [
                        i64::from(public.kind.entity_type()),
                        public.position.x.to_bits() as i64,
                        public.position.y.to_bits() as i64,
                        public.position.z.to_bits() as i64,
                        i64::from(public.yaw.to_bits() as i32),
                        vehicle.map_or(-1, |index| index as i64),
                    ]
                })
                .collect();
            let ours = SpawnerFrame {
                delay: level
                    .block_entities
                    .get::<SpawnerBlockEntity>(pos)
                    .map(|spawner| spawner.delay_for_test())
                    .unwrap_or_default(),
                entity: level
                    .block_entities
                    .get::<SpawnerBlockEntity>(pos)
                    .map(|spawner| spawner.entity_for_test())
                    .unwrap_or_default(),
                spawned,
                level_seed: level.random.source().seed(),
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
    }
}
