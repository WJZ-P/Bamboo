//! 包改动的启动表定义里，哪些是三个维度的生成器实际会用到的。
//!
//! 这里只检查尚未接入的生成表和不支持的定义。官方会照包里的定义生成并
//! 存盘，所以实际用到的定义一旦被包新增、覆盖或过滤，就不能打开这个世界：生成出来的地形和
//! 官方不同，写盘以后改不回来。没被用到的定义只告警。
//!
//! 「用到」从本世界的生成设置出发：
//!
//! - 每个维度的 stem。官方 `WorldDimensions.bake` 里，包的 `dimension` 文件盖过存档和预设里
//!   同名的 stem。
//! - stem 按键引用的维度类型、噪声设置、群系源预设和群系；新世界还有所选的世界预设。
//! - 从这些定义出发，沿核心定义和包定义里出现的键名走到的密度函数、噪声、地表规则和条件、群系、
//!   地物、雕刻器、方块状态提供器、结构、模板池和处理器列表。
//! - 官方代码按名字直接取的：有噪声生成器时的全部噪声（`Noises` 里的键），群系源预设的全部
//!   群系（`MultiNoiseBiomeSourceParameterList.Preset`），生成器遍历的全部结构集（含包新增
//!   的），以及模板里的拼图方块按名字取的模板池（这里不读模板，按全部核心模板池算）。
//!
//! 键名匹配不看字段含义，同名的方块等字符串会让范围偏大，不会偏小。标签引用不展开。
//!
//! Which startup registry definitions changed by packs the generators of the three dimensions
//! actually use.
//!
//! Only unimplemented tables or unsupported definitions reach this check. The official server
//! would generate and save using them, so once a definition in
//! use is added, replaced or filtered by a pack the world must not open: the terrain would differ
//! and saving makes that permanent. Definitions not in use only produce a warning.
//!
//! "In use" starts from this world's generation settings:
//!
//! - Each dimension's stem. In official `WorldDimensions.bake` a pack's `dimension` file wins over
//!   the saved or preset stem of the same name.
//! - The dimension type, noise settings, biome source preset and biomes a stem references by key,
//!   plus the chosen world preset for a new world.
//! - From those, whatever key names appearing in core and pack definitions lead to: density functions,
//!   noises, material rules and conditions, biomes, features, carvers, block state providers,
//!   structures, template pools and processor lists.
//! - What official code looks up by name: every noise when a noise generator exists (the keys in
//!   `Noises`), every biome for a biome source preset
//!   (`MultiNoiseBiomeSourceParameterList.Preset`), every structure set the generator walks
//!   (including those a pack adds), and the template pools jigsaw blocks inside templates name
//!   (templates are not read here, so every core template pool counts).
//!
//! Key names are matched without regard to the field holding them, so a block or other string of
//! the same name can widen the set but never narrow it. Tag references are not expanded.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};

use mc_bamboo_data::world_registries::{CORE_FILES, CORE_TABLES};
use mc_bamboo_nbt::Tag;
use serde_json::Value;

mod dimensions;
mod feature_order;
mod features;
mod parameters;
pub(super) mod spawns;
mod structures;
mod tables;
pub(crate) use dimensions::Dimensions;
pub(crate) use tables::{Tables, prepare};

use super::{Change, directory};
use crate::world_gen_settings;

const DIMENSION: &str = "minecraft:dimension";
const DIMENSION_TYPE: &str = "minecraft:dimension_type";
const WORLD_PRESET: &str = "minecraft:worldgen/world_preset";
const PARAMETER_LIST: &str = "minecraft:worldgen/multi_noise_biome_source_parameter_list";
const NOISE: &str = "minecraft:worldgen/noise";
const BIOME: &str = "minecraft:worldgen/biome";
const STRUCTURE_SET: &str = "minecraft:worldgen/structure_set";
const TEMPLATE_POOL: &str = "minecraft:worldgen/template_pool";

const NOISE_SETTINGS: &str = "minecraft:worldgen/noise_settings";

