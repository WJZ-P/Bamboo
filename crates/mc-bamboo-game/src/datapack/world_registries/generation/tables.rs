//! 先合并所有改过的生成表，再解析跨表引用。缓存属于本次开世界，重载沿用。
//! Merge changed generation tables before resolving references. The caches survive reloads
//! and belong to this opening of the world.

use std::sync::Arc;

use mc_bamboo_core::DimId;
use mc_bamboo_datapack::{Resource, ResourceManager};
use mc_bamboo_worldgen::Worldgen;
use serde_json::{Map, Value};

use super::{
    super::{Change, ChangeKind, read, table_changes, warn_unsupported},
    NOISE_SETTINGS,
};
use crate::{world_options::WorldGenConfig, worldgen::GenerationContext};

#[derive(Default)]
pub(crate) struct Tables {
    root: Option<Value>,
    biomes: Option<Arc<mc_bamboo_worldgen::biome_registry::BiomeRegistry>>,
    features: Vec<(Change, Value)>,
    rebuild_order: bool,
    spawn_overrides: Option<crate::structure_spawn::OwnedRules>,
    changed: Vec<(&'static str, String)>,
}

impl Tables {
    fn ensure_root(&mut self) -> Result<&mut Value, String> {
        if self.root.is_none() {
            self.root = Some(
                serde_json::from_str(mc_bamboo_data::worldgen::WORLDGEN)
                    .map_err(|e| e.to_string())?,
            );
        }
        self.root
            .as_mut()
            .ok_or_else(|| "missing generation tables".to_owned())
    }

    pub(in crate::datapack::world_registries) fn bind_biomes(
        &mut self,
        definitions: Vec<(String, Option<super::super::biomes::Definition>)>,
        changes: Vec<Change>,
        tags: std::collections::HashMap<String, Vec<i32>>,
    ) -> Result<(), String> {
        let root = self.ensure_root()?;
        let mut climates = Vec::with_capacity(definitions.len());
        let mut gameplay = Vec::with_capacity(definitions.len());
        for (name, definition) in definitions {
            let definition = definition.ok_or_else(|| format!("missing definition for {name}"))?;
            root["biome_features"][&name] = definition.features;
            root["biome_carvers"][&name] = definition.carvers;
            climates.push((name, definition.climate));
            gameplay.push(definition.gameplay);
        }
        self.biomes = Some(Arc::new(
            mc_bamboo_worldgen::biome_registry::BiomeRegistry::new(climates, tags)?
                .with_gameplay(gameplay)?,
        ));
        self.changed
            .extend(changes.into_iter().map(|change| (super::BIOME, change.key)));
        self.rebuild_order = true;
        Ok(())
    }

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
        if let Err(error) = self.ensure_root() {
            errors.push(error);
            return;
        }
        if registry == super::PARAMETER_LIST
            && let Some(root) = &mut self.root
        {
            let start = unsupported.len();
            unsupported.extend(
                table_changes(resources, registry, files)
                    .into_iter()
                    .filter(|change| change.kind == ChangeKind::Filtered),
            );
            warn_unsupported(registry, &unsupported[start..]);
            super::parameters::collect(root, files, errors);
            self.rebuild_order = true;
            return;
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
        let changes = table_changes(resources, registry, files);
        let start = unsupported.len();
        for change in &changes {
            if change.kind == ChangeKind::Filtered {
                // 未能重建被删条目的全部反向依赖之前，仍按存档保护检查。
                // Keep the save guard until every reverse dependency of a deletion can be rebuilt.
                unsupported.push(change.clone());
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
                    unsupported.push(change.clone());
                    continue;
                }
                if let Err(error) = check_settings(&value) {
                    errors.push(format!("{change}: {error}"));
                    continue;
                }
            }
            // 化石的两条处理链仍直接查核心表，先保护这些引用。
            // Fossil placement still reads its two chains from the core table.
            if name == "processor_list"
                && matches!(
                    key.as_str(),
                    "minecraft:fossil_rot" | "minecraft:fossil_coal" | "minecraft:fossil_diamonds"
                )
            {
                unsupported.push(change.clone());
                continue;
            }
            if name == "structure" {
                if let Some(overrides) = value.get_mut("spawn_overrides") {
                    qualify(overrides, "spawn_overrides");
                }
                match super::spawns::replace(
                    &mut self.spawn_overrides,
                    key,
                    entries.get(key),
                    &value,
                ) {
                    Ok(true) => (),
                    Ok(false) => {
                        unsupported.push(change.clone());
                        continue;
                    }
                    Err(error) => {
                        errors.push(format!("{change}: {error}"));
                        continue;
                    }
                }
            } else if matches!(name, "template_pool" | "processor_list") {
                if let Err(error) = super::structures::qualify(&mut value, name) {
                    errors.push(format!("{change}: {error}"));
                    continue;
                }
            } else {
                qualify(&mut value, name);
            }
            if matches!(name, "feature" | "placed_feature") {
                self.features.push((change.clone(), value));
                continue;
            }
            // 要塞定位还绑定原有同心环。其他环配置暂交给存档保护。
            // Stronghold location still requires the original ring set. Guard other placements.
            if name == "structure_set"
                && (value["placement"]["type"] == "minecraft:concentric_rings")
                    != (key == "minecraft:strongholds")
            {
                unsupported.push(change.clone());
                continue;
            }
            entries.insert(key.clone(), value);
        }
        if name == "structure_set"
            && let Some(root) = &self.root
            && let Err(error) = super::structures::sets(root)
        {
            errors.push(format!("{registry}: {error}"));
        }
        if name == "block_state_provider"
            && errors.is_empty()
            && let Some(root) = self.root.as_mut()
        {
            bind_providers(root, &changes, unsupported);
        }
        self.changed.extend(
            changes
                .into_iter()
                .filter(|change| change.kind != ChangeKind::Filtered)
                .map(|change| (registry, change.key)),
        );
        warn_unsupported(registry, &unsupported[start..]);
    }

