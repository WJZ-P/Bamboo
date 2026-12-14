//! 末影龙的对拍（多维度 D10，龙战第 2 期）。
//!
//! `DragonOracle.java` 在假末地里逐刻跑官方 `EnderDragon`：每个场景一行描述（地面方块、
//! `mob_griefing`、龙战、龙的起始状态和随机源、玩家、水晶），每刻一行（这一刻的动作，跑完以后
//! 龙的位置 / 速度 / 四个朝向 / 血量 / 阶段 / 转向 / 扇翅 / 撞墙 / 死亡计时 / 随机源 / 最近的水晶 /
//! 受伤计时、八个分体、世界事件、拆掉的方块、龙战通知、对玩家的伤害和推动、龙息弹和龙息云、累计
//! 经验）。这里照同样的输入在 [`DragonLevel`] 上重放 `mc_bamboo_blocks` 的龙，浮点按原始位比较。
//!
//! `--break-self-test` 把 Bamboo 一侧的结果改坏几处（龙的位置、阶段、随机源、拆掉的方块、
//! 龙战通知），确认都被抓到。
//!
//! Ender dragon oracle (multi-dimension D10): the official dragon ticked in a
//! fake end, Bamboo's replayed on the same inputs and compared bit for bit.

use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Read},
    process::{Command, Stdio},
};

use mc_bamboo_blocks::{
    BlockEntities, BlockEvents, BlockState, BlockTicks, Effect, EntityStore, EntityTables, Level,
    LevelRandom, LevelTables, World,
    entity::{
        Entities, Entity, EntityKind, EntityUid, JavaRandom,
        ctx::PlayerView,
        mob::{DamageSource, MobType, ender_dragon},
    },
};
use mc_bamboo_core::{BlockPos, ChunkPos, LightLayer, Vec3, sign::SignContent};
use mc_bamboo_protocol::item::ItemStack;
use serde_json::{Value, json};

use crate::oracle::collect_log;

const USAGE: &str = "usage: dragon-oracle <java> [--break-self-test] [--show N] [--only PREFIX]";
const DEFAULT_SHOW: usize = 8;
const MIN_Y: i32 = 0;
const MAX_Y: i32 = 255;
/// 官方一侧的游戏时间从 1000 开始，每刻先加一。
const START_TIME: i64 = 1000;

#[derive(Debug, Default)]
struct Report {
    checks: usize,
    mismatches: usize,
    shown: usize,
    show: usize,
    /// 每个场景第一处差异的刻（后面的差异多半是它带出来的）。
    first: Vec<String>,
}

impl Report {
    fn compare(&mut self, what: &str, official: &Value, bamboo: &Value) -> bool {
        self.checks += 1;
        if official == bamboo {
            return true;
        }
        self.mismatches += 1;
        if self.shown < self.show {
            self.shown += 1;
            eprintln!("{what}:\n  official {official}\n  bamboo   {bamboo}");
        }
        false
    }
}

/// Bamboo 一侧的改坏（`--break-self-test`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Break {
    /// 龙的 x 坐标加一个最小步长。
    Position,
    /// 阶段编号加一。
    Phase,
    /// 随机源多取一个数。
    Random,
    /// 丢掉第一处拆掉的方块。
    Blocks,
    /// 龙战通知的进度改成 1。
    Fight,
}

