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

pub(super) fn decode(value: &Value) -> Result<(Option<Definition>, Tag), String> {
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
    Ok((definition(value, flag)?, top_level_order(entries)))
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

pub(super) struct Definition {
    pub climate: mc_bamboo_worldgen::biome_temperature::BiomeClimate,
    pub gameplay: mc_bamboo_worldgen::biome_registry::BiomeGameplay,
    pub carvers: Value,
    pub features: Value,
}

fn holders(value: &Value) -> Result<Option<Value>, String> {
    let mut keys = Vec::new();
    for holder in value
        .as_array()
        .map_or(std::slice::from_ref(value), Vec::as_slice)
    {
        if holder.is_object() || holder.as_str().is_some_and(|s| s.starts_with('#')) {
            return Ok(None);
        }
        keys.push(Value::String(super::variants::identifier(
            Some(holder),
            "biome holder",
        )?));
    }
    Ok(Some(Value::Array(keys)))
}

fn definition(value: &Value, has_precipitation: bool) -> Result<Option<Definition>, String> {
    let Some(gameplay) = super::generation::spawns::gameplay(&value["attributes"])? else {
        return Ok(None);
    };
    let Some(carvers) = holders(&value["carvers"])? else {
        return Ok(None);
    };
    let mut features = Vec::new();
    for step in value["features"].as_array().ok_or("missing features")? {
        let Some(placed) = holders(step)? else {
            return Ok(None);
        };
        features.push(placed);
    }
    Ok(Some(Definition {
        climate: mc_bamboo_worldgen::biome_temperature::BiomeClimate {
            has_precipitation,
            temperature: value["temperature"].as_f64().ok_or("missing temperature")? as f32,
            frozen: value["temperature_modifier"] == "frozen",
        },
        gameplay,
        carvers,
        features: Value::Array(features),
    }))
}
