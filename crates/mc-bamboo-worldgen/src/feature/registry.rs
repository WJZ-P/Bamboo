//! `feature` / `placed_feature` / `biome_features` / `features_per_step` 的解析。
//!
//! 这四个键都是官方 codec 或注册表名导出的 JSON，这里只做「按名字索引」，
//! 具体的类型解析（feature 配置、placement modifier）放在各自的模块里。

use std::{collections::HashMap, sync::OnceLock};

use serde_json::Value;

use super::{dispatch::Leaf, placement::Modifier};

/// `GenerationStep.Decoration` 的 11 个步骤名，顺序即 ordinal。
pub const STEP_NAMES: [&str; crate::feature::DECORATION_STEPS] = [
    "raw_generation",
    "lakes",
    "local_modifications",
    "underground_structures",
    "surface_structures",
    "strongholds",
    "underground_ores",
    "underground_decoration",
    "fluid_springs",
    "vegetal_decoration",
    "top_layer_modification",
];

/// `StructureProcessorType.LIST_CODEC` 接受注册表键、带 processors 的对象或裸数组。
///
/// Resolve a processor list holder or either form of the direct codec.
pub(super) fn processor_entries(value: &Value) -> Option<&[Value]> {
    let list = if let Some(key) = value.as_str() {
        let entries = crate::Worldgen::shared()
            .ok()?
            .raw()
            .get("processor_list")?;
        match key.split_once(':') {
            None => entries.get(format!("minecraft:{key}"))?,
            Some(("", path)) => entries.get(format!("minecraft:{path}"))?,
            _ => entries.get(key)?,
        }
    } else {
        value
    };
    list.get("processors")
        .unwrap_or(list)
        .as_array()
        .map(Vec::as_slice)
}

/// 一个 `feature` 注册表条目：类型 ID 加官方 codec 编出的原始配置。
#[derive(Debug, Clone)]
pub struct FeatureDef {
    pub name: String,
    pub kind: String,
    pub config: Value,
}

/// 一个 `placed_feature` 注册表条目。
#[derive(Debug, Clone)]
pub struct PlacedFeatureDef {
    pub name: String,
    /// `feature` 字段的值：注册表引用（字符串）或内联配置（对象）。
    pub feature: Value,
    /// `placement` 数组，逐条保留原始 JSON。
    pub placement: Vec<Value>,
    /// 第一次放这个地物时解析出的结果，见 [`Prepared`]。
    /// What the first placement of this feature parsed, see [`Prepared`].
    pub(crate) prepared: Prepared,
}

/// 一个注册表条目解析好的修饰器链和叶子地物配置。两样都只由条目的 JSON 和所在
/// 注册表决定，每次放置重新解析得到的是同一份，所以各解析一次留着。
///
/// The parsed modifier chain and leaf feature config of one registry entry. Both
/// depend only on the entry's JSON and its registry, so parsing them again for
/// every placement yields the same values; each is parsed once and kept.
#[derive(Default)]
pub(crate) struct Prepared {
    /// `placement` 解析好的修饰器链；有一条解析不了或不支持就是 `None`。
    /// The parsed `placement` chain; `None` when any modifier fails to parse or
    /// is unsupported.
    modifiers: OnceLock<Option<Box<[Modifier]>>>,
    /// 叶子地物的配置，下标 0 是世界生成、1 是实时模式（两种模式解析结果可以
    /// 不同）；不是叶子就是 `None`。
    /// The leaf feature config, index 0 for world generation and 1 for live
    /// placement (the two modes may parse differently); `None` for a non-leaf.
    pub(crate) leaves: [OnceLock<Option<Leaf>>; 2],
}

impl Prepared {
    pub(crate) fn modifiers(&self, placement: &[Value]) -> Option<&[Modifier]> {
        self.modifiers
            .get_or_init(|| {
                let modifiers = placement
                    .iter()
                    .map(Modifier::parse)
                    .collect::<Result<Box<[_]>, _>>()
                    .ok()?;
                modifiers
                    .iter()
                    .all(Modifier::is_supported)
                    .then_some(modifiers)
            })
            .as_deref()
    }
}