pub fn run(mut command: Command, args: &[&str]) -> Result<(), String> {
    let mut show = DEFAULT_SHOW;
    let mut break_self_test = false;
    let mut only: Option<String> = None;
    let mut rest = args.iter();
    while let Some(&arg) = rest.next() {
        match arg {
            "--break-self-test" => break_self_test = true,
            "--show" => {
                show = rest
                    .next()
                    .and_then(|value| value.parse().ok())
                    .ok_or(USAGE)?;
            }
            "--only" => only = Some(rest.next().ok_or(USAGE)?.to_string()),
            _ => return Err(USAGE.to_owned()),
        }
    }
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("cannot run java: {error}"))?;
    let log = collect_log(&mut child)?;
    let stdout = child.stdout.take().ok_or("java has no stdout")?;
    let lines = read_lines(stdout);
    let status = child
        .wait()
        .map_err(|error| format!("cannot wait for java: {error}"))?;
    let log = log.recv().unwrap_or_default().join("\n");
    if !status.success() {
        return Err(format!("DragonOracle.java failed: {status}\n{log}"));
    }
    let lines = lines.map_err(|error| format!("{error}\n{log}"))?;
    if break_self_test {
        let mut caught = Vec::new();
        for which in [
            Break::Position,
            Break::Phase,
            Break::Random,
            Break::Blocks,
            Break::Fight,
        ] {
            let mut report = Report::default();
            compare_all(&lines, &mut report, Some(which), only.as_deref())?;
            caught.push(format!("{which:?}={}", report.mismatches));
            if report.mismatches == 0 {
                return Err(format!("dragon break {which:?} was not caught"));
            }
        }
        println!("dragon break checks: {}", caught.join(" "));
        return Ok(());
    }
    let mut report = Report {
        show,
        ..Report::default()
    };
    let (scenes, ticks) = compare_all(&lines, &mut report, None, only.as_deref())?;
    for first in &report.first {
        eprintln!("first mismatch: {first}");
    }
    println!(
        "dragon: {scenes} scenes, {ticks} ticks, {} checks, {} mismatches",
        report.checks, report.mismatches
    );
    if report.mismatches > 0 {
        return Err(format!("{} mismatches", report.mismatches));
    }
    Ok(())
}

fn read_lines<R: Read>(reader: R) -> Result<Vec<Value>, String> {
    let mut out = Vec::new();
    for line in BufReader::new(reader).lines() {
        let line = line.map_err(|error| format!("cannot read java output: {error}"))?;
        let value: Value =
            serde_json::from_str(&line).map_err(|error| format!("bad JSON {line}: {error}"))?;
        if value["type"] == "end" {
            return Ok(out);
        }
        out.push(value);
    }
    Err("java output ended without an end line".to_owned())
}

/// 生物对拍沿用龙的完整帧比较，包括各部位、阶段、水晶和战斗事件。
/// Mob cases use the full dragon comparison, including parts, phases, crystals and fight events.
pub(super) fn compare_behavior(frames: &[Value], show: usize) -> Result<usize, String> {
    let mut report = Report {
        show,
        ..Report::default()
    };
    let (scenes, ticks) = compare_all(frames, &mut report, None, None)?;
    if scenes != 1 || ticks == 0 {
        return Err(format!(
            "expected one dragon scene, got {scenes} scenes and {ticks} ticks"
        ));
    }
    if report.mismatches != 0 {
        return Err(format!(
            "{} mismatches, first at {:?}",
            report.mismatches, report.first
        ));
    }
    Ok(ticks)
}

fn compare_all(
    lines: &[Value],
    report: &mut Report,
    broken: Option<Break>,
    only: Option<&str>,
) -> Result<(usize, usize), String> {
    let mut scenes = 0;
    let mut ticks = 0;
    let mut current: Option<Replay> = None;
    for line in lines {
        match line["type"].as_str() {
            Some("scene") => {
                let name = line["name"].as_str().unwrap_or_default();
                if only.is_some_and(|prefix| !name.starts_with(prefix)) {
                    current = None;
                    continue;
                }
                current = Some(Replay::start(line)?);
                scenes += 1;
            }
            Some("tick") => {
                let Some(replay) = current.as_mut() else {
                    continue;
                };
                replay.tick(line, report, broken)?;
                ticks += 1;
            }
            other => return Err(format!("unknown line type {other:?}")),
        }
    }
    Ok((scenes, ticks))
}

fn int(value: &Value) -> Result<i64, String> {
    value
        .as_i64()
        .ok_or_else(|| format!("not an integer: {value}"))
}

