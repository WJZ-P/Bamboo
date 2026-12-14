//! 用官方的 `ServerGamePacketListenerImpl.handleMovePlayer` 对照玩家移动校验。
//!
//! `MovementOracle.java` 在假世界里跑官方监听器，一题一行写下接受、拉回还是断开，以及最终位置。
//! 这里用同样的起点、方块和移动包重放，按原始位比较位置和摔落距离。
//!
//! Compares player movement checks with official `ServerGamePacketListenerImpl.handleMovePlayer`.
//! `MovementOracle.java` runs the official listener in a fake world and writes whether each case
//! was accepted, rubber-banded, or disconnected, plus the final position. This replays the same
//! start, blocks, and move packets and compares position and fall distance by their raw bits.

use std::{
    io::{BufRead, BufReader, Read},
    process::{Command, Stdio},
};

use mc_bamboo_core::{BlockPos, Vec3};
use mc_bamboo_data::version;
use mc_bamboo_game::{
    MoveReplay, MoveReplayPacket, replay_inside, replay_landing, replay_movement, replay_steps,
};
use mc_bamboo_protocol::packet::play::GameMode;
use serde::Deserialize;

use crate::oracle::collect_log;

const USAGE: &str = "usage: move-oracle <java> [--cases N] [--seed S] [--show N]";
const DEFAULT_SHOW: usize = 8;

#[derive(Debug, Default)]
struct Options {
    forwarded: Vec<String>,
    show: Option<usize>,
}

impl Options {
    fn parse(args: &[&str]) -> Result<Self, String> {
        let mut options = Self::default();
        let mut args = args.iter();
        while let Some(&arg) = args.next() {
            match arg {
                "--cases" | "--seed" => {
                    let value = args.next().ok_or(USAGE)?;
                    options
                        .forwarded
                        .extend([arg.to_owned(), (*value).to_owned()]);
                }
                "--show" => {
                    let value = args.next().ok_or(USAGE)?;
                    options.show = Some(value.parse().map_err(|_| USAGE.to_owned())?);
                }
                _ => return Err(USAGE.to_owned()),
            }
        }
        Ok(options)
    }
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type")]
enum Line {
    #[serde(rename = "header")]
    Header(Header),
    #[serde(rename = "case")]
    Case(Box<Case>),
    #[serde(rename = "end")]
    End(End),
}

#[derive(Debug, Deserialize)]
struct Header {
    version: String,
    protocol: i32,
}

#[derive(Debug, Deserialize)]
struct Case {
    name: String,
    outcome: String,
    kicked: bool,
    teleports: u32,
    #[serde(rename = "xBits")]
    x_bits: i64,
    #[serde(rename = "yBits")]
    y_bits: i64,
    #[serde(rename = "zBits")]
    z_bits: i64,
    #[serde(rename = "fallBits")]
    fall_bits: i64,
    #[serde(rename = "fallFlying")]
    fall_flying: bool,
    #[serde(rename = "glideHealthBits")]
    glide_health_bits: Option<i32>,
    landing: Option<Landing>,
    mount: Option<String>,
    distance: Option<u8>,
    /// 碰方块场景（`inside_`）每一步之后的方块状态、计划刻和信号。
    #[serde(default)]
    inside: Option<Inside>,
    steps: Option<Vec<[i64; 6]>>,
    vehicle: Option<Vec<[i64; 6]>>,
    mode: String,
    shift: bool,
    sprint: bool,
    flying: bool,
    loaded: bool,
    #[serde(rename = "onGround")]
    on_ground: bool,
    #[serde(default)]
    boots: bool,
    #[serde(default)]
    effects: Vec<[i32; 2]>,
    sx: i64,
    sy: i64,
    sz: i64,
    blocks: Vec<[i32; 4]>,
    packets: Vec<Packet>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Landing {
    health_bits: i32,
    fall_damage: bool,
    blocks: Vec<u32>,
    player_packets: Vec<String>,
    observer_packets: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct Inside {
    states: Vec<Vec<u32>>,
    ticks: Vec<Vec<bool>>,
    signals: Vec<Vec<i32>>,
}

#[derive(Debug, Deserialize)]
struct Packet {
    kind: String,
    #[serde(default)]
    x: i64,
    #[serde(default)]
    y: i64,
    #[serde(default)]
    z: i64,
    #[serde(default, rename = "onGround")]
    on_ground: bool,
    #[serde(default)]
    horizontal: bool,
}

#[derive(Debug, Deserialize)]
struct End {
    cases: u32,
}

struct Report {
    show: usize,
    cases: u32,
    mismatches: Vec<String>,
    ended: bool,
}

/// 启动官方进程，逐题重放。
///
/// Starts the official process and replays each case.
pub fn run(mut command: Command, args: &[&str]) -> Result<(), String> {
    let options = Options::parse(args)?;
    command.env(
        "JAVA_TOOL_OPTIONS",
        "-Dstdout.encoding=UTF-8 -Dstderr.encoding=UTF-8",
    );
    let mut child = command
        .args(&options.forwarded)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("cannot run java: {error}"))?;
    let log = collect_log(&mut child)?;
    let stdout = child.stdout.take().ok_or("java has no stdout")?;
    let mut report = Report {
        show: options.show.unwrap_or(DEFAULT_SHOW),
        cases: 0,
        mismatches: Vec::new(),
        ended: false,
    };
    let read = report.read(BufReader::new(stdout));
    if read.is_err() {
        let _ = child.kill();
    }
    let status = child
        .wait()
        .map_err(|error| format!("cannot wait for java: {error}"))?;
    let log = log.recv().unwrap_or_default().join("\n");
    read.map_err(|error| format!("{error}\n{log}"))?;
    if !status.success() {
        return Err(format!("MovementOracle.java failed: {status}\n{log}"));
    }
    report.finish()
}

impl Report {
    fn read(&mut self, source: BufReader<impl Read>) -> Result<(), String> {
        for line in source.lines() {
            let line = line.map_err(|error| format!("cannot read from java: {error}"))?;
            if line.is_empty() {
                continue;
            }
            let parsed: Line = serde_json::from_str(&line)
                .map_err(|error| format!("bad movement oracle line: {error}: {line}"))?;
            match parsed {
                Line::Header(header) => self.check_header(&header)?,
                Line::Case(case) => self.replay(&case)?,
                Line::End(end) => {
                    self.ended = true;
                    if end.cases != self.cases {
                        return Err(format!(
                            "java wrote {} cases, {} arrived",
                            end.cases, self.cases
                        ));
                    }
                }
            }
        }
        Ok(())
    }