/// 复制出来的条目重新解析，结果和原来那份相同。
/// A cloned entry parses again, to the same values.
impl Clone for Prepared {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl std::fmt::Debug for Prepared {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Prepared")
    }
}

/// 地物注册表，按名字索引；`features_per_step` 用 [`PlacedFeatureId`] 引用。
#[derive(Debug)]
pub struct Registry {
    features: Vec<FeatureDef>,
    feature_ids: HashMap<String, usize>,
    placed: Vec<PlacedFeatureDef>,
    placed_ids: HashMap<String, usize>,
    /// 每群系 11 个 step 的 placed feature 名字，群系按注册表 ID 索引。
    biome_features: Vec<Vec<Vec<String>>>,
    biome_ids: HashMap<String, usize>,
    pub(crate) biomes: Option<std::sync::Arc<crate::biome_registry::BiomeRegistry>>,
    /// `FeatureSorter` 排好的每步全局顺序；每个元素是 `placed` 的下标，
    /// 下标本身即 `setFeatureSeed(decorationSeed, index, step)` 用的 index。
    steps: Vec<Vec<u32>>,
    /// 每步「placed id → 全局 index」的反查表，内容和 `steps` 严格对应。
    /// 主循环每个群系每个地物都要问一次，原来线性扫 `steps[step]`。
    ///
    /// Per-step reverse lookup (placed id -> global index), mirroring `steps`.
    /// The main loop asks for every biome/feature pair; a linear scan of
    /// `steps[step]` there was quadratic.
    step_indices: Vec<HashMap<u32, u32>>,
    /// 下界、末地 `LevelStem` 生成器各自的 `featuresPerStep`（按它们自己的群系源排），
    /// 补齐到 11 步，带反查表。下标 0 是下界、1 是末地。
    ///
    /// The nether and end `LevelStem` generators' own `featuresPerStep` (sorted over
    /// their biome sources), padded to 11 steps, with reverse tables. Index 0 is the
    /// nether, 1 the end.
    dimension_steps: [StepTables; 2],
    /// `block_state_provider` 注册表（`Holder<BlockStateProvider>` 的字符串引用）。
    ///
    /// The `block_state_provider` registry behind `Holder<BlockStateProvider>` strings.
    state_providers: HashMap<String, Value>,
}

/// `placed` 里的下标。
pub type PlacedFeatureId = u32;

/// 一份 `featuresPerStep`（每步的全局顺序）和它的每步反查表。
/// One `featuresPerStep` (per-step global order) with its per-step reverse tables.
type StepTables = (Vec<Vec<u32>>, Vec<HashMap<u32, u32>>);

impl Registry {
    /// 从 `worldgen.json` 的顶层对象解析。
    pub fn parse(root: &serde_json::Map<String, Value>) -> Result<Self, String> {
        Self::parse_with_biomes(root, None)
    }

