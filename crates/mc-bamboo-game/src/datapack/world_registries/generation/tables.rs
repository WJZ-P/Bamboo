//! 先合并所有改过的生成表，再解析跨表引用。缓存属于本次开世界，重载沿用。
//! Merge changed generation tables before resolving references. The caches survive reloads
//! and belong to this opening of the world.

use std::sync::Arc;

use mc_bamboo_core::DimId;
use mc_bamboo_datapack::{Resource, ResourceManager};
use mc_bamboo_worldgen::Worldgen;
use serde_json::{Map, Value};

use super::{
    super::{Change, ChangeKind, read, unsupported_changes},
    NOISE_SETTINGS,
};
use crate::{world_options::WorldGenConfig, worldgen::GenerationContext};

#[derive(Default)]
pub(crate) struct Tables {
    root: Option<Value>,
}

impl Tables {
    pub(crate) fn collect(
        &mut self,
        resources: &ResourceManager,
        registry: &'static str,
        files: &[(String, Resource)],
        errors: &mut Vec<String>,
        unsupported: &mut Vec<Change>,
    ) {
        let Some(name) = registry.strip_prefix("minecraft:worldgen/") else {
            return;
        };
        if self.root.is_none() {
            match serde_json::from_str(mc_bamboo_data::worldgen::WORLDGEN) {
                Ok(core) => self.root = Some(core),
                Err(error) => {
                    errors.push(error.to_string());
                    return;
                }
            }
        }
        let Some(entries) = self
            .root
            .as_mut()
            .and_then(|root| root.get_mut(name))
            .and_then(Value::as_object_mut)
        else {
            errors.push(format!("missing generation table {registry}"));
            return;
        };
        let changes = unsupported_changes(resources, registry, files);
        for change in changes {
            if change.kind == ChangeKind::Filtered {
                // 未能重建被删条目的全部反向依赖之前，仍按存档保护检查。
                // Keep the save guard until every reverse dependency of a deletion can be rebuilt.
                unsupported.push(change);
                continue;
            }
            let Some((key, file)) = files.iter().find(|(key, _)| key == &change.key) else {
                continue;
            };
            let mut value = match read(file) {
                Ok(value) => value,
                Err(error) => {
                    errors.push(format!("{change}: {error}"));
                    continue;
                }
            };
            if registry == NOISE_SETTINGS {
                if let Some(core) = entries.get(key)
                    && core.get("noise") != value.get("noise")
                {
                    unsupported.push(change);
                    continue;
                }
                if let Err(error) = check_settings(&value) {
                    errors.push(format!("{change}: {error}"));
                    continue;
                }
            }
            qualify(&mut value, name);
            entries.insert(key.clone(), value);
        }
    }

    pub(crate) fn compile(self, errors: &mut Vec<String>) -> Option<Arc<GenerationContext>> {
        let root = self.root?;
        if !errors.is_empty() {
            return None;
        }
        let result = root
            .as_object()
            .ok_or_else(|| "invalid generation tables".to_owned())
            .and_then(Worldgen::from_root);
        match result {
            Ok(tables) => Some(Arc::new(GenerationContext::new(tables))),
            Err(error) => {
                errors.push(error);
                None
            }
        }
    }
}

// 资源名省略命名空间时用 minecraft。枚举和字符串常量不走这一步。
// Resource identifiers default to the minecraft namespace. Leave enums and literals alone.
fn qualify(value: &mut Value, field: &str) {
    match value {
        Value::Array(values) => values.iter_mut().for_each(|v| qualify(v, field)),
        Value::Object(fields) => {
            for (key, v) in fields {
                qualify(v, key);
            }
        }
        Value::String(key)
            if !key.contains(':')
                && !matches!(field, "normalize" | "axis" | "tiling" | "metric") =>
        {
            key.insert_str(0, "minecraft:");
        }
        _ => {}
    }
}

fn check_settings(value: &Value) -> Result<(), String> {
    let object = value.as_object().ok_or("expected noise settings")?;
    let noise = object
        .get("noise")
        .and_then(Value::as_object)
        .ok_or("missing noise")?;
    let int = |map: &Map<String, Value>, key: &str| {
        map.get(key)
            .and_then(Value::as_i64)
            .and_then(|v| i32::try_from(v).ok())
            .ok_or_else(|| format!("expected integer {key}"))
    };
    let min = int(noise, "min_y")?;
    let height = int(noise, "height")?;
    if !(-2032..=2031).contains(&min) || !(0..=4064).contains(&height) || min + height > 2032 {
        return Err("noise range outside dimension limits".to_owned());
    }
    for key in ["disable_mob_generation", "legacy_random_source"] {
        object
            .get(key)
            .and_then(Value::as_bool)
            .ok_or_else(|| format!("expected boolean {key}"))?;
    }
    object
        .get("spawn_target")
        .and_then(Value::as_array)
        .ok_or("missing spawn_target")?;
    int(object, "sea_level")?;
    Ok(())
}

/// 在写盘前编译所有会进入计算池的生成器，不能把坏引用留到生成区块时才发现。
/// Compile all generators used by workers before the first write, catching bad references early.
pub(crate) fn prepare(context: &GenerationContext, config: &WorldGenConfig) -> Result<(), String> {
    for dim in DimId::ALL {
        let config = config.for_dimension(dim);
        let Some(settings) = config.noise_settings_id() else {
            continue;
        };
        if dim == DimId::Overworld {
            context.tables.shared_generator(settings, config.seed)
        } else {
            context
                .tables
                .shared_dimension_generator(config.worldgen_dimension(), config.seed)
        }
        .map_err(|error| format!("dimension {} noise_settings {settings}: {error}", dim.key()))?;
    }
    Ok(())
}
