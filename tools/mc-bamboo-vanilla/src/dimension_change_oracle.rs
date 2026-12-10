//! 换维度的对拍（多维度 D5）。
//!
//! `DimensionChangeOracle.java` 在假世界里直接跑官方 `ServerPlayer.teleport(TeleportTransition)`
//! 的跨维度分支，记下发给玩家的包（类型、重生包的维度 / `dataToKeep` / 超平坦 / 海平面、位置包
//! 的坐标和朝向、游戏事件的编号、区块中心）和之后的状态（进下界的位置、上次发送的经验和饥饿）；
//! 再跑官方 `ServerPlayer.findRespawnAndUseSpawnBlock` 找床 / 重生锚 / 强制点的重生位置。这里
//! 把同样的场景交给 `mc-bamboo-game` 的正式实现（`replay_dimension_change`、`replay_respawn_spot`）
//! 逐项比较。
//!
//! 已知、有意的差异在比较前按名字去掉（多维度设计稿第 5 节，玩家感觉不到）：
//! - 官方的 `sendPlayerPermissionLevel` 在假世界里只记一个标记 `permission_level`，Bamboo 对应的
//!   是 `entity_event` + `commands` 两包；
//! - 旧维度的 forget / remove：官方假世界里没有区块和实体管理器，Bamboo 有意不发。
//!
//! `--break-self-test` 把 Bamboo 一侧改坏几处（重生包的 `dataToKeep`、两包换位、进下界的位置、
//! 锚不扣电），确认都被抓到。
//!
//! Dimension-change oracle (multi-dimension D5): the official cross-dimension
//! branch of `ServerPlayer.teleport` and `findRespawnAndUseSpawnBlock`
//! compared with Bamboo's production paths.

use std::{
    io::{BufRead, BufReader, Read},
    process::{Command, Stdio},
};

use mc_bamboo_blocks::{
    BlockState,
    state::{BED_PART, BedPart, HORIZONTAL_FACING, RESPAWN_ANCHOR_CHARGES},
};
use mc_bamboo_core::{DimId, Direction};
use mc_bamboo_data::{blocks, packets::play::clientbound};
use mc_bamboo_game::{
    DimensionChangeScene, RespawnSpotScene, replay_dimension_change, replay_respawn_spot,
};
use serde_json::{Value, json};

use crate::oracle::collect_log;

const USAGE: &str = "usage: dimension-change <java> [--break-self-test] [--show N]";
const DEFAULT_SHOW: usize = 8;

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
    KeepData,
    SwapPackets,
    EnteredNether,
    AnchorCharge,
    PearlRotation,
}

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
        return Err(format!(
            "DimensionChangeOracle.java failed: {status}\n{log}"
        ));
    }
    let lines = lines.map_err(|error| format!("{error}\n{log}"))?;
    if break_self_test {
        let breaks = [
            Break::KeepData,
            Break::SwapPackets,
            Break::EnteredNether,
            Break::AnchorCharge,
            Break::PearlRotation,
        ];
        let mut caught = Vec::new();
        for which in breaks {
            let mut report = Report::default();
            compare_all(&lines, &mut report, Some(which))?;
            caught.push(format!("{which:?}={}", report.mismatches));
            if report.mismatches == 0 {
                return Err(format!("dimension-change break {which:?} was not caught"));
            }
        }
        println!("dimension-change break checks: {}", caught.join(" "));
        return Ok(());
    }
    let mut report = Report {
        show,
        ..Report::default()
    };
    compare_all(&lines, &mut report, None)?;
    println!(
        "dimension-change: {} checks, {} mismatches",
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
    let mut teleports = 0;
    let mut respawns = 0;
    for line in lines {
        let name = line["name"].as_str().ok_or("a line without a name")?;
        match line["type"].as_str() {
            Some("teleport") => {
                teleports += 1;
                compare_teleport(name, line, report, which)?;
            }
            Some("respawn") => {
                respawns += 1;
                compare_respawn(name, line, report, which)?;
            }
            other => return Err(format!("unknown line type {other:?}")),
        }
    }
    if teleports != 4 || respawns != 10 {
        return Err(format!(
            "expected 4 teleports and 10 respawn points, got {teleports} and {respawns}"
        ));
    }
    Ok(())
}