    pub(crate) fn parse_with_biomes(
        root: &serde_json::Map<String, Value>,
        biomes: Option<std::sync::Arc<crate::biome_registry::BiomeRegistry>>,
    ) -> Result<Self, String> {
        let feature_object = object_field(root, "feature")?;
        let placed_object = object_field(root, "placed_feature")?;
        let biome_object = object_field(root, "biome_features")?;
        let steps_value = root
            .get("features_per_step")
            .and_then(Value::as_array)
            .ok_or("missing features_per_step")?;
        if steps_value.len() != crate::feature::DECORATION_STEPS {
            return Err(format!(
                "features_per_step has {} steps, expected {}",
                steps_value.len(),
                crate::feature::DECORATION_STEPS
            ));
        }

        let mut features = Vec::with_capacity(feature_object.len());
        let mut feature_ids = HashMap::with_capacity(feature_object.len());
        for (name, value) in feature_object.iter() {
            let object = value
                .as_object()
                .ok_or_else(|| format!("feature {name} is not an object"))?;
            let kind = object
                .get("type")
                .and_then(Value::as_str)
                .ok_or_else(|| format!("feature {name} has no type"))?
                .to_owned();
            feature_ids.insert(name.clone(), features.len());
            features.push(FeatureDef {
                name: name.clone(),
                kind,
                config: value.clone(),
            });
        }

        let mut placed = Vec::with_capacity(placed_object.len());
        let mut placed_ids = HashMap::with_capacity(placed_object.len());
        for (name, value) in placed_object.iter() {
            let object = value
                .as_object()
                .ok_or_else(|| format!("placed feature {name} is not an object"))?;
            let feature = object
                .get("feature")
                .ok_or_else(|| format!("placed feature {name} has no feature"))?
                .clone();
            let placement = object
                .get("placement")
                .and_then(Value::as_array)
                .ok_or_else(|| format!("placed feature {name} has no placement"))?
                .clone();
            placed_ids.insert(name.clone(), placed.len());
            placed.push(PlacedFeatureDef {
                name: name.clone(),
                feature,
                placement,
                prepared: Prepared::default(),
            });
        }

        let mut biome_ids = HashMap::with_capacity(biome_object.len());
        let mut biome_features = Vec::with_capacity(biome_object.len());
        if let Some(table) = &biomes {
            if table.count() as usize != biome_object.len() {
                return Err("biome features do not cover the registry".into());
            }
            biome_features.resize_with(biome_object.len(), Vec::new);
        }
        for (name, value) in biome_object.iter() {
            let steps = value
                .as_array()
                .ok_or_else(|| format!("biome {name} features is not an array"))?;
            // 官方 `BiomeGenerationSettings.features()` 允许短于 11 步：
            // `applyBiomeDecoration` 对越界的 step 直接跳过（字节码 484–496）。
            // 末地/下界几个群系只有 0..10 步，不能按 11 强校验。
            if steps.len() > crate::feature::DECORATION_STEPS {
                return Err(format!(
                    "biome {name} has {} feature steps, more than {}",
                    steps.len(),
                    crate::feature::DECORATION_STEPS
                ));
            }
            let mut parsed_steps = Vec::with_capacity(crate::feature::DECORATION_STEPS);
            for (index, step) in steps.iter().enumerate() {
                let entries = step
                    .as_array()
                    .ok_or_else(|| format!("biome {name} step {index} is not an array"))?;
                let mut names = Vec::with_capacity(entries.len());
                for entry in entries {
                    let id = entry.as_str().ok_or_else(|| {
                        format!("biome {name} step {index} has a non-string entry")
                    })?;
                    if !placed_ids.contains_key(id) {
                        return Err(format!(
                            "biome {name} references unknown placed feature {id}"
                        ));
                    }
                    names.push(id.to_owned());
                }
                parsed_steps.push(names);
            }
            parsed_steps.resize_with(crate::feature::DECORATION_STEPS, Vec::new);
            if let Some(table) = &biomes {
                let id = table
                    .id(name)
                    .ok_or_else(|| format!("unknown biome {name}"))?;
                biome_features[id as usize] = parsed_steps;
            } else {
                biome_ids.insert(name.clone(), biome_features.len());
                biome_features.push(parsed_steps);
            }
        }

        let steps = parse_steps(steps_value, &placed_ids, "features_per_step")?;
        let step_indices = reverse_tables(&steps);
        // 下界 / 末地的全局顺序：官方列表可以短于 11 步（下界最多 10 步），
        // `applyBiomeDecoration` 对越界的 step 不跑地物，补空列表等价。
        // The nether / end order may be shorter than 11 steps (the nether has at most
        // 10); `applyBiomeDecoration` runs no features past its end, so padding with
        // empty steps is equivalent.
        let dimension_steps = ["features_per_step_nether", "features_per_step_end"].map(|key| {
            let mut steps = match root.get(key).and_then(Value::as_array) {
                Some(value) => parse_steps(value, &placed_ids, key)?,
                None => return Err(format!("missing {key}")),
            };
            if steps.len() > crate::feature::DECORATION_STEPS {
                return Err(format!("{key} has {} steps", steps.len()));
            }
            steps.resize_with(crate::feature::DECORATION_STEPS, Vec::new);
            let indices = reverse_tables(&steps);
            Ok((steps, indices))
        });
        let [nether_steps, end_steps] = dimension_steps;
        let dimension_steps = [nether_steps?, end_steps?];

        Ok(Self {
            features,
            feature_ids,
            placed,
            placed_ids,
            biome_features,
            biome_ids,
            biomes,
            steps,
            step_indices,
            dimension_steps,
            // 缺这个键时保持空表：旧版 `worldgen.json` 仍能加载，字符串 provider 会被
            // 当成不支持，行为和以前一致。
            // Keep an empty table when the key is missing: an older `worldgen.json` still
            // loads, and string providers simply stay unsupported as before.
            state_providers: root
                .get("block_state_provider")
                .and_then(Value::as_object)
                .map(|object| {
                    object
                        .iter()
                        .map(|(name, value)| (name.clone(), value.clone()))
                        .collect()
                })
                .unwrap_or_default(),
        })
    }

