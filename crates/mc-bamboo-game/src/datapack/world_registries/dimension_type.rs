//! 维度类型的网络表示，以及尚需静态世界高度和玩法参数的存档保护。
//! Network representation of dimension types and guards for static world geometry and gameplay.

use mc_bamboo_datapack::{Resource, ResourceManager, ident};
use mc_bamboo_nbt::Tag;
use serde_json::Value;

use super::{
    CORE_FILES, Change, ChangeKind, int, read, string, table_changes, timeline, top_level_order,
    warn_unsupported,
};

pub(super) const REGISTRY: &str = "minecraft:dimension_type";

fn number(value: &Value, name: &str, min: i32, max: i32) -> Result<i32, String> {
    let n = int(value.get(name), name)?;
    if (min..=max).contains(&n) {
        Ok(n)
    } else {
        Err(format!("{name} outside {min}..={max}"))
    }
}

fn id(value: &Value) -> Result<String, String> {
    value
        .as_str()
        .and_then(ident::parse)
        .ok_or_else(|| format!("invalid identifier {value}"))
}

fn tag(value: &Value) -> Result<String, String> {
    value
        .as_str()
        .and_then(|name| name.strip_prefix('#'))
        .and_then(ident::parse)
        .map(|name| format!("#{name}"))
        .ok_or_else(|| format!("invalid tag {value}"))
}

fn light(value: &Value) -> Result<Tag, String> {
    if value.is_number() {
        let n = int(Some(value), "monster_spawn_light_level")?;
        return (0..=15)
            .contains(&n)
            .then_some(Tag::Int(n))
            .ok_or_else(|| "invalid monster_spawn_light_level".into());
    }
    let kind = id(&value["type"])?;
    match kind.as_str() {
        "minecraft:constant" => Ok(Tag::Int(number(value, "value", 0, 15)?)),
        "minecraft:uniform" | "minecraft:biased_to_bottom" => {
            let min = number(value, "min_inclusive", 0, 15)?;
            let max = number(value, "max_inclusive", min, 15)?;
            Ok(top_level_order(vec![
                ("type".into(), Tag::String(kind)),
                ("min_inclusive".into(), Tag::Int(min)),
                ("max_inclusive".into(), Tag::Int(max)),
            ]))
        }
        _ => Err(format!("unsupported monster_spawn_light_level {kind}")),
    }
}

fn timelines(value: &Value, known: &[(String, Resource)]) -> Result<Option<Tag>, String> {
    if value.as_str().is_some_and(|s| s.starts_with('#')) {
        return tag(value).map(Tag::String).map(Some);
    }
    let names = value
        .as_array()
        .map_or_else(|| std::slice::from_ref(value), Vec::as_slice);
    let mut keys = Vec::new();
    for name in names {
        let name = id(name)?;
        if !known.iter().any(|(key, _)| key == &name) {
            return Err(format!("unknown timeline {name}"));
        }
        keys.push(Tag::String(name));
    }
    Ok(match keys.len() {
        0 => None,
        1 => keys.pop(),
        _ => Some(Tag::List(keys)),
    })
}

