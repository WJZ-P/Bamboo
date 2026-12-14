//! 官方 `Timeline.DIRECT_CODEC` 和 `WorldClock.DIRECT_CODEC`：解码、校验、编成网络 NBT（`NETWORK_CODEC`
//! 只留可同步的属性轨道），并抽出服务端要读的轨道（[`mc_bamboo_data::timeline`]）。
//!
//! 未接入的服务端轨道单独告警，保留同一条时间线的其他轨道和标记。
//!
//! The official `Timeline.DIRECT_CODEC` and `WorldClock.DIRECT_CODEC`: decode, validate, encode the
//! network NBT (`NETWORK_CODEC` keeps only syncable attribute tracks) and extract the tracks the
//! server reads ([`mc_bamboo_data::timeline`]). Keep other tracks and markers when warning
//! about a server-only attribute without a reader.

mod ambient;
pub(crate) mod appearance;

use mc_bamboo_data::timeline::{
    ACTIVITIES, Attribute, EASE_NAMES, Ease, MOON_PHASES, Marker, Modifier, Timeline, Track, Value,
};
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::components::java_hash::hash_order;
use serde_json::Value as Json;

/// 属性值的类型（`AttributeTypes`）。 / An attribute's value type (`AttributeTypes`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Boolean,
    TriState,
    Float,
    Angle,
    Rgb,
    Argb,
    MoonPhase,
    Activity,
    Bed,
    Particle,
    AmbientParticles,
    Music,
    AmbientSounds,
    Spawns,
}

/// `AttributeRange`：`None` 是 `any()`。 / `AttributeRange`; `None` is `any()`.
type Range = Option<(f32, f32)>;

const UNIT: Range = Some((0.0, 1.0));
const NON_NEGATIVE: Range = Some((0.0, f32::INFINITY));

/// `EnvironmentAttributes` 的全部 51 种：（名字，类型，范围，可同步）。
/// All 51 `EnvironmentAttributes`: (name, type, range, syncable).
const ATTRIBUTES: [(&str, Kind, Range, bool); 51] = [
    ("visual/fog_color", Kind::Rgb, None, true),
    ("visual/fog_start_distance", Kind::Float, None, true),
    ("visual/fog_end_distance", Kind::Float, NON_NEGATIVE, true),
    (
        "visual/sky_fog_end_distance",
        Kind::Float,
        NON_NEGATIVE,
        true,
    ),
    (
        "visual/cloud_fog_end_distance",
        Kind::Float,
        NON_NEGATIVE,
        true,
    ),
    ("visual/water_fog_color", Kind::Rgb, None, true),
    ("visual/water_fog_start_distance", Kind::Float, None, true),
    (
        "visual/water_fog_end_distance",
        Kind::Float,
        NON_NEGATIVE,
        true,
    ),
    ("visual/sky_color", Kind::Rgb, None, true),
    ("visual/sunrise_sunset_color", Kind::Argb, None, true),
    ("visual/cloud_color", Kind::Argb, None, true),
    ("visual/cloud_height", Kind::Float, None, true),
    ("visual/sun_angle", Kind::Angle, None, true),
    ("visual/moon_angle", Kind::Angle, None, true),
    ("visual/star_angle", Kind::Angle, None, true),
    ("visual/moon_phase", Kind::MoonPhase, None, true),
    ("visual/star_brightness", Kind::Float, UNIT, true),
    ("visual/block_light_tint", Kind::Rgb, None, true),
    ("visual/sky_light_color", Kind::Rgb, None, true),
    ("visual/sky_light_factor", Kind::Float, UNIT, true),
    ("visual/night_vision_color", Kind::Rgb, None, true),
    ("visual/ambient_light_color", Kind::Rgb, None, true),
    (
        "visual/default_dripstone_particle",
        Kind::Particle,
        None,
        true,
    ),
    (
        "visual/ambient_particles",
        Kind::AmbientParticles,
        None,
        true,
    ),
    ("audio/background_music", Kind::Music, None, true),
    ("audio/music_volume", Kind::Float, UNIT, true),
    ("audio/ambient_sounds", Kind::AmbientSounds, None, true),
    ("audio/firefly_bush_sounds", Kind::Boolean, None, true),
    (
        "gameplay/sky_light_level",
        Kind::Float,
        Some((0.0, 15.0)),
        true,
    ),
    ("gameplay/can_start_raid", Kind::Boolean, None, false),
    ("gameplay/water_evaporates", Kind::Boolean, None, true),
    ("gameplay/bed_rule", Kind::Bed, None, false),
    ("gameplay/straw_bed_rule", Kind::Bed, None, false),
    ("gameplay/respawn_anchor_works", Kind::Boolean, None, false),
    (
        "gameplay/nether_portal_spawns_piglin",
        Kind::Boolean,
        None,
        false,
    ),
    ("gameplay/fast_lava", Kind::Boolean, None, true),
    (
        "gameplay/increased_fire_burnout",
        Kind::Boolean,
        None,
        false,
    ),
    ("gameplay/eyeblossom_open", Kind::TriState, None, false),
    ("gameplay/turtle_egg_hatch_chance", Kind::Float, UNIT, false),
    ("gameplay/piglins_zombify", Kind::Boolean, None, true),
    ("gameplay/snow_golem_melts", Kind::Boolean, None, false),
    ("gameplay/creaking_active", Kind::Boolean, None, true),
    (
        "gameplay/surface_slime_spawn_chance",
        Kind::Float,
        UNIT,
        false,
    ),
    (
        "gameplay/cat_waking_up_gift_chance",
        Kind::Float,
        UNIT,
        false,
    ),
    ("gameplay/bees_stay_in_hive", Kind::Boolean, None, false),
    ("gameplay/monsters_burn", Kind::Boolean, None, false),
    (
        "gameplay/can_pillager_patrol_spawn",
        Kind::Boolean,
        None,
        false,
    ),
    ("gameplay/natural_mob_spawns", Kind::Spawns, None, false),
    (
        "gameplay/creature_world_gen_spawn_probability",
        Kind::Float,
        Some((0.0, 0.999_999_9)),
        false,
    ),
    ("gameplay/villager_activity", Kind::Activity, None, false),
    (
        "gameplay/baby_villager_activity",
        Kind::Activity,
        None,
        false,
    ),
];