    /// `block_state_provider` 注册表里某个名字的配置。
    ///
    /// The config of one `block_state_provider` registry entry.
    pub fn state_provider(&self, name: &str) -> Option<&Value> {
        match name.split_once(':') {
            Some(("", path)) => self.state_providers.get(&format!("minecraft:{path}")),
            None => self.state_providers.get(&format!("minecraft:{name}")),
            _ => self.state_providers.get(name),
        }
    }

    pub fn feature(&self, id: usize) -> Option<&FeatureDef> {
        self.features.get(id)
    }

    /// 注册的地物名。
    ///
    /// Registered feature names.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.features.iter().map(|feature| feature.name.as_str())
    }

    pub fn feature_id(&self, name: &str) -> Option<usize> {
        self.feature_ids.get(name).copied()
    }

    pub fn placed(&self, id: PlacedFeatureId) -> Option<&PlacedFeatureDef> {
        self.placed.get(id as usize)
    }

    pub fn placed_id(&self, name: &str) -> Option<PlacedFeatureId> {
        self.placed_ids.get(name).copied().map(|id| id as u32)
    }

    /// 每个 step 的全局有序 `PlacedFeatureId` 列表。
    pub fn steps(&self) -> &[Vec<u32>] {
        &self.steps
    }

    /// 某步里 placed id 对应的全局 index；`None` 表示这个地物不在导出的全局顺序里
    /// （目前只有下界 / 末地群系的条目会落到这种情况）。
    ///
    /// Global index of a placed id in a step; `None` means it is missing from the
    /// exported global order (as with nether/end biome entries today).
    pub fn step_index(&self, step: usize, placed: u32) -> Option<u32> {
        self.step_indices.get(step)?.get(&placed).copied()
    }

    /// 某个维度生成器的每步全局顺序：主世界就是 [`Self::steps`]，下界和末地按各自的
    /// 群系源排。
    ///
    /// The per-step global order of one dimension's generator: [`Self::steps`] for the
    /// overworld, the nether and end sorted over their own biome sources.
    pub fn steps_for(&self, dimension: crate::dimension::Dimension) -> &[Vec<u32>] {
        match dimension {
            crate::dimension::Dimension::Overworld => &self.steps,
            crate::dimension::Dimension::Nether => &self.dimension_steps[0].0,
            crate::dimension::Dimension::End => &self.dimension_steps[1].0,
        }
    }

    /// [`Self::step_index`] 的按维度版本。
    ///
    /// The per-dimension [`Self::step_index`].
    pub fn step_index_for(
        &self,
        dimension: crate::dimension::Dimension,
        step: usize,
        placed: u32,
    ) -> Option<u32> {
        let tables = match dimension {
            crate::dimension::Dimension::Overworld => &self.step_indices,
            crate::dimension::Dimension::Nether => &self.dimension_steps[0].1,
            crate::dimension::Dimension::End => &self.dimension_steps[1].1,
        };
        tables.get(step)?.get(&placed).copied()
    }

    /// 某个群系某个 step 的 placed feature 名字列表。
    pub fn biome_features(&self, biome_id: u32, step: usize) -> &[String] {
        static EMPTY: Vec<String> = Vec::new();
        self.biome_features
            .get(biome_id as usize)
            .and_then(|steps| steps.get(step))
            .map(Vec::as_slice)
            .unwrap_or(&EMPTY)
    }

    pub fn biome_id(&self, name: &str) -> Option<u32> {
        match &self.biomes {
            Some(table) => table.id(name),
            None => self.biome_ids.get(name).copied().map(|id| id as u32),
        }
    }

    /// 一个群系是否包含某个 placed feature（任意 step），对应
    /// `BiomeGenerationSettings.hasFeature`。
    pub fn biome_has_feature(&self, biome_id: u32, placed: PlacedFeatureId) -> bool {
        let Some(name) = self.placed.get(placed as usize).map(|p| p.name.as_str()) else {
            return false;
        };
        self.biome_features
            .get(biome_id as usize)
            .is_some_and(|steps| steps.iter().any(|step| step.iter().any(|n| n == name)))
    }
}