pub(super) fn decode(
    value: &Value,
    clocks: &[String],
    tracks: &[(String, Resource)],
) -> Result<((), Tag), String> {
    let mut entries = Vec::new();
    for key in [
        "has_fixed_time",
        "has_skylight",
        "has_ceiling",
        "has_ender_dragon_fight",
    ] {
        if key == "has_fixed_time" && value.get(key).is_none() {
            continue;
        }
        let flag = value[key]
            .as_bool()
            .ok_or_else(|| format!("expected boolean {key}"))?;
        if key != "has_fixed_time" || flag {
            entries.push((key.to_owned(), Tag::Byte(i8::from(flag))));
        }
    }
    let scale = value["coordinate_scale"]
        .as_f64()
        .filter(|n| (f64::from(1e-5f32)..=30_000_000.0).contains(n))
        .ok_or("invalid coordinate_scale")?;
    entries.push(("coordinate_scale".into(), Tag::Double(scale)));
    let min = number(value, "min_y", -2032, 2031)?;
    let height = number(value, "height", 16, 4064)?;
    let logical = number(value, "logical_height", 0, height)?;
    if min % 16 != 0 || height % 16 != 0 || min + height > 2032 {
        return Err("invalid dimension min_y or height".into());
    }
    let ambient = value["ambient_light"]
        .as_f64()
        .ok_or("invalid ambient_light")? as f32;
    entries.extend([
        ("min_y".into(), Tag::Int(min)),
        ("height".into(), Tag::Int(height)),
        ("logical_height".into(), Tag::Int(logical)),
        ("infiniburn".into(), Tag::String(tag(&value["infiniburn"])?)),
        ("ambient_light".into(), Tag::Float(ambient)),
        (
            "monster_spawn_light_level".into(),
            light(&value["monster_spawn_light_level"])?,
        ),
        (
            "monster_spawn_block_light_limit".into(),
            Tag::Int(number(value, "monster_spawn_block_light_limit", 0, 15)?),
        ),
    ]);
    for (key, default, choices) in [
        ("skybox", "overworld", &["none", "end"][..]),
        ("cardinal_light", "default", &["nether"][..]),
    ] {
        if let Some(entry) = value.get(key) {
            let name = string(Some(entry), key)?;
            if name != default {
                if !choices.contains(&name) {
                    return Err(format!("unknown {key} {name}"));
                }
                entries.push((key.to_owned(), Tag::String(name.to_owned())));
            }
        }
    }
    if let Some(attributes) = value.get("attributes")
        && let Some(attributes) = timeline::network_attributes(attributes)?
    {
        entries.push(("attributes".into(), attributes));
    }
    if let Some(list) = value.get("timelines")
        && let Some(list) = timelines(list, tracks)?
    {
        entries.push(("timelines".into(), list));
    }
    if let Some(clock) = value.get("default_clock") {
        let clock = id(clock)?;
        if !clocks.contains(&clock) {
            return Err(format!("unknown default_clock {clock}"));
        }
        entries.push(("default_clock".into(), Tag::String(clock)));
    }
    Ok(((), top_level_order(entries)))
}

// 声画设置由客户端读取。太阳角、月相也参与服务端判定。
// Rendering and audio settings belong to the client. Sun angle and moon phase also affect gameplay.
fn server_fields(mut value: Value) -> Value {
    if let Some(fields) = value.as_object_mut() {
        for key in ["ambient_light", "skybox", "cardinal_light"] {
            fields.remove(key);
        }
        if let Some(Value::Object(attrs)) = fields.get_mut("attributes") {
            attrs.retain(|key, _| {
                let path = key.strip_prefix("minecraft:").unwrap_or(key);
                path.starts_with("gameplay/")
                    || matches!(path, "visual/moon_phase" | "visual/sun_angle")
            });
            if attrs.is_empty() {
                fields.remove("attributes");
            }
        }
    }
    value
}

pub(super) fn guard(
    resources: &ResourceManager,
    files: &[(String, Resource)],
    unsupported: &mut Vec<Change>,
) {
    let start = unsupported.len();
    for change in table_changes(resources, REGISTRY, files) {
        let differs = match change.kind {
            ChangeKind::Filtered => true,
            ChangeKind::Added => false,
            ChangeKind::Replaced => {
                let path = format!(
                    "minecraft/dimension_type/{}.json",
                    change.key.trim_start_matches("minecraft:")
                );
                let core = CORE_FILES
                    .iter()
                    .find(|(k, _)| *k == path)
                    .and_then(|(_, s)| serde_json::from_str(s).ok());
                let replacement = files
                    .iter()
                    .find(|(k, _)| *k == change.key)
                    .and_then(|(_, r)| read(r).ok());
                core.map(server_fields) != replacement.map(server_fields)
            }
        };
        if differs {
            unsupported.push(change)
        }
    }
    warn_unsupported(REGISTRY, &unsupported[start..]);
}