fn vec3_bits(value: &Value) -> Result<Vec3, String> {
    Ok(Vec3::new(
        f64::from_bits(int(&value[0])? as u64),
        f64::from_bits(int(&value[1])? as u64),
        f64::from_bits(int(&value[2])? as u64),
    ))
}

fn bits(value: f64) -> i64 {
    value.to_bits() as i64
}

fn fbits(value: f32) -> i64 {
    i64::from(value.to_bits() as i32)
}

/// 一个场景的重放状态。
struct Replay {
    name: String,
    level: DragonLevel,
    ticks: BlockTicks,
    dragon: EntityUid,
    players: Vec<EntityUid>,
    crystals: Vec<EntityUid>,
    index: usize,
    /// 这个场景已经报过第一处差异。
    reported: bool,
    /// 最近一次看到的龙。
    last: Option<Entity>,
}

impl Replay {
    fn start(line: &Value) -> Result<Self, String> {
        let name = line["name"].as_str().unwrap_or_default().to_owned();
        let mut blocks = HashMap::new();
        for entry in line["blocks"].as_array().ok_or("scene without blocks")? {
            blocks.insert(
                BlockPos::new(
                    int(&entry[0])? as i32,
                    int(&entry[1])? as i32,
                    int(&entry[2])? as i32,
                ),
                BlockState(int(&entry[3])? as u32),
            );
        }
        let mut rules = mc_bamboo_blocks::BlockGameRules::vanilla();
        rules.mob_griefing = line["griefing"].as_bool().unwrap_or(true);
        let dragon = &line["dragon"];
        let dragon_id = int(&dragon["id"])? as i32;
        let uuid = {
            let mut uuid = [0_u8; 16];
            uuid[15] = 77;
            uuid
        };
        let fight = match line.get("fight") {
            Some(Value::Array(values)) => Some(ender_dragon::FightView {
                dragon_uuid: Some(uuid),
                alive_crystals: int(&values[0])? as i32,
                previously_killed: values[1].as_bool().unwrap_or(false),
            }),
            _ => None,
        };
        let mut players = Vec::new();
        let mut player_uids = Vec::new();
        for (index, entry) in line["players"]
            .as_array()
            .ok_or("scene without players")?
            .iter()
            .enumerate()
        {
            let uid = int(&entry[4])? as i32;
            player_uids.push(uid);
            players.push(player_view(
                uid,
                index,
                vec3_bits(entry)?,
                entry[3].as_bool().unwrap_or(false),
            ));
        }
        let mut level = DragonLevel {
            blocks,
            random: LevelRandom::new(1),
            rules,
            block_entities: BlockEntities::default(),
            block_events: BlockEvents::default(),
            redstone: mc_bamboo_blocks::RedstoneMemory::default(),
            entities: Entities::with_next_id(dragon_id),
            players,
            fight,
            writes: Vec::new(),
            pushes: Vec::new(),
        };
        let mut ticks = BlockTicks::default();
        ticks.set_time(START_TIME);
        let position = vec3_bits(&dragon["position"])?;
        let y_rot = f32::from_bits(int(&dragon["yRot"])? as u32);
        let phase = int(&dragon["phase"])? as i32;
        let health = f32::from_bits(int(&dragon["health"])? as u32);
        let seed = int(&dragon["seed"])?;
        let bound = dragon["bound"].as_bool().unwrap_or(false);
        let crystals = line["crystals"]
            .as_array()
            .ok_or("scene without crystals")?
            .clone();
        let mut crystal_uids = Vec::new();
        let uid = {
            let mut world = World::new(&mut level, &mut ticks);
            let uid = world.spawn_entity(Entity::by_mob_type(MobType::EnderDragon, position));
            if uid != dragon_id {
                return Err(format!("{name}: dragon got id {uid}, official {dragon_id}"));
            }
            world.with_entity_mut(uid, &mut |entity| {
                entity.position = position;
                entity.old_position = position;
                entity.y_rot = y_rot;
                entity.random = JavaRandom::from_state(seed);
                entity.with_mob(|me, mob| {
                    me.set_uuid(uuid);
                    mob.x_rot = 0.0;
                    mob.y_rot_o = y_rot;
                    mob.y_head_rot = y_rot;
                    mob.y_body_rot = y_rot;
                    mob.health = health;
                    ender_dragon::phases::set_phase_quiet(&mut mob.dragon, phase);
                    if bound {
                        mob.dragon.fight = fight.map(|view| ender_dragon::FightLink {
                            alive_crystals: view.alive_crystals,
                            previously_killed: view.previously_killed,
                        });
                    }
                });
            });
            for crystal in &crystals {
                let at = vec3_bits(crystal)?;
                let id = world.spawn_entity(mc_bamboo_blocks::entity::end_crystal::entity(at));
                if i64::from(id) != int(&crystal[3])? {
                    return Err(format!("{name}: crystal got id {id}"));
                }
                crystal_uids.push(id);
            }
            uid
        };
        let _ = level.entities.take_spawn_snapshots();
        Ok(Self {
            name,
            level,
            ticks,
            dragon: uid,
            players: player_uids,
            crystals: crystal_uids,
            index: 0,
            reported: false,
            last: None,
        })
    }