/// 一种类型的修饰库里有没有这个修饰。 / Whether a type's modifier library has this modifier.
fn allowed(kind: Kind, modifier: Modifier) -> bool {
    use Modifier as M;
    if modifier == M::Override {
        return true;
    }
    match kind {
        Kind::Boolean => matches!(
            modifier,
            M::And | M::Nand | M::Or | M::Nor | M::Xor | M::Xnor
        ),
        Kind::Float | Kind::Angle => matches!(
            modifier,
            M::AlphaBlend | M::Add | M::Subtract | M::Multiply | M::Minimum | M::Maximum
        ),
        Kind::Rgb | Kind::Argb => matches!(
            modifier,
            M::AlphaBlend | M::Add | M::Subtract | M::Multiply | M::Other
        ),
        _ => false,
    }
}

/// 解码出来的一条时间线：服务端视图、网络 NBT，以及有没有碰到还没接的类型。
/// One decoded timeline: the server view, the network NBT, and whether it hit an unwired type.
pub(super) struct Decoded {
    pub(super) timeline: Timeline,
    pub(super) network: Tag,
    pub(super) unwired: Option<String>,
}

/// `Timeline.DIRECT_CODEC`。`clocks` 是本世界的时钟键。
/// `Timeline.DIRECT_CODEC`. `clocks` are this world's clock keys.
pub(super) fn decode(key: &str, value: &Json, clocks: &[String]) -> Result<Decoded, String> {
    let Json::Object(fields) = value else {
        return Err(format!("Not a JSON object: {value}"));
    };
    let clock = match fields.get("clock") {
        Some(Json::String(name)) => {
            let name = identifier(name);
            if !clocks.contains(&name) {
                return Err(format!(
                    "Unknown registry key in ResourceKey[minecraft:root / minecraft:world_clock]: {name}"
                ));
            }
            name
        }
        Some(other) => return Err(format!("clock: Not a string: {other}")),
        None => return Err("No key clock".to_owned()),
    };
    let period = match fields.get("period_ticks") {
        None => None,
        Some(Json::Number(number)) => match number.as_i64() {
            Some(period) if period > 0 && period <= i64::from(i32::MAX) => Some(period as i32),
            _ => return Err(format!("Value must be positive: {number}")),
        },
        Some(other) => return Err(format!("period_ticks: Not a number: {other}")),
    };
    let mut tracks = Vec::new();
    let mut beds = Vec::new();
    let mut spawns = Vec::new();
    let mut network_tracks = Vec::new();
    let mut unwired = None;
    if let Some(value) = fields.get("tracks") {
        let Json::Object(entries) = value else {
            return Err(format!("tracks: Not a JSON object: {value}"));
        };
        let mut sorted: Vec<(String, &Json)> = entries
            .iter()
            .map(|(name, track)| (identifier(name), track))
            .collect();
        sorted.sort_by(|a, b| a.0.cmp(&b.0));
        for (name, track) in sorted {
            let Some(&(_, kind, range, syncable)) = ATTRIBUTES
                .iter()
                .find(|(attribute, ..)| name.strip_prefix("minecraft:") == Some(*attribute))
            else {
                return Err(format!(
                    "Unknown registry key in ResourceKey[minecraft:root / minecraft:environment_attribute]: {name}"
                ));
            };
            let (server, network) =
                track_of(&name, kind, range, period, track, &mut beds, &mut spawns)
                    .map_err(|error| format!("tracks: {name}: {error}"))?;
            if kind == Kind::Spawns && server.is_none() {
                unwired.get_or_insert_with(|| name.clone());
            }
            if let (Some(attribute), Some(server)) = (Attribute::by_name(&name), server) {
                tracks.push(Track {
                    attribute,
                    ..server
                });
            }
            if syncable {
                network_tracks.push((name, network));
            }
        }
    }
    let mut markers = Vec::new();
    let mut network_markers = Vec::new();
    if let Some(value) = fields.get("time_markers") {
        let Json::Object(entries) = value else {
            return Err(format!("time_markers: Not a JSON object: {value}"));
        };
        for (name, marker) in entries {
            let (ticks, show) = match marker {
                Json::Number(_) => (non_negative(marker)?, false),
                Json::Object(marker) => (
                    non_negative(marker.get("ticks").ok_or("No key ticks")?)?,
                    match marker.get("show_in_commands") {
                        None => false,
                        Some(Json::Bool(show)) => *show,
                        Some(other) => return Err(format!("Not a boolean: {other}")),
                    },
                ),
                other => return Err(format!("time_markers: {name}: Not a number: {other}")),
            };
            let name = identifier(name);
            if let Some(period) = period
                && ticks >= period
            {
                return Err(format!("Time Marker {name} must be in range [0; {period})"));
            }
            network_markers.push((
                name.clone(),
                if show {
                    Tag::Compound(vec![
                        ("ticks".to_owned(), Tag::Int(ticks)),
                        ("show_in_commands".to_owned(), Tag::Byte(1)),
                    ])
                } else {
                    Tag::Int(ticks)
                },
            ));
            markers.push(Marker {
                key: name,
                ticks,
                show_in_commands: show,
            });
        }
    }
    // 按 `Timeline.NETWORK_CODEC` 的字段顺序放进复合标签，再换成 `HashMap` 的遍历顺序。
    // Put fields in `Timeline.NETWORK_CODEC` order, then switch to `HashMap` iteration order.
    let mut network = vec![("clock".to_owned(), Tag::String(clock.clone()))];
    if let Some(period) = period {
        network.push(("period_ticks".to_owned(), Tag::Int(period)));
    }
    if !network_tracks.is_empty() {
        network.push(("tracks".to_owned(), Tag::Compound(network_tracks)));
    }
    if !network_markers.is_empty() {
        network.push(("time_markers".to_owned(), Tag::Compound(network_markers)));
    }
    Ok(Decoded {
        timeline: Timeline {
            key: key.to_owned(),
            clock,
            period,
            tracks,
            beds,
            spawns,
            markers,
        },
        network: hash_order(Tag::Compound(network)),
        unwired,
    })
}

