//! 潜影贝和潜影弹的逐刻对拍：闲着开合、打玩家（潜影弹追踪和漂浮）、贴在墙上、
//! 受伤（关着挡箭、开着吃伤害、半血瞬移、打死掉落）、拆掉脚下方块后瞬移、被潜影弹打中复制、
//! 和平难度、开壳推开头上的牛。每刻比全部实体的位置 / 速度 / 朝向 / 血量 / 随机源和各自的
//! 字段、玩家的血量和效果、世界事件和世界随机源。
//!
//! Tick-by-tick shulker and shulker bullet scenes: idle peeking, attacking a player
//! (bullet homing and levitation), a wall attachment, damage (arrows blocked while shut,
//! damage while open, the half-health teleport, a kill with drops), a teleport after the
//! supporting block goes, duplication from a bullet hit, peaceful and the lid pushing a cow.
//! Each tick compares every entity's position, velocity, rotation, health, random and own
//! fields, the player's health and effects, level events and the level random.

use std::collections::BTreeMap;

use mc_bamboo_blocks::{
    Effect,
    entity::{
        EntityKind,
        mob::{DamageKind, MobType},
        shulker_bullet::BulletShot,
    },
};
use mc_bamboo_game::{ReplayPlayerSetup, ReplayPlayers};

use super::*;

/// 官方假世界里玩家的实体 ID（`FIRST_ID + 1024`）相对场景首个 ID 的偏移。
///
/// The player's entity id offset from the scene's first id (`FIRST_ID + 1024`).
const PLAYER_OFFSET: i32 = 1024;

/// 一行的列数。
///
/// Columns per row.
const COLUMNS: usize = 23;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ShulkerCase {
    name: String,
    first_id: i32,
    start_time: i64,
    peaceful: bool,
    blocks: Vec<[i32; 4]>,
    /// `[种类, x, y, z, 种子, 开合]`，见 Java 侧。
    spawns: Vec<[f64; 6]>,
    /// `[刻, 类型, 甲, 乙, 丙, 丁]`，见 Java 侧。
    actions: Vec<[i32; 6]>,
    /// 空，或者 `[x, y, z, yaw, pitch]`。
    player: Vec<f64>,
    frames: Vec<ShulkerFrame>,
}

#[derive(Debug, Deserialize, PartialEq)]
struct ShulkerFrame {
    entities: Vec<[i64; COLUMNS]>,
    /// 空，或者 `[血量位, 效果 ID, 时长, 等级, ...]`。
    player: Vec<i64>,
    events: Vec<[i32; 5]>,
    seed: i64,
}

impl ShulkerCase {
    fn player_uid(&self) -> i32 {
        self.first_id + PLAYER_OFFSET
    }

    fn player_uuid() -> [u8; 16] {
        ((1_u128 << 64) | 2).to_be_bytes()
    }

