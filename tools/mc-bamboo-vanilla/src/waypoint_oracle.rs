//! 定位栏路标包的编码对拍：官方 `ClientboundTrackedWaypointPacket.STREAM_CODEC` /
//! `TrackedWaypoint.STREAM_CODEC` 对 `mc-bamboo-protocol` 的 `TrackedWaypoint`。
//!
//! 三种形态（方块坐标、区块、方位角）各配 `TRACK` / `UPDATE`，加上 `UNTRACK`；颜色有无、
//! 各种样式、边界整数（VarInt 的 1 / 5 字节、`i32` 两端）、方位角的特殊浮点（±0、无穷、
//! NaN、最小正数）。UUID 题逐字节比官方工厂方法造出来的整包和单独的路标；所有题（含官方
//! 没有工厂的名字标识）再让官方解码器解 Bamboo 的字节、编回去，要求逐字节相同、没有剩余。
//!
//! Encoding oracle for the locator bar's waypoint packet: the official
//! `ClientboundTrackedWaypointPacket.STREAM_CODEC` / `TrackedWaypoint.STREAM_CODEC`
//! against `mc-bamboo-protocol`'s `TrackedWaypoint`. Each of the three shapes with
//! `TRACK` / `UPDATE`, plus `UNTRACK`; with and without colour, several styles,
//! edge integers and special floats. UUID cases compare the whole packet and the bare
//! waypoint with the official factories byte for byte; every case (including name
//! identifiers, which have no official factory) is also decoded by the official
//! decoder and encoded again, which must give the same bytes with nothing left over.

use std::{fs, path::Path, process::Command};

use mc_bamboo_protocol::packet::{
    ClientboundPacket,
    play::{TrackedWaypoint, WaypointIcon, WaypointId, WaypointOperation, WaypointShape},
};
use uuid::Uuid;

/// `--show` 的默认值。
const DEFAULT_SHOW: usize = 10;

/// 一题：Bamboo 的包和给官方的那一行。
///
/// One case: Bamboo's packet and the line handed to the official side.
struct Case {
    line: String,
    bytes: Vec<u8>,
    /// 名字标识的题官方没有工厂方法，只做解码重编。
    ///
    /// Name-identifier cases have no official factory; only the round trip runs.
    uuid: bool,
}

const UUIDS: [u128; 3] = [0, 0x0011_2233_4455_6677_8899_aabb_ccdd_eeff, u128::MAX];

const STYLES: [&str; 3] = [
    "minecraft:default",
    "minecraft:bowtie",
    "bamboo:a_rather_long_custom_waypoint_style_name",
];

/// 颜色：没有、黑、白、红队、黑队（`0x303030` 带 alpha）、负数、alpha 里有杂位。
///
/// Colours: none, black, white, the red team, the black team (`0x303030` with
/// alpha), negative, junk in the alpha byte.
const COLORS: [Option<i32>; 7] = [
    None,
    Some(0),
    Some(0x00ff_ffff),
    Some(0x00ff_5555),
    Some(-13_619_152),
    Some(-1),
    Some(0x7f12_3456),
];

fn shapes() -> Vec<WaypointShape> {
    let mut shapes = vec![
        WaypointShape::Vec3i { x: 0, y: 0, z: 0 },
        WaypointShape::Vec3i {
            x: 1,
            y: -1,
            z: 300,
        },
        WaypointShape::Vec3i {
            x: -30_000_000,
            y: -64,
            z: 30_000_000,
        },
        WaypointShape::Vec3i {
            x: i32::MIN,
            y: i32::MAX,
            z: 127,
        },
        WaypointShape::Vec3i {
            x: 128,
            y: -129,
            z: 16_384,
        },
        WaypointShape::Chunk { x: 0, z: 0 },
        WaypointShape::Chunk { x: -1, z: 1 },
        WaypointShape::Chunk {
            x: 1_875_000,
            z: -1_875_000,
        },
        WaypointShape::Chunk {
            x: i32::MIN,
            z: i32::MAX,
        },
    ];
    let angles = [
        0.0_f32,
        -0.0,
        std::f32::consts::PI,
        -std::f32::consts::PI,
        0.123_45,
        f32::MIN_POSITIVE,
        f32::from_bits(1),
        f32::MAX,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::NAN,
    ];
    shapes.extend(angles.into_iter().map(WaypointShape::Azimuth));
    shapes
}

fn shape_text(shape: WaypointShape) -> String {
    match shape {
        WaypointShape::Empty => "empty".to_owned(),
        WaypointShape::Vec3i { x, y, z } => format!("vec3i {x} {y} {z}"),
        WaypointShape::Chunk { x, z } => format!("chunk {x} {z}"),
        WaypointShape::Azimuth(angle) => format!("azimuth {}", angle.to_bits() as i32),
    }
}