/// `Timeline.validateRegistry`：同一个时钟上的时间标记不能重名。
/// `Timeline.validateRegistry`: time marker names must be unique per clock.
pub(super) fn validate_markers(timelines: &[Timeline]) -> Result<(), String> {
    let mut seen: Vec<(&str, &str)> = Vec::new();
    for timeline in timelines {
        for marker in &timeline.markers {
            let entry = (timeline.clock.as_str(), marker.key.as_str());
            if seen.contains(&entry) {
                return Err(format!(
                    "{} was defined multiple times in {}",
                    marker.key, timeline.clock
                ));
            }
            seen.push(entry);
        }
    }
    Ok(())
}

/// `WorldClock.DIRECT_CODEC` 是 `MapCodec.unitCodec`：任何 JSON 对象都行，网络上是空复合。
/// `WorldClock.DIRECT_CODEC` is a `MapCodec.unitCodec`: any JSON object, an empty compound on the
/// wire.
pub(super) fn world_clock(value: &Json) -> Result<((), Tag), String> {
    match value {
        Json::Object(_) => Ok(((), Tag::Compound(Vec::new()))),
        other => Err(format!("Not a JSON object: {other}")),
    }
}

fn modifier_for(
    name: &str,
    kind: Kind,
    fields: &serde_json::Map<String, Json>,
) -> Result<(Modifier, String), String> {
    let (modifier, modifier_name) = match fields.get("modifier") {
        None => (Modifier::Override, "override".to_owned()),
        Some(Json::String(id)) => (
            Modifier::by_name(id).ok_or_else(|| format!("Unknown element name:{id}"))?,
            id.clone(),
        ),
        Some(other) => return Err(format!("modifier: Not a string: {other}")),
    };
    let valid = match (kind, modifier) {
        (Kind::Spawns, Modifier::Other) => modifier_name == "overlay",
        (Kind::AmbientParticles, Modifier::Other) => modifier_name == "append",
        (Kind::Rgb | Kind::Argb, Modifier::Other) => modifier_name == "blend_to_gray",
        _ => allowed(kind, modifier),
    };
    if !valid {
        return Err(format!("Modifier {modifier_name} is not valid for {name}"));
    }
    Ok((modifier, modifier_name))
}

/// 维度类型和群系的可同步环境属性，按注册名排序后写入复合标签。
/// Syncable dimension and biome attributes, inserted by sorted registry name.
pub(super) fn network_attributes(value: &Json) -> Result<Option<Tag>, String> {
    let attributes = value.as_object().ok_or("expected environment attributes")?;
    let mut result = Vec::new();
    for (name, value) in attributes {
        let name = identifier(name);
        let Some(&(_, kind, range, sync)) = ATTRIBUTES
            .iter()
            .find(|(key, ..)| name.strip_prefix("minecraft:") == Some(*key))
        else {
            return Err(format!("unknown environment attribute {name}"));
        };
        if kind == Kind::Spawns {
            continue;
        }
        let (modifier, modifier_name, argument_value) = match value.as_object() {
            Some(fields) if fields.contains_key("modifier") => {
                let (m, n) = modifier_for(&name, kind, fields)?;
                (
                    m,
                    n,
                    fields.get("argument").ok_or("missing attribute argument")?,
                )
            }
            _ => (Modifier::Override, String::new(), value),
        };
        let (_, mut tag) = argument(
            kind,
            range,
            modifier,
            argument_value,
            &mut Vec::new(),
            &mut Vec::new(),
        )?;
        if !sync {
            continue;
        }
        if modifier != Modifier::Override {
            tag = Tag::Compound(vec![
                ("modifier".into(), Tag::String(modifier_name)),
                ("argument".into(), tag),
            ]);
        }
        result.push((name, tag));
    }
    result.sort_by(|a, b| a.0.cmp(&b.0));
    // optionalFieldOf 在网络过滤之前和 EMPTY 比较。仅有服务端属性时仍写空复合标签。
    // optionalFieldOf compares with EMPTY before network filtering. Server-only maps encode as {}.
    Ok((!attributes.is_empty()).then(|| hash_order(Tag::Compound(result))))
}