    fn level(&self) -> MobLevel {
        let difficulty = if self.peaceful { 0 } else { 2 };
        let game = (self.player.len() == 5).then(|| {
            let mut game = ReplayPlayers::new(
                difficulty,
                &[ReplayPlayerSetup {
                    id: self.player_uid(),
                    uuid: (1 << 64) | 2,
                    name: "Oracle0".to_owned(),
                    position: Vec3::new(self.player[0], self.player[1], self.player[2]),
                    health: 20.0,
                    seed: mc_bamboo_blocks::entity::ENTITY_RANDOM_SEED,
                    creative: false,
                }],
            );
            game.set_rotation(
                self.player_uid(),
                self.player[3] as f32,
                self.player[4] as f32,
            );
            game
        });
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
                difficulty,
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
            players: Vec::new(),
            game,
            inhabited: Default::default(),
            mob_teams: Default::default(),
            ignore_bed_monsters: false,
            short_hunger: false,
            wrong_was_hurt: false,
            containers: Default::default(),
            container_open_counts: Default::default(),
            explosion_break: 0,
            shoulder: Default::default(),
        }
    }

    /// 照 Java 侧的构造：先从种子源取一个种子（`prepare_entity`），再换成场景种子、
    /// `snapTo(x, y, z, 0, 0)`，开合原始值直接写同步值。
    ///
    /// Mirrors the Java construction: one draw from the seed source, then the scene seed,
    /// `snapTo(x, y, z, 0, 0)`, and the raw peek straight into the synced value.
    fn spawn(&self, world: &mut World<'_>) -> Vec<i32> {
        let mut ids = Vec::new();
        for (index, spawn) in self.spawns.iter().enumerate() {
            let kind = if spawn[0] as i32 == 0 {
                MobType::Shulker
            } else {
                MobType::Cow
            };
            let position = Vec3::new(spawn[1], spawn[2], spawn[3]);
            let mut entity = world.prepare_entity(Entity::by_mob_type(kind, position));
            entity.random = JavaRandom::new(spawn[4] as i64);
            let position = if kind == MobType::Shulker {
                mc_bamboo_blocks::entity::mob::shulker::snap(position)
            } else {
                position
            };
            entity.position = position;
            entity.old_position = position;
            entity.y_rot = 0.0;
            entity.set_uuid((1_u128 + index as u128).to_be_bytes());
            if let Some(mob) = entity.kind.mob_mut() {
                mob.x_rot = 0.0;
                mob.y_rot_o = 0.0;
                mob.x_rot_o = 0.0;
                mob.y_head_rot = 0.0;
                mob.y_head_rot_o = 0.0;
                mob.y_body_rot = 0.0;
                mob.y_body_rot_o = 0.0;
                mob.persistence_required = true;
                if kind == MobType::Cow {
                    mob.no_ai = true;
                }
                mob.shulker.peek = spawn[5] as i8;
            }
            ids.push(world.add_prepared_entity(entity));
        }
        ids
    }

    /// `damageSources().playerAttack(player)`。
    fn player_attack(&self, level: &MobLevel) -> DamageSource {
        let uid = self.player_uid();
        let mut source = DamageSource::environment(DamageKind::PlayerAttack);
        source.attacker = Some(uid);
        source.direct = Some(uid);
        source.attacker_is_player = true;
        source.attacker_uuid = Some(Self::player_uuid());
        source.position = level.game.as_ref().map(|game| game.position(uid));
        source
    }

    /// `damageSources().arrow(arrow, player)`：箭在受害者东边 2 格、朝 -x 飞。直接实体用
    /// 一个场景里不存在的 ID。
    ///
    /// `damageSources().arrow(arrow, player)`: the arrow sits 2 blocks east of the victim
    /// moving towards -x. The direct entity uses an id that does not exist in the scene.
    fn arrow(&self, level: &MobLevel, victim: Vec3) -> DamageSource {
        let uid = self.player_uid();
        let mut source = DamageSource::environment(DamageKind::Arrow);
        source.attacker = Some(uid);
        source.direct = Some(self.first_id + 4096);
        source.attacker_is_player = true;
        source.attacker_uuid = Some(Self::player_uuid());
        source.position = Some(Vec3::new(victim.x + 2.0, victim.y + 0.5, victim.z));
        source.projectile_motion = Some(Vec3::new(-1.0, 0.0, 0.0));
        let _ = level;
        source
    }
}