    fn player_index(&self, uid: EntityUid) -> i64 {
        self.players
            .iter()
            .position(|&player| player == uid)
            .map_or(-1, |index| index as i64)
    }

    fn tick(
        &mut self,
        line: &Value,
        report: &mut Report,
        broken: Option<Break>,
    ) -> Result<(), String> {
        let index = self.index;
        self.index += 1;
        self.ticks.set_time(START_TIME + index as i64 + 1);
        let mut actions = Vec::new();
        let mut effects = Vec::new();
        for action in line["actions"].as_array().ok_or("tick without actions")? {
            match action[0].as_str() {
                Some("move") => {
                    let player = int(&action[1])? as usize;
                    let at = Vec3::new(
                        f64::from_bits(int(&action[2])? as u64),
                        f64::from_bits(int(&action[3])? as u64),
                        f64::from_bits(int(&action[4])? as u64),
                    );
                    self.level.players[player].position = at;
                    actions.push(action.clone());
                }
                Some("attack") => {
                    let player = int(&action[1])? as usize;
                    let part = int(&action[2])? as i32;
                    let amount = f32::from_bits(int(&action[3])? as u32);
                    let view = self.level.players[player];
                    let source = DamageSource::player(view.uid, view.position, view.creative);
                    let mut world = World::new(&mut self.level, &mut self.ticks);
                    let hurt = world.hurt_mob(self.dragon + 1 + part, source, amount);
                    effects.extend(world.drain_effects());
                    actions.push(json!(["attack", player, part, int(&action[3])?, hurt]));
                }
                Some("crystal") => {
                    let index = int(&action[1])? as usize;
                    let player = int(&action[2])?;
                    let crystal = self.crystals[index];
                    let attacker = usize::try_from(player)
                        .ok()
                        .map(|player| self.level.players[player].uid);
                    if let Some(fight) = &mut self.level.fight {
                        fight.alive_crystals -= 1;
                    }
                    let mut world = World::new(&mut self.level, &mut self.ticks);
                    let at = world
                        .entity(crystal)
                        .map_or(Vec3::default(), |entity| entity.position);
                    world.remove_entity(crystal);
                    ender_dragon::on_crystal_destroyed(
                        &mut world,
                        self.dragon,
                        crystal,
                        BlockPos::containing(at),
                        at,
                        attacker,
                    );
                    effects.extend(world.drain_effects());
                    actions.push(action.clone());
                }
                other => return Err(format!("unknown action {other:?}")),
            }
        }
        let kept = {
            let mut world = World::new(&mut self.level, &mut self.ticks);
            let kept = world.tick_entities_kept();
            effects.extend(world.drain_effects());
            kept
        };
        // 龙离表以后官方一侧还拿着它（不再 tick），这里接着用离表那一刻的样子。
        // After removal the official side keeps the dragon object untouched.
        if let Some(dragon) = kept
            .into_iter()
            .find(|entity| entity.id == self.dragon)
            .or_else(|| self.level.entities.get(self.dragon))
        {
            self.last = Some(dragon);
        }
        let dragon = self.last.clone();
        let _ = self.level.entities.take_spawn_snapshots();
        let label = format!("{} tick {index}", self.name);
        let mut ok = report.compare(
            &format!("{label} actions"),
            &line["actions"],
            &Value::Array(actions),
        );
        let (frame, parts) = frame(dragon.as_ref(), broken);
        ok &= report.compare(&format!("{label} dragon"), &line["dragon"], &frame);
        ok &= report.compare(&format!("{label} parts"), &line["parts"], &parts);
        let events = self.events(&effects, broken);
        for kind in ["fight", "hurt", "push", "level", "global", "set"] {
            let official: Vec<Value> = line["events"]
                .as_array()
                .ok_or("tick without events")?
                .iter()
                .filter(|event| event[0] == kind)
                .cloned()
                .collect();
            let ours: Vec<Value> = events
                .iter()
                .filter(|event| event[0] == kind)
                .cloned()
                .collect();
            ok &= report.compare(
                &format!("{label} {kind}"),
                &Value::Array(official),
                &Value::Array(ours),
            );
        }
        ok &= report.compare(
            &format!("{label} entities"),
            &line["entities"],
            &self.entities(),
        );
        ok &= report.compare(
            &format!("{label} xp"),
            &line["xp"],
            &json!(self.experience()),
        );
        if !ok && !self.reported {
            self.reported = true;
            report.first.push(label);
        }
        Ok(())
    }

