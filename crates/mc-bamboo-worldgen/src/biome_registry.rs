//! 一个世界开服时冻结的群系，编号由调用方按注册顺序给出。
//! Biomes frozen at world open. The caller supplies registry order.

use std::collections::HashMap;

use crate::biome_temperature::BiomeClimate;
use mc_bamboo_data::spawning::{MobSpawnCostDef, MobSpawnerDef};

/// 群系的服务端环境属性。 / Server-side environment attributes of a biome.
#[derive(Debug)]
pub struct BiomeGameplay {
    /// 按生物类别排列。 / Spawn lists in category order.
    pub spawns: [Box<[MobSpawnerDef]>; 8],
    /// 实体的刷怪费用。 / Spawn costs by entity type.
    pub costs: Vec<MobSpawnCostDef>,
    /// 生成期动物群的概率。 / Probability of a group during generation.
    pub creature_spawn_probability: f32,
    /// 雪傀儡是否融化。 / Whether snow golems melt.
    pub snow_golem_melts: Option<bool>,
    /// 允许巡逻队。 / Whether patrols may spawn.
    pub can_patrol: Option<bool>,
    /// 火焰更快熄灭。 / Increased fire burnout.
    pub increased_fire_burnout: Option<bool>,
}

/// 包里的名字、气候与标签共享同一组稠密编号。
/// Names, climates and tags in a pack world share one dense numbering.
#[derive(Debug)]
pub struct BiomeRegistry {
    entries: Vec<(String, BiomeClimate)>,
    gameplay: Vec<BiomeGameplay>,
    /// 有群系记了刷怪代价的实体类型，升序。 / Entity types some biome charges, ascending.
    charged: Vec<i32>,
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
        Ok(Self {
            entries,
            ids,
            tags,
            gameplay: Vec::new(),
            charged: Vec::new(),
        })
    }

    /// 冻结同一顺序的游戏属性。 / Freeze gameplay settings in the same order.
    pub fn with_gameplay(mut self, gameplay: Vec<BiomeGameplay>) -> Result<Self, String> {
        if gameplay.len() != self.entries.len() {
            return Err("missing biome gameplay settings".into());
        }
        let mut charged: Vec<i32> = gameplay
            .iter()
            .flat_map(|biome| biome.costs.iter().map(|cost| cost.entity_type))
            .collect();
        charged.sort_unstable();
        charged.dedup();
        self.charged = charged;
        self.gameplay = gameplay;
        Ok(self)
    }

    /// 有没有哪个群系给这种实体记了刷怪代价。
    /// Whether any biome charges a spawn cost for this entity type.
    pub fn charges_spawn_cost(&self, entity_type: i32) -> bool {
        self.charged.binary_search(&entity_type).is_ok()
    }

    /// 按编号借用游戏属性。 / Borrow the settings of a biome by id.
    pub fn gameplay(&self, id: u32) -> Option<&BiomeGameplay> {
        self.gameplay.get(id as usize)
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
