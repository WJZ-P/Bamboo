//! 动物花色和叫声变种表的直接编解码器：校验包里的定义，取出服务端要用的生成条件或音效，
//! 并写出网络 `Codec` 的 NBT。
//!
//! Direct codecs of the animal coat and sound variant tables: validate a pack definition, take the
//! spawn conditions or sounds the server uses, and write the NBT of the network codec.

use mc_bamboo_data::{
    variant::{
        Bounds, HolderSet, Selector, SoundRef, SpawnCondition, registered_sound, sound_slots,
    },
    world_registries::CORE_TABLES,
};
use mc_bamboo_datapack::ident;
use mc_bamboo_nbt::Tag;
use serde_json::{Map, Value};

use super::{int, string, top_level_order};

pub(super) fn object<'a>(value: &'a Value, name: &str) -> Result<&'a Map<String, Value>, String> {
    match value {
        Value::Object(fields) => Ok(fields),
        _ if name.is_empty() => Err(format!("Not a JSON object: {value}")),
        _ => Err(format!("{name}: Not a JSON object: {value}")),
    }
}

/// 官方 `Identifier.CODEC`：返回规范的 `namespace:path`。
/// Official `Identifier.CODEC`: the canonical `namespace:path`.
pub(super) fn identifier(value: Option<&Value>, name: &str) -> Result<String, String> {
    let text = string(value, name)?;
    ident::parse(text).ok_or_else(|| format!("{name}: Not a valid resource location: {text}"))
}

/// 官方 `ClientAsset.ResourceTexture.CODEC`：一个标识符。
/// Official `ClientAsset.ResourceTexture.CODEC`: one identifier.
fn texture(fields: &Map<String, Value>, name: &str) -> Result<(String, Tag), String> {
    Ok((
        name.to_owned(),
        Tag::String(identifier(fields.get(name), name)?),
    ))
}

fn keys_of(registry: &str) -> &'static [&'static str] {
    CORE_TABLES
        .iter()
        .find(|table| table.name == registry)
        .map_or(&[], |table| table.keys)
}

/// 官方 `RegistryCodecs.homogeneousList`：`#标签`、一个键或一串键；键要在注册表里。
/// Official `RegistryCodecs.homogeneousList`: a `#tag`, one key or a list of keys, each of which
/// must be registered.
fn holder_set(
    value: Option<&Value>,
    name: &str,
    registry: &str,
    keys: &[&str],
) -> Result<HolderSet, String> {
    let value = value.ok_or_else(|| format!("No key {name}"))?;
    let known = |text: &str| -> Result<String, String> {
        let key = ident::parse(text)
            .ok_or_else(|| format!("{name}: Not a valid resource location: {text}"))?;
        if keys.contains(&key.as_str()) {
            Ok(key)
        } else {
            Err(format!(
                "{name}: Failed to get element ResourceKey[{registry} / {key}]"
            ))
        }
    };
    match value {
        Value::String(text) => match text.strip_prefix('#') {
            Some(tag) => ident::parse(tag)
                .map(HolderSet::Tag)
                .ok_or_else(|| format!("{name}: Not a valid resource location: {tag}")),
            None => Ok(HolderSet::Direct(vec![known(text)?])),
        },
        Value::Array(items) => {
            let mut keys = Vec::with_capacity(items.len());
            for item in items {
                let text = item
                    .as_str()
                    .ok_or_else(|| format!("{name}: Not a string: {item}"))?;
                keys.push(known(text)?);
            }
            Ok(HolderSet::Direct(keys))
        }
        _ => Err(format!("{name}: Not a string or list: {value}")),
    }
}

fn number(value: Option<&Value>, name: &str) -> Result<Option<f64>, String> {
    match value {
        None => Ok(None),
        Some(Value::Number(number)) => Ok(number.as_f64()),
        Some(other) => Err(format!("{name}: Not a number: {other}")),
    }
}