    /// 这一刻的事件，格式和官方一侧一样。
    fn events(&mut self, effects: &[Effect], broken: Option<Break>) -> Vec<Value> {
        let mut out = Vec::new();
        for effect in effects {
            match effect {
                Effect::EnderDragonUpdated { progress, .. } => {
                    let progress = if broken == Some(Break::Fight) {
                        1.0
                    } else {
                        *progress
                    };
                    out.push(json!(["fight", fbits(progress), false]));
                }
                Effect::EnderDragonKilled { progress, .. } => {
                    out.push(json!(["fight", fbits(*progress), true]));
                }
                Effect::HurtPlayer {
                    target,
                    source,
                    amount,
                } => {
                    let name = source.kind.name();
                    let kind = name.trim_start_matches("minecraft:");
                    out.push(json!([
                        "hurt",
                        self.player_index(*target),
                        kind,
                        fbits(*amount)
                    ]));
                }
                Effect::LevelEvent {
                    event, pos, data, ..
                } => out.push(json!(["level", event, pos.x, pos.y, pos.z, data])),
                Effect::GlobalLevelEvent { event, pos, data } => {
                    out.push(json!(["global", event, pos.x, pos.y, pos.z, data]));
                }
                _ => {}
            }
        }
        for (target, push) in std::mem::take(&mut self.level.pushes) {
            out.push(json!([
                "push",
                self.player_index(target),
                bits(push.x),
                bits(push.y),
                bits(push.z)
            ]));
        }
        let mut writes = std::mem::take(&mut self.level.writes);
        if broken == Some(Break::Blocks) && !writes.is_empty() {
            writes.remove(0);
        }
        for (pos, state) in writes {
            out.push(json!(["set", pos.x, pos.y, pos.z, state.0]));
        }
        out
    }

    /// 龙息弹和龙息云，按进表顺序。
    fn entities(&self) -> Value {
        let mut out = Vec::new();
        for entity in self.level.entities.iter() {
            match &entity.kind {
                EntityKind::DragonFireball(_) => out.push(json!([
                    "fireball",
                    bits(entity.position.x),
                    bits(entity.position.y),
                    bits(entity.position.z),
                    bits(entity.delta.x),
                    bits(entity.delta.y),
                    bits(entity.delta.z)
                ])),
                EntityKind::AreaEffectCloud(cloud) => out.push(json!([
                    "cloud",
                    bits(entity.position.x),
                    bits(entity.position.y),
                    bits(entity.position.z),
                    fbits(cloud.radius),
                    cloud.duration,
                    cloud.owner.is_some()
                ])),
                _ => {}
            }
        }
        Value::Array(out)
    }