/// 和 Java 一侧同名的传送场景。
fn teleport_scene(name: &str) -> Result<DimensionChangeScene, String> {
    let scene = |from, to, start, position, yaw, pitch| DimensionChangeScene {
        from,
        to,
        start,
        position,
        yaw,
        pitch,
        raining: false,
        entered_nether: None,
        effect: None,
        pearl: false,
    };
    Ok(match name {
        "overworld_to_nether" => scene(
            DimId::Overworld,
            DimId::Nether,
            [0.5, 64.0, 0.5],
            [100.5, 70.0, 100.5],
            30.0,
            10.0,
        ),
        "nether_to_overworld" => DimensionChangeScene {
            entered_nether: Some([800.5, 64.0, 32.5]),
            ..scene(
                DimId::Nether,
                DimId::Overworld,
                [12.5, 70.0, 4.5],
                [1600.5, 64.0, 40.5],
                -90.0,
                0.0,
            )
        },
        "remote_pearl" => DimensionChangeScene {
            pearl: true,
            ..scene(
                DimId::Nether,
                DimId::Overworld,
                [12.5, 70.0, 4.5],
                [5.5, 65.0, 5.5],
                77.0,
                13.0,
            )
        },
        "into_rain_with_an_effect" => DimensionChangeScene {
            raining: true,
            effect: Some(1),
            ..scene(
                DimId::Nether,
                DimId::Overworld,
                [12.5, 70.0, 4.5],
                [8.5, 64.0, 8.5],
                45.0,
                -20.0,
            )
        },
        other => return Err(format!("unknown teleport scene {other}")),
    })
}

fn compare_teleport(
    name: &str,
    official: &Value,
    report: &mut Report,
    which: Option<Break>,
) -> Result<(), String> {
    let mut scene = teleport_scene(name)?;
    if which == Some(Break::PearlRotation) {
        scene.pearl = false;
    }
    let sample = replay_dimension_change(&scene);
    let mut bamboo: Vec<Value> = sample
        .frames
        .iter()
        .map(|frame| describe(frame))
        .collect::<Result<_, _>>()?;
    // `entity_event` + `commands` 是官方 `sendPlayerPermissionLevel` 的两包。
    // `entity_event` + `commands` are vanilla's `sendPlayerPermissionLevel`.
    let mut merged: Vec<Value> = Vec::new();
    for packet in bamboo.drain(..) {
        if packet["type"] == "commands"
            && merged
                .last()
                .is_some_and(|last: &Value| last["type"] == "entity_event")
        {
            merged.pop();
            merged.push(json!({"type": "permission_level"}));
            continue;
        }
        merged.push(packet);
    }
    let mut bamboo = merged;
    match which {
        Some(Break::KeepData) => {
            if let Some(first) = bamboo.first_mut() {
                first["keep"] = json!(0);
            }
        }
        Some(Break::SwapPackets) if bamboo.len() > 4 => bamboo.swap(3, 4),
        _ => {}
    }
    let official_packets: Vec<Value> = official["packets"].as_array().ok_or("no packets")?.to_vec();
    report.compare(
        &format!("{name}: packets"),
        &Value::Array(official_packets),
        &Value::Array(bamboo),
    );
    let mut entered = sample
        .entered_nether
        .map_or(Value::Null, |[x, y, z]| json!([bits(x), bits(y), bits(z)]));
    if which == Some(Break::EnteredNether) && name == "overworld_to_nether" {
        entered = Value::Null;
    }
    report.compare(
        &format!("{name}: entered nether position"),
        &official["entered"],
        &entered,
    );
    report.compare(
        &format!("{name}: last sent experience"),
        &official["lastSentExp"],
        &json!(sample.last_sent_exp),
    );
    let triggers: Vec<&str> = sample.triggers.iter().map(String::as_str).collect();
    let expected: &[&str] = if name == "nether_to_overworld" {
        &["minecraft:changed_dimension", "minecraft:nether_travel"]
    } else {
        &["minecraft:changed_dimension"]
    };
    report.compare(
        &format!("{name}: advancement triggers (ServerPlayer.triggerDimensionChangeTriggers)"),
        &json!(expected),
        &json!(triggers),
    );
    Ok(())
}

fn bits(value: f64) -> i64 {
    value.to_bits() as i64
}