/// 只从生成设置进入、不靠键名匹配走到的表：只有 stem 和世界预设会引用它们。
/// Registries entered only from the generation settings, never by matching key names: only stems
/// and world presets reference them.
const ENTRY_ONLY: [&str; 5] = [
    DIMENSION,
    DIMENSION_TYPE,
    WORLD_PRESET,
    PARAMETER_LIST,
    NOISE_SETTINGS,
];

/// 定义里出现的键名会被当成引用的表。
/// Registries whose key names count as references when they appear in a definition.
const LINKED: [&str; 13] = [
    "minecraft:worldgen/density_function",
    NOISE,
    "minecraft:worldgen/material_rule",
    "minecraft:worldgen/material_condition",
    BIOME,
    "minecraft:worldgen/placed_feature",
    "minecraft:worldgen/feature",
    "minecraft:worldgen/carver",
    "minecraft:worldgen/block_state_provider",
    STRUCTURE_SET,
    "minecraft:worldgen/structure",
    TEMPLATE_POOL,
    "minecraft:worldgen/processor_list",
];

fn core_keys(registry: &str) -> &'static [&'static str] {
    CORE_TABLES
        .iter()
        .find(|table| table.name == registry)
        .map_or(&[], |table| table.keys)
}

fn json_strings<'a>(value: &'a Value, out: &mut Vec<&'a str>) {
    match value {
        Value::String(text) => out.push(text),
        Value::Array(items) => items.iter().for_each(|item| json_strings(item, out)),
        Value::Object(fields) => fields.values().for_each(|item| json_strings(item, out)),
        _ => {}
    }
}

fn tag_strings<'a>(tag: &'a Tag, out: &mut Vec<&'a str>) {
    match tag {
        Tag::String(text) => out.push(text),
        Tag::List(items) => items.iter().for_each(|item| tag_strings(item, out)),
        Tag::Compound(fields) => fields.iter().for_each(|(_, item)| tag_strings(item, out)),
        _ => {}
    }
}

pub(crate) type Links = HashMap<&'static str, HashMap<String, Vec<String>>>;