fn operation_text(operation: WaypointOperation) -> &'static str {
    match operation {
        WaypointOperation::Track => "track",
        WaypointOperation::Untrack => "untrack",
        WaypointOperation::Update => "update",
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn case(index: usize, packet: &TrackedWaypoint<'_>) -> Case {
    let mut bytes = Vec::new();
    packet.write_body(&mut bytes);
    let id = match packet.id {
        WaypointId::Uuid(uuid) => format!("u:{}", uuid.simple()),
        WaypointId::Name(name) => format!("n:{}", hex(name.as_bytes())),
    };
    let color = packet
        .icon
        .color
        .map_or_else(|| "-".to_owned(), |color| color.to_string());
    let line = format!(
        "{index} {} {id} {} {color} {} {}",
        operation_text(packet.operation),
        packet.icon.style,
        shape_text(packet.shape),
        hex(&bytes),
    );
    Case {
        line,
        bytes,
        uuid: matches!(packet.id, WaypointId::Uuid(_)),
    }
}

fn cases() -> Vec<Case> {
    let mut cases = Vec::new();
    let mut next = 0;
    for (shape_index, shape) in shapes().into_iter().enumerate() {
        for operation in [WaypointOperation::Track, WaypointOperation::Update] {
            for (color_index, color) in COLORS.into_iter().enumerate() {
                let pick = shape_index + color_index;
                let packet = TrackedWaypoint {
                    operation,
                    id: WaypointId::Uuid(Uuid::from_u128(UUIDS[pick % UUIDS.len()])),
                    icon: WaypointIcon {
                        style: STYLES[pick % STYLES.len()],
                        color,
                    },
                    shape,
                };
                cases.push(case(next, &packet));
                next += 1;
            }
        }
    }
    for uuid in UUIDS {
        cases.push(case(next, &TrackedWaypoint::untrack(Uuid::from_u128(uuid))));
        next += 1;
    }
    // 名字标识：官方只在客户端自己用，服务端从不发；这里只验解码重编。
    // Name identifiers: only the client uses them, the server never sends one;
    // only the round trip is checked.
    let long = "x".repeat(200);
    for (index, name) in ["", "a", "名字", long.as_str()].into_iter().enumerate() {
        let shapes = shapes();
        let packet = TrackedWaypoint {
            operation: WaypointOperation::Track,
            id: WaypointId::Name(name),
            icon: WaypointIcon {
                style: STYLES[index % STYLES.len()],
                color: COLORS[index % COLORS.len()],
            },
            shape: shapes[index * 5 % shapes.len()],
        };
        cases.push(case(next, &packet));
        next += 1;
    }
    cases
}

/// 解析选项里的 `--show N`。
///
/// Parse `--show N` from the options.
fn show_limit(options: &[&str]) -> Result<usize, String> {
    match options {
        [] => Ok(DEFAULT_SHOW),
        ["--show", count] => count
            .parse()
            .map_err(|_| format!("--show 需要一个整数，收到 {count}")),
        _ => Err("usage: waypoint-oracle <java> [--show N]".to_owned()),
    }
}

pub fn run(mut command: Command, cases_path: &Path, options: &[&str]) -> Result<(), String> {
    let show = show_limit(options)?;
    let cases = cases();
    let text: Vec<&str> = cases.iter().map(|case| case.line.as_str()).collect();
    fs::write(cases_path, text.join("\n") + "\n")
        .map_err(|error| format!("cannot write cases file: {error}"))?;
    command.env("JAVA_TOOL_OPTIONS", "-Xmx2g");
    let output = command
        .arg(cases_path)
        .output()
        .map_err(|error| format!("cannot run WaypointOracle: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "WaypointOracle failed: {}\n{}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    compare(&cases, &String::from_utf8_lossy(&output.stdout), show)
}

fn compare(cases: &[Case], stdout: &str, show: usize) -> Result<(), String> {
    let mut mismatches = Vec::new();
    let mut answered = 0;
    let (mut packet_checks, mut waypoint_checks, mut round_trips) = (0, 0, 0);
    for line in stdout.lines().filter(|line| line.starts_with("C ")) {
        let parts: Vec<&str> = line.split(' ').collect();
        let [_, index, packet, waypoint, rest @ ..] = parts.as_slice() else {
            mismatches.push(format!("unparsable line: {line}"));
            continue;
        };
        let Some(case) = index
            .parse::<usize>()
            .ok()
            .and_then(|index| cases.get(index))
        else {
            mismatches.push(format!("unknown case: {line}"));
            continue;
        };
        answered += 1;
        let mine = hex(&case.bytes);
        if case.uuid {
            packet_checks += 1;
            if *packet != mine {
                mismatches.push(format!(
                    "case {index} packet: official {packet} bamboo {mine} ({})",
                    case.line
                ));
            }
            // 包体去掉开头一个字节的操作 VarInt 就是路标本身。
            // The body without its one-byte operation VarInt is the waypoint itself.
            waypoint_checks += 1;
            let bare = hex(&case.bytes[1..]);
            if *waypoint != bare {
                mismatches.push(format!(
                    "case {index} waypoint: official {waypoint} bamboo {bare} ({})",
                    case.line
                ));
            }
        }
        round_trips += 1;
        match rest {
            [reencoded, left] if *reencoded == mine && *left == "0" => {}
            other => mismatches.push(format!(
                "case {index} round trip: official decoder gave {} for bamboo {mine}",
                other.join(" ")
            )),
        }
    }
    if answered != cases.len() {
        mismatches.push(format!(
            "official side answered {answered} of {} cases",
            cases.len()
        ));
    }
    println!(
        "waypoint-oracle: {} cases, {packet_checks} packet / {waypoint_checks} waypoint byte checks, \
         {round_trips} official round trips, {} mismatches",
        cases.len(),
        mismatches.len()
    );
    for mismatch in mismatches.iter().take(show) {
        println!("  {mismatch}");
    }
    if mismatches.is_empty() {
        Ok(())
    } else {
        Err(format!("{} mismatches", mismatches.len()))
    }
}