    fn check_header(&self, header: &Header) -> Result<(), String> {
        if header.version != version::GAME_VERSION || header.protocol != version::PROTOCOL_VERSION {
            return Err(format!(
                "the generated data is for {} (protocol {}), the official jar is {} (protocol {})",
                version::GAME_VERSION,
                version::PROTOCOL_VERSION,
                header.version,
                header.protocol,
            ));
        }
        Ok(())
    }

    fn replay(&mut self, case: &Case) -> Result<(), String> {
        self.cases += 1;
        let sample = MoveReplay {
            mode: game_mode(&case.mode)?,
            shift: case.shift,
            sprint: case.sprint,
            flying: case.flying,
            loaded: case.loaded,
            blocks: case
                .blocks
                .iter()
                .map(|block| (BlockPos::new(block[0], block[1], block[2]), block[3] as u32))
                .collect(),
            start: Vec3::new(
                f64::from_bits(case.sx as u64),
                f64::from_bits(case.sy as u64),
                f64::from_bits(case.sz as u64),
            ),
            yaw: 0.0,
            pitch: 0.0,
            on_ground: case.on_ground,
            boots: case.boots,
            effects: case.effects.iter().map(|pair| (pair[0], pair[1])).collect(),
            packets: case
                .packets
                .iter()
                .map(replay_packet)
                .collect::<Result<Vec<_>, _>>()?,
        };
        let report = if case.vehicle.is_some() {
            mc_bamboo_game::replay_vehicle(
                &sample,
                case.name == "vehicle_boat",
                case.name == "vehicle_gravity",
                case.name == "vehicle_collider",
            )
        } else if let Some(mount) = &case.mount {
            let kind = match mount.as_str() {
                "horse" => mc_bamboo_blocks::entity::mob::MobType::Horse,
                "llama" => mc_bamboo_blocks::entity::mob::MobType::Llama,
                "pig" => mc_bamboo_blocks::entity::mob::MobType::Pig,
                _ => return Err(format!("unknown mount {mount}")),
            };
            mc_bamboo_game::replay_mounted_fall(
                &sample,
                kind,
                case.distance.ok_or("missing fall distance")?,
            )
        } else if let Some(kind) = case.name.strip_prefix("collider_") {
            mc_bamboo_game::replay_collider(
                &sample,
                kind.starts_with("shulker"),
                kind.ends_with("_overlap"),
            )
        } else if case.steps.is_some() {
            replay_steps(&sample)
        } else if case.inside.is_some() {
            replay_inside(&sample)
        } else if let Some(landing) = &case.landing {
            replay_landing(&sample, landing.fall_damage)
        } else {
            replay_movement(&sample)
        };
        let official_position = Vec3::new(
            f64::from_bits(case.x_bits as u64),
            f64::from_bits(case.y_bits as u64),
            f64::from_bits(case.z_bits as u64),
        );
        let official_fall = f64::from_bits(case.fall_bits as u64);
        let same = report.outcome == case.outcome
            && report.kicked == case.kicked
            && report.teleports == case.teleports
            && report.position.x.to_bits() == case.x_bits as u64
            && report.position.y.to_bits() == case.y_bits as u64
            && report.position.z.to_bits() == case.z_bits as u64
            && report.fall_distance.to_bits() == case.fall_bits as u64
            && report.fall_flying == case.fall_flying
            && case
                .glide_health_bits
                .is_none_or(|bits| report.health.to_bits() == bits as u32);
        if !same {
            self.mismatches.push(format!(
                "{}: official {} kick {} tp {} pos {:?} fall {} gliding {} health {:?}, bamboo {} kick {} tp {} pos {:?} fall {} gliding {} health {}",
                case.name,
                case.outcome,
                case.kicked,
                case.teleports,
                official_position,
                official_fall,
                case.fall_flying,
                case.glide_health_bits.map(|bits| f32::from_bits(bits as u32)),
                report.outcome,
                report.kicked,
                report.teleports,
                report.position,
                report.fall_distance,
                report.fall_flying,
                report.health,
            ));
        }
        if let Some(expected) = &case.steps {
            if let Some(vehicle) = &case.vehicle {
                if vehicle != &report.vehicle {
                    let diff = vehicle
                        .iter()
                        .zip(&report.vehicle)
                        .enumerate()
                        .find(|(_, (a, b))| a != b);
                    self.mismatches.push(format!(
                        "{} vehicle state: {diff:?}, row counts {} and {}",
                        case.name,
                        vehicle.len(),
                        report.vehicle.len()
                    ));
                }
            } else {
                let (sounds, vibrations, event) = match case.name.as_str() {
                    "footstep_stone" | "footstep_inside" => (14, 14, "step"),
                    "footstep_crystal" => (16, 14, "step"),
                    "footstep_combination" | "footstep_wading" => (28, 14, "step"),
                    "footstep_swim" => (14, 14, "swim"),
                    "footstep_sneak" | "footstep_flying" => (0, 0, "step"),
                    name => return Err(format!("unexpected footstep scene {name}")),
                };
                let id = mc_bamboo_blocks::game_event::GameEvent::from_name(event)
                    .expect("movement event")
                    .id();
                if !expected
                    .last()
                    .is_some_and(|row| row[0] == 0 && row[1] == sounds)
                    || expected
                        .iter()
                        .filter(|row| row[2] == i64::from(id))
                        .count()
                        != vibrations
                {
                    self.mismatches.push(format!(
                        "{} missed the expected recipient or vibration coverage",
                        case.name
                    ));
                }
            }
            if let Some((step, (theirs, ours))) = expected
                .iter()
                .zip(&report.steps)
                .enumerate()
                .find(|(_, (a, b))| a != b)
            {
                self.mismatches.push(format!(
                    "{} step {step}: official {theirs:?}, bamboo {ours:?}",
                    case.name
                ));
            }
            if expected.len() != report.steps.len() || expected.len() != sample.packets.len() {
                self.mismatches
                    .push(format!("{} step count mismatch", case.name));
            }
        }
        if case.name.starts_with("inside_") {
            self.compare_inside(case, &report)?;
        }
        if case.name.starts_with("landing_") && case.landing.is_none() {
            return Err(format!(
                "{} has no official landing observations",
                case.name
            ));
        }
        if let Some(official) = &case.landing {
            let actual = report
                .landing
                .as_ref()
                .ok_or_else(|| format!("{} has no replay landing observations", case.name))?;
            let official_health = f32::from_bits(official.health_bits as u32);
            if report.health.to_bits() != official.health_bits as u32 {
                self.mismatches.push(format!(
                    "{} health: official {official_health}, bamboo {}",
                    case.name, report.health
                ));
            }
            if official.blocks != actual.blocks {
                self.mismatches.push(format!(
                    "{} blocks: official {:?}, bamboo {:?}",
                    case.name, official.blocks, actual.blocks
                ));
            }
            for (recipient, expected, observed) in [
                ("player", &official.player_packets, &actual.player_packets),
                (
                    "observer",
                    &official.observer_packets,
                    &actual.observer_packets,
                ),
            ] {
                let wire: Vec<String> = observed
                    .iter()
                    .map(|body| {
                        use std::fmt::Write;
                        let mut hex = String::with_capacity(body.len() * 2);
                        for byte in body {
                            write!(&mut hex, "{byte:02x}").expect("writing to a string");
                        }
                        hex
                    })
                    .collect();
                if *expected != wire {
                    self.mismatches.push(format!(
                        "{} {recipient} packets: official {expected:?}, bamboo {wire:?}",
                        case.name
                    ));
                }
            }
        }
        Ok(())
    }