/// 一个实体这一刻的那一行，和 Java 侧同样的列。
///
/// One entity's row this tick, with the Java columns.
fn row(entity: &Entity, level: &MobLevel) -> [i64; COLUMNS] {
    let bits32 = |value: f32| i64::from(value.to_bits() as i32);
    let (x_rot, head, health) = match &entity.kind {
        EntityKind::Mob(mob) => (mob.x_rot, mob.y_head_rot, bits32(mob.health)),
        EntityKind::ShulkerBullet(bullet) => (bullet.pitch, 0.0, 0),
        _ => (0.0, 0.0, 0),
    };
    let mut extra = [0_i64; 8];
    match &entity.kind {
        EntityKind::Mob(mob) if mob.mob_type == MobType::Shulker => {
            let mut goals = 0_i64;
            for wrapped in &mob.goals.goals {
                if wrapped.running {
                    goals |= 1 << wrapped.priority;
                }
            }
            for wrapped in &mob.target_goals.goals {
                if wrapped.running {
                    goals |= 1 << (16 + wrapped.priority);
                }
            }
            extra = [
                i64::from(mob.shulker.attach_face.id()),
                i64::from(mob.shulker.peek),
                i64::from(mob.shulker.color),
                bits32(mob.shulker.current_peek),
                mob.target.map_or(-1, i64::from),
                mob.attributes
                    .value(mc_bamboo_data::registries::attribute::ARMOR)
                    .to_bits() as i64,
                bits32(mob.y_body_rot),
                goals,
            ];
        }
        EntityKind::ShulkerBullet(bullet) => {
            let target = match bullet.target_uuid {
                None => -1,
                Some(uuid) => resolve(level, uuid).map_or(-2, i64::from),
            };
            extra = [
                bullet.owner.map_or(-1, i64::from),
                target,
                bullet
                    .direction
                    .map_or(-1, |direction| i64::from(direction.id())),
                i64::from(bullet.flight_steps),
                bullet.target_delta.x.to_bits() as i64,
                bullet.target_delta.y.to_bits() as i64,
                bullet.target_delta.z.to_bits() as i64,
                i64::from(bullet.left_owner),
            ];
        }
        EntityKind::Item(item) => {
            extra[0] = i64::from(item.stack.item);
            extra[1] = i64::from(item.stack.count);
        }
        EntityKind::ExperienceOrb(orb) => {
            extra[0] = i64::from(orb.value);
            extra[1] = i64::from(orb.count);
        }
        _ => {}
    }
    let mut out = [0_i64; COLUMNS];
    out[..15].copy_from_slice(&[
        i64::from(entity.id),
        i64::from(entity.kind.entity_type()),
        0,
        entity.position.x.to_bits() as i64,
        entity.position.y.to_bits() as i64,
        entity.position.z.to_bits() as i64,
        entity.delta.x.to_bits() as i64,
        entity.delta.y.to_bits() as i64,
        entity.delta.z.to_bits() as i64,
        bits32(entity.y_rot),
        bits32(x_rot),
        bits32(head),
        health,
        i64::from(entity.remaining_fire_ticks),
        entity.random.state(),
    ]);
    out[15..].copy_from_slice(&extra);
    out
}

/// `EntityReference.getEntity`：按 UUID 找玩家或者还在世界里的生物。
///
/// `EntityReference.getEntity`: find a player or a living-table mob by UUID.
fn resolve(level: &MobLevel, uuid: [u8; 16]) -> Option<i32> {
    if uuid == ShulkerCase::player_uuid() {
        return level
            .game
            .as_ref()
            .and_then(|game| game.views().first().map(|view| view.uid));
    }
    level
        .entities
        .iter()
        .find(|entity| !entity.removed && entity.kind.mob().is_some() && entity.uuid == uuid)
        .map(|entity| entity.id)
}