/// `AttributeTrack.createCodec`：服务端视图（服务端不读的属性也照样解出来，调用方丢掉）和网络 NBT。
/// `AttributeTrack.createCodec`: the server view and the network NBT.
fn track_of(
    name: &str,
    kind: Kind,
    range: Range,
    period: Option<i32>,
    value: &Json,
    beds: &mut Vec<mc_bamboo_data::timeline::BedFrame>,
    spawns: &mut Vec<mc_bamboo_data::timeline::SpawnFrame>,
) -> Result<(Option<Track>, Tag), String> {
    let Json::Object(fields) = value else {
        return Err(format!("Not a JSON object: {value}"));
    };
    let (modifier, modifier_name) = modifier_for(name, kind, fields)?;
    let ease = match fields.get("ease") {
        None => (Ease::Linear, None),
        Some(value) => ease(value)?,
    };
    let Some(Json::Array(frames)) = fields.get("keyframes") else {
        return Err("No key keyframes".to_owned());
    };
    if frames.is_empty() {
        return Err("Keyframes must not be empty".to_owned());
    }
    let mut keyframes = Vec::with_capacity(frames.len());
    let mut network_frames = Vec::with_capacity(frames.len());
    for frame in frames {
        let Json::Object(frame) = frame else {
            return Err(format!("Not a JSON object: {frame}"));
        };
        let ticks = non_negative(frame.get("ticks").ok_or("No key ticks")?)?;
        let raw = frame.get("value").ok_or("No key value")?;
        let (value, tag) = argument(kind, range, modifier, raw, beds, spawns)?;
        keyframes.push((ticks, value));
        network_frames.push(Tag::Compound(vec![
            ("ticks".to_owned(), Tag::Int(ticks)),
            ("value".to_owned(), tag),
        ]));
    }
    // `KeyframeTrack.validateKeyframes`。
    for pair in keyframes.windows(2) {
        if pair[1].0 < pair[0].0 {
            return Err("Keyframes must be ordered by ticks field".to_owned());
        }
    }
    for window in keyframes.windows(3) {
        if window[0].0 == window[2].0 {
            return Err(format!(
                "More than 2 keyframes on same tick: {}",
                window[0].0
            ));
        }
    }
    if let Some(period) = period {
        for (ticks, _) in &keyframes {
            if *ticks > period {
                return Err(format!(
                    "Keyframe at tick {ticks} must be in range [0; {period}]"
                ));
            }
        }
    }
    let mut network = Vec::new();
    if modifier != Modifier::Override {
        network.push(("modifier".to_owned(), Tag::String(modifier_name)));
    }
    network.push(("keyframes".to_owned(), Tag::List(network_frames)));
    if let Some(tag) = ease.1 {
        network.push(("ease".to_owned(), tag));
    }
    let server = keyframes
        .iter()
        .all(|(_, value)| value.is_some())
        .then(|| Track {
            // 调用方按名字填上真正的属性。 / The caller fills in the real attribute by name.
            attribute: Attribute::SkyLightLevel,
            modifier,
            ease: ease.0,
            keyframes: keyframes
                .iter()
                .filter_map(|(ticks, value)| value.map(|value| (*ticks, value)))
                .collect(),
        });
    Ok((server, Tag::Compound(network)))
}

/// `EasingType.CODEC`：名字，或者 `{cubic_bezier: [x1, y1, x2, y2]}`。
/// `EasingType.CODEC`: a name, or `{cubic_bezier: [x1, y1, x2, y2]}`.
fn ease(value: &Json) -> Result<(Ease, Option<Tag>), String> {
    match value {
        Json::String(name) => {
            let ease = match name.as_str() {
                "linear" => return Ok((Ease::Linear, None)),
                "constant" => Ease::Constant,
                other => Ease::Named(
                    EASE_NAMES
                        .iter()
                        .position(|known| *known == other)
                        .ok_or_else(|| format!("Unknown element name:{other}"))?
                        as u8,
                ),
            };
            Ok((ease, Some(Tag::String(name.clone()))))
        }
        Json::Object(fields) => {
            let Some(Json::Array(controls)) = fields.get("cubic_bezier") else {
                return Err("No key cubic_bezier".to_owned());
            };
            if controls.len() != 4 {
                return Err(format!(
                    "Input is not a list of 4 elements: {}",
                    Json::Array(controls.clone())
                ));
            }
            let mut out = [0.0_f32; 4];
            for (slot, value) in out.iter_mut().zip(controls) {
                *slot = value
                    .as_f64()
                    .ok_or_else(|| format!("Not a number: {value}"))?
                    as f32;
            }
            if !(0.0..=1.0).contains(&out[0]) {
                return Err("x1 must be in range [0; 1]".to_owned());
            }
            if !(0.0..=1.0).contains(&out[2]) {
                return Err("x2 must be in range [0; 1]".to_owned());
            }
            Ok((
                Ease::Bezier(out),
                Some(Tag::Compound(vec![(
                    "cubic_bezier".to_owned(),
                    Tag::List(out.iter().map(|value| Tag::Float(*value)).collect()),
                )])),
            ))
        }
        other => Err(format!("Not a string: {other}")),
    }
}

