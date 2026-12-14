//! 铁傀儡 / 雪傀儡逐刻对拍：位置、速度、朝向、血量、随机源、着地、目标、元数据、
//! 脚下雪、新生成的实体和世界随机源。
//!
//! Golem per-tick comparison: motion, health, random, target, metadata, snow
//! trail, spawned entities and the level random seed.

use mc_bamboo_blocks::entity::{
    Entity, KindPublic,
    mob::{DamageSource, MobType},
};
use mc_bamboo_core::{Hand, Vec3};
use mc_bamboo_data::{items, registries::entity_type};
use mc_bamboo_protocol::item::ItemStack;

use super::*;

#[derive(Debug, Deserialize)]
pub(super) struct GolemPattern {
    name: String,
    frames: Vec<Vec<i64>>,
}

impl Report {
    pub(super) fn replay_golem_pattern(&mut self, case: &GolemPattern) {
        use mc_bamboo_data::blocks;
        let mut level = super::armor_stand::scene_level();
        let mut ticks = BlockTicks::default();
        let iron = case.name.contains("_iron");
        let material = if iron {
            blocks::IRON_BLOCK
        } else {
            blocks::SNOW_BLOCK
        };
        let cells = [
            (0, 64, material),
            (
                0,
                65,
                if case.name.ends_with("_incomplete") {
                    blocks::AIR
                } else {
                    material
                },
            ),
            (-1, 65, if iron { material } else { blocks::AIR }),
            (1, 65, if iron { material } else { blocks::AIR }),
            (
                -1,
                64,
                if case.name.ends_with("_obstructed") {
                    blocks::STONE
                } else {
                    blocks::AIR
                },
            ),
            (0, 66, blocks::CARVED_PUMPKIN),
        ];
        self.cases += 1;
        for (tick, expected) in case.frames.iter().enumerate() {
            ticks.set_time(1000 + tick as i64);
            if let Some((x, y, state)) = tick.checked_sub(1).and_then(|i| cells.get(i)).copied() {
                World::new(&mut level, &mut ticks).set_block(
                    BlockPos::new(x, y, 0),
                    BlockState(state),
                    3,
                );
            }
            let mut frame: Vec<i64> = cells
                .iter()
                .map(|(x, y, _)| i64::from(level.block_state(BlockPos::new(*x, *y, 0)).0))
                .collect();
            let ids = level.entities.ids();
            frame.push(ids.len() as i64);
            for uid in ids {
                let entity = level.entities.get(uid).unwrap();
                let mob = entity.kind.mob().unwrap();
                frame.extend([
                    i64::from(mob.mob_type.entity_type()),
                    entity.position.x.to_bits() as i64,
                    entity.position.y.to_bits() as i64,
                    entity.position.z.to_bits() as i64,
                    i64::from(
                        mob.mob_type == MobType::IronGolem && mob.iron_golem.is_player_created(),
                    ),
                    i64::from(mob.mob_type == MobType::SnowGolem && mob.snow_golem.has_pumpkin()),
                ]);
            }
            if &frame != expected {
                self.mismatch(format!(
                    "{} tick {tick}: official {expected:?}, bamboo {frame:?}",
                    case.name
                ));
            }
            self.steps += 1;
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct GolemCase {
    name: String,
    first_id: i32,
    blocks: Vec<[i32; 4]>,
    start: [f64; 3],
    iron: bool,
    prey: bool,
    player_id: i32,
    raining: bool,
    hot: bool,
    no_grief: bool,
    /// 整段刻循环的游戏事件（`名字@x,y,z|来源|状态`）。
    ///
    /// The whole tick loop's game events (`name@x,y,z|source|state`).
    game_events: Vec<String>,
    frames: Vec<GolemFrame>,
}

#[derive(Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
struct GolemFrame {
    motion: [i64; 8],
    state: [i32; 7],
    seed: i64,
    target: i32,
    prey: Option<[i64; 3]>,
    snow: i32,
    spawns: Vec<[i64; 3]>,
    level_seed: i64,
    /// 最近一次伤害的类型注册名，没受过伤是 `-`。
    ///
    /// The latest damage type's registry name, `-` when never hurt.
    damage: String,
}

impl GolemCase {
    fn level(&self) -> MobLevel {
        let mut level = MobLevel {
            raid: None,
            blocks: self
                .blocks
                .iter()
                .map(|&[x, y, z, state]| (BlockPos::new(x, y, z), BlockState(state as u32)))
                .collect(),
            random: LevelRandom::new(1),
            loot_sequences: mc_bamboo_loot::RandomSequences::new(0),
            looting: vec![0],
            rules: mc_bamboo_blocks::BlockGameRules {
                mob_griefing: !self.no_grief,
                ..mc_bamboo_blocks::BlockGameRules::vanilla()
            },
            facts: ZombieFacts {
                difficulty: 2,
                can_see_sky: true,
                bright_outside: true,
                monsters_burn: false,
                raining: self.raining,
                snow_golem_melts: self.hot,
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
            entities: Entities::with_next_id(self.first_id),
            players: vec![super::bat::player_view(self.player_id, [2.5, 64.0, 0.5])],
            game: None,
            inhabited: Default::default(),
            mob_teams: Default::default(),
            ignore_bed_monsters: false,
            short_hunger: false,
            wrong_was_hurt: false,
            containers: Default::default(),
            container_open_counts: Default::default(),
            explosion_break: 0,
            shoulder: Default::default(),
        };
        // 官方夹具的 `heightmap_y` 在这些方块世界里挡不住雨，统一注入。
        let _ = &mut level;
        level
    }

    fn spawn(&self, world: &mut World<'_>) -> (i32, Option<i32>) {
        let [x, y, z] = self.start;
        let kind = if self.iron {
            MobType::IronGolem
        } else {
            MobType::SnowGolem
        };
        let mut golem = Entity::by_mob_type(kind, Vec3::new(x, y, z));
        golem.old_position = Vec3::new(x, y, z);
        golem.y_rot = 0.0;
        if self.name.contains("player_created") {
            mc_bamboo_blocks::entity::mob::iron_golem::mark_player_created(
                golem.kind.mob_mut().unwrap(),
            );
        }
        let golem_id = world.spawn_entity(golem);
        let prey = self.prey.then(|| {
            let mut zombie = Entity::by_mob_type(MobType::Zombie, Vec3::new(3.5, 61.0, 0.5));
            zombie.y_rot = 0.0;
            zombie.with_mob(|_, mob| mob.no_ai = true);
            world.spawn_entity(zombie)
        });
        (golem_id, prey)
    }
}

/// 官方帧里「新生成的实体」：实体类型、物品 ID、速度三项。雪球在 Bamboo 里复用
/// `KindPublic::Egg`，但 `entity_type()` 已按 `ThrowableKind` 分派。
fn spawned_shapes(publics: &[mc_bamboo_blocks::entity::EntityPublic]) -> Vec<[i64; 3]> {
    let mut out = Vec::new();
    for public in publics {
        let (kind, item, count) = match &public.kind {
            KindPublic::Item { stack, .. } => (entity_type::ITEM, stack.item, stack.count),
            KindPublic::Egg(_) => (public.kind.entity_type(), 0, 1),
            _ => continue,
        };
        out.push([i64::from(kind), i64::from(item), i64::from(count)]);
    }
    out
}

fn golem_state(entity: &Entity) -> ([i64; 8], [i32; 7], i64, i32, u8) {
    let mob = entity.kind.mob().expect("a golem is a mob");
    let (p, v) = (entity.position, entity.delta);
    let flags = if mob.mob_type == MobType::IronGolem {
        mob.iron_golem.flags
    } else {
        mob.snow_golem.flags
    };
    (
        [
            p.x.to_bits() as i64,
            p.y.to_bits() as i64,
            p.z.to_bits() as i64,
            v.x.to_bits() as i64,
            v.y.to_bits() as i64,
            v.z.to_bits() as i64,
            i64::from(entity.y_rot.to_bits() as i32),
            i64::from(mob.x_rot.to_bits() as i32),
        ],
        [
            mob.health.to_bits() as i32,
            mob.hurt_time,
            mob.death_time,
            mob.no_action_time,
            i32::from(entity.on_ground),
            i32::from(entity.removed),
            i32::from(flags),
        ],
        entity.random.state(),
        mob.target.unwrap_or(-1),
        flags,
    )
}

impl Report {
    pub(super) fn replay_golem(&mut self, case: &GolemCase) {
        self.cases += 1;
        let broken = self.break_test.clone();
        let mut level = case.level();
        let mut ticks = BlockTicks::default();
        ticks.set_time(1000);
        let (golem_id, prey_id) = case.spawn(&mut World::new(&mut level, &mut ticks));
        level.game_event_listeners.observed = Some(Vec::new());
        let mut seen_snow = 0;
        let mut seen_spawns = 0;
        for (tick, expected) in case.frames.iter().enumerate() {
            if tick != 0 {
                ticks.set_time(1000 + tick as i64);
                let mut world = World::new(&mut level, &mut ticks);
                if case.name.ends_with("_repair") && tick == 2 {
                    world.hurt_mob(
                        golem_id,
                        DamageSource::environment(
                            mc_bamboo_blocks::entity::mob::DamageKind::Generic,
                        ),
                        40.0,
                    );
                }
                if case.name.ends_with("_death") && tick == 2 {
                    world.hurt_mob(
                        golem_id,
                        DamageSource::environment(
                            mc_bamboo_blocks::entity::mob::DamageKind::GenericKill,
                        ),
                        200.0,
                    );
                }
                if case.name.ends_with("_repair") && tick == 20 {
                    interact(
                        &mut world,
                        golem_id,
                        case.player_id,
                        ItemStack::new(items::IRON_INGOT, 1),
                        broken.as_deref() == Some("golem_repair"),
                    );
                }
                if case.name.ends_with("_shear") && tick == 5 {
                    interact(
                        &mut world,
                        golem_id,
                        case.player_id,
                        ItemStack::new(items::SHEARS, 1),
                        broken.as_deref() == Some("golem_shear"),
                    );
                }
                world.tick_entities();
            }
            let entity = level.entities.get(golem_id);
            let gone = entity.is_none();
            let (motion, state, seed, target, flags) = if let Some(entity) = &entity {
                golem_state(entity)
            } else {
                ([0; 8], [0; 7], 0, -1, 0)
            };
            // 死亡后只比还在不在，不再比状态数组（官方帧仍写最后一次血量）。
            if gone {
                if expected.state[5] == 0 {
                    self.mismatch(format!("{} tick {tick}: removed flag mismatch", case.name));
                }
            } else {
                let label = format!("{} tick {tick}", case.name);
                if motion != expected.motion {
                    self.mismatch(format!(
                        "{label} motion: official {:?}, bamboo {motion:?}",
                        expected.motion
                    ));
                }
                if state != expected.state {
                    self.mismatch(format!(
                        "{label} state: official {:?}, bamboo {state:?}",
                        expected.state
                    ));
                }
                if seed != expected.seed {
                    self.mismatch(format!(
                        "{label} seed: official {}, bamboo {seed}",
                        expected.seed
                    ));
                }
                if target != expected.target {
                    self.mismatch(format!(
                        "{label} target: official {}, bamboo {target}",
                        expected.target
                    ));
                }
                if flags != 0 && broken.as_deref() == Some("golem_flags") {
                    self.mismatch(format!("{label}: deliberate flag mismatch"));
                }
            }
            let prey = prey_id.and_then(|id| level.entities.get(id)).map(|entity| {
                let mob = entity.kind.mob().unwrap();
                [
                    entity.delta.y.to_bits() as i64,
                    i64::from(mob.health.to_bits() as i32),
                    entity.random.state(),
                ]
            });
            if prey != expected.prey {
                self.mismatch(format!(
                    "{} tick {tick} prey: official {:?}, bamboo {prey:?}",
                    case.name, expected.prey
                ));
            }
            let mut snow = (-1..=1_i32)
                .flat_map(|x| (-1..=1_i32).map(move |z| (x, z)))
                .filter(|&(x, z)| {
                    level
                        .blocks
                        .get(&BlockPos::new(x, 61, z))
                        .is_some_and(|state| state.is(mc_bamboo_data::blocks::SNOW))
                })
                .count() as i32;
            seen_snow = seen_snow.max(snow);
            // 改坏确认：关掉雪的落地，铺雪场景立刻不一致。
            if broken.as_deref() == Some("golem_snow") && snow > 0 {
                snow = 0;
            }
            if snow != expected.snow {
                self.mismatch(format!(
                    "{} tick {tick} snow: official {}, bamboo {snow}",
                    case.name, expected.snow
                ));
            }
            let spawns = spawned_shapes(&level.entities.take_spawn_snapshots());
            seen_spawns += spawns.len();
            if spawns != expected.spawns {
                self.mismatch(format!(
                    "{} tick {tick} spawns: official {:?}, bamboo {spawns:?}",
                    case.name, expected.spawns
                ));
            }
            let level_seed = level.random.source().seed();
            if level_seed != expected.level_seed {
                self.mismatch(format!(
                    "{} tick {tick} level random: official {}, bamboo {level_seed}",
                    case.name, expected.level_seed
                ));
            }
            if let Some(entity) = &entity {
                let damage = entity
                    .kind
                    .mob()
                    .and_then(|mob| mob.last_damage_source)
                    .map_or(std::borrow::Cow::Borrowed("-"), |source| source.kind.name());
                if damage != expected.damage {
                    self.mismatch(format!(
                        "{} tick {tick} damage type: official {}, bamboo {damage}",
                        case.name, expected.damage
                    ));
                }
            }
            self.steps += 1;
            if self.mismatches.len() >= self.show {
                return;
            }
        }
        let events: Vec<String> = level
            .game_event_listeners
            .observed
            .take()
            .unwrap_or_default()
            .into_iter()
            // 和 Java 一侧 `golemSceneEvent` 一样：只留没有来源或来源是傀儡、猎物、玩家的，
            // 去掉新生成的雪球首刻的 `PROJECTILE_SHOOT`（官方假世界不 tick 它们）。
            // Like `golemSceneEvent` on the Java side: keep events without a source or sourced
            // by the golem, the prey or the player, and drop the spawned snowballs' first-tick
            // `PROJECTILE_SHOOT` (vanilla's fake level never ticks them).
            .filter(|(event, _, context)| {
                *event != mc_bamboo_blocks::game_event::GameEvent::ProjectileShoot
                    && context.source_entity.is_none_or(|uid| {
                        uid == golem_id || uid == case.player_id || Some(uid) == prey_id
                    })
            })
            .map(|(event, at, context)| super::game_event_line(event, at, &context))
            .collect();
        if events != case.game_events {
            self.mismatch(format!(
                "{} game events: official {:?}, bamboo {events:?}",
                case.name, case.game_events
            ));
        }
        println!(
            "{}: {} ticks, {seen_snow} snow, {seen_spawns} spawns, {} game events",
            case.name,
            case.frames.len(),
            events.len()
        );
    }
}

fn interact(world: &mut World<'_>, id: i32, player: i32, held: ItemStack, wrong_item: bool) {
    let request = mc_bamboo_blocks::entity::mob::interact::MobInteractRequest {
        player_uid: player,
        player_uuid: ((1_u128 << 64) | 2).to_be_bytes(),
        hand: Hand::Main,
        held: if wrong_item {
            ItemStack::new(items::AIR, 1)
        } else {
            held
        },
        other_item: mc_bamboo_data::items::AIR,
        creative: false,
        position: Vec3::new(2.5, 64.0, 0.5),
        player_height: 1.8,
        sneaking: false,
        difficulty: 2,
        hit_pos: None,
        spectator: false,
    };
    world.interact_mob(id, &request);
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct GolemAttackRollCase {
    seed: i64,
    after_seed: i64,
    damage: i32,
}

impl Report {
    pub(super) fn replay_golem_attack_roll(&mut self, case: &GolemAttackRollCase) {
        self.cases += 1;
        self.steps += 1;
        let mut entity = Entity::by_mob_type(MobType::IronGolem, Vec3::new(0.5, 61.0, 0.5));
        entity.random = JavaRandom::new(case.seed);
        let mob = entity.kind.mob().unwrap().clone();
        let amount = mc_bamboo_blocks::entity::mob::iron_golem::attack_amount(&mut entity, &mob);
        if entity.random.state() != case.after_seed {
            self.mismatch(format!(
                "golem attack roll seed {}: official {}, bamboo {}",
                case.seed,
                case.after_seed,
                entity.random.state()
            ));
        }
        if amount.to_bits() as i32 != case.damage {
            self.mismatch(format!(
                "golem attack roll seed {}: official {}, bamboo {}",
                case.seed, case.damage, amount
            ));
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct GolemSaveCase {
    kind: i32,
    setup: i32,
    nbt: String,
    reloaded: String,
}

const SAVE_KEYS: &[&str] = &[
    "PlayerCreated",
    "Pumpkin",
    "anger_end_time",
    "angry_at",
    "Health",
    "attributes",
];

impl Report {
    pub(super) fn replay_golem_save(&mut self, case: &GolemSaveCase) {
        use mc_bamboo_blocks::entity::mob::nbt;
        self.cases += 1;
        self.steps += 1;
        let kind = if case.kind == 0 {
            MobType::IronGolem
        } else {
            MobType::SnowGolem
        };
        let label = format!("{kind:?} save setup {}", case.setup);
        let official = match mc_bamboo_nbt::parse_snbt(&case.nbt) {
            Ok(tag) => tag,
            Err(error) => {
                self.mismatch(format!("{label}: SNBT does not parse: {error:?}"));
                return;
            }
        };
        let mut entity = Entity::by_mob_type(kind, Vec3::default());
        if let Err(error) = nbt::load_into(&mut entity, &official) {
            self.mismatch(format!("{label}: load failed: {error:?}"));
            return;
        }
        let ours = match nbt::write_mob(&entity.split()) {
            Ok(tag) => tag,
            Err(error) => {
                self.mismatch(format!("{label}: save failed: {error:?}"));
                return;
            }
        };
        let reloaded = match mc_bamboo_nbt::parse_snbt(&case.reloaded) {
            Ok(tag) => tag,
            Err(error) => {
                self.mismatch(format!("{label}: reloaded SNBT does not parse: {error:?}"));
                return;
            }
        };
        for key in SAVE_KEYS {
            let expected = field(&reloaded, key);
            let actual = field(&ours, key);
            if expected != actual {
                self.mismatch(format!(
                    "{label} {key}: official {expected:?}, bamboo {actual:?}"
                ));
            }
        }
        println!("{label}: save round trip");
    }
}

fn field<'a>(tag: &'a mc_bamboo_nbt::Tag, key: &str) -> Option<&'a mc_bamboo_nbt::Tag> {
    match tag {
        mc_bamboo_nbt::Tag::Compound(entries) => entries
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value),
        _ => None,
    }
}
