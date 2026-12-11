//! 按键表的直接编解码器：旗帜图案、陶罐图案、盔甲纹饰的图案和材料、唱片、乐器和对话框。
//! 校验包里的定义，取出服务端要用的内容，并写出网络 `Codec` 的 NBT（这几张表的网络编解码器
//! 和直接编解码器相同）。
//!
//! Direct codecs of the keyed tables: banner and pot patterns, armour trim patterns and materials,
//! jukebox songs, instruments and dialogs. Validate a pack definition, take what the server uses and
//! write the NBT of the network codec (the same as the direct codec for these tables).

use mc_bamboo_data::keyed::{self, Instrument, Song};
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::packet::dialog::inline_definition;
use serde_json::{Map, Value};

use super::{
    component, int, string, top_level_order,
    variants::{identifier, object, sound},
};

/// 一条定义里服务端要的内容。
/// What the server takes from one definition.
pub(super) enum Content {
    Keys,
    Song(Song),
    Instrument(Instrument),
}

fn float(fields: &Map<String, Value>, name: &str) -> Result<f32, String> {
    let value = fields.get(name).ok_or_else(|| format!("No key {name}"))?;
    match value {
        Value::Number(number) => Ok(number.as_f64().unwrap_or(0.0) as f32),
        _ => Err(format!("{name}: Not a number: {value}")),
    }
}

/// 官方 `ExtraCodecs.POSITIVE_FLOAT`。
/// Official `ExtraCodecs.POSITIVE_FLOAT`.
fn positive(fields: &Map<String, Value>, name: &str) -> Result<f32, String> {
    let value = float(fields, name)?;
    if value > 0.0 {
        Ok(value)
    } else {
        Err(format!("{name}: Value must be positive: {value}"))
    }
}

/// 官方 `ExtraCodecs.NON_NEGATIVE_FLOAT`。
/// Official `ExtraCodecs.NON_NEGATIVE_FLOAT`.
fn non_negative(fields: &Map<String, Value>, name: &str) -> Result<f32, String> {
    let value = float(fields, name)?;
    if value >= 0.0 {
        Ok(value)
    } else {
        Err(format!("{name}: Value must be non-negative: {value}"))
    }
}

/// 官方 `Codec.BOOL` 读 JSON：布尔，或者数（非零为真）。
/// Official `Codec.BOOL` on JSON: a boolean, or a number (non-zero is true).
fn boolean(value: &Value, name: &str) -> Result<bool, String> {
    match value {
        Value::Bool(value) => Ok(*value),
        Value::Number(number) => Ok(number.as_f64().is_some_and(|value| value != 0.0)),
        _ => Err(format!("{name}: Not a boolean: {value}")),
    }
}

fn asset(fields: &Map<String, Value>) -> Result<(String, Tag), String> {
    Ok((
        "asset_id".to_owned(),
        Tag::String(identifier(fields.get("asset_id"), "asset_id")?),
    ))
}

fn description(fields: &Map<String, Value>) -> Result<(String, Tag), String> {
    let value = fields
        .get("description")
        .ok_or_else(|| "No key description".to_owned())?;
    Ok(("description".to_owned(), component(value, "description")?))
}

/// 官方 `BannerPattern.DIRECT_CODEC`。
/// Official `BannerPattern.DIRECT_CODEC`.
fn banner_pattern(fields: &Map<String, Value>) -> Result<Vec<(String, Tag)>, String> {
    let key = string(fields.get("translation_key"), "translation_key")?;
    Ok(vec![
        asset(fields)?,
        ("translation_key".to_owned(), Tag::String(key.to_owned())),
    ])
}

/// 官方 `TrimPattern.DIRECT_CODEC`：`decal` 缺省假，但总是写出。
/// Official `TrimPattern.DIRECT_CODEC`: `decal` defaults to false and is always written.
fn trim_pattern(fields: &Map<String, Value>) -> Result<Vec<(String, Tag)>, String> {
    let decal = match fields.get("decal") {
        Some(value) => boolean(value, "decal")?,
        None => false,
    };
    Ok(vec![
        asset(fields)?,
        description(fields)?,
        ("decal".to_owned(), Tag::Byte(i8::from(decal))),
    ])
}

/// 官方 `TrimMaterial.DIRECT_CODEC`。
/// Official `TrimMaterial.DIRECT_CODEC`.
fn trim_material(fields: &Map<String, Value>) -> Result<Vec<(String, Tag)>, String> {
    Ok(vec![
        (
            "palette_id".to_owned(),
            Tag::String(identifier(fields.get("palette_id"), "palette_id")?),
        ),
        description(fields)?,
    ])
}