fn bed_frame(value: &Json) -> Result<mc_bamboo_data::timeline::BedFrame, String> {
    use mc_bamboo_data::dimension::{BedRule, BedRuleTest};

    let test = |key: &str| match value[key].as_str() {
        Some("always") => Ok(BedRuleTest::Always),
        Some("when_dark") => Ok(BedRuleTest::WhenDark),
        Some("never") => Ok(BedRuleTest::Never),
        _ => Err(format!("Invalid bed rule {key}")),
    };
    let flag = |key: &str| match value.get(key) {
        None => Ok(false),
        Some(Json::Bool(b)) => Ok(*b),
        _ => Err(format!("Expected boolean {key}")),
    };
    let message = if let Some(text) = value.get("error_message") {
        let mut bytes = Vec::new();
        super::component(text, "error_message")?.write_network(&mut bytes);
        Some(bytes.into())
    } else {
        None
    };
    Ok(mc_bamboo_data::timeline::BedFrame {
        rule: BedRule {
            can_sleep: test("can_sleep")?,
            can_set_spawn: test("can_set_spawn")?,
            destroy_on_use: flag("destroy_on_use")?,
            destroy_on_leave: flag("destroy_on_leave")?,
            error_message: None,
        },
        message,
    })
}

/// 一个关键帧的值：按修饰选参数的编解码（`override` 是属性本身的值，带范围校验）。返回服务端的
/// 值（服务端用不上的类型是 `None`）和网络 NBT。
///
/// One keyframe value, decoded with the modifier's argument codec (`override` uses the attribute's
/// own value codec with its range). Returns the server value (`None` for types the server does not
/// use) and the network NBT.
fn argument(
    kind: Kind,
    range: Range,
    modifier: Modifier,
    value: &Json,
    beds: &mut Vec<mc_bamboo_data::timeline::BedFrame>,
    spawns: &mut Vec<mc_bamboo_data::timeline::SpawnFrame>,
) -> Result<(Option<Value>, Tag), String> {
    match (kind, modifier) {
        (Kind::Boolean, _) => match value {
            Json::Bool(flag) => Ok((Some(Value::Bool(*flag)), Tag::Byte(i8::from(*flag)))),
            other => Err(format!("Not a boolean: {other}")),
        },
        (Kind::TriState, _) => {
            let state = match value {
                Json::Bool(flag) => Some(*flag),
                Json::String(name) if name == "true" => Some(true),
                Json::String(name) if name == "false" => Some(false),
                Json::String(name) if name == "default" => None,
                other => return Err(format!("Not a boolean: {other}")),
            };
            let tag = match state {
                Some(flag) => Tag::Byte(i8::from(flag)),
                None => Tag::String("default".to_owned()),
            };
            Ok((Some(Value::TriState(state)), tag))
        }
        (Kind::Float | Kind::Angle, Modifier::AlphaBlend) => {
            let (number, alpha) = match value {
                Json::Object(fields) => {
                    let number = float(fields.get("value").ok_or("No key value")?)?;
                    let alpha = match fields.get("alpha") {
                        None => 1.0,
                        Some(alpha) => float(alpha)?,
                    };
                    if !(0.0..=1.0).contains(&alpha) {
                        return Err(format!(
                            "Value {} outside of range [0.0:1.0]",
                            java_float(alpha)
                        ));
                    }
                    (number, alpha)
                }
                other => (float(other)?, 1.0),
            };
            let tag = if alpha == 1.0 {
                Tag::Float(number)
            } else {
                hash_order(Tag::Compound(vec![
                    ("value".to_owned(), Tag::Float(number)),
                    ("alpha".to_owned(), Tag::Float(alpha)),
                ]))
            };
            Ok((Some(Value::FloatAlpha(number, alpha)), tag))
        }
        (Kind::Float | Kind::Angle, _) => {
            let number = float(value)?;
            if modifier == Modifier::Override
                && let Some((min, max)) = range
                && !(number >= min && number <= max)
            {
                return Err(format!(
                    "{} is not in range [{}; {}]",
                    java_float(number),
                    java_float(min),
                    java_float(max)
                ));
            }
            Ok((Some(Value::Float(number)), Tag::Float(number)))
        }
        (Kind::Rgb | Kind::Argb, Modifier::Other) => blend_to_gray(value).map(|tag| (None, tag)),
        (Kind::Rgb, Modifier::AlphaBlend) | (Kind::Argb, _) => {
            let color = color(value, true)?;
            Ok((None, Tag::String(format!("#{color:08x}"))))
        }
        (Kind::Rgb, _) => {
            let color = color(value, false)?;
            Ok((None, Tag::String(format!("#{color:06x}"))))
        }
        (Kind::MoonPhase, _) => match value {
            Json::String(name) => {
                let index = MOON_PHASES
                    .iter()
                    .position(|phase| phase == name)
                    .ok_or_else(|| format!("Unknown element name:{name}"))?;
                Ok((Some(Value::Index(index as u8)), Tag::String(name.clone())))
            }
            other => Err(format!("Not a string: {other}")),
        },
        (Kind::Activity, _) => match value {
            Json::String(name) => {
                let name = identifier(name);
                let index = ACTIVITIES
                    .iter()
                    .position(|activity| *activity == name)
                    .ok_or_else(|| {
                        format!(
                            "Unknown registry key in ResourceKey[minecraft:root / minecraft:activity]: {name}"
                        )
                    })?;
                Ok((Some(Value::Index(index as u8)), Tag::String(name)))
            }
            other => Err(format!("Not a string: {other}")),
        },
        (Kind::Bed, _) => {
            let index = u32::try_from(beds.len()).map_err(|_| "Too many bed rules")?;
            beds.push(bed_frame(value)?);
            Ok((Some(Value::Bed(index)), Tag::Byte(0)))
        }
        (Kind::Particle, _) => super::enchantment::particle(value).map(|tag| (None, tag)),
        (Kind::AmbientParticles, _) => ambient::particles(value).map(|tag| (None, tag)),
        (Kind::Music, _) => ambient::music(value).map(|tag| (None, tag)),
        (Kind::AmbientSounds, _) => ambient::sounds(value).map(|tag| (None, tag)),
        (Kind::Spawns, _) => {
            let Some(frame) = super::generation::spawns::spawn_frame(value)? else {
                return Ok((None, Tag::Byte(0)));
            };
            let index = u32::try_from(spawns.len()).map_err(|_| "Too many spawn tables")?;
            spawns.push(frame);
            Ok((Some(Value::Spawns(index)), Tag::Byte(0)))
        }
    }
}

