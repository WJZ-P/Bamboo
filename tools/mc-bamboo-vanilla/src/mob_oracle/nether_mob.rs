//! 下界生物第二批（烈焰人、恶魂、大火球）的逐刻对拍：悬浮和闲逛、三连小火球打玩家和牛、
//! 近战、怕水、被玩家打死掉落。每刻比全部实体的位置 / 速度 / 朝向 / 血量 / 着火刻数 /
//! 随机源和各自的字段、玩家的血量和着火刻数、改过的方块、世界事件和世界随机源。
//!
//! Tick-by-tick scenes for the second batch of nether mobs (blaze, ghast, large fireball):
//! hovering and strolling, three-shot small fireballs at a player and a cow, melee, water
//! damage and a player kill with drops. Each tick compares every entity's position, velocity,
//! rotation, health, fire ticks, random and own fields, the player's health and fire ticks,
//! the changed blocks, level events and the level random.

use std::collections::BTreeMap;

use mc_bamboo_blocks::{
    Effect,
    entity::{
        EntityKind,
        mob::{DamageKind, MobType},
    },
};
use mc_bamboo_game::{ReplayPlayerSetup, ReplayPlayers};

use super::*;

/// 官方假世界里玩家的实体 ID（`FIRST_ID + 1024`）相对场景首个 ID 的偏移。
///
/// The player's entity id offset from the scene's first id (`FIRST_ID + 1024`).
const PLAYER_OFFSET: i32 = 1024;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct NetherMobCase {
    name: String,
    first_id: i32,
    start_time: i64,
    griefing: bool,
    blocks: Vec<[i32; 4]>,
    /// `[种类, x, y, z, dx, dy, dz, 种子, 参数]`，见 Java 侧。
    spawns: Vec<[f64; 9]>,
    /// 空，或者 `[x, y, z, yaw, pitch]`。
    player: Vec<f64>,
    frames: Vec<NetherFrame>,
}

#[derive(Debug, Deserialize, PartialEq)]
struct NetherFrame {
    /// `[ID, 种类, 已移除, x, y, z, dx, dy, dz, yRot, xRot, yHeadRot, 血量位, 着火刻数,
    /// 随机源, 甲, 乙, 丙]`。
    entities: Vec<[i64; 18]>,
    /// 空，或者 `[血量位, 着火刻数]`。
    player: Vec<i64>,
    /// 和开局不同的方块 `[x, y, z, 状态号]`，按坐标排序。
    blocks: Vec<[i64; 4]>,
    events: Vec<[i32; 5]>,
    seed: i64,
}

impl NetherMobCase {
    fn player_uid(&self) -> i32 {
        self.first_id + PLAYER_OFFSET
    }