/// 解析一份 `features_per_step`：每步一列 placed feature 名字，换成 `placed` 下标。
///
/// Parse one `features_per_step`: per step, a list of placed feature names turned into
/// `placed` indices.
fn parse_steps(
    value: &[Value],
    placed_ids: &HashMap<String, usize>,
    key: &str,
) -> Result<Vec<Vec<u32>>, String> {
    let mut steps = Vec::with_capacity(value.len());
    for (index, step) in value.iter().enumerate() {
        let entries = step
            .as_array()
            .ok_or_else(|| format!("{key}[{index}] is not an array"))?;
        let mut ids = Vec::with_capacity(entries.len());
        for entry in entries {
            let name = entry
                .as_str()
                .ok_or_else(|| format!("{key}[{index}] has a non-string entry"))?;
            let id = *placed_ids
                .get(name)
                .ok_or_else(|| format!("{key} references unknown {name}"))?;
            ids.push(id as u32);
        }
        steps.push(ids);
    }
    Ok(steps)
}

/// 每步「placed id → 全局 index」的反查表。同一个 placed id 在一步里只出现一次；
/// 若数据里重复，保留第一次，和原来的 `position()` 语义一致。
///
/// Per-step reverse tables (placed id -> global index). A placed id appears once per
/// step; keep the first, matching `position()`.
fn reverse_tables(steps: &[Vec<u32>]) -> Vec<HashMap<u32, u32>> {
    steps
        .iter()
        .map(|globals| {
            let mut map = HashMap::with_capacity(globals.len());
            for (index, &id) in globals.iter().enumerate() {
                map.entry(id).or_insert(index as u32);
            }
            map
        })
        .collect()
}

