//! 新世界按预设写入存档，维度注册表在每次打开时盖过存档里的同名生成器。
//! New saves record their preset. The dimension registry overrides saved stems on each open.

use std::collections::HashMap;

use mc_bamboo_core::DimId;
use mc_bamboo_datapack::{Resource, ResourceManager, ident};
use serde_json::Value;

use super::{
    super::{Change, ChangeKind, flat, read, table_changes, warn_unsupported},
    DIMENSION, WORLD_PRESET,
};
use crate::world_options::{FlatSettings, LevelType, PresetSelection, WorldGenConfig};

#[derive(Debug)]
enum Generator {
    Noise(LevelType),
    Flat(FlatSettings),
    OtherDimension,
}

impl Generator {
    fn apply(&self, config: &mut WorldGenConfig) {
        match self {
            Self::Noise(level) => config.level_type = *level,
            Self::Flat(settings) => {
                config.level_type = LevelType::Flat;
                config.flat.clone_from(settings);
            }
            Self::OtherDimension => (),
        }
    }
}

#[derive(Debug, Default)]
pub(crate) struct Dimensions {
    presets: HashMap<String, Generator>,
    overworld: Option<Generator>,
}

impl Dimensions {
    pub(crate) fn is_empty(&self) -> bool {
        self.presets.is_empty() && self.overworld.is_none()
    }

    pub(crate) fn collect(
        &mut self,
        resources: &ResourceManager,
        registry: &'static str,
        files: &[(String, Resource)],
        biomes: &[&str],
        errors: &mut Vec<String>,
        unsupported: &mut Vec<Change>,
    ) {
        let before = unsupported.len();
        for change in table_changes(resources, registry, files) {
            if change.kind == ChangeKind::Filtered {
                unsupported.push(change);
                continue;
            }
            let Some((key, file)) = files.iter().find(|(key, _)| key == &change.key) else {
                continue;
            };
            let parsed = read(file).and_then(|value| {
                if registry == WORLD_PRESET {
                    preset(&value, biomes)
                } else {
                    stem(key, &value, biomes)
                }
            });
            match parsed {
                Ok(Some(generator)) if registry == WORLD_PRESET => {
                    self.presets.insert(key.clone(), generator);
                }
                Ok(Some(generator)) if registry == DIMENSION && key == DimId::Overworld.key() => {
                    self.overworld = Some(generator)
                }
                Ok(Some(_)) => (),
                Ok(None) => unsupported.push(change),
                Err(error) => errors.push(format!("{change}: {error}")),
            }
        }
        warn_unsupported(registry, &unsupported[before..]);
    }

    pub(crate) fn preset(&self, config: &mut WorldGenConfig, request: Option<&PresetSelection>) {
        let key = request.map_or_else(|| config.level_type.id(), |r| r.key.as_str());
        if let Some(json) = request.and_then(|r| r.deferred_flat.as_deref())
            && let Some(table) = config.biomes()
            && let Ok(flat) =
                FlatSettings::parse_with_biomes(json, |name| table.id(&ident::parse(name)?))
        {
            config.flat = flat;
            config.level_type = LevelType::Flat;
            return;
        }
        let generator = self.presets.get(key).or_else(|| {
            if LevelType::from_level_id(key).is_none() {
                self.presets.get(LevelType::Normal.id())
            } else {
                None
            }
        });
        if let Some(generator) = generator
            && !(key == LevelType::Flat.id() && request.is_some_and(|r| r.override_flat))
        {
            generator.apply(config);
        }
    }

    pub(crate) fn bake(&self, config: &mut WorldGenConfig) -> bool {
        if let Some(generator) = &self.overworld {
            generator.apply(config);
            true
        } else {
            false
        }
    }
}

fn key(value: &Value) -> Option<String> {
    value.as_str().and_then(ident::parse)
}

fn preset(value: &Value, biomes: &[&str]) -> Result<Option<Generator>, String> {
    let dimensions = value["dimensions"]
        .as_object()
        .ok_or("missing dimensions")?;
    if !dimensions
        .keys()
        .any(|name| DimId::from_key(name) == Some(DimId::Overworld))
    {
        return Err("Missing overworld dimension".into());
    }
    // 目前只支持完整的三维世界；用到其他维度布局时由存档保护拒开。
    // The save guard rejects a selected layout outside the three supported dimensions.
    if dimensions.len() != DimId::COUNT {
        return Ok(None);
    }
    let mut seen = [false; DimId::COUNT];
    let mut overworld = None;
    for (name, value) in dimensions {
        let Some(dim) = DimId::from_key(name) else {
            return Ok(None);
        };
        if std::mem::replace(&mut seen[dim.index()], true) {
            return Err(format!("duplicate dimension {name}"));
        }
        let Some(generator) = stem(name, value, biomes)? else {
            return Ok(None);
        };
        if dim == DimId::Overworld {
            overworld = Some(generator);
        }
    }
    Ok(overworld)
}

fn stem(name: &str, value: &Value, biomes: &[&str]) -> Result<Option<Generator>, String> {
    let Some(dim) = DimId::from_key(name) else {
        return Ok(None);
    };
    if key(&value["type"]).as_deref() != Some(dim.key()) {
        return Ok(None);
    }
    let generator = &value["generator"];
    match key(&generator["type"]).as_deref() {
        Some("minecraft:flat") if dim == DimId::Overworld => {
            return flat::settings(&generator["settings"], biomes)
                .map(Generator::Flat)
                .map(Some);
        }
        Some("minecraft:noise") => (),
        _ => return Ok(None),
    }
    let source = &generator["biome_source"];
    let kind = key(&source["type"]);
    let preset = key(&source["preset"]);
    let settings = key(&generator["settings"]);
    let multi_noise = kind.as_deref() == Some("minecraft:multi_noise");
    let supported = match dim {
        DimId::Overworld if multi_noise && preset.as_deref() == Some("minecraft:overworld") => {
            let level = match settings.as_deref() {
                Some("minecraft:overworld") => LevelType::Normal,
                Some("minecraft:amplified") => LevelType::Amplified,
                Some("minecraft:large_biomes") => LevelType::LargeBiomes,
                _ => return Ok(None),
            };
            Generator::Noise(level)
        }
        DimId::Nether
            if multi_noise
                && preset.as_deref() == Some("minecraft:nether")
                && settings.as_deref() == Some("minecraft:nether") =>
        {
            Generator::OtherDimension
        }
        DimId::End
            if kind.as_deref() == Some("minecraft:the_end")
                && settings.as_deref() == Some("minecraft:end") =>
        {
            Generator::OtherDimension
        }
        _ => return Ok(None),
    };
    Ok(Some(supported))
}