    /// 场上经验球的总经验（`value × count`）。
    fn experience(&self) -> i64 {
        self.level
            .entities
            .iter()
            .map(|entity| match &entity.kind {
                EntityKind::ExperienceOrb(orb) => i64::from(orb.value) * i64::from(orb.count),
                _ => 0,
            })
            .sum()
    }
}

/// 龙这一刻的样子，和官方 `dragonFrame` 同序；龙这一刻离表时用离表前最后的状态。
fn frame(entity: Option<&Entity>, broken: Option<Break>) -> (Value, Value) {
    let Some(entity) = entity else {
        return (json!(null), json!(null));
    };
    let EntityKind::Mob(mob) = &entity.kind else {
        return (json!(null), json!(null));
    };
    let mut random = entity.random;
    if broken == Some(Break::Random) {
        let _ = random.next_float();
    }
    let x = if broken == Some(Break::Position) {
        f64::from_bits(entity.position.x.to_bits() + 1)
    } else {
        entity.position.x
    };
    let phase = if broken == Some(Break::Phase) {
        mob.dragon.phase + 1
    } else {
        mob.dragon.phase
    };
    let frame = json!([
        bits(x),
        bits(entity.position.y),
        bits(entity.position.z),
        bits(entity.delta.x),
        bits(entity.delta.y),
        bits(entity.delta.z),
        fbits(entity.y_rot),
        fbits(mob.x_rot),
        fbits(mob.y_head_rot),
        fbits(mob.y_body_rot),
        fbits(mob.health),
        phase,
        fbits(mob.dragon.y_rot_a),
        fbits(mob.dragon.flap_time),
        mob.dragon.in_wall,
        mob.dragon.death_time,
        random.state(),
        mob.dragon.nearest_crystal.unwrap_or(-1),
        entity.removed,
        mob.hurt_time,
    ]);
    let parts: Vec<Value> = mob
        .dragon
        .parts
        .iter()
        .map(|part| {
            json!([
                bits(part.position.x),
                bits(part.position.y),
                bits(part.position.z)
            ])
        })
        .collect();
    (frame, Value::Array(parts))
}

fn player_view(uid: EntityUid, index: usize, position: Vec3, creative: bool) -> PlayerView {
    PlayerView {
        main_arm_right: true,
        fall_flying: false,
        uid,
        uuid: Some(((1_u128 << 64) | (2 + index as u128)).to_be_bytes()),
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
        creative,
        game_mode: i32::from(creative),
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
        combat: mc_bamboo_blocks::entity::ctx::PlayerCombat {
            tick_count: 100,
            ..Default::default()
        },
        effects: Default::default(),
        shoulder_left: None,
        shoulder_right: None,
    }
}

/// 对拍用的假末地：方块表、规则、玩家、龙战快照；记下方块写入和对玩家的推动。
struct DragonLevel {
    blocks: HashMap<BlockPos, BlockState>,
    random: LevelRandom,
    rules: mc_bamboo_blocks::BlockGameRules,
    block_entities: BlockEntities,
    block_events: BlockEvents,
    redstone: mc_bamboo_blocks::RedstoneMemory,
    entities: Entities,
    players: Vec<PlayerView>,
    fight: Option<ender_dragon::FightView>,
    writes: Vec<(BlockPos, BlockState)>,
    pushes: Vec<(EntityUid, Vec3)>,
}

impl LevelTables for DragonLevel {
    fn block_entities_table(&self) -> &BlockEntities {
        &self.block_entities
    }

    fn block_entities_table_mut(&mut self) -> &mut BlockEntities {
        &mut self.block_entities
    }

    fn block_events_table(&self) -> &BlockEvents {
        &self.block_events
    }

    fn block_events_table_mut(&mut self) -> &mut BlockEvents {
        &mut self.block_events
    }

