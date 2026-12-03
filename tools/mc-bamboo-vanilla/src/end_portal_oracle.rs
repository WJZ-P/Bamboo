//! 末地传送门的对拍（多维度 D8）。
//!
//! `EndPortalOracle.java` 在假世界里跑官方 `EndPlatformFeature.createEndPlatform`、
//! `EndPortalBlock.getPortalDestination`（进末地的玩家和猪、出末地的猪和玩家）、
//! `ServerPlayer.showEndCredits` 和 `PlayerList.respawn(player, true, CHANGED_DIMENSION)`；这里把
//! 同样的场景交给 Bamboo 的正式实现逐项比较：
//! - 补平台：`mc_bamboo_blocks::end_platform::create_end_platform` 的调用序列（拆、写、状态、标志）；
//! - 进末地：落点（玩家低一格）、到达以后的朝向和速度（`Relative.DELTA | X_ROT`，速度跟着转）、
//!   末地补平台的调用序列；
//! - 出末地的猪：世界出生点那一列 `MOTION_BLOCKING_NO_LEAVES` 上面的落点、朝向加世界出生点的、
//!   速度跟着转；
//! - 出末地的玩家：重生点的位置 / 朝向、锚不扣电、重生点失效的标志和去的维度；
//! - 片尾：`showEndCredits` 发的包、`wonGame` / `seenCredits`，重生发的包（类型和关键字段），
//!   重生以后的位置和标志。
//!
//! 已知、有意的差异在比较前按名字去掉（多维度设计稿第 5、8.2 节，玩家感觉不到）：
//! - `post_effects`：Bamboo 进服也不发（`ticking_state` / `ticking_step` 已照 `sendLevelInfo` 发，参与比较）；
//! - 官方 `restoreFrom` 在重生包之前给旧客户端玩家补发效果（`update_mob_effect`），客户端收到重生包
//!   就扔了；Bamboo 只发重生包之后的那一份；
//! - 官方的 `sendPlayerPermissionLevel` 在假世界里只记一个标记 `permission_level`，Bamboo 对应
//!   `entity_event` + `commands` 两包；之后的配对和物品栏包由假世界的桩构造，不比；
//! - 玩家的速度 Bamboo 不在服务端记（客户端说了算），进末地只比玩家的位置和朝向；
//! - 世界出生点的落点搜索（`PlayerSpawnFinder`）官方一侧换成了原样返回，只比失效标志和维度。
//!
//! `--break-self-test` 把 Bamboo 一侧改坏几处，确认都被抓到。
//!
//! End portal oracle (multi-dimension D8): the official platform, portal
//! destinations, credits and keep-all respawn compared with Bamboo's
//! production paths.

use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Read},
    process::{Command, Stdio},
};

use mc_bamboo_blocks::{
    BlockState,
    end_platform::{
        END_SPAWN_POINT, PlatformLevel, create_end_platform, end_landing, end_platform_arrival,
        end_return_arrival,
    },
    state::RESPAWN_ANCHOR_CHARGES,
};
use mc_bamboo_core::{BlockPos, DimId, Vec3};
use mc_bamboo_data::{blocks, packets::play::clientbound};
use mc_bamboo_game::{
    EndCreditsScene, RespawnSpotScene, replay_end_credits, replay_end_return_landing,
    replay_respawn_spot,
};
use serde_json::{Value, json};

use crate::oracle::collect_log;

const USAGE: &str = "usage: end-portal-oracle <java> [--break-self-test] [--show N]";
const DEFAULT_SHOW: usize = 8;

/// 官方发、Bamboo 有意不发的包（见模块注释）。
const OFFICIAL_ONLY: &[&str] = &["post_effects"];

#[derive(Debug, Default)]
struct Report {
    checks: usize,
    mismatches: usize,
    shown: usize,
    show: usize,
}

impl Report {
    fn compare(&mut self, what: &str, official: &Value, bamboo: &Value) {
        self.checks += 1;
        if official == bamboo {
            return;
        }
        self.mismatches += 1;
        if self.shown < self.show {
            self.shown += 1;
            eprintln!("{what}:\n  official {official}\n  bamboo   {bamboo}");
        }
    }
}

