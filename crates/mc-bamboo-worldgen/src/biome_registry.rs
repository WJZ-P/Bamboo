//! 一个世界开服时冻结的群系，编号由调用方按注册顺序给出。
//! Biomes frozen at world open. The caller supplies registry order.

use std::collections::HashMap;

use crate::biome_temperature::BiomeClimate;

/// 包里的名字、气候与标签共享同一组稠密编号。
/// Names, climates and tags in a pack world share one dense numbering.
#[derive(Debug)]
pub struct BiomeRegistry {
    entries: Vec<(String, BiomeClimate)>,
    ids: HashMap<String, u32>,
    tags: HashMap<String, Vec<i32>>,
}

impl BiomeRegistry {
    /// 名字按线上 ID 排列，标签成员也用这些 ID。
    /// Entries and tag members use wire ids.
    pub fn new(
        entries: Vec<(String, BiomeClimate)>,
        tags: HashMap<String, Vec<i32>>,
    ) -> Result<Self, String> {
        let mut ids = HashMap::with_capacity(entries.len());
        for (id, (name, _)) in entries.iter().enumerate() {
            if id > i32::MAX as usize || ids.insert(name.clone(), id as u32).is_some() {
                return Err(format!("invalid biome index for {name}"));
            }
        }
        if !ids.contains_key("minecraft:plains") {
            return Err("missing minecraft:plains".into());
        }
        for (name, members) in &tags {
            if members
                .iter()
                .any(|&id| id < 0 || id as usize >= entries.len())
            {
                return Err(format!("invalid biome in #{name}"));
            }
        }
        Ok(Self { entries, ids, tags })
    }

    /// 按名字查注册编号。 / Resolve a key to its registry id.
    pub fn id(&self, key: &str) -> Option<u32> {
        self.ids.get(key).copied()
    }

    /// 按编号查注册名。 / Look up a name by registry id.
    pub fn name(&self, id: u32) -> Option<&str> {
        self.entries.get(id as usize).map(|(key, _)| key.as_str())
    }

    /// 按编号查群系气候。 / Look up a climate by registry id.
    pub fn climate(&self, id: u32) -> Option<BiomeClimate> {
        self.entries.get(id as usize).map(|(_, climate)| *climate)
    }

    /// 配置阶段同步的条目数。 / Number of synchronized entries.
    pub fn count(&self) -> u32 {
        self.entries.len() as u32
    }

    /// 开世界时的标签成员。 / Tag membership at world open.
    pub fn tag(&self, name: &str) -> Option<&[i32]> {
        self.tags.get(name).map(Vec::as_slice)
    }
}

pub(crate) fn resolve(registry: Option<&BiomeRegistry>, name: &str) -> Result<u32, String> {
    match registry {
        Some(table) => table.id(name),
        None => mc_bamboo_data::registries::biome::by_name(name).map(|id| id as u32),
    }
    .ok_or_else(|| format!("unknown biome {name}"))
}

pub(crate) fn climate(registry: Option<&BiomeRegistry>, id: u32) -> BiomeClimate {
    match registry {
        Some(table) => table.climate(id).unwrap_or_default(),
        None => BiomeClimate::of(id as i32),
    }
}

pub(crate) fn name(registry: Option<&BiomeRegistry>, id: i32) -> Option<&str> {
    match registry {
        Some(table) => table.name(id as u32),
        None => mc_bamboo_data::registries::biome::name_of(id),
    }
}