/// 官方 `MinMaxBounds.Doubles.CODEC`：一个数或 `{min, max}`，`min` 不能大于 `max`。
/// Official `MinMaxBounds.Doubles.CODEC`: a number or `{min, max}`, with `min` not above `max`.
fn bounds(value: Option<&Value>, name: &str) -> Result<Bounds, String> {
    let value = value.ok_or_else(|| format!("No key {name}"))?;
    let bounds = match value {
        Value::Number(number) => {
            let exact = number.as_f64();
            Bounds {
                min: exact,
                max: exact,
            }
        }
        Value::Object(fields) => Bounds {
            min: number(fields.get("min"), "min")?,
            max: number(fields.get("max"), "max")?,
        },
        _ => return Err(format!("{name}: Not a number or object: {value}")),
    };
    if let (Some(min), Some(max)) = (bounds.min, bounds.max)
        && min > max
    {
        return Err(format!("{name}: Swapped values: min {min} > max {max}"));
    }
    Ok(bounds)
}

/// 官方 `SpawnCondition.CODEC`：按 `type` 分派三种条件。
/// Official `SpawnCondition.CODEC`: dispatch the three conditions by `type`.
fn condition(value: &Value, biomes: &[&str]) -> Result<SpawnCondition, String> {
    let fields = object(value, "condition")?;
    let kind = identifier(fields.get("type"), "type")?;
    match kind.as_str() {
        "minecraft:structure" => Ok(SpawnCondition::Structure(holder_set(
            fields.get("structures"),
            "structures",
            "minecraft:worldgen/structure",
            keys_of("minecraft:worldgen/structure"),
        )?)),
        "minecraft:moon_brightness" => Ok(SpawnCondition::MoonBrightness(bounds(
            fields.get("range"),
            "range",
        )?)),
        "minecraft:biome" => {
            let set = holder_set(
                fields.get("biomes"),
                "biomes",
                "minecraft:worldgen/biome",
                biomes,
            )?;
            Ok(SpawnCondition::Biome(set))
        }
        other => Err(format!("type: Unknown spawn condition type: {other}")),
    }
}

/// 官方 `SpawnPrioritySelectors.CODEC`：选择器的列表。
/// Official `SpawnPrioritySelectors.CODEC`: a list of selectors.
fn selectors(value: Option<&Value>, biomes: &[&str]) -> Result<Vec<Selector>, String> {
    let name = "spawn_conditions";
    let value = value.ok_or_else(|| format!("No key {name}"))?;
    let Value::Array(items) = value else {
        return Err(format!("{name}: Not a list: {value}"));
    };
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let fields = object(item, name)?;
        out.push(Selector {
            condition: fields
                .get("condition")
                .map(|value| condition(value, biomes))
                .transpose()?,
            priority: int(fields.get("priority"), "priority")?,
        });
    }
    Ok(out)
}

/// 花色表的 `model` 字段（`ModelAndTexture.codec(..., NORMAL)`）：缺省 `normal`，等于缺省时不写。
/// The `model` field of a coat table (`ModelAndTexture.codec(..., NORMAL)`): defaults to `normal`
/// and is not written when equal to the default.
fn model(
    fields: &Map<String, Value>,
    models: &[&str],
    out: &mut Vec<(String, Tag)>,
) -> Result<(), String> {
    let Some(value) = fields.get("model") else {
        return Ok(());
    };
    let name = value
        .as_str()
        .ok_or_else(|| format!("model: Not a string: {value}"))?;
    if !models.contains(&name) && name != "normal" {
        return Err(format!("model: Unknown element name: {name}"));
    }
    if name != "normal" {
        out.push(("model".to_owned(), Tag::String(name.to_owned())));
    }
    Ok(())
}