/// Bamboo 一侧的改坏（`--break-self-test`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Break {
    /// 补平台不掉落（不拆就写）。
    PlatformNoDrop,
    /// 玩家进末地不往下一格。
    PlayerNotLowered,
    /// 到达以后速度不跟着朝向转。
    DeltaNotTurned,
    /// 出末地的猪不加世界出生点的朝向。
    ReturnKeepsFacing,
    /// 回程扣了锚的电。
    AnchorSpent,
    /// 片尾不发 `WIN_GAME`。
    NoCredits,
    /// 看完片尾的重生包不保留属性修饰符。
    KeepNothing,
}

const BREAKS: [Break; 7] = [
    Break::PlatformNoDrop,
    Break::PlayerNotLowered,
    Break::DeltaNotTurned,
    Break::ReturnKeepsFacing,
    Break::AnchorSpent,
    Break::NoCredits,
    Break::KeepNothing,
];

pub fn run(mut command: Command, args: &[&str]) -> Result<(), String> {
    let mut show = DEFAULT_SHOW;
    let mut break_self_test = false;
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
        return Err(format!("EndPortalOracle.java failed: {status}\n{log}"));
    }
    let lines = lines.map_err(|error| format!("{error}\n{log}"))?;
    if break_self_test {
        let mut caught = Vec::new();
        for which in BREAKS {
            let mut report = Report::default();
            compare_all(&lines, &mut report, Some(which))?;
            caught.push(format!("{which:?}={}", report.mismatches));
            if report.mismatches == 0 {
                return Err(format!("end-portal break {which:?} was not caught"));
            }
        }
        println!("end-portal break checks: {}", caught.join(" "));
        return Ok(());
    }
    let mut report = Report {
        show,
        ..Report::default()
    };
    compare_all(&lines, &mut report, None)?;
    println!(
        "end-portal-oracle: {} checks, {} mismatches",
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

fn compare_all(lines: &[Value], report: &mut Report, which: Option<Break>) -> Result<(), String> {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for line in lines {
        let kind = line["type"].as_str().ok_or("a line without a type")?;
        *counts.entry(kind).or_default() += 1;
        match kind {
            "platform" => compare_platform(line, report, which)?,
            "enter" => compare_enter(line, report, which)?,
            "return_entity" => compare_return_entity(line, report, which)?,
            "return_player" => compare_return_player(line, report, which)?,
            "credits" => compare_credits(line, report, which)?,
            other => return Err(format!("unknown line type {other}")),
        }
    }
    let expected = [
        ("platform", 4),
        ("enter", 3),
        ("return_entity", 3),
        ("return_player", 5),
        ("credits", 2),
    ];
    for (kind, count) in expected {
        if counts.get(kind).copied().unwrap_or(0) != count {
            return Err(format!("expected {count} {kind} lines, got {counts:?}"));
        }
    }
    Ok(())
}

fn name(line: &Value) -> &str {
    line["name"].as_str().unwrap_or("?")
}

fn bits(value: f64) -> i64 {
    value.to_bits() as i64
}

fn float_bits(value: f32) -> i32 {
    value.to_bits() as i32
}

fn vec_bits(at: Vec3) -> Value {
    json!([bits(at.x), bits(at.y), bits(at.z)])
}

fn json_f32(value: &Value) -> Result<f32, String> {
    let raw = value.as_i64().ok_or("not a float's bits")?;
    Ok(f32::from_bits(raw as i32 as u32))
}

fn json_vec(value: &Value) -> Result<Vec3, String> {
    let parts = value.as_array().ok_or("not a vector")?;
    let part = |index: usize| -> Result<f64, String> {
        let raw = parts
            .get(index)
            .and_then(Value::as_i64)
            .ok_or("bad vector")?;
        Ok(f64::from_bits(raw as u64))
    };
    Ok(Vec3::new(part(0)?, part(1)?, part(2)?))
}

fn json_pos(value: &Value) -> Result<[i32; 3], String> {
    let parts = value.as_array().ok_or("not a position")?;
    let part = |index: usize| -> Result<i32, String> {
        Ok(parts
            .get(index)
            .and_then(Value::as_i64)
            .ok_or("bad position")? as i32)
    };
    Ok([part(0)?, part(1)?, part(2)?])
}

/// 方块表 `[[x,y,z,状态],...]`。
fn json_blocks(value: &Value) -> Result<Vec<([i32; 3], u32)>, String> {
    value
        .as_array()
        .ok_or("no blocks")?
        .iter()
        .map(|entry| {
            let parts = entry.as_array().ok_or("bad block")?;
            let get = |index: usize| -> Result<i64, String> {
                parts
                    .get(index)
                    .and_then(Value::as_i64)
                    .ok_or_else(|| "bad block".to_owned())
            };
            Ok((
                [get(0)? as i32, get(1)? as i32, get(2)? as i32],
                get(3)? as u32,
            ))
        })
        .collect()
}

/// 记下补平台调用的替身世界：`destroy` 换成这一格的流体方块（没有流体时是空气），和 Java 一侧的
/// 假世界一样。
///
/// A recorder standing in for the world while the platform is built.
struct Recorder {
    blocks: HashMap<BlockPos, u32>,
    ops: Vec<Value>,
    which: Option<Break>,
}

impl Recorder {
    fn new(blocks: &[([i32; 3], u32)], which: Option<Break>) -> Self {
        Self {
            blocks: blocks
                .iter()
                .map(|&([x, y, z], state)| (BlockPos::new(x, y, z), state))
                .collect(),
            ops: Vec::new(),
            which,
        }
    }
}

impl PlatformLevel for Recorder {
    fn platform_state(&self, pos: BlockPos) -> BlockState {
        BlockState(self.blocks.get(&pos).copied().unwrap_or(blocks::AIR))
    }

    fn platform_destroy(&mut self, pos: BlockPos) {
        if self.which == Some(Break::PlatformNoDrop) {
            return;
        }
        let state = self.platform_state(pos);
        self.ops
            .push(json!(["destroy", pos.x, pos.y, pos.z, state.0, true]));
        let fluid = if state.is(blocks::WATER) || state.is(blocks::LAVA) {
            state.0
        } else {
            blocks::AIR
        };
        self.blocks.insert(pos, fluid);
    }

    fn platform_set(&mut self, pos: BlockPos, state: BlockState) {
        self.ops
            .push(json!(["set", pos.x, pos.y, pos.z, state.0, 3]));
        self.blocks.insert(pos, state.0);
    }
}

fn platform_ops(blocks: &[([i32; 3], u32)], origin: BlockPos, which: Option<Break>) -> Value {
    let mut recorder = Recorder::new(blocks, which);
    create_end_platform(&mut recorder, origin, true);
    Value::Array(recorder.ops)
}

fn compare_platform(line: &Value, report: &mut Report, which: Option<Break>) -> Result<(), String> {
    let [x, y, z] = json_pos(&line["origin"])?;
    let blocks = json_blocks(&line["blocks"])?;
    report.compare(
        &format!("{}: platform calls", name(line)),
        &line["ops"],
        &platform_ops(&blocks, BlockPos::new(x, y, z), which),
    );
    Ok(())
}

fn compare_enter(line: &Value, report: &mut Report, which: Option<Break>) -> Result<(), String> {
    let name = name(line);
    let player = line["player"].as_bool().ok_or("no player flag")?;
    let old_yaw = json_f32(&line["old"]["yaw"])?;
    let old_pitch = json_f32(&line["old"]["pitch"])?;
    let old_delta = json_vec(&line["old"]["delta"])?;
    let mut landing = end_landing(player);
    if which == Some(Break::PlayerNotLowered) && player {
        landing = end_landing(false);
    }
    let (yaw, pitch, mut delta) = end_platform_arrival(old_yaw, old_pitch, old_delta);
    if which == Some(Break::DeltaNotTurned) {
        delta = old_delta;
    }
    report.compare(
        &format!("{name}: dimension"),
        &line["dimension"],
        &json!("minecraft:the_end"),
    );
    report.compare(
        &format!("{name}: landing"),
        &line["pos"],
        &vec_bits(landing),
    );
    report.compare(
        &format!("{name}: facing"),
        &json!([line["yaw"], line["pitch"]]),
        &json!([float_bits(yaw), float_bits(pitch)]),
    );
    if !player {
        report.compare(&format!("{name}: motion"), &line["delta"], &vec_bits(delta));
    }
    report.compare(
        &format!("{name}: platform calls in the end"),
        &line["ops"],
        &platform_ops(&[], END_SPAWN_POINT.below(), which),
    );
    Ok(())
}

fn compare_return_entity(
    line: &Value,
    report: &mut Report,
    which: Option<Break>,
) -> Result<(), String> {
    let name = name(line);
    let blocks = json_blocks(&line["blocks"])?;
    let spawn = json_pos(&line["spawn"])?;
    let spawn_yaw = json_f32(&line["spawnYaw"])?;
    let spawn_pitch = json_f32(&line["spawnPitch"])?;
    let old_yaw = json_f32(&line["old"]["yaw"])?;
    let old_pitch = json_f32(&line["old"]["pitch"])?;
    let old_delta = json_vec(&line["old"]["delta"])?;
    let [x, y, z] = replay_end_return_landing(&blocks, spawn);
    let (mut yaw, mut pitch, mut delta) =
        end_return_arrival(old_yaw, old_pitch, old_delta, spawn_yaw, spawn_pitch);
    match which {
        Some(Break::ReturnKeepsFacing) => (yaw, pitch) = (old_yaw, old_pitch),
        Some(Break::DeltaNotTurned) => delta = old_delta,
        _ => {}
    }
    report.compare(
        &format!("{name}: dimension"),
        &line["dimension"],
        &json!("minecraft:overworld"),
    );
    report.compare(
        &format!("{name}: landing (adjustSpawnLocation)"),
        &line["pos"],
        &vec_bits(Vec3::new(x, y, z)),
    );
    report.compare(
        &format!("{name}: facing"),
        &json!([line["yaw"], line["pitch"]]),
        &json!([float_bits(yaw), float_bits(pitch)]),
    );
    report.compare(&format!("{name}: motion"), &line["delta"], &vec_bits(delta));
    Ok(())
}

fn compare_return_player(
    line: &Value,
    report: &mut Report,
    which: Option<Break>,
) -> Result<(), String> {
    let name = name(line);
    let point = match line["point"].as_str() {
        None => None,
        Some(key) => Some(DimId::from_key(key).ok_or("unknown dimension")?),
    };
    let at = json_pos(&line["at"])?;
    let block = line["block"].as_u64().ok_or("no block")? as u32;
    let forced = line["forced"].as_bool().ok_or("no forced flag")?;
    let (found, charge, dimension) = match point {
        Some(dim) => {
            let (found, after) = replay_respawn_spot(&RespawnSpotScene {
                dim,
                pos: at,
                block,
                other: None,
                floor: blocks::OBSIDIAN,
                yaw: 12.0,
                pitch: 5.0,
                forced,
                consume: which == Some(Break::AnchorSpent),
            });
            let state = BlockState(after);
            let charge = if state.is(blocks::RESPAWN_ANCHOR) {
                state.get(RESPAWN_ANCHOR_CHARGES)
            } else {
                -1
            };
            let dimension = if found.is_some() {
                dim
            } else {
                DimId::Overworld
            };
            (found, charge, dimension)
        }
        None => (None, -1, DimId::Overworld),
    };
    let missing = point.is_some() && found.is_none();
    report.compare(
        &format!("{name}: missing respawn block"),
        &line["missing"],
        &json!(missing),
    );
    report.compare(
        &format!("{name}: dimension"),
        &line["dimension"],
        &json!(dimension.key()),
    );
    if let Some(([x, y, z], yaw, pitch)) = found {
        report.compare(
            &format!("{name}: respawn point landing"),
            &json!([line["pos"], line["yaw"], line["pitch"], line["relatives"]]),
            &json!([
                vec_bits(Vec3::new(x, y, z)),
                float_bits(yaw),
                float_bits(pitch),
                []
            ]),
        );
    }
    report.compare(
        &format!("{name}: anchor charge afterwards"),
        &line["charge"],
        &json!(charge),
    );
    Ok(())
}

fn compare_credits(line: &Value, report: &mut Report, which: Option<Break>) -> Result<(), String> {
    let name = name(line);
    let extras = line["extras"].as_bool().ok_or("no extras flag")?;
    let sample = replay_end_credits(&EndCreditsScene {
        start: [100.5, 49.0, 0.5],
        point: [8, 64, 8],
        point_yaw: 12.0,
        point_pitch: 5.0,
        experience: (7, 123, 0.25),
        effect: extras.then_some((1, 1, 600)),
        raining: extras,
    });
    let mut before: Vec<Value> = sample
        .before
        .iter()
        .map(|frame| describe(frame))
        .collect::<Result<_, _>>()?;
    if which == Some(Break::NoCredits) {
        before.clear();
    }
    report.compare(
        &format!("{name}: packets of showEndCredits"),
        &line["before"],
        &Value::Array(before),
    );
    report.compare(
        &format!("{name}: wonGame / seenCredits after showEndCredits"),
        &json!([line["wonGame"], line["seenCredits"]]),
        &json!([sample.won_game, sample.seen_credits]),
    );
    // 官方：去掉有意不发的，去掉重生包之前补发的效果，比到权限那一步为止。
    // Vanilla: drop what Bamboo leaves out on purpose and the effects resent
    // before the respawn packet, up to the permission step.
    let mut official = Vec::new();
    let mut respawned = false;
    for packet in line["after"].as_array().ok_or("no packets after")? {
        let kind = packet["type"].as_str().unwrap_or_default();
        respawned |= kind == "respawn";
        if OFFICIAL_ONLY.contains(&kind) || (!respawned && kind == "update_mob_effect") {
            continue;
        }
        official.push(packet.clone());
        if kind == "permission_level" {
            break;
        }
    }
    let mut bamboo = Vec::new();
    let mut frames = sample.after.iter().map(|frame| describe(frame)).peekable();
    while let Some(packet) = frames.next() {
        let packet = packet?;
        if packet["type"] == "entity_event"
            && frames
                .peek()
                .is_some_and(|next| next.as_ref().is_ok_and(|next| next["type"] == "commands"))
        {
            frames.next();
            bamboo.push(json!({"type": "permission_level"}));
            break;
        }
        bamboo.push(packet);
    }
    if which == Some(Break::KeepNothing) {
        for packet in &mut bamboo {
            if packet["type"] == "respawn" {
                packet["keep"] = json!(0);
            }
        }
    }
    report.compare(
        &format!("{name}: packets of PlayerList.respawn(player, true, CHANGED_DIMENSION)"),
        &Value::Array(official),
        &Value::Array(bamboo),
    );
    let [x, y, z] = sample.position;
    report.compare(
        &format!("{name}: respawned player"),
        &json!([
            line["respawnedWonGame"],
            line["respawnedSeenCredits"],
            line["dimension"],
            line["pos"]
        ]),
        &json!([
            sample.respawned_won_game,
            sample.respawned_seen_credits,
            "minecraft:overworld",
            vec_bits(Vec3::new(x, y, z))
        ]),
    );
    Ok(())
}

/// Bamboo 一帧的类型和关键字段，和 Java 一侧的 `describe` 同形。
fn describe(frame: &[u8]) -> Result<Value, String> {
    let mut reader = Reader {
        bytes: frame,
        at: 0,
    };
    let id = reader.varint()?;
    let name = match id {
        clientbound::RESPAWN => "respawn",
        clientbound::CHANGE_DIFFICULTY => "change_difficulty",
        clientbound::ENTITY_EVENT => "entity_event",
        clientbound::COMMANDS => "commands",
        clientbound::PLAYER_POSITION => "player_position",
        clientbound::SET_CHUNK_CACHE_CENTER => "set_chunk_cache_center",
        clientbound::PLAYER_ABILITIES => "player_abilities",
        clientbound::INITIALIZE_BORDER => "initialize_border",
        clientbound::SET_TIME => "set_time",
        clientbound::SET_DEFAULT_SPAWN_POSITION => "set_default_spawn_position",
        clientbound::GAME_EVENT => "game_event",
        clientbound::TICKING_STATE => "ticking_state",
        clientbound::TICKING_STEP => "ticking_step",
        clientbound::SET_EXPERIENCE => "set_experience",
        clientbound::CONTAINER_SET_CONTENT => "container_set_content",
        clientbound::SET_HELD_SLOT => "set_held_slot",
        clientbound::UPDATE_MOB_EFFECT => "update_mob_effect",
        other => return Ok(json!({"type": format!("unknown packet {other}")})),
    };
    Ok(match id {
        clientbound::RESPAWN => {
            let _dimension_type = reader.varint()?;
            let dimension = reader.string()?;
            let _seed = reader.take(8)?;
            let _game_mode = reader.take(1)?;
            let _previous = reader.take(1)?;
            let _debug = reader.take(1)?;
            let _flat = reader.take(1)?;
            if reader.take(1)?[0] != 0 {
                let _death_dimension = reader.string()?;
                let _death_pos = reader.take(8)?;
            }
            let _portal_cooldown = reader.varint()?;
            let _sea = reader.varint()?;
            let keep = reader.take(1)?[0];
            json!({"type": name, "dimension": dimension, "keep": keep})
        }
        clientbound::PLAYER_POSITION => {
            let _teleport = reader.varint()?;
            let x = reader.f64()?;
            let y = reader.f64()?;
            let z = reader.f64()?;
            let _motion = reader.take(24)?;
            let yaw = reader.f32()?;
            let pitch = reader.f32()?;
            let relative = reader.i32()?;
            json!({
                "type": name,
                "pos": [bits(x), bits(y), bits(z)],
                "yaw": float_bits(yaw),
                "pitch": float_bits(pitch),
                "relative": relative.count_ones(),
            })
        }
        clientbound::GAME_EVENT => {
            let event = reader.take(1)?[0];
            let param = reader.f32()?;
            json!({"type": name, "event": event, "param": float_bits(param)})
        }
        clientbound::SET_EXPERIENCE => {
            let progress = reader.f32()?;
            let level = reader.varint()?;
            let total = reader.varint()?;
            json!({"type": name, "progress": float_bits(progress), "total": total, "level": level})
        }
        clientbound::UPDATE_MOB_EFFECT => {
            let _entity = reader.varint()?;
            let effect = reader.varint()?;
            let amplifier = reader.varint()?;
            let duration = reader.varint()?;
            json!({"type": name, "effect": effect, "amplifier": amplifier, "duration": duration})
        }
        clientbound::SET_DEFAULT_SPAWN_POSITION => {
            let dimension = reader.string()?;
            let packed = reader.i64()?;
            let x = (packed >> 38) as i32;
            let y = ((packed << 52) >> 52) as i32;
            let z = ((packed << 26) >> 38) as i32;
            json!({"type": name, "dimension": dimension, "at": [x, y, z]})
        }
        _ => json!({"type": name}),
    })
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn take(&mut self, len: usize) -> Result<&[u8], String> {
        let end = self.at + len;
        let slice = self.bytes.get(self.at..end).ok_or("a frame ended early")?;
        self.at = end;
        Ok(slice)
    }

    fn varint(&mut self) -> Result<i32, String> {
        let mut value = 0i32;
        for shift in 0..5 {
            let byte = self.take(1)?[0];
            value |= i32::from(byte & 0x7f) << (7 * shift);
            if byte & 0x80 == 0 {
                return Ok(value);
            }
        }
        Err("a VarInt is too long".to_owned())
    }

    fn string(&mut self) -> Result<String, String> {
        let len = self.varint()? as usize;
        String::from_utf8(self.take(len)?.to_vec()).map_err(|error| error.to_string())
    }

    fn f64(&mut self) -> Result<f64, String> {
        let bytes: [u8; 8] = self.take(8)?.try_into().map_err(|_| "short")?;
        Ok(f64::from_be_bytes(bytes))
    }

    fn f32(&mut self) -> Result<f32, String> {
        let bytes: [u8; 4] = self.take(4)?.try_into().map_err(|_| "short")?;
        Ok(f32::from_be_bytes(bytes))
    }

    fn i32(&mut self) -> Result<i32, String> {
        let bytes: [u8; 4] = self.take(4)?.try_into().map_err(|_| "short")?;
        Ok(i32::from_be_bytes(bytes))
    }

    fn i64(&mut self) -> Result<i64, String> {
        let bytes: [u8; 8] = self.take(8)?.try_into().map_err(|_| "short")?;
        Ok(i64::from_be_bytes(bytes))
    }
}