fn float_bits(value: f32) -> i32 {
    value.to_bits() as i32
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
        clientbound::POST_EFFECTS => "post_effects",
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
            let flat = reader.take(1)?[0] != 0;
            if reader.take(1)?[0] != 0 {
                let _death_dimension = reader.string()?;
                let _death_pos = reader.take(8)?;
            }
            let _portal_cooldown = reader.varint()?;
            let sea = reader.varint()?;
            let keep = reader.take(1)?[0];
            json!({"type": name, "dimension": dimension, "keep": keep, "flat": flat, "sea": sea})
        }
        clientbound::PLAYER_POSITION => {
            let _teleport = reader.varint()?;
            let x = reader.f64()?;
            let y = reader.f64()?;
            let z = reader.f64()?;
            let motion = [
                bits(reader.f64()?),
                bits(reader.f64()?),
                bits(reader.f64()?),
            ];
            let yaw = reader.f32()?;
            let pitch = reader.f32()?;
            let relative = reader.i32()?;
            json!({
                "type": name,
                "pos": [bits(x), bits(y), bits(z)],
                "yaw": float_bits(yaw),
                "pitch": float_bits(pitch),
                "relative": relative,
                "motion": motion,
            })
        }
        clientbound::GAME_EVENT => {
            let event = reader.take(1)?[0];
            json!({"type": name, "event": event})
        }
        clientbound::SET_CHUNK_CACHE_CENTER => {
            let x = reader.varint()?;
            let z = reader.varint()?;
            json!({"type": name, "x": x, "z": z})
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
}

/// 和 Java 一侧同名的重生点场景（重生点在 (8, 64, 8)，下面和四周是黑曜石）。
fn respawn_scene(name: &str) -> Result<RespawnSpotScene, String> {
    let anchor = |charges: i32| {
        BlockState(blocks::RESPAWN_ANCHOR)
            .with(RESPAWN_ANCHOR_CHARGES, charges)
            .0
    };
    let bed = |part| {
        BlockState(blocks::RED_BED)
            .with(HORIZONTAL_FACING, Direction::East)
            .with(BED_PART, part)
            .0
    };
    let scene = |dim, block, other, forced, consume| RespawnSpotScene {
        dim,
        pos: [8, 64, 8],
        block,
        other,
        floor: blocks::OBSIDIAN,
        yaw: 12.0,
        pitch: 5.0,
        forced,
        consume,
    };
    let foot = Some((bed(BedPart::Foot), [7, 64, 8]));
    Ok(match name {
        "anchor_charged" => scene(DimId::Nether, anchor(2), None, false, true),
        "anchor_kept" => scene(DimId::Nether, anchor(2), None, false, false),
        "anchor_empty" => scene(DimId::Nether, anchor(0), None, false, true),
        "anchor_forced_empty" => scene(DimId::Nether, anchor(0), None, true, true),
        "anchor_in_the_overworld" => scene(DimId::Overworld, anchor(3), None, false, true),
        "bed_head" => scene(DimId::Overworld, bed(BedPart::Head), foot, false, true),
        "bed_in_the_nether" => scene(DimId::Nether, bed(BedPart::Head), foot, false, true),
        "forced_air" => scene(DimId::Overworld, blocks::AIR, None, true, true),
        "forced_stone" => scene(DimId::Overworld, blocks::STONE, None, true, true),
        "unforced_air" => scene(DimId::Overworld, blocks::AIR, None, false, true),
        other => return Err(format!("unknown respawn scene {other}")),
    })
}

fn compare_respawn(
    name: &str,
    official: &Value,
    report: &mut Report,
    which: Option<Break>,
) -> Result<(), String> {
    let scene = respawn_scene(name)?;
    let (found, after) = replay_respawn_spot(&scene);
    let found = found.map_or(Value::Null, |([x, y, z], yaw, pitch)| {
        json!({
            "pos": [bits(x), bits(y), bits(z)],
            "yaw": float_bits(yaw),
            "pitch": float_bits(pitch),
        })
    });
    report.compare(
        &format!("{name}: respawn position"),
        &official["found"],
        &found,
    );
    let state = BlockState(after);
    let mut charge = if state.is(blocks::RESPAWN_ANCHOR) {
        state.get(RESPAWN_ANCHOR_CHARGES)
    } else {
        -1
    };
    if which == Some(Break::AnchorCharge) && name == "anchor_charged" {
        charge += 1;
    }
    report.compare(
        &format!("{name}: anchor charge afterwards"),
        &official["charge"],
        &json!(charge),
    );
    Ok(())
}