    /// 碰方块场景：每一步之后的方块状态、计划刻、信号逐项比，不一致只报第一步。
    fn compare_inside(
        &mut self,
        case: &Case,
        report: &mc_bamboo_game::MoveReplayReport,
    ) -> Result<(), String> {
        let official = case
            .inside
            .as_ref()
            .ok_or_else(|| format!("{} has no official inside observations", case.name))?;
        let ours = report
            .inside
            .as_ref()
            .ok_or_else(|| format!("{} has no replay inside observations", case.name))?;
        let health = case
            .landing
            .as_ref()
            .map(|landing| f32::from_bits(landing.health_bits as u32));
        if let Some(error) = inside_coverage(&case.name, official, health) {
            self.mismatches.push(error);
        }
        for (what, same, steps) in [
            (
                "states",
                official.states == ours.states,
                official.states.len().max(ours.states.len()),
            ),
            (
                "ticks",
                official.ticks == ours.ticks,
                official.ticks.len().max(ours.ticks.len()),
            ),
            (
                "signals",
                official.signals == ours.signals,
                official.signals.len().max(ours.signals.len()),
            ),
        ] {
            if same {
                continue;
            }
            let first = (0..steps)
                .find(|&step| match what {
                    "states" => official.states.get(step) != ours.states.get(step),
                    "ticks" => official.ticks.get(step) != ours.ticks.get(step),
                    _ => official.signals.get(step) != ours.signals.get(step),
                })
                .unwrap_or(0);
            let show = |rows: String| rows;
            let (theirs, mine) = match what {
                "states" => (
                    show(format!("{:?}", official.states.get(first))),
                    show(format!("{:?}", ours.states.get(first))),
                ),
                "ticks" => (
                    show(format!("{:?}", official.ticks.get(first))),
                    show(format!("{:?}", ours.ticks.get(first))),
                ),
                _ => (
                    show(format!("{:?}", official.signals.get(first))),
                    show(format!("{:?}", ours.signals.get(first))),
                ),
            };
            self.mismatches.push(format!(
                "{} {what} at step {first}: official {theirs}, bamboo {mine}",
                case.name
            ));
        }
        Ok(())
    }