/// 一张花色表的直接编解码器：返回生成条件和网络 NBT。
/// The direct codec of one coat table: the spawn selectors and the network NBT.
pub(super) fn coat(
    registry: &str,
    value: &Value,
    biomes: &[&str],
) -> Result<(Vec<Selector>, Tag), String> {
    let fields = object(value, "")?;
    let mut out = Vec::new();
    match registry {
        "minecraft:cat_variant" => {
            out.push(texture(fields, "asset_id")?);
            out.push(texture(fields, "baby_asset_id")?);
        }
        "minecraft:frog_variant" => out.push(texture(fields, "asset_id")?),
        "minecraft:wolf_variant" => {
            for name in ["assets", "baby_assets"] {
                let value = fields.get(name).ok_or_else(|| format!("No key {name}"))?;
                let assets = object(value, name)?;
                let mut set = Vec::with_capacity(3);
                for slot in ["wild", "tame", "angry"] {
                    set.push(texture(assets, slot).map_err(|error| format!("{name}: {error}"))?);
                }
                out.push((name.to_owned(), top_level_order(set)));
            }
        }
        "minecraft:pig_variant" | "minecraft:chicken_variant" => {
            model(fields, &["cold"], &mut out)?;
            out.push(texture(fields, "asset_id")?);
            out.push(texture(fields, "baby_asset_id")?);
        }
        "minecraft:cow_variant" => {
            model(fields, &["cold", "warm"], &mut out)?;
            out.push(texture(fields, "asset_id")?);
            out.push(texture(fields, "baby_asset_id")?);
        }
        "minecraft:zombie_nautilus_variant" => {
            model(fields, &["warm"], &mut out)?;
            out.push(texture(fields, "asset_id")?);
        }
        _ => return Err(format!("{registry} is not a coat table")),
    }
    let selectors = selectors(fields.get("spawn_conditions"), biomes)?;
    Ok((selectors, top_level_order(out)))
}

/// 官方 `SoundEvent.CODEC`：注册表里的音效名，或者 `{sound_id, range}` 的内联定义。
/// Official `SoundEvent.CODEC`: a registered sound name or an inline `{sound_id, range}`.
pub(super) fn sound(value: Option<&Value>, name: &str) -> Result<(SoundRef, Tag), String> {
    let value = value.ok_or_else(|| format!("No key {name}"))?;
    match value {
        Value::String(text) => {
            let key = ident::parse(text)
                .ok_or_else(|| format!("{name}: Not a valid resource location: {text}"))?;
            let sound = registered_sound(&key).ok_or_else(|| {
                format!("{name}: Failed to get element ResourceKey[minecraft:sound_event / {key}]")
            })?;
            Ok((SoundRef::Registered(sound), Tag::String(key)))
        }
        Value::Object(fields) => {
            let id = identifier(fields.get("sound_id"), "sound_id")
                .map_err(|error| format!("{name}: {error}"))?;
            let range = match fields.get("range") {
                None => None,
                Some(Value::Number(number)) => number.as_f64().map(|range| range as f32),
                Some(other) => return Err(format!("{name}: range: Not a number: {other}")),
            };
            let mut out = vec![("sound_id".to_owned(), Tag::String(id.clone()))];
            if let Some(range) = range {
                out.push(("range".to_owned(), Tag::Float(range)));
            }
            Ok((SoundRef::Inline { id, range }, top_level_order(out)))
        }
        _ => Err(format!("{name}: Not a string or object: {value}")),
    }
}

fn sound_set(
    fields: &Map<String, Value>,
    slots: &[&str],
    sounds: &mut Vec<SoundRef>,
) -> Result<Tag, String> {
    let mut out = Vec::with_capacity(slots.len());
    for slot in slots {
        let (sound, tag) = sound(fields.get(*slot), slot)?;
        sounds.push(sound);
        out.push(((*slot).to_owned(), tag));
    }
    Ok(top_level_order(out))
}

/// 一张叫声表的直接编解码器（网络编解码器与它相同）：返回音效和网络 NBT。
/// The direct codec of one sound table, which is also its network codec: the sounds and the
/// network NBT.
pub(super) fn sounds(registry: &str, value: &Value) -> Result<(Vec<SoundRef>, Tag), String> {
    let fields = object(value, "")?;
    let (slots, split) =
        sound_slots(registry).ok_or_else(|| format!("{registry} is not a sound table"))?;
    let mut sounds = Vec::with_capacity(slots.len() * 2);
    if !split {
        let tag = sound_set(fields, slots, &mut sounds)?;
        return Ok((sounds, tag));
    }
    let mut out = Vec::with_capacity(2);
    for name in ["adult_sounds", "baby_sounds"] {
        let value = fields.get(name).ok_or_else(|| format!("No key {name}"))?;
        let set = sound_set(object(value, name)?, slots, &mut sounds)
            .map_err(|error| format!("{name}: {error}"))?;
        out.push((name.to_owned(), set));
    }
    Ok((sounds, top_level_order(out)))
}
