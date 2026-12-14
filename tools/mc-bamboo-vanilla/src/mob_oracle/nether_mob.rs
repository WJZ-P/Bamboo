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
        large_fireball::LargeFireball,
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
    /// 空，或者 `[刻, yaw 位, pitch 位]`：玩家在这一刻转头对准恶魂后左键（客户端输入）。
    ///
    /// Empty, or `[tick, yaw bits, pitch bits]`: the player turns to the ghast and punches
    /// on this tick (client input).
    punch: Vec<i64>,
    /// 每个场景实体的传感器起始延迟（按登记顺序），没有大脑的是空表。
    ///
    /// Each scene entity's sensor start delays (registration order); empty without a brain.
    #[serde(default)]
    sensors: Vec<Vec<i64>>,
    frames: Vec<NetherFrame>,
}

#[derive(Debug, Deserialize, PartialEq)]
struct NetherFrame {
    swings: Vec<String>,
    /// `[ID, 种类, 已移除, x, y, z, dx, dy, dz, yRot, xRot, yHeadRot, 血量位, 着火刻数,
    /// 随机源, 甲, 乙, 丙]`。
    entities: Vec<[i64; 18]>,
    /// 还活着的大脑生物的大脑快照 `[ID, 快照]`（格式同 `brain::dump`）。
    ///
    /// The brain dump of every living brain mob, `[id, dump]` (as in `brain::dump`).
    #[serde(default)]
    brains: Vec<(i64, String)>,
    /// 空，或者 `[血量位, 着火刻数]`；疣猪兽场景再加 `dx 位, dy 位, dz 位`。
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
            if spawn[0] as i32 == 3 {
                // 没有主人的大火球：`new LargeFireball(type, level)`、`snapTo`、
                // 速度是方向乘 0.1，再写爆炸威力。
                // An ownerless large fireball: `new LargeFireball(type, level)`, `snapTo`, the
                // direction times 0.1, then the explosion power.
                let mut fireball = LargeFireball::new();
                fireball.explosion_power = spawn[8] as i32;
                let mut entity = world.prepare_entity(Entity::new(
                    EntityKind::LargeFireball(Box::new(fireball)),
                    position,
                ));
                entity.random = JavaRandom::new(spawn[7] as i64);
                entity.position = position;
                entity.old_position = position;
                entity.y_rot = 0.0;
                entity.delta = Vec3::new(spawn[4], spawn[5], spawn[6])
                    .normalize()
                    .scale(0.1);
                ids.push(world.add_prepared_entity(entity));
                continue;
            }
            let kind = match spawn[0] as i32 {
                0 => MobType::Cow,
                1 => MobType::Blaze,
                4 => MobType::Hoglin,
                5 => MobType::Zoglin,
                6 => MobType::Piglin,
                _ => MobType::Ghast,
            };
            let mut entity = world.prepare_entity(Entity::by_mob_type(kind, position));
            entity.random = JavaRandom::new(spawn[7] as i64);
            entity.position = position;
            entity.old_position = position;
            entity.y_rot = 0.0;
            entity.delta = Vec3::new(spawn[4], spawn[5], spawn[6]);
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
            }
            // 疣猪兽 / 僵尸疣猪兽的参数位：1 幼年，2 免疫僵尸化，4 着火 100 刻。
            // Hoglin / zoglin parameter bits: 1 baby, 2 immune to zombification, 4 burning.
            if matches!(kind, MobType::Hoglin | MobType::Zoglin) {
                let param = spawn[8] as i32;
                if param & 1 != 0 {
                    mc_bamboo_blocks::entity::mob::hoglin::set_baby(&mut entity, true);
                }
                if param & 4 != 0 {
                    entity.remaining_fire_ticks = 100;
                }
                if let Some(mob) = entity.kind.mob_mut() {
                    mob.hoglin.immune_to_zombification = param & 2 != 0;
                }
            }
            // 猪灵的参数位：1 幼年，2 主手金剑，4 不免疫僵尸化。
            // Piglin parameter bits: 1 baby, 2 golden sword, 4 not immune to zombification.
            if kind == MobType::Piglin {
                let param = spawn[8] as i32;
                entity.with_mob(|me, mob| {
                    if param & 1 != 0 {
                        mc_bamboo_blocks::entity::mob::piglin::set_baby(me, mob, true);
                    }
                    if param & 2 != 0 {
                        mob.equipment.set(
                            mc_bamboo_protocol::packet::play::EquipmentSlot::MainHand,
                            ItemStack::new(mc_bamboo_data::items::GOLDEN_SWORD, 1),
                        );
                    }
                    mob.piglin.immune_to_zombification = param & 4 == 0;
                });
            }
            let state = entity.random.state();
            if let Some(mob) = entity.kind.mob_mut()
                && let Some(sensors) = self.sensors.get(index)
            {
                super::brain::setup(state, mob, sensors, 0, None);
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

    /// `nether_ghast_deflect`：官方那一刻恶魂的大火球离玩家眼睛不到 3 格，玩家转头左键；
    /// 这边同样要找得到这样一枚火球，返回它和玩家的视线。
    ///
    /// `nether_ghast_deflect`: on the official tick the ghast's fireball is within 3 blocks of
    /// the player's eyes and the player turns and punches; the same fireball must exist here.
    /// Returns it and the player's look.
    fn punch(&self, level: &MobLevel, ids: &[i32]) -> Option<(i32, Vec3)> {
        let ghast = ids.first().copied()?;
        let game = level.game.as_ref()?;
        let at = game.position(self.player_uid());
        let eye = Vec3::new(at.x, at.y + f64::from(1.62_f32), at.z);
        let fireball = level.entities.iter().find(|entity| {
            !entity.removed
                && matches!(&entity.kind, EntityKind::LargeFireball(fireball)
                    if fireball.core.owner == Some(ghast))
                && entity.position.distance_to_sqr(eye) < 9.0
        })?;
        let yaw = f32::from_bits(*self.punch.get(1)? as u32);
        let pitch = f32::from_bits(*self.punch.get(2)? as u32);
        Some((fireball.id, Vec3::view_vector(yaw, pitch)))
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
        EntityKind::LargeFireball(fireball) => (fireball.core.pitch, 0.0, 0),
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
        EntityKind::Mob(mob) if mob.mob_type == MobType::Ghast => {
            extra = [
                i64::from(mob.ghast.charging),
                i64::from(mob.ghast.explosion_power),
                i64::from(mob.ghast.float_duration),
            ];
        }
        EntityKind::SmallFireball(fireball) => {
            extra = [
                fireball.owner.map_or(-1, i64::from),
                i64::from(fireball.left_owner),
                fireball.acceleration_power.to_bits() as i64,
            ];
        }
        EntityKind::LargeFireball(fireball) => {
            extra = [
                fireball.core.owner.map_or(-1, i64::from),
                fireball.core.acceleration_power.to_bits() as i64,
                i64::from(fireball.explosion_power),
            ];
        }
        EntityKind::Mob(mob) if mob.mob_type == MobType::Hoglin => {
            extra = [
                i64::from(mob.hoglin.attack_animation),
                i64::from(mob.hoglin.time_in_overworld),
                i64::from(mob.aggressive)
                    | i64::from(mob.is_baby()) << 1
                    | i64::from(mob.hoglin.immune_to_zombification) << 2,
            ];
        }
        EntityKind::Mob(mob) if mob.mob_type == MobType::Piglin => {
            let main = mob
                .equipment
                .get(mc_bamboo_protocol::packet::play::EquipmentSlot::MainHand);
            extra = [
                entity.vehicle.map_or(-1, i64::from),
                if main.is_empty() {
                    0
                } else {
                    i64::from(main.item)
                },
                i64::from(mob.aggressive)
                    | i64::from(mob.is_baby()) << 1
                    | i64::from(mob.piglin.dancing) << 2
                    | i64::from(mob.piglin.immune_to_zombification) << 3,
            ];
        }
        EntityKind::Mob(mob) if mob.mob_type == MobType::Zoglin => {
            let nausea = mob
                .effects
                .get(mc_bamboo_data::registries::mob_effect::NAUSEA)
                .map_or(0, |effect| effect.duration);
            extra = [
                i64::from(mob.hoglin.attack_animation),
                i64::from(nausea),
                i64::from(mob.aggressive) | i64::from(mob.is_baby()) << 1,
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
        let environment = case.name.starts_with("nether_environment_");
        if environment {
            let broken = self.break_test.as_deref() == Some("nether_environment");
            level.facts.nether = !broken;
            level.facts.sea_level = 32;
            level.biome = Some(if case.name.ends_with("_lava") {
                mc_bamboo_data::registries::biome::NETHER_WASTES
            } else {
                mc_bamboo_data::registries::biome::SOUL_SAND_VALLEY
            });
            if broken {
                for state in level.blocks.values_mut() {
                    if state.is(mc_bamboo_data::blocks::SOUL_SOIL) {
                        *state = BlockState(mc_bamboo_data::blocks::STONE);
                    }
                }
            }
        }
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
                // 同一刻生成又被丢弃的实体（爆炸当场炸掉的掉落）也要报，和官方一侧的名单一致。
                // Entities born and discarded within the tick (drops a blast destroys at
                // once) are reported too, as on the official side.
                level.entities.log_departures(true);
                ticks.set_time(case.start_time + tick as i64);
                let hit = (case.name.starts_with("nether_hoglin_hit_") && tick == 1)
                    .then(|| case.player_attack(&level));
                let kill = (matches!(
                    case.name.as_str(),
                    "nether_blaze_kill"
                        | "nether_ghast_kill"
                        | "nether_hoglin_kill"
                        | "nether_zoglin_kill"
                ) && tick == 1)
                    .then(|| case.player_attack(&level));
                let punch = (case.punch.first() == Some(&(tick as i64)))
                    .then(|| case.punch(&level, &ids))
                    .flatten();
                let mut world = World::new(&mut level, &mut ticks);
                if let Some(mut source) = hit {
                    if self.break_test.as_deref() == Some("hoglin_ignore_hit") {
                        source.causing_living = false;
                    }
                    world.hurt_mob(ids[0], source, 1.0);
                }
                if let Some(source) = kill {
                    for (spawn, &id) in case.spawns.iter().zip(&ids) {
                        if matches!(spawn[0] as i32, 1 | 2 | 4 | 5) {
                            world.hurt_mob(id, source, 100.0);
                        }
                    }
                }
                if let Some((fireball, look)) = punch {
                    world.deflect_redirectable_projectile(
                        fireball,
                        player_uid,
                        ((1_u128 << 64) | 2).to_be_bytes(),
                        look,
                    );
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
            for gone in level.entities.log_departures(false) {
                known.entry(gone.id).or_insert(gone.kind.entity_type());
            }
            let swings = super::take_swings(&mut level);
            let world = World::new(&mut level, &mut ticks);
            for id in world.entity_ids() {
                if let Some(entity) = world.entity(id) {
                    known.entry(id).or_insert(entity.kind.entity_type());
                }
            }
            let mut rows = Vec::new();
            let mut thinking = Vec::new();
            for (&id, &kind) in &known {
                match world.entity(id).filter(|entity| !entity.removed) {
                    Some(entity) => {
                        rows.push(row(&entity));
                        if entity.kind.mob().is_some_and(|mob| mob.brain.is_some()) {
                            thinking.push(entity);
                        }
                    }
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
            let brains = thinking
                .iter()
                .map(|entity| (i64::from(entity.id), super::brain::dump(&level, entity)))
                .collect();
            let player = level.game.as_ref().map_or_else(Vec::new, |game| {
                let views = game.views();
                let view = views.iter().find(|view| view.uid == player_uid);
                let health = view.map_or(0, |view| i64::from(view.health.to_bits() as i32));
                let delta = view.map_or(Vec3::default(), |view| view.delta);
                let mut player = vec![health, i64::from(game.fire_ticks(player_uid))];
                // 只有疣猪兽场景比玩家速度，和 Java 一侧一致。
                // Only hoglin scenes compare the player's velocity, as on the Java side.
                if case.name.contains("hoglin") || case.name.contains("zoglin") {
                    player.extend([
                        delta.x.to_bits() as i64,
                        delta.y.to_bits() as i64,
                        delta.z.to_bits() as i64,
                    ]);
                }
                player
            });
            let ours = NetherFrame {
                swings,
                entities: rows,
                brains,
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
                    "{}{} tick {tick}: official {expected:?}, bamboo {ours:?}",
                    if self.break_test.as_deref() == Some("hoglin_ignore_hit") {
                        "hoglin_ignore_hit: "
                    } else if environment
                        && self.break_test.as_deref() == Some("nether_environment")
                    {
                        "nether_environment: "
                    } else {
                        ""
                    },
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
            "nether_environment_blaze_lava" | "nether_environment_blaze_soul" => {
                !health_changed(first) && charged && saw_type(types::SMALL_FIREBALL)
            }
            "nether_environment_ghast_lava" | "nether_environment_ghast_soul" => {
                !health_changed(first)
                    && saw_type(types::FIREBALL)
                    && (case.name.ends_with("_lava")
                        || case.frames.iter().any(|frame| {
                            frame
                                .blocks
                                .iter()
                                .any(|row| row[3] == i64::from(mc_bamboo_data::blocks::SOUL_FIRE))
                        }))
            }
            "nether_blaze_player" | "nether_blaze_high" => {
                charged && saw_type(types::SMALL_FIREBALL) && player_hurt
            }
            "nether_blaze_cow" => {
                charged && saw_type(types::SMALL_FIREBALL) && health_changed(first + 1)
            }
            "nether_blaze_melee" => player_hurt,
            "nether_blaze_water" => health_changed(first),
            "nether_blaze_kill" => removed(first) && saw_type(types::ITEM),
            "nether_ghast_player" => {
                saw_type(types::FIREBALL)
                    && player_hurt
                    && case.frames.iter().any(|f| !f.blocks.is_empty())
            }
            "nether_ghast_player_no_grief" => {
                saw_type(types::FIREBALL)
                    && player_hurt
                    && case.frames.iter().all(|frame| frame.blocks.is_empty())
            }
            // 恶魂被打回的火球当场打死，掉落同一刻就被这颗火球的爆炸炸掉，只看它生成过。
            // The returned fireball kills the ghast; its drops are destroyed by the same
            // fireball's blast that tick, so only check that one was born.
            "nether_ghast_deflect" => {
                saw_type(types::FIREBALL)
                    && removed(first)
                    && case.frames.iter().any(|frame| {
                        frame
                            .entities
                            .iter()
                            .any(|row| row[1] == i64::from(types::ITEM))
                    })
            }
            "nether_ghast_kill" => removed(first) && saw_type(types::ITEM),
            "nether_fireball_cow" => {
                health_changed(first) && case.frames.iter().any(|f| !f.blocks.is_empty())
            }
            "nether_fireball_cow_no_grief" => health_changed(first),
            "nether_hoglin_player" | "nether_hoglin_baby_player" | "nether_zoglin_player" => {
                player_hurt
            }
            "nether_hoglin_repellent" => {
                !player_hurt
                    && case.frames.iter().any(|frame| {
                        frame
                            .brains
                            .iter()
                            .any(|(_, dump)| dump.contains("pacified="))
                    })
            }
            "nether_hoglin_zombify" => saw_type(types::ZOGLIN) && removed(first),
            "nether_hoglin_hit_clear" | "nether_hoglin_hit_wall" | "nether_hoglin_hit_far" => {
                let target = format!("attack_target={}", case.player_uid());
                health_changed(first)
                    && case.frames[1]
                        .brains
                        .iter()
                        .any(|(id, dump)| *id == first && dump.contains(&target))
                        == case.name.ends_with("_clear")
            }
            "nether_hoglin_retaliate" => {
                let target = format!("attack_target={first}");
                health_changed(first)
                    && [first + 1, first + 2].iter().all(|hoglin| {
                        case.frames.iter().any(|frame| {
                            frame
                                .brains
                                .iter()
                                .any(|(id, dump)| id == hoglin && dump.contains(&target))
                        })
                    })
            }
            "nether_hoglin_baby_flee" => case.frames.iter().any(|frame| {
                frame
                    .brains
                    .iter()
                    .any(|(id, dump)| *id == first + 1 && dump.starts_with("avoid,"))
            }),
            "nether_hoglin_kill" => {
                removed(first) && saw_type(types::ITEM) && saw_type(types::EXPERIENCE_ORB)
            }
            "nether_zoglin_cow" => health_changed(first + 1),
            // 成年疣猪兽被猎死，猪灵记下「刚猎过」并庆祝过。
            // The adult hoglin is hunted down; a piglin remembers the hunt and celebrated.
            "nether_hoglin_piglin_hunt" => {
                let brains = |needle: &str| {
                    case.frames.iter().any(|frame| {
                        frame
                            .brains
                            .iter()
                            .any(|(id, dump)| *id <= first + 1 && dump.contains(needle))
                    })
                };
                removed(first + 2) && brains("hunted_recently") && brains("celebrate_location")
            }
            // 猪灵被成群的疣猪兽打退，进了 AVOID。
            // The piglin is beaten back by the herd and enters AVOID.
            "nether_hoglin_piglin_retreat" => case.frames.iter().any(|frame| {
                frame
                    .brains
                    .iter()
                    .any(|(id, dump)| *id == first && dump.starts_with("avoid,"))
            }),
            // 小猪灵骑上过小疣猪兽，后来又下来了。
            // The baby piglin rode the baby hoglin at some point and got off later.
            "nether_hoglin_piglin_ride" => {
                let riding: Vec<bool> = case
                    .frames
                    .iter()
                    .filter_map(|frame| frame.entities.iter().find(|row| row[0] == first))
                    .map(|row| row[2] == 0 && row[15] == first + 1)
                    .collect();
                let mounted = riding.iter().position(|&on| on);
                mounted.is_some_and(|at| riding[at..].iter().any(|&on| !on))
            }
            "nether_zoglin_kill" => removed(first) && saw_type(types::ITEM),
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