    fn level(&self) -> MobLevel {
        let mut rules = mc_bamboo_blocks::BlockGameRules::vanilla();
        rules.mob_griefing = self.griefing;
        let game = (self.player.len() == 5).then(|| {
            let mut game = ReplayPlayers::new(
                2,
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
    /// `snapTo(x, y, z, 0, 0)`。
    ///
    /// Mirrors the Java construction: one draw from the seed source (`prepare_entity`),
    /// then the scene seed and `snapTo(x, y, z, 0, 0)`.
    fn spawn(&self, world: &mut World<'_>) -> Vec<i32> {
        let mut ids = Vec::new();
        for (index, spawn) in self.spawns.iter().enumerate() {
            let position = Vec3::new(spawn[1], spawn[2], spawn[3]);
            let kind = match spawn[0] as i32 {
                0 => MobType::Cow,
                _ => MobType::Blaze,
            };
            let mut entity = world.prepare_entity(Entity::by_mob_type(kind, position));
            entity.random = JavaRandom::new(spawn[7] as i64);
            entity.position = position;
            entity.old_position = position;
            entity.y_rot = 0.0;
            entity.delta = Vec3::new(spawn[4], spawn[5], spawn[6]);
            if let Some(mob) = entity.kind.mob_mut() {
                mob.uuid = (1_u128 + index as u128).to_be_bytes();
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
            }
            ids.push(world.add_prepared_entity(entity));
        }
        // 参数 1 的牛是第一只烈焰人的目标。
        // A cow with parameter 1 is the first blaze's target.
        let first_blaze = self
            .spawns
            .iter()
            .position(|spawn| spawn[0] as i32 == 1)
            .map(|index| ids[index]);
        for (index, spawn) in self.spawns.iter().enumerate() {
            if spawn[0] as i32 == 0
                && spawn[8] as i32 == 1
                && let Some(blaze) = first_blaze
            {
                let cow = ids[index];
                world.with_entity_mut(blaze, &mut |entity| {
                    if let Some(mob) = entity.kind.mob_mut() {
                        mob.target = Some(cow);
                    }
                });
            }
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
        source.attacker_uuid = Some(((1_u128 << 64) | 2).to_be_bytes());
        source.position = level
            .game
            .as_ref()
            .map(|game| game.position(uid))
            .or(Some(Vec3::new(
                self.player[0],
                self.player[1],
                self.player[2],
            )));
        source
    }
}

/// 一个实体这一刻的那一行，和 Java 侧同样的列。
///
/// One entity's row this tick, with the Java columns.
fn row(entity: &Entity) -> [i64; 18] {
    let bits32 = |value: f32| i64::from(value.to_bits() as i32);
    let (x_rot, head, health) = match &entity.kind {
        EntityKind::Mob(mob) => (mob.x_rot, mob.y_head_rot, bits32(mob.health)),
        EntityKind::SmallFireball(fireball) => (fireball.pitch, 0.0, 0),
        _ => (0.0, 0.0, 0),
    };
    let mut extra = [0_i64; 3];
    match &entity.kind {
        EntityKind::Mob(mob) if mob.mob_type == MobType::Blaze => {
            extra = [
                i64::from(mob.blaze.flags()),
                bits32(mob.blaze.allowed_height_offset),
                i64::from(mob.blaze.next_height_offset_change_tick),
            ];
        }
        EntityKind::SmallFireball(fireball) => {
            extra = [
                fireball.owner.map_or(-1, i64::from),
                i64::from(fireball.left_owner),
                fireball.acceleration_power.to_bits() as i64,
            ];
        }
        EntityKind::Item(item) => {
            extra = [i64::from(item.stack.item), i64::from(item.stack.count), 0];
        }
        EntityKind::ExperienceOrb(orb) => {
            extra = [i64::from(orb.value), i64::from(orb.count), 0];
        }
        _ => {}
    }
    [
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
        extra[0],
        extra[1],
        extra[2],
    ]
}

/// 和开局不同的方块，按坐标排序。
///
/// The blocks that differ from the start, sorted by position.
fn changed_blocks(initial: &HashMap<BlockPos, BlockState>, level: &MobLevel) -> Vec<[i64; 4]> {
    let mut out: Vec<[i64; 4]> = level
        .blocks
        .iter()
        .filter(|(pos, state)| initial.get(pos).copied().unwrap_or(BlockState::AIR) != **state)
        .map(|(pos, state)| {
            [
                i64::from(pos.x),
                i64::from(pos.y),
                i64::from(pos.z),
                i64::from(state.0),
            ]
        })
        .collect();
    out.sort_unstable();
    out
}

impl Report {
    pub(super) fn replay_nether_mob(&mut self, case: &NetherMobCase) {
        self.cases += 1;
        let mut level = case.level();
        let initial = level.blocks.clone();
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
                let kill = (case.name == "nether_blaze_kill" && tick == 1)
                    .then(|| case.player_attack(&level));
                let mut world = World::new(&mut level, &mut ticks);
                if let Some(source) = kill {
                    for (spawn, &id) in case.spawns.iter().zip(&ids) {
                        if spawn[0] as i32 == 1 {
                            world.hurt_mob(id, source, 100.0);
                        }
                    }
                }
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
            let world = World::new(&mut level, &mut ticks);
            for id in world.entity_ids() {
                if let Some(entity) = world.entity(id) {
                    known.entry(id).or_insert(entity.kind.entity_type());
                }
            }
            let mut rows = Vec::new();
            for (&id, &kind) in &known {
                match world.entity(id).filter(|entity| !entity.removed) {
                    Some(entity) => rows.push(row(&entity)),
                    None => {
                        let mut gone = [0_i64; 18];
                        gone[0] = i64::from(id);
                        gone[1] = i64::from(kind);
                        gone[2] = 1;
                        rows.push(gone);
                    }
                }
            }
            drop(world);
            let player = level.game.as_ref().map_or_else(Vec::new, |game| {
                let health = game
                    .views()
                    .iter()
                    .find(|view| view.uid == player_uid)
                    .map_or(0, |view| i64::from(view.health.to_bits() as i32));
                vec![health, i64::from(game.fire_ticks(player_uid))]
            });
            let ours = NetherFrame {
                entities: rows,
                player,
                blocks: changed_blocks(&initial, &level),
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
        self.check_nether_coverage(case);
        println!("{}: {} ticks", case.name, case.frames.len());
    }

    /// 覆盖检查：官方那一侧真的走到了场景要测的东西。
    ///
    /// Coverage: the official side really reached what the scene is about.
    fn check_nether_coverage(&mut self, case: &NetherMobCase) {
        use mc_bamboo_data::registries::entity_type as types;
        let saw_type = |kind: i32| {
            case.frames.iter().any(|frame| {
                frame
                    .entities
                    .iter()
                    .any(|row| row[1] == i64::from(kind) && row[2] == 0)
            })
        };
        let first = i64::from(case.first_id);
        let health_changed = |id: i64| {
            let healths: Vec<i64> = case
                .frames
                .iter()
                .filter_map(|frame| frame.entities.iter().find(|row| row[0] == id))
                .filter(|row| row[2] == 0)
                .map(|row| row[12])
                .collect();
            healths.windows(2).any(|pair| pair[0] != pair[1])
        };
        let player_hurt = case
            .frames
            .windows(2)
            .any(|pair| pair[0].player.first() != pair[1].player.first());
        let charged = case.frames.iter().any(|frame| {
            frame
                .entities
                .iter()
                .any(|row| row[1] == i64::from(types::BLAZE) && row[2] == 0 && row[15] == 1)
        });
        let removed = |id: i64| {
            case.frames
                .last()
                .is_some_and(|frame| frame.entities.iter().any(|row| row[0] == id && row[2] == 1))
        };
        let ok = match case.name.as_str() {
            "nether_blaze_player" | "nether_blaze_high" => {
                charged && saw_type(types::SMALL_FIREBALL) && player_hurt
            }
            "nether_blaze_cow" => {
                charged && saw_type(types::SMALL_FIREBALL) && health_changed(first + 1)
            }
            "nether_blaze_melee" => player_hurt,
            "nether_blaze_water" => health_changed(first),
            "nether_blaze_kill" => removed(first) && saw_type(types::ITEM),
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