/// `ColorModifier.BLEND_TO_GRAY` 的参数：`{brightness, factor}`，都在 [0, 1]。
/// The `ColorModifier.BLEND_TO_GRAY` argument: `{brightness, factor}`, both in [0, 1].
fn blend_to_gray(value: &Json) -> Result<Tag, String> {
    let Json::Object(fields) = value else {
        return Err(format!("Not a JSON object: {value}"));
    };
    let mut out = Vec::new();
    for name in ["brightness", "factor"] {
        let number = float(fields.get(name).ok_or_else(|| format!("No key {name}"))?)?;
        if !(0.0..=1.0).contains(&number) {
            return Err(format!(
                "Value {} outside of range [0.0:1.0]",
                java_float(number)
            ));
        }
        out.push((name.to_owned(), Tag::Float(number)));
    }
    Ok(hash_order(Tag::Compound(out)))
}

/// `ExtraCodecs.STRING_RGB_VEC3_COLOR` / `STRING_ARGB_VEC4_COLOR` 解成整数颜色：`#rrggbb`
/// （`#aarrggbb`）、整数或者浮点列表（每通道 `floor(x * 255)`）。
///
/// `ExtraCodecs.STRING_RGB_VEC3_COLOR` / `STRING_ARGB_VEC4_COLOR` as an integer colour: `#rrggbb`
/// (`#aarrggbb`), an integer, or a float list (`floor(x * 255)` per channel).
pub(super) fn color(value: &Json, alpha: bool) -> Result<u32, String> {
    let digits = if alpha { 8 } else { 6 };
    match value {
        Json::String(text) => {
            let Some(hex) = text.strip_prefix('#') else {
                return Err("Hex color must begin with #".to_owned());
            };
            if hex.len() != digits {
                return Err(format!(
                    "Hex color is wrong size, expected {digits} digits but got {}",
                    hex.len()
                ));
            }
            u32::from_str_radix(hex, 16).map_err(|_| format!("Invalid color value: {text}"))
        }
        Json::Number(number) => number
            .as_i64()
            .map(|value| {
                let value = value as u32;
                if alpha { value } else { value & 0x00ff_ffff }
            })
            .ok_or_else(|| format!("Not a number: {number}")),
        Json::Array(channels) => {
            let wanted = if alpha { 4 } else { 3 };
            if channels.len() != wanted {
                return Err(format!("Input is not a list of {wanted} elements: {value}"));
            }
            let mut out = 0u32;
            for channel in channels {
                let channel = float(channel)?;
                let byte = (channel * 255.0).floor() as i32;
                out = (out << 8) | (byte as u32 & 0xff);
            }
            // `ARGB` 列表是 r, g, b, a：把 a 挪到最高位。
            // An `ARGB` list is r, g, b, a: move a to the top byte.
            Ok(if alpha { out.rotate_right(8) } else { out })
        }
        other => Err(format!("Not a string: {other}")),
    }
}

fn float(value: &Json) -> Result<f32, String> {
    value
        .as_f64()
        .map(|number| number as f32)
        .ok_or_else(|| format!("Not a number: {value}"))
}

/// `ExtraCodecs.NON_NEGATIVE_INT`。
fn non_negative(value: &Json) -> Result<i32, String> {
    match value.as_i64() {
        Some(number) if (0..=i64::from(i32::MAX)).contains(&number) => Ok(number as i32),
        Some(number) => Err(format!("Value must be non-negative: {number}")),
        None => Err(format!("Not a number: {value}")),
    }
}