/// 官方 `JukeboxSong.DIRECT_CODEC`：长度为正，比较器输出在 0 到 15。
/// Official `JukeboxSong.DIRECT_CODEC`: a positive length and a comparator output in 0..=15.
fn jukebox_song(fields: &Map<String, Value>) -> Result<(Song, Vec<(String, Tag)>), String> {
    let (_, sound_tag) = sound(fields.get("sound_event"), "sound_event")?;
    let length_in_seconds = positive(fields, "length_in_seconds")?;
    let comparator_output = int(fields.get("comparator_output"), "comparator_output")?;
    if !(0..=15).contains(&comparator_output) {
        return Err(format!(
            "comparator_output: Value {comparator_output} outside of range [0:15]"
        ));
    }
    Ok((
        Song {
            length_in_seconds,
            comparator_output,
        },
        vec![
            ("sound_event".to_owned(), sound_tag),
            description(fields)?,
            (
                "length_in_seconds".to_owned(),
                Tag::Float(length_in_seconds),
            ),
            ("comparator_output".to_owned(), Tag::Int(comparator_output)),
        ],
    ))
}

/// 官方 `Instrument.DIRECT_CODEC`：`durability_damage` 缺省 0，等于缺省时不写。
/// Official `Instrument.DIRECT_CODEC`: `durability_damage` defaults to 0 and is not written then.
fn instrument(fields: &Map<String, Value>) -> Result<(Instrument, Vec<(String, Tag)>), String> {
    let (sound_ref, sound_tag) = sound(fields.get("sound_event"), "sound_event")?;
    let use_duration = non_negative(fields, "use_duration")?;
    let range = positive(fields, "range")?;
    let durability_damage = match fields.get("durability_damage") {
        Some(value) => int(Some(value), "durability_damage")?,
        None => 0,
    };
    if durability_damage < 0 {
        return Err(format!(
            "durability_damage: Value must be non-negative: {durability_damage}"
        ));
    }
    let mut out = vec![
        ("sound_event".to_owned(), sound_tag),
        ("use_duration".to_owned(), Tag::Float(use_duration)),
        ("range".to_owned(), Tag::Float(range)),
    ];
    if durability_damage != 0 {
        out.push(("durability_damage".to_owned(), Tag::Int(durability_damage)));
    }
    out.push(description(fields)?);
    Ok((
        Instrument {
            sound: sound_ref,
            use_duration,
            range,
            durability_damage,
        },
        out,
    ))
}

/// 一张按键表的直接编解码器：返回服务端要的内容和网络 NBT。对话框在 [`dialog`] 里解。
/// The direct codec of one keyed table: what the server needs and the network NBT. Dialogs decode
/// in [`dialog`].
pub(super) fn decode(registry: &str, value: &Value) -> Result<(Content, Tag), String> {
    let fields = object(value, "")?;
    let (content, out) = match registry {
        keyed::BANNER_PATTERN => (Content::Keys, banner_pattern(fields)?),
        keyed::DECORATED_POT_PATTERN => (Content::Keys, vec![asset(fields)?]),
        keyed::TRIM_PATTERN => (Content::Keys, trim_pattern(fields)?),
        keyed::TRIM_MATERIAL => (Content::Keys, trim_material(fields)?),
        keyed::JUKEBOX_SONG => {
            let (song, out) = jukebox_song(fields)?;
            (Content::Song(song), out)
        }
        keyed::INSTRUMENT => {
            let (instrument, out) = instrument(fields)?;
            (Content::Instrument(instrument), out)
        }
        _ => return Err(format!("{registry} is not a keyed table")),
    };
    Ok((content, top_level_order(out)))
}

/// 官方 `Dialog.DIRECT_CODEC`。引用的对话框和标签由调用方的加载范围校验
/// （`mc_bamboo_protocol::packet::dialog::with_load_scope`）。
///
/// Official `Dialog.DIRECT_CODEC`. Referenced dialogs and tags check against the caller's load
/// scope (`mc_bamboo_protocol::packet::dialog::with_load_scope`).
pub(super) fn dialog(value: &Value) -> Result<(Content, Tag), String> {
    object(value, "")?;
    let tag = mc_bamboo_nbt::json::json_to_tag(value);
    inline_definition(&tag)
        .map(|tag| (Content::Keys, tag))
        .map_err(|error| error.to_string())
}