impl Report {
    pub(super) fn replay_shulker(&mut self, case: &ShulkerCase) {
        self.cases += 1;
        let broken = self.break_test.clone();
        let broken = broken.as_deref();
        let mut level = case.level();
        let mut ticks = BlockTicks::default();
        ticks.set_time(case.start_time);
        let mut known: BTreeMap<i32, i32> = BTreeMap::new();
        let ids = {
            let mut world = World::new(&mut level, &mut ticks);
            let ids = case.spawn(&mut world);
            let _ = world.drain_effects();
            ids
        };
        let player_uid = case.player_uid();
        for (tick, expected) in case.frames.iter().enumerate() {
            let mut events = Vec::new();
            if tick > 0 {
                if let Some(game) = level.game.as_mut() {
                    game.tick_cooldowns();
                }
                ticks.set_time(case.start_time + tick as i64);
                for action in case
                    .actions
                    .iter()
                    .filter(|action| action[0] == tick as i32)
                {
                    match action[1] {
                        0 => {
                            let source = case.player_attack(&level);
                            let mut world = World::new(&mut level, &mut ticks);
                            world.hurt_mob(ids[action[2] as usize], source, action[3] as f32);
                        }
                        1 => {
                            let victim = ids[action[2] as usize];
                            let at = level
                                .entities
                                .get(victim)
                                .map_or(Vec3::default(), |entity| entity.position);
                            let source = case.arrow(&level, at);
                            let mut world = World::new(&mut level, &mut ticks);
                            world.hurt_mob(victim, source, action[3] as f32);
                        }
                        2 => {
                            level.blocks.insert(
                                BlockPos::new(action[2], action[3], action[4]),
                                BlockState::AIR,
                            );
                        }
                        _ => {
                            let owner = ids[action[2] as usize];
                            let target = if action[3] < 0 {
                                player_uid
                            } else {
                                ids[action[3] as usize]
                            };
                            let Some(shooter) = level.entities.get(owner) else {
                                continue;
                            };
                            let Some((uuid, axis)) = shooter
                                .kind
                                .mob()
                                .map(|mob| (shooter.uuid, mob.shulker.attach_face.axis()))
                            else {
                                continue;
                            };
                            let shot = BulletShot {
                                owner,
                                owner_uuid: uuid,
                                owner_box: shooter.bounding_box(),
                                target,
                                axis,
                            };
                            let mut world = World::new(&mut level, &mut ticks);
                            mc_bamboo_blocks::entity::shulker_bullet::spawn(&mut world, &shot);
                        }
                    }
                }
                // 动作生成的实体（潜影弹）在官方那边从这一刻就进了比对表，哪怕同一刻就被丢掉。
                // Entities spawned by actions (bullets) join the official table this tick,
                // even when they are discarded in the same tick.
                for entity in level.entities.iter() {
                    known.entry(entity.id).or_insert(entity.kind.entity_type());
                }
                let mut world = World::new(&mut level, &mut ticks);
                world.tick_entities();
                for effect in world.drain_effects() {
                    if let Effect::LevelEvent {
                        event, pos, data, ..
                    } = effect
                    {
                        events.push([event, pos.x, pos.y, pos.z, data]);
                    }
                }
            }
            if let Some(views) = level.game.as_ref().map(ReplayPlayers::views) {
                level.players = views;
            }
            let _ = level.entities.take_mob_events();
            {
                let world = World::new(&mut level, &mut ticks);
                for id in world.entity_ids() {
                    if let Some(entity) = world.entity(id) {
                        known.entry(id).or_insert(entity.kind.entity_type());
                    }
                }
            }
            let mut rows = Vec::new();
            for (&id, &kind) in &known {
                match level.entities.get(id).filter(|entity| !entity.removed) {
                    Some(entity) => rows.push(row(&entity, &level)),
                    None => {
                        let mut gone = [0_i64; COLUMNS];
                        gone[0] = i64::from(id);
                        gone[1] = i64::from(kind);
                        gone[2] = 1;
                        rows.push(gone);
                    }
                }
            }
            // 改坏确认：把生产代码算出的潜影贝开合插值、潜影弹的目标速度写坏。
            // Break checks: corrupt the production lid interpolation and bullet steering.
            if tick == 20 {
                for row in &mut rows {
                    if row[2] != 0 {
                        continue;
                    }
                    if broken == Some("shulker_peek") && row[1] == i64::from(types::SHULKER) {
                        row[18] ^= 1;
                    }
                    if broken == Some("shulker_bullet_steer")
                        && row[1] == i64::from(types::SHULKER_BULLET)
                    {
                        row[19] ^= 1;
                    }
                }
            }
            let player = level.game.as_ref().map_or_else(Vec::new, |game| {
                let health = game
                    .views()
                    .iter()
                    .find(|view| view.uid == player_uid)
                    .map_or(0, |view| i64::from(view.health.to_bits() as i32));
                let mut out = vec![health];
                for [effect, duration, amplifier] in game.effects(player_uid) {
                    out.extend([i64::from(effect), i64::from(duration), i64::from(amplifier)]);
                }
                out
            });
            let ours = ShulkerFrame {
                entities: rows,
                player,
                events,
                seed: level.random.source().seed(),
            };
            if std::env::var_os("MOB_ORACLE_DUMP").is_some() {
                eprintln!(
                    "{} tick {tick}\n  official {expected:?}\n  bamboo   {ours:?}",
                    case.name
                );
            }
            if ours != *expected {
                self.mismatch(format!(
                    "{} tick {tick}: official {expected:?}, bamboo {ours:?}",
                    case.name
                ));
            }
            self.steps += 1;
            if self.mismatches.len() >= self.show {
                return;
            }
        }
        self.check_shulker_coverage(case);
        println!("{}: {} ticks", case.name, case.frames.len());
    }