/// 包改动里会改变本世界生成结果的那些，每条写明包、动作、注册表、键和用到它的维度。
/// `settings` 是本世界的生成设置（存档里的，或新世界将要写的）；`preset` 只有新世界有，是
/// 所选世界预设的键。
///
/// The pack changes that would alter this world's generation, each naming the pack, the action, the
/// registry, the key and the dimension using it. `settings` are this world's generation settings
/// (saved, or about to be written for a new world); `preset` is the chosen world preset key, for a
/// new world only.
pub(crate) fn conflicts(
    changes: &[Change],
    settings: &Tag,
    preset: Option<&str>,
    links: Option<&Links>,
) -> Vec<String> {
    let in_family = |registry: &str| ENTRY_ONLY.contains(&registry) || LINKED.contains(&registry);
    let changed: HashMap<(&str, &str), &Change> = changes
        .iter()
        .filter(|change| in_family(change.registry))
        .map(|change| ((change.registry, change.key.as_str()), change))
        .collect();
    if changed.is_empty() {
        return Vec::new();
    }
    let empty = Links::new();
    let links = links.unwrap_or(&empty);
    let mut known: HashMap<&str, BTreeSet<&str>> = LINKED
        .iter()
        .map(|registry| (*registry, core_keys(registry).iter().copied().collect()))
        .collect();
    for (registry, entries) in links {
        if let Some(keys) = known.get_mut(registry) {
            keys.extend(entries.keys().map(String::as_str));
        }
    }
    // 一个字符串在哪些表里是键（核心的，或包改动的）。
    // The registries in which a string is a key, core or changed by a pack.
    let linked = |name: &str| -> Vec<(&'static str, String)> {
        if name.starts_with('#') {
            return Vec::new();
        }
        let id = if name.contains(':') {
            name.to_owned()
        } else {
            format!("minecraft:{name}")
        };
        LINKED
            .iter()
            .filter(|registry| {
                known[*registry].contains(id.as_str())
                    || changed.contains_key(&(**registry, id.as_str()))
            })
            .map(|registry| (*registry, id.clone()))
            .collect()
    };

    let found = world_gen_settings::references(settings);
    let mut queue: VecDeque<(&'static str, String, String)> = VecDeque::new();
    if let Tag::Compound(fields) = settings
        && let Some((_, Tag::Compound(dimensions))) =
            fields.iter().find(|(key, _)| key == "dimensions")
    {
        for (dimension, _) in dimensions {
            let user = format!("dimension {dimension}");
            queue.push_back((DIMENSION, dimension.clone(), user));
        }
    }
    for reference in found.references {
        let user = format!("dimension {}", reference.dimension);
        queue.push_back((reference.registry, reference.key, user));
    }
    for (dimension, definition) in &found.inline {
        let mut names = Vec::new();
        tag_strings(definition, &mut names);
        for (registry, key) in names.into_iter().flat_map(&linked) {
            queue.push_back((registry, key, format!("dimension {dimension}")));
        }
    }
    if let Some(dimension) = found.noise_generators.first() {
        for key in core_keys(NOISE) {
            queue.push_back((NOISE, (*key).to_owned(), format!("dimension {dimension}")));
        }
    }
    if let Some(dimension) = found.every_structure_set.first() {
        let user = format!("dimension {dimension}");
        let added = changes
            .iter()
            .filter(|change| change.registry == STRUCTURE_SET)
            .map(|change| change.key.as_str());
        for key in known[STRUCTURE_SET].iter().copied().chain(added) {
            queue.push_back((STRUCTURE_SET, key.to_owned(), user.clone()));
        }
        for &key in &known[TEMPLATE_POOL] {
            queue.push_back((TEMPLATE_POOL, key.to_owned(), user.clone()));
        }
    }
    if let Some(preset) = preset {
        queue.push_back((WORLD_PRESET, preset.to_owned(), "the new world".to_owned()));
    }

    let files: HashMap<&str, &str> = CORE_FILES.iter().copied().collect();
    let mut seen: HashSet<(&'static str, String)> = HashSet::new();
    let mut hits: Vec<(&Change, String)> = Vec::new();
    while let Some((registry, key, user)) = queue.pop_front() {
        if !seen.insert((registry, key.clone())) {
            continue;
        }
        if let Some(change) = changed.get(&(registry, key.as_str())) {
            hits.push((change, user));
            continue;
        }
        if registry == PARAMETER_LIST {
            for biome in core_keys(BIOME) {
                queue.push_back((BIOME, (*biome).to_owned(), user.clone()));
            }
            continue;
        }
        // 这几张表的定义里没有要跟的引用；噪声设置虽然只从 stem 进入，自己的定义要往下走。
        // These definitions hold no references to follow; noise settings are entered only from a
        // stem but their own definition is followed.
        if registry == NOISE || (registry != NOISE_SETTINGS && ENTRY_ONLY.contains(&registry)) {
            continue;
        }
        if let Some(values) = links.get(registry).and_then(|entries| entries.get(&key)) {
            for (target, id) in values.iter().flat_map(|value| linked(value)) {
                queue.push_back((target, id, user.clone()));
            }
        }
        let Some(name) = key.strip_prefix("minecraft:") else {
            continue;
        };
        let path = format!("minecraft/{}/{name}.json", directory(registry));
        let Some(value) = files
            .get(path.as_str())
            .and_then(|text| serde_json::from_str::<Value>(text).ok())
        else {
            continue;
        };
        let mut names = Vec::new();
        json_strings(&value, &mut names);
        for (target, id) in names.into_iter().flat_map(&linked) {
            if !seen.contains(&(target, id.clone())) {
                queue.push_back((target, id, user.clone()));
            }
        }
    }
    hits.sort_by(|a, b| (a.0.registry, &a.0.key).cmp(&(b.0.registry, &b.0.key)));
    hits.into_iter()
        .map(|(change, user)| format!("{change} (used by {user})"))
        .collect()
}

#[cfg(test)]
mod tests;
