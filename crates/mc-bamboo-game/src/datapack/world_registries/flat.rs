//! 平坦世界预设的展示物品和地层。世界预设内嵌同一套设置，不引用展示预设。
//! Flat presets have a display item and layers. World presets inline the same settings.

use mc_bamboo_datapack::ident;
use serde_json::Value;

use crate::world_options::FlatSettings;

const Y_SIZE: i32 = (1 << 12) - 32;

pub(super) fn preset(value: &Value, biomes: &[&str]) -> Result<String, String> {
    let display = value["display"]
        .as_str()
        .and_then(ident::parse)
        .ok_or("expected display item")?;
    mc_bamboo_data::item_id_by_name(&display)
        .ok_or_else(|| format!("unknown display item {display}"))?;
    settings(&value["settings"], biomes)?;
    Ok(value.to_string())
}

pub(super) fn settings(value: &Value, biomes: &[&str]) -> Result<FlatSettings, String> {
    let mut settings = value.clone();
    for flag in ["features", "lakes"] {
        if settings.get(flag).is_some_and(|v| !v.is_boolean()) {
            return Err(format!("expected boolean {flag}"));
        }
    }
    let mut remaining = Y_SIZE;
    for layer in settings["layers"]
        .as_array_mut()
        .ok_or("missing flat layers")?
    {
        let height = layer["height"]
            .as_i64()
            .and_then(|h| i32::try_from(h).ok())
            .filter(|h| (0..=remaining).contains(h))
            .ok_or("invalid flat layer height")?;
        remaining -= height;
        layer["block"] = Value::String(
            layer["block"]
                .as_str()
                .and_then(ident::parse)
                .ok_or("invalid flat layer block")?,
        );
    }
    if let Some(biome) = settings.get_mut("biome") {
        *biome = biome
            .as_str()
            .and_then(ident::parse)
            .map_or(Value::Null, Value::String);
    }
    FlatSettings::parse_with_biomes(&settings.to_string(), |name| {
        biomes.iter().position(|k| *k == name).map(|i| i as u32)
    })
}