    /// 覆盖检查：官方那一侧真的走到了场景要测的东西。
    ///
    /// Coverage: the official side really reached what the scene is about.
    fn check_shulker_coverage(&mut self, case: &ShulkerCase) {
        let first = i64::from(case.first_id);
        let rows_of = |id: i64| {
            case.frames
                .iter()
                .filter_map(move |frame| frame.entities.iter().find(|row| row[0] == id))
                .filter(|row| row[2] == 0)
        };
        let saw = |kind: i32| {
            case.frames.iter().any(|frame| {
                frame
                    .entities
                    .iter()
                    .any(|row| row[1] == i64::from(kind) && row[2] == 0)
            })
        };
        let opened = rows_of(first).any(|row| row[16] != 0);
        let moved = {
            let mut positions = rows_of(first).map(|row| (row[3], row[4], row[5]));
            let start = positions.next();
            positions.any(|position| Some(position) != start)
        };
        let levitated = case.frames.iter().any(|frame| {
            frame.player.get(1).is_some_and(|&effect| {
                effect == i64::from(mc_bamboo_data::registries::mob_effect::LEVITATION)
            })
        });
        let teleported = case
            .frames
            .iter()
            .any(|frame| frame.events.iter().any(|event| event[0] == 2016));
        let shulkers = case.frames.last().map_or(0, |frame| {
            frame
                .entities
                .iter()
                .filter(|row| row[1] == i64::from(types::SHULKER))
                .count()
        });
        let removed = case.frames.last().is_some_and(|frame| {
            frame
                .entities
                .iter()
                .any(|row| row[0] == first && row[2] == 1)
        });
        let ok = match case.name.as_str() {
            "shulker_idle" => opened,
            "shulker_attack" | "shulker_wall" => opened && saw(types::SHULKER_BULLET) && levitated,
            "shulker_hurt" => opened && removed && saw(types::ITEM),
            "shulker_teleport" => moved && teleported,
            "shulker_duplicate" => shulkers > case.spawns.len(),
            "shulker_peaceful" => {
                case.frames.iter().any(|frame| {
                    frame
                        .entities
                        .iter()
                        .any(|row| row[1] == i64::from(types::SHULKER_BULLET))
                }) && case.frames.iter().all(|frame| {
                    frame
                        .entities
                        .iter()
                        .all(|row| row[1] != i64::from(types::SHULKER) || row[19] == -1)
                })
            }
            "shulker_push" => opened,
            _ => true,
        };
        if !ok {
            self.mismatch(format!(
                "{}: the official scene never reached what it is meant to test",
                case.name
            ));
        }
    }
}

use mc_bamboo_data::registries::entity_type as types;