    pub(crate) fn compile(
        self,
        errors: &mut Vec<String>,
        unsupported: &mut Vec<Change>,
    ) -> Option<Arc<GenerationContext>> {
        let mut root = self.root?;
        if errors.is_empty() {
            super::features::bind(&mut root, self.features, errors, unsupported);
        }
        if !errors.is_empty() {
            return None;
        }
        if self.rebuild_order
            && let Err(error) = super::feature_order::rebuild(&mut root)
        {
            errors.push(error);
            return None;
        }
        if let Err(error) = super::structures::pools(&root) {
            errors.push(error);
            return None;
        }
        let result = root
            .as_object()
            .ok_or_else(|| "invalid generation tables".to_owned())
            .and_then(|root| Worldgen::from_root_with_biomes(root, self.biomes));
        match result {
            Ok(tables) => {
                let mut context = GenerationContext::new(tables);
                context.spawn_overrides = self.spawn_overrides;
                // 只有同一组选包还包含未支持的改动时才追踪包里的新增引用。
                // Track new edges only when the same selection has unsupported changes.
                if !unsupported.is_empty() {
                    for (registry, key) in self.changed {
                        let name = registry.trim_start_matches("minecraft:worldgen/");
                        let mut values = Vec::new();
                        if registry == super::BIOME {
                            super::json_strings(&root["biome_features"][&key], &mut values);
                            super::json_strings(&root["biome_carvers"][&key], &mut values);
                        } else {
                            super::json_strings(&root[name][&key], &mut values);
                        }
                        context
                            .pack_links
                            .entry(registry)
                            .or_default()
                            .insert(key, values.into_iter().map(str::to_owned).collect());
                    }
                }
                Some(Arc::new(context))
            }
            Err(error) => {
                errors.push(error);
                None
            }
        }
    }
}

// 树的两个快速解析器把核心 holder 视为常量。在构造阶段代入内联值，
// 不能用现有采样器表达的覆盖仍交给存档保护。
// Two tree parsers specialize the core holders. Inline their replacements at construction,
// retaining the save guard for definitions the existing samplers cannot express.
fn bind_providers(root: &mut Value, changes: &[Change], unsupported: &mut Vec<Change>) {
    use mc_bamboo_worldgen::feature::{
        simple_block::SimpleBlockFeature, state_provider::StateProvider,
    };

    fn without_position(provider: &StateProvider) -> bool {
        match provider {
            StateProvider::Simple(_)
            | StateProvider::Weighted { .. }
            | StateProvider::RandomBlock(_) => true,
            StateProvider::RandomizedInt { source, .. } => without_position(source),
            _ => false,
        }
    }

    for change in changes.iter().filter(|c| c.kind == ChangeKind::Replaced) {
        let key = change.key.as_str();
        let table = &root["block_state_provider"];
        let value = &table[key];
        let lookup = |id: &str| table.get(id);
        let supported = match key {
            "minecraft:soil_beneath_tree" | "minecraft:mangrove_propagule" => {
                if !StateProvider::parse(value)
                    .as_ref()
                    .is_some_and(without_position)
                {
                    false
                } else {
                    let inline = value.clone();
                    if let Some(features) = root["feature"].as_object_mut() {
                        for feature in features.values_mut() {
                            if feature["below_trunk_provider"] == key {
                                feature["below_trunk_provider"] = inline.clone();
                            }
                            if let Some(decorators) =
                                feature.get_mut("decorators").and_then(Value::as_array_mut)
                            {
                                for decorator in decorators {
                                    if decorator["block_provider"] == key {
                                        decorator["block_provider"] = inline.clone();
                                    }
                                }
                            }
                        }
                    }
                    true
                }
            }
            "minecraft:podzol_beneath_tree" => false,
            "minecraft:flower_plain"
            | "minecraft:flower_flower_forest"
            | "minecraft:flower_meadow" => {
                SimpleBlockFeature::parse(&root["feature"][key], &lookup).is_some()
            }
            _ => StateProvider::parse_with(value, &lookup)
                .is_some_and(|provider| provider.supported()),
        };
        if !supported {
            unsupported.push(change.clone());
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
                if key != "properties" {
                    qualify(v, key);
                }
            }
        }
        Value::String(key)
            if !key.contains(':')
                && !matches!(
                    field,
                    "normalize"
                        | "axis"
                        | "tiling"
                        | "metric"
                        | "direction"
                        | "property"
                        | "surface_type"
                        | "frequency_reduction_method"
                        | "spread_type"
                        | "bounding_box"
                        | "heightmap"
                ) =>
        {
            key.insert_str(usize::from(key.starts_with('#')), "minecraft:");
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