fn object_field<'a>(
    root: &'a serde_json::Map<String, Value>,
    name: &str,
) -> Result<&'a serde_json::Map<String, Value>, String> {
    root.get(name)
        .and_then(Value::as_object)
        .ok_or_else(|| format!("missing worldgen field {name}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Worldgen;

    /// 反查表与线性 `position()` 逐步、逐 placed id 一致。
    /// The reverse table agrees with a linear `position()` for every step/id.
    #[test]
    fn step_index_matches_the_linear_global_order() {
        let text = mc_bamboo_data::worldgen::WORLDGEN;
        let root: serde_json::Value = serde_json::from_str(text).unwrap();
        let registry = Registry::parse(root.as_object().unwrap()).unwrap();
        for (step, globals) in registry.steps().iter().enumerate() {
            for (index, &id) in globals.iter().enumerate() {
                assert_eq!(
                    registry.step_index(step, id),
                    Some(globals.iter().position(|&g| g == id).unwrap() as u32),
                    "step {step} index {index}"
                );
                assert_eq!(
                    index as u32,
                    globals.iter().position(|&g| g == id).unwrap() as u32
                );
            }
            // 不在这步里的 id 不能凭空命中。
            assert_eq!(registry.step_index(step, u32::MAX), None);
            assert_eq!(registry.step_index(step + 100, 0), None);
        }
    }

    /// 条目上留着的修饰器链和每次重新解析得到的相同，而且只解析一次；有一条
    /// 解析不了或不支持就没有。
    /// The chain kept on an entry equals a fresh parse and is parsed only once;
    /// one unparsable or unsupported modifier leaves none.
    #[test]
    fn prepared_modifiers_match_a_fresh_parse() {
        let root: serde_json::Value =
            serde_json::from_str(mc_bamboo_data::worldgen::WORLDGEN).unwrap();
        let registry = Registry::parse(root.as_object().unwrap()).unwrap();
        let fresh = |placement: &[Value]| {
            let modifiers = placement
                .iter()
                .map(Modifier::parse)
                .collect::<Result<Vec<_>, _>>()
                .ok()?;
            modifiers
                .iter()
                .all(Modifier::is_supported)
                .then_some(modifiers)
        };
        let (mut supported, mut modifiers) = (0, 0);
        for entry in &registry.placed {
            let kept = entry.prepared.modifiers(&entry.placement);
            let expected = fresh(&entry.placement);
            assert_eq!(
                format!("{kept:?}"),
                format!("{:?}", expected.as_deref()),
                "{}",
                entry.name
            );
            let again = entry.prepared.modifiers(&entry.placement);
            assert_eq!(
                kept.map(<[Modifier]>::as_ptr),
                again.map(<[Modifier]>::as_ptr),
                "{}",
                entry.name
            );
            supported += usize::from(kept.is_some());
            modifiers += kept.map_or(0, <[Modifier]>::len);
        }
        assert!(
            supported > 200 && modifiers > 600,
            "{supported} {modifiers}"
        );
        let copy = registry.placed[0].clone();
        assert_eq!(
            format!("{:?}", copy.prepared.modifiers(&copy.placement)),
            format!("{:?}", fresh(&copy.placement).as_deref())
        );
        for bad in [
            serde_json::json!([{"type": "minecraft:in_square"}, 7]),
            serde_json::json!([{"type": "minecraft:in_square"}, {"type": "minecraft:no_such_modifier"}]),
        ] {
            let placement = bad.as_array().unwrap();
            assert!(fresh(placement).is_none());
            assert!(Prepared::default().modifiers(placement).is_none());
        }
    }

    #[test]
    fn parses_the_exported_feature_registries() {
        let text = mc_bamboo_data::worldgen::WORLDGEN;
        let root: serde_json::Value = serde_json::from_str(text).unwrap();
        let registry = Registry::parse(root.as_object().unwrap()).unwrap();
        // 和 Extractor 导出的条目数一致。
        assert_eq!(registry.features.len(), 240);
        assert_eq!(registry.placed.len(), 273);
        assert_eq!(registry.biome_features.len(), 67);
        assert_eq!(registry.steps.len(), crate::feature::DECORATION_STEPS);

        // step 6 是 34 个全局有序矿石，第一个是 ore_dirt。
        let step6 = &registry.steps[6];
        assert_eq!(step6.len(), 34);
        let first = registry.placed(step6[0]).unwrap();
        assert_eq!(first.name, "minecraft:ore_dirt");
        assert_eq!(first.feature.as_str(), Some("minecraft:ore_dirt"));

        // 每个群系都是 11 步，平原的 step 6 以 ore_dirt 开头。
        let plains = registry.biome_id("minecraft:plains").unwrap();
        assert_eq!(
            registry.biome_features[plains as usize].len(),
            crate::feature::DECORATION_STEPS
        );
        assert_eq!(
            registry
                .biome_features(plains, 6)
                .first()
                .map(String::as_str),
            Some("minecraft:ore_dirt")
        );
        assert!(registry.biome_has_feature(plains, step6[0]));

        // Worldgen::load 也会核对这四个键。
        let _ = Worldgen::load().unwrap();
    }
}