    fn finish(self) -> Result<(), String> {
        if !self.ended {
            return Err(format!(
                "movement oracle stopped after {} cases, before the end line",
                self.cases
            ));
        }
        println!(
            "MOVE ORACLE: {} cases, {} mismatches",
            self.cases,
            self.mismatches.len()
        );
        for mismatch in self.mismatches.iter().take(self.show) {
            println!("MOVE ORACLE FAIL: {mismatch}");
        }
        if self.mismatches.is_empty() {
            Ok(())
        } else {
            Err(format!(
                "movement oracle: {} mismatches in {} cases",
                self.mismatches.len(),
                self.cases
            ))
        }
    }
}

/// 第 `index` 格在官方逐步状态里先变了、最后又回到原样。
fn pressed_and_released(official: &Inside, index: usize) -> bool {
    let column: Vec<u32> = official
        .states
        .iter()
        .filter_map(|row| row.get(index).copied())
        .collect();
    match (column.first(), column.last()) {
        (Some(first), Some(last)) => first == last && column.iter().any(|state| state != first),
        _ => false,
    }
}

/// 碰方块场景的覆盖检查：官方那一侧确实发生了场景想测的事。
///
/// Coverage checks for the inside-block scenes: the official side did what the scene is for.
fn inside_coverage(name: &str, official: &Inside, health: Option<f32>) -> Option<String> {
    let first_changed = |index: usize| {
        official
            .states
            .iter()
            .any(|row| row.get(index) != official.states.first().and_then(|row| row.get(index)))
    };
    let ok = match name {
        "inside_plate_spectator" => !first_changed(0),
        // 样本方块顺序：两个钩子、三格线；玩家只踩中间那一格。
        "inside_tripwire" => {
            pressed_and_released(official, 0)
                && pressed_and_released(official, 1)
                && pressed_and_released(official, 3)
                && !first_changed(2)
                && !first_changed(4)
        }
        // 踩中解除的那一格：钩子不触发，整条线断开（钩子的状态最后和开头不同）。
        "inside_tripwire_disarmed" => {
            first_changed(0)
                && official.states.first().map(|row| row[0])
                    != official.states.last().map(|row| row[0])
        }
        "inside_berry_bush_age_3" => health.is_some_and(|health| health < 20.0),
        "inside_berry_bush_age_0" => health == Some(20.0),
        _ if name.starts_with("inside_plate_") => pressed_and_released(official, 0),
        _ => true,
    };
    (!ok).then(|| format!("{name}: the official run did not exercise the scene"))
}

fn game_mode(name: &str) -> Result<GameMode, String> {
    match name {
        "survival" => Ok(GameMode::Survival),
        "creative" => Ok(GameMode::Creative),
        "adventure" => Ok(GameMode::Adventure),
        "spectator" => Ok(GameMode::Spectator),
        other => Err(format!("unknown game mode {other}")),
    }
}

fn replay_packet(packet: &Packet) -> Result<MoveReplayPacket, String> {
    match packet.kind.as_str() {
        "move" => Ok(MoveReplayPacket::Move {
            position: Some(Vec3::new(
                f64::from_bits(packet.x as u64),
                f64::from_bits(packet.y as u64),
                f64::from_bits(packet.z as u64),
            )),
            rotation: None,
            on_ground: packet.on_ground,
            horizontal_collision: packet.horizontal,
        }),
        "vehicle" => Ok(MoveReplayPacket::Vehicle(
            Vec3::new(
                f64::from_bits(packet.x as u64),
                f64::from_bits(packet.y as u64),
                f64::from_bits(packet.z as u64),
            ),
            packet.on_ground,
        )),
        "velocity" => Ok(MoveReplayPacket::Velocity(Vec3::new(
            f64::from_bits(packet.x as u64),
            f64::from_bits(packet.y as u64),
            f64::from_bits(packet.z as u64),
        ))),
        "sleep" => Ok(MoveReplayPacket::Sleep),
        "dimension" => Ok(MoveReplayPacket::ChangeDimension),
        "impulse" => Ok(MoveReplayPacket::Impulse),
        "spin" => Ok(MoveReplayPacket::Spin),
        "startGlide" => Ok(MoveReplayPacket::StartGlide),
        "tickEnd" => Ok(MoveReplayPacket::TickEnd),
        "serverTick" => Ok(MoveReplayPacket::ServerTick),
        other => Err(format!("unknown movement packet {other}")),
    }
}
