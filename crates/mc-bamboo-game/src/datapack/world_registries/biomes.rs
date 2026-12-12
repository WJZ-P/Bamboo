//! 群系的网络定义只包含气候、同步的环境属性和效果。
//! Network biomes contain only climate, synchronized environment attributes and effects.

use mc_bamboo_nbt::Tag;
use serde_json::Value;

use super::{string, timeline, top_level_order};

pub(super) const REGISTRY: &str = "minecraft:worldgen/biome";

fn effects(value: &Value) -> Result<Tag, String> {
    let mut entries = Vec::new();
    for key in [
        "water_color",
        "foliage_color",
        "dry_foliage_color",
        "grass_color",
    ] {
        let Some(color) = value.get(key) else {
            if key == "water_color" {
                return Err("missing water_color".into());
            }
            continue;
        };
        if color.is_array() {
            return Err(format!("invalid {key}"));
        }
        let rgb = timeline::color(color, false)?;
        entries.push((key.to_owned(), Tag::String(format!("#{rgb:06x}"))));
    }
    if let Some(modifier) = value.get("grass_color_modifier") {
        match string(Some(modifier), "grass_color_modifier")? {
            "none" => (),
            name @ ("dark_forest" | "swamp") => {
                entries.push(("grass_color_modifier".into(), Tag::String(name.into())))
            }
            unknown => return Err(format!("unknown grass_color_modifier {unknown}")),
        }
    }
    Ok(top_level_order(entries))
}

pub(super) fn decode(value: &Value) -> Result<((), Tag), String> {
    let flag = value["has_precipitation"]
        .as_bool()
        .ok_or("expected has_precipitation")?;
    let mut entries = vec![("has_precipitation".into(), Tag::Byte(i8::from(flag)))];
    for key in ["temperature", "downfall"] {
        let number = value[key]
            .as_f64()
            .ok_or_else(|| format!("expected {key}"))?;
        entries.push((key.to_owned(), Tag::Float(number as f32)));
    }
    if let Some(modifier) = value.get("temperature_modifier") {
        match string(Some(modifier), "temperature_modifier")? {
            "none" => (),
            "frozen" => entries.push(("temperature_modifier".into(), Tag::String("frozen".into()))),
            unknown => return Err(format!("unknown temperature_modifier {unknown}")),
        }
    }
    if let Some(attributes) = value.get("attributes")
        && let Some(tag) = timeline::network_attributes(attributes)?
    {
        entries.push(("attributes".into(), tag));
    }
    entries.push(("effects".into(), effects(&value["effects"])?));
    Ok(((), top_level_order(entries)))
}

pub(super) fn server_fields(mut value: Value) -> Value {
    if let Some(fields) = value.as_object_mut() {
        fields.remove("effects");
        if let Some(Value::Object(attrs)) = fields.get_mut("attributes") {
            attrs.retain(|name, _| {
                name.strip_prefix("minecraft:")
                    .unwrap_or(name)
                    .starts_with("gameplay/")
            });
            if attrs.is_empty() {
                fields.remove("attributes");
            }
        }
    }
    value
}