/// 没写命名空间的标识符补上 `minecraft:`。 / Default a bare identifier to `minecraft:`.
fn identifier(name: &str) -> String {
    if name.contains(':') {
        name.to_owned()
    } else {
        format!("minecraft:{name}")
    }
}

/// Java `Float.toString` 的常见写法：整数值带 `.0`。
/// Java's `Float.toString` for common values: integral values get `.0`.
fn java_float(value: f32) -> String {
    if value.is_infinite() {
        if value > 0.0 { "Infinity" } else { "-Infinity" }.to_owned()
    } else if value.fract() == 0.0 && value.abs() < 1.0e7 {
        format!("{value:.1}")
    } else {
        format!("{value}")
    }
}

/// 核心包的时间线，按核心 ID 排（只改了时间线标签的世界用它展开维度）。
/// The core pack's timelines in core id order (used by worlds that only changed timeline tags).
pub(crate) fn core_timelines() -> Vec<Timeline> {
    let clocks: Vec<String> = mc_bamboo_data::world_registries::CORE_TABLES
        .iter()
        .find(|table| table.name == "minecraft:world_clock")
        .map(|table| table.keys.iter().map(|key| (*key).to_owned()).collect())
        .unwrap_or_default();
    let keys = mc_bamboo_data::world_registries::CORE_TABLES
        .iter()
        .find(|table| table.name == "minecraft:timeline")
        .map_or(&[][..], |table| table.keys);
    keys.iter()
        .filter_map(|key| {
            let path = format!(
                "{}/timeline/{}.json",
                key.split(':').next()?,
                key.split(':').nth(1)?
            );
            let (_, text) = mc_bamboo_data::world_registries::CORE_FILES
                .iter()
                .find(|(file, _)| *file == path)?;
            let value: Json = serde_json::from_str(text).ok()?;
            decode(key, &value, &clocks)
                .ok()
                .map(|decoded| decoded.timeline)
        })
        .collect()
}

/// 本世界每种维度类型叠的时间线（官方 `DimensionType.timelines()` 在建 `ServerLevel` 时按当时的
/// 标签展开，之后 `/reload` 不再变）。包没改时间线、也没改时间线标签时是 `None`，读者走核心快路径。
///
/// The timelines each dimension type layers in this world (official `DimensionType.timelines()`,
/// expanded from the tags when the `ServerLevel` is built and fixed across `/reload`). `None` when
/// packs changed neither timelines nor their tags, and readers take the core fast path.
pub(crate) fn timeline_set(
    timelines: Option<&[Timeline]>,
    tags: &mc_bamboo_data::tag_snapshot::TagSnapshot,
) -> Option<mc_bamboo_data::timeline::TimelineSet> {
    const REGISTRY: &str = "minecraft:timeline";
    if timelines.is_none() && tags.core_group(REGISTRY) {
        return None;
    }
    let timelines = timelines.map_or_else(core_timelines, <[Timeline]>::to_vec);
    let dimensions = mc_bamboo_data::world_registries::CORE_FILES
        .iter()
        .filter_map(|(path, text)| {
            let (namespace, rest) = path.split_once('/')?;
            let name = rest
                .strip_prefix("dimension_type/")?
                .strip_suffix(".json")?;
            let value: Json = serde_json::from_str(text).ok()?;
            let list = match value.get("timelines") {
                Some(Json::String(text)) => match text.strip_prefix('#') {
                    Some(tag) => tags
                        .find(REGISTRY, &identifier(tag))
                        .unwrap_or(&[])
                        .iter()
                        .filter_map(|&id| usize::try_from(id).ok())
                        .collect(),
                    None => index_of(&timelines, text).into_iter().collect(),
                },
                Some(Json::Array(items)) => items
                    .iter()
                    .filter_map(Json::as_str)
                    .filter_map(|key| index_of(&timelines, key))
                    .collect(),
                _ => Vec::new(),
            };
            Some((format!("{namespace}:{name}"), list))
        })
        .collect();
    Some(mc_bamboo_data::timeline::TimelineSet::new(
        timelines, dimensions,
    ))
}

fn index_of(timelines: &[Timeline], key: &str) -> Option<usize> {
    let key = identifier(key);
    timelines.iter().position(|timeline| timeline.key == key)
}

#[cfg(test)]
mod tests {
    use mc_bamboo_blocks::{sky, timeline};
    use mc_bamboo_data::{
        dimension::{DimId, DimensionFacts},
        timeline::{ACTIVITIES, Attribute, MOON_PHASES, Value},
    };