    fn redstone_table(&self) -> &mc_bamboo_blocks::RedstoneMemory {
        &self.redstone
    }

    fn redstone_table_mut(&mut self) -> &mut mc_bamboo_blocks::RedstoneMemory {
        &mut self.redstone
    }
}

impl EntityTables for DragonLevel {
    fn entities_table(&self) -> &EntityStore {
        &self.entities
    }

    fn entities_table_mut(&mut self) -> &mut EntityStore {
        &mut self.entities
    }
}

impl Level for DragonLevel {
    fn block_state(&self, pos: BlockPos) -> BlockState {
        if !(MIN_Y..=MAX_Y).contains(&pos.y) {
            return BlockState(mc_bamboo_data::blocks::VOID_AIR);
        }
        self.blocks.get(&pos).copied().unwrap_or(BlockState::AIR)
    }

    fn write_block(&mut self, pos: BlockPos, state: BlockState, _flags: u32) -> bool {
        if !(MIN_Y..=MAX_Y).contains(&pos.y) {
            return false;
        }
        let old = self.blocks.get(&pos).copied().unwrap_or(BlockState::AIR);
        if old == state {
            return false;
        }
        self.writes.push((pos, state));
        if state.is_air() {
            self.blocks.remove(&pos);
        } else {
            self.blocks.insert(pos, state);
        }
        true
    }

    fn is_unobstructed(&self, _boxes: &[mc_bamboo_blocks::Aabb]) -> bool {
        true
    }

    fn min_y(&self) -> i32 {
        MIN_Y
    }

    fn max_y(&self) -> i32 {
        MAX_Y
    }

    fn random(&self) -> &LevelRandom {
        &self.random
    }

    fn block_game_rules(&self) -> mc_bamboo_blocks::BlockGameRules {
        self.rules
    }

    fn is_randomly_ticking_section(&self, _chunk: ChunkPos, _section_y: i32) -> bool {
        false
    }

    fn any_player_close_enough_to(&self, _pos: BlockPos, _max_distance: i32) -> bool {
        true
    }

    fn brightness(&self, layer: LightLayer, _pos: BlockPos) -> i32 {
        match layer {
            LightLayer::Sky => 15,
            LightLayer::Block => 0,
        }
    }

    fn biome_id(&self, _pos: BlockPos) -> i32 {
        mc_bamboo_data::registries::biome::THE_END
    }

    fn noise_biome_id(&self, pos: BlockPos) -> i32 {
        self.biome_id(pos)
    }

    fn sign(&self, _pos: BlockPos) -> Option<SignContent> {
        None
    }

    fn set_sign(&mut self, _pos: BlockPos, _content: SignContent) -> bool {
        false
    }

    fn note_block_sound(&self, _pos: BlockPos) -> Option<String> {
        None
    }

    fn vault_resolve_reward(
        &mut self,
        _pos: BlockPos,
        _player: [u8; 16],
        _key: &ItemStack,
        _loot_table: &str,
    ) -> Vec<ItemStack> {
        Vec::new()
    }

    /// 官方 `FakeLevel.getHeight`：列里最高的「挡」方块上面一格，整列不挡时是世界底部。
    fn heightmap_y(&self, pos: BlockPos) -> i32 {
        for y in (MIN_Y..=MAX_Y).rev() {
            let state = self.block_state(BlockPos::new(pos.x, y, pos.z));
            if state.is_tagged(mc_bamboo_data::tags::block_tags::BLOCKS_MOTION_IN_HEIGHTMAP)
                || !state.fluid().is_empty()
            {
                return y + 1;
            }
        }
        MIN_Y
    }

    fn for_each_player(&self, visit: &mut dyn FnMut(&PlayerView)) {
        for player in &self.players {
            visit(player);
        }
    }

    fn push_player_now(&mut self, target: EntityUid, push: Vec3) -> bool {
        self.pushes.push((target, push));
        true
    }

    fn dragon_fight_view(&self) -> Option<ender_dragon::FightView> {
        self.fight
    }
}
