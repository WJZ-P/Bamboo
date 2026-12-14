//! 状态提供器在地物之后加载，延迟到所有表就绪再按名字绑定。
//! State providers load after features. Bind holders only once all tables are available.

use mc_bamboo_worldgen::feature::{
    dispatch::parse_leaf,
    placement::Modifier,
    provider::{HeightProvider, IntProvider, VerticalAnchor},
};
use serde_json::Value;

use super::super::{Change, warn_unsupported};

pub(super) fn bind(
    root: &mut Value,
    pending: Vec<(Change, Value)>,
    errors: &mut Vec<String>,
    unsupported: &mut Vec<Change>,
) {
    for (change, value) in pending {
        let name = change.registry.trim_start_matches("minecraft:worldgen/");
        let supported = if name == "feature" {
            configured(root, &value)
        } else {
            placed(root, &change.key, &value, unsupported)
        };
        match supported {
            Ok(true) => root[name][&change.key] = value,
            Ok(false) => {
                warn_unsupported(change.registry, std::slice::from_ref(&change));
                unsupported.push(change);
            }
            Err(error) => errors.push(format!("{change}: {error}")),
        }
    }
}

fn configured(root: &Value, value: &Value) -> Result<bool, String> {
    let kind = value["type"].as_str().ok_or("missing feature type")?;
    match kind {
        "minecraft:simple_block" => {
            if let Some(key) = value["to_place"].as_str()
                && root["block_state_provider"].get(key).is_none()
            {
                return Err(format!("unknown block_state_provider {key}"));
            }
            if value.get("schedule_tick").is_some_and(|v| !v.is_boolean()) {
                return Err("invalid schedule_tick".into());
            }
        }
        "minecraft:ore" | "minecraft:scattered_ore" => {
            if !value["size"]
                .as_i64()
                .is_some_and(|n| (0..=64).contains(&n))
            {
                return Err("invalid ore size".into());
            }
            if !value["discard_chance_on_air_exposure"]
                .as_f64()
                .is_some_and(|p| (0.0..=1.0).contains(&p))
            {
                return Err("invalid discard_chance_on_air_exposure".into());
            }
        }
        "minecraft:no_op" | "minecraft:freeze_top_layer" => return Ok(true),
        "minecraft:blue_ice"
        | "minecraft:chorus_plant"
        | "minecraft:end_island"
        | "minecraft:end_platform"
        | "minecraft:void_start_platform" => (),
        // 组合、树木等还能间接引用其他放置地物，需要先验证整张依赖图。
        // Compositions and trees can indirectly name other placed features, requiring graph validation.
        _ => return Ok(false),
    }
    Ok(parse_leaf(kind, value, &|key| root["block_state_provider"].get(key)).is_some())
}

fn bounded(provider: &IntProvider) -> bool {
    let Some(width) = provider.max_value().checked_sub(provider.min_value()) else {
        return false;
    };
    if !(0..i32::MAX).contains(&width) {
        return false;
    }
    match provider {
        IntProvider::WeightedList { entries, total } => {
            *total > 0 && entries.iter().all(|(_, item)| bounded(item))
        }
        IntProvider::Clamped { source, .. } => bounded(source),
        IntProvider::Trapezoid { plateau, .. } => (0..=width).contains(plateau),
        _ => true,
    }
}

fn height_range(height: HeightProvider) -> bool {
    let (min, max) = match height {
        HeightProvider::Uniform { min, max } => (min, max),
        HeightProvider::Trapezoid { min, max, plateau } if plateau >= 0 => (min, max),
        HeightProvider::VeryBiasedToBottom { min, max, inner } if inner > 0 => (min, max),
        _ => return false,
    };
    [min, max].into_iter().all(|anchor| {
        let (VerticalAnchor::Absolute(y)
        | VerticalAnchor::AboveBottom(y)
        | VerticalAnchor::BelowTop(y)
        | VerticalAnchor::RelativeToSeaLevel(y)) = anchor;
        (-2032..=2031).contains(&y)
    })
}

fn placed(root: &Value, name: &str, value: &Value, unsupported: &[Change]) -> Result<bool, String> {
    let modifiers = value["placement"]
        .as_array()
        .ok_or("expected placement list")?;
    for entry in modifiers {
        let modifier = Modifier::parse(entry)?;
        let valid = match modifier {
            Modifier::Count(provider) => {
                bounded(&provider) && provider.min_value() >= 0 && provider.max_value() <= 4096
            }
            Modifier::RarityFilter(n) => n > 0,
            Modifier::RandomChance(p) => (0.0..=1.0).contains(&p),
            Modifier::Offset { x, y, z } => [x, y, z]
                .iter()
                .all(|p| bounded(p) && p.min_value() >= -16 && p.max_value() <= 16),
            Modifier::HeightRange(height) => height_range(height),
            Modifier::Biome
            | Modifier::InSquare
            | Modifier::Heightmap(_)
            | Modifier::BlockPredicateFilter(_)
            | Modifier::SurfaceWaterDepthFilter(_) => modifier.is_supported(),
            _ => return Ok(false),
        };
        if !valid {
            return Err(format!("invalid placement {}", entry["type"]));
        }
    }
    match value.get("feature") {
        Some(Value::String(key)) => {
            if unsupported
                .iter()
                .any(|change| change.registry == "minecraft:worldgen/feature" && &change.key == key)
            {
                return Ok(false);
            }
            let Some(feature) = root["feature"].get(key) else {
                return Err(format!("unknown feature {key}"));
            };
            // 保留原边或改指向叶子，两者都无法给原有地物图引入环。
            // Keeping an edge or redirecting it to a leaf cannot introduce a cycle.
            if root["placed_feature"][name]["feature"] == *key {
                Ok(true)
            } else {
                configured(root, feature)
            }
        }
        Some(feature) => configured(root, feature),
        None => Err("missing feature".into()),
    }
}