    /// 核心时间线喂给通用采样器，逐刻和 [`sky`] 的快路径逐位相同：覆盖日、月、早期游戏和村民
    /// 日程四条，跨一个完整月相周期再多一天，也跨过早期游戏的 120000 刻；下界和末地只叠
    /// `#universal`，停在维度层的值上。
    ///
    /// The core timelines fed to the generic sampler match the [`sky`] fast path bit for bit at
    /// every tick: day, moon, early game and villager schedule, over a full moon cycle plus a day
    /// and past the early-game tick 120000; the Nether and the End only layer `#universal` and keep
    /// their dimension values.
    #[test]
    fn core_timelines_match_the_fast_path_at_every_tick() {
        let set = super::timeline_set(
            Some(&super::core_timelines()),
            &mc_bamboo_data::tag_snapshot::TagSnapshot::default(),
        )
        .expect("a pack table always builds a set");
        assert_eq!(set.timelines.len(), 4);
        let overworld = DimensionFacts::of(DimId::Overworld);
        let in_overworld = set.for_dimension(overworld.type_key).count();
        assert_eq!(in_overworld, 4);
        let at = |dimension: &DimensionFacts, attribute, base, ticks| {
            timeline::apply(&set, dimension.type_key, attribute, base, ticks)
        };
        let float = |value: Value| match value {
            Value::Float(value) => value.to_bits(),
            other => panic!("{other:?}"),
        };
        let boolean = |value: Value| match value {
            Value::Bool(value) => value,
            other => panic!("{other:?}"),
        };
        for ticks in -1_000..=sky::MOON_PERIOD + sky::DAY_PERIOD {
            let o = overworld;
            let sky_light = at(o, Attribute::SkyLightLevel, Value::Float(15.0), ticks);
            assert_eq!(
                float(sky_light),
                (sky::MAX_SKY_LIGHT * sky::day_sky_light_factor(ticks)).to_bits(),
                "sky light {ticks}"
            );
            assert_eq!(
                boolean(at(o, Attribute::MonstersBurn, Value::Bool(false), ticks)),
                sky::monsters_burn(ticks),
                "monsters burn {ticks}"
            );
            assert_eq!(
                boolean(at(o, Attribute::BeesStayInHive, Value::Bool(false), ticks)),
                sky::bees_stay_in_hive(ticks),
                "bees {ticks}"
            );
            assert_eq!(
                boolean(at(o, Attribute::CreakingActive, Value::Bool(false), ticks)),
                sky::creaking_active(ticks),
                "creaking {ticks}"
            );
            assert_eq!(
                at(o, Attribute::EyeblossomOpen, Value::TriState(None), ticks),
                Value::TriState(Some(sky::eyeblossom_open(ticks))),
                "eyeblossom {ticks}"
            );
            assert_eq!(
                float(at(
                    o,
                    Attribute::CatWakingUpGiftChance,
                    Value::Float(0.0),
                    ticks
                )),
                sky::cat_waking_up_gift_chance_in(o, ticks).to_bits(),
                "cat gift {ticks}"
            );
            assert_eq!(
                float(at(
                    o,
                    Attribute::SurfaceSlimeSpawnChance,
                    Value::Float(0.0),
                    ticks
                )),
                sky::surface_slime_spawn_chance(ticks).to_bits(),
                "slime {ticks}"
            );
            let night_hatch = (21_062..21_905).contains(&ticks.rem_euclid(sky::DAY_PERIOD));
            assert_eq!(
                float(at(
                    o,
                    Attribute::TurtleEggHatchChance,
                    Value::Float(0.002),
                    ticks
                )),
                if night_hatch { 1.0_f32 } else { 0.002 }.to_bits(),
                "turtle egg {ticks}"
            );
            assert_eq!(
                boolean(at(
                    o,
                    Attribute::CanPillagerPatrolSpawn,
                    Value::Bool(true),
                    ticks
                )),
                mc_bamboo_blocks::entity::mob::patrol::can_patrol_spawn_at(ticks, -1),
                "patrol {ticks}"
            );
            let Value::Index(phase) = at(o, Attribute::MoonPhase, Value::Index(0), ticks) else {
                panic!("moon phase {ticks}");
            };
            assert_eq!(
                MOON_PHASES[usize::from(phase)],
                MOON_PHASES[(ticks.rem_euclid(sky::MOON_PERIOD) / sky::DAY_PERIOD) as usize],
                "moon {ticks}"
            );
            assert_eq!(
                float(at(o, Attribute::SunAngle, Value::Float(0.0), ticks)),
                sky::sun_angle(ticks).to_bits(),
                "sun {ticks}"
            );
            for (attribute, fast) in [
                (Attribute::VillagerActivity, sky::villager_activity(ticks)),
                (
                    Attribute::BabyVillagerActivity,
                    sky::baby_villager_activity(ticks),
                ),
            ] {
                let idle = ACTIVITIES.iter().position(|name| *name == "minecraft:idle");
                let base = Value::Index(idle.expect("idle") as u8);
                let Value::Index(index) = at(o, attribute, base, ticks) else {
                    panic!("{attribute:?} {ticks}");
                };
                assert_eq!(
                    ACTIVITIES[usize::from(index)],
                    format!("minecraft:{}", fast.name()),
                    "{attribute:?} {ticks}"
                );
            }
        }
        for dim in [DimId::Nether, DimId::End] {
            let facts = DimensionFacts::of(dim);
            let base = facts.attributes.sky_light_level;
            for ticks in [0, 6_000, 13_000, 18_000, 100_000] {
                assert_eq!(
                    at(facts, Attribute::SkyLightLevel, Value::Float(base), ticks),
                    Value::Float(base),
                    "{dim:?} {ticks}"
                );
                assert_eq!(
                    at(facts, Attribute::MonstersBurn, Value::Bool(false), ticks),
                    Value::Bool(false)
                );
            }
        }
    }
}
