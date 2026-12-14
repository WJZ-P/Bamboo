//! 自然刷怪用的数据表：`MobCategory` 的上限和每个群系的刷怪设置。
//!
//! 表由 `mc-bamboo-vanilla` 从官方 `MobCategory` 和 `Biome.getMobSettings()` 导出，
//! 这个模块只给出按类别、按群系查表的入口。
//!
//! Data tables for natural spawning: the `MobCategory` caps and each biome's spawn
//! settings, exported from the official `MobCategory` and `Biome.getMobSettings()`.
//! This module only provides the lookups.

use crate::generated::mob_spawns::{BiomeMobSpawns, MobCategoryDef, MobCategorySpawns};
use crate::generated::registries;

pub use crate::generated::mob_spawns::{
    BIOME_MOB_SPAWNS, MOB_CATEGORIES, MobSpawnCostDef, MobSpawnerDef, SNOW_GOLEM_MELTS,
};

/// 官方 `MobCategory`，判别值就是 `MobCategory.values()` 的下标。
///
/// The official `MobCategory`; the discriminant is the `values()` index.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MobCategory {
    Monster = 0,
    Creature = 1,
    Ambient = 2,
    Axolotls = 3,
    UndergroundWaterCreature = 4,
    WaterCreature = 5,
    WaterAmbient = 6,
    Misc = 7,
}

impl MobCategory {
    /// `MobCategory.values()`。
    pub const ALL: [Self; 8] = [
        Self::Monster,
        Self::Creature,
        Self::Ambient,
        Self::Axolotls,
        Self::UndergroundWaterCreature,
        Self::WaterCreature,
        Self::WaterAmbient,
        Self::Misc,
    ];

    /// `NaturalSpawner.SPAWNING_CATEGORIES`：除 `MISC` 之外的七类。
    pub const SPAWNING: [Self; 7] = [
        Self::Monster,
        Self::Creature,
        Self::Ambient,
        Self::Axolotls,
        Self::UndergroundWaterCreature,
        Self::WaterCreature,
        Self::WaterAmbient,
    ];

    pub const fn index(self) -> usize {
        self as usize
    }

    /// 这一类在官方表里的常量。
    pub fn facts(self) -> &'static MobCategoryDef {
        &MOB_CATEGORIES[self.index()]
    }
}

/// 一个群系的刷怪设置；群系没有条目时返回空表。
///
/// A biome's spawn settings; an unknown biome gets the empty table.
#[derive(Debug, Clone, Copy, Default)]
pub struct MobSpawnSettings {
    pub name: &'static str,
    pub categories: &'static [MobCategorySpawns],
    pub costs: &'static [MobSpawnCostDef],
    /// 环境属性 `CREATURE_WORLD_GEN_SPAWN_PROBABILITY`：生成期刷动物的概率。
    ///
    /// The `CREATURE_WORLD_GEN_SPAWN_PROBABILITY` attribute: the world-generation
    /// creature odds.
    pub creature_spawn_probability: f32,
}

/// `CREATURE_WORLD_GEN_SPAWN_PROBABILITY` 的缺省值 `0.1F`。
///
/// The `0.1F` default of `CREATURE_WORLD_GEN_SPAWN_PROBABILITY`.
pub const DEFAULT_CREATURE_SPAWN_PROBABILITY: f32 = 0.1;

/// 空表：`MobSpawnSettings.EMPTY`。
pub const EMPTY: MobSpawnSettings = MobSpawnSettings {
    name: "",
    categories: &[],
    costs: &[],
    creature_spawn_probability: DEFAULT_CREATURE_SPAWN_PROBABILITY,
};

impl MobSpawnSettings {
    /// `getMobsToSpawn(category)`：这一类没有条目时返回空表。
    pub fn mobs_to_spawn(&self, category: MobCategory) -> &'static [MobSpawnerDef] {
        self.categories
            .iter()
            .find(|row| row.category == category.index() as u8)
            .map_or(&[], |row| row.entries)
    }

    /// `getMobSpawnCost(type)`。
    pub fn spawn_cost(&self, entity_type: i32) -> Option<MobSpawnCostDef> {
        self.costs
            .iter()
            .find(|cost| cost.entity_type == entity_type)
            .copied()
    }
}

/// 按群系注册名查刷怪设置。
pub fn by_biome_name(name: &str) -> Option<&'static BiomeMobSpawns> {
    BIOME_MOB_SPAWNS.iter().find(|biome| biome.name == name)
}

/// 按群系注册表 ID 预建的刷怪设置表，免掉每次按名字线性扫描 `BIOME_MOB_SPAWNS`。
///
/// Spawn settings indexed by biome registry id, avoiding a linear name scan on
/// `BIOME_MOB_SPAWNS` per lookup.
static BY_BIOME_ID: std::sync::LazyLock<[MobSpawnSettings; registries::biome::TOTAL as usize]> =
    std::sync::LazyLock::new(|| {
        std::array::from_fn(|id| {
            let Some(name) = registries::biome::name_of(id as i32) else {
                return EMPTY;
            };
            by_biome_name(name).map_or(EMPTY, |biome| MobSpawnSettings {
                name: biome.name,
                categories: biome.categories,
                costs: biome.costs,
                creature_spawn_probability: biome.creature_spawn_probability,
            })
        })
    });

/// 按群系注册表 ID 查刷怪设置，超过已知范围或没有条目时给空表。
#[inline]
pub fn for_biome_id(id: i32) -> MobSpawnSettings {
    usize::try_from(id)
        .ok()
        .and_then(|index| BY_BIOME_ID.get(index).copied())
        .unwrap_or(EMPTY)
}

/// 有没有哪个群系给这种实体记了刷怪代价（官方只有几个下界群系记了）。没有时
/// `getMobSpawnCost` 在哪儿都是空的，调用方不用先查群系。
///
/// Whether any biome charges a spawn cost for this entity type (vanilla charges
/// only in a few Nether biomes). When none does, `getMobSpawnCost` is empty
/// everywhere and callers can skip the biome lookup.
#[inline]
pub fn any_spawn_cost(entity_type: i32) -> bool {
    static CHARGED: std::sync::LazyLock<Vec<i32>> = std::sync::LazyLock::new(|| {
        let mut types: Vec<i32> = BIOME_MOB_SPAWNS
            .iter()
            .flat_map(|biome| biome.costs.iter().map(|cost| cost.entity_type))
            .collect();
        types.sort_unstable();
        types.dedup();
        types
    });
    CHARGED.contains(&entity_type)
}

/// 按群系和类别取内置刷怪表。保留原切片和条目顺序，未知群系返回空表。
///
/// Return the original ordered spawn list for a built-in biome and category,
/// or an empty list for unknown biomes.
#[inline]
pub fn mobs_for_biome_id(id: i32, category: MobCategory) -> &'static [MobSpawnerDef] {
    type Lists = [&'static [MobSpawnerDef]; MobCategory::ALL.len()];
    static LISTS: std::sync::LazyLock<[Lists; registries::biome::TOTAL as usize]> =
        std::sync::LazyLock::new(|| {
            std::array::from_fn(|id| {
                let settings = for_biome_id(id as i32);
                MobCategory::ALL.map(|category| settings.mobs_to_spawn(category))
            })
        });
    LISTS
        .get(id as usize)
        .map_or(&[], |lists| lists[category.index()])
}

/// `StructureSpawnOverride.BoundingBoxType`，由官方数据包生成。
///
/// `StructureSpawnOverride.BoundingBoxType`, generated from the vanilla data pack.
pub use crate::generated::mob_spawns::StructureSpawnOverrideBox as SpawnOverrideBox;

/// 官方 `Structure.spawnOverrides()` 的一项：某结构在某一类里替换群系表的加权列表。
/// 整表由 `data/minecraft/worldgen/structure/*.json` 生成，空表也保留（它挡住群系表）。
///
/// One entry of vanilla `Structure.spawnOverrides()`: a structure replaces the biome
/// table for one category. The whole table comes from the structure data pack,
/// including empty lists, which suppress the biome table.
#[derive(Debug, Clone, Copy)]
pub struct StructureSpawnOverride {
    /// 结构的注册名，例如 `minecraft:monument`。
    ///
    /// The structure's registry name, e.g. `minecraft:monument`.
    pub structure: &'static str,
    pub bounding: SpawnOverrideBox,
    pub category: MobCategory,
    /// `StructureSpawnOverride.spawns()` 的加权表。
    ///
    /// The weighted `StructureSpawnOverride.spawns()` list.
    pub spawns: &'static [MobSpawnerDef],
}

/// 所有结构刷怪覆盖，按 `structure` 和 `category` 查。[`structure_spawn_override`]
/// 是唯一的入口。顺序照生成的注册表：结构名字典序，再按 `MobCategory` 判别值。
///
/// Every structure spawn override, looked up by `structure` and `category`.
/// [`structure_spawn_override`] is the single entry point. Generated order: structure
/// name, then the `MobCategory` discriminant.
pub static STRUCTURE_SPAWN_OVERRIDES: std::sync::LazyLock<Vec<StructureSpawnOverride>> =
    std::sync::LazyLock::new(|| {
        crate::generated::mob_spawns::STRUCTURE_SPAWN_OVERRIDES
            .iter()
            .map(|row| StructureSpawnOverride {
                structure: row.structure,
                bounding: row.bounding,
                category: MobCategory::ALL
                    .into_iter()
                    .find(|candidate| candidate.index() == usize::from(row.category))
                    .expect("生成的覆盖类别必须是官方 MobCategory"),
                spawns: row.spawns,
            })
            .collect()
    });

/// 按结构名和类别取覆盖表；没有覆盖的结构返回 `None`（调用方回退到群系表）。
///
/// The override list for a structure and category, or `None` when the structure has
/// no override (the caller then falls back to the biome table).
pub fn structure_spawn_override(
    structure: &str,
    category: MobCategory,
) -> Option<&'static [MobSpawnerDef]> {
    structure_spawn_override_row(structure, category).map(|row| row.spawns)
}

/// 同 [`structure_spawn_override`]，但要整行，调用方还读 `bounding` 决定用哪个盒。
///
/// Like [`structure_spawn_override`], but the whole row, so the caller can read
/// `bounding` and pick the box.
pub fn structure_spawn_override_row(
    structure: &str,
    category: MobCategory,
) -> Option<&'static StructureSpawnOverride> {
    STRUCTURE_SPAWN_OVERRIDES
        .iter()
        .find(|row| row.structure == structure && row.category == category)
}

/// 这个类别有没有任何结构覆盖。没有时查询方可以省掉整条结构链。
///
/// Whether any structure overrides this category; if not, the caller can skip the
/// whole structure lookup.
#[inline]
pub fn has_structure_spawn_override(category: MobCategory) -> bool {
    const PRESENT: [bool; MobCategory::ALL.len()] = {
        let rows = crate::generated::mob_spawns::STRUCTURE_SPAWN_OVERRIDES;
        let mut present = [false; MobCategory::ALL.len()];
        let mut i = 0;
        while i < rows.len() {
            present[rows[i].category as usize] = true;
            i += 1;
        }
        present
    };
    PRESENT[category.index()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn categories_match_the_official_order() {
        assert_eq!(MOB_CATEGORIES.len(), MobCategory::ALL.len());
        for (index, category) in MobCategory::ALL.into_iter().enumerate() {
            assert_eq!(category.index(), index);
            assert_eq!(category.facts().name, MOB_CATEGORIES[index].name);
        }
        assert_eq!(MobCategory::Monster.facts().max_instances, 70);
        assert_eq!(MobCategory::Creature.facts().max_instances, 10);
        assert!(MobCategory::Creature.facts().friendly);
        assert!(!MobCategory::Monster.facts().friendly);
        assert!(!MobCategory::Monster.facts().persistent);
        assert_eq!(MobCategory::Monster.facts().despawn_distance, 128);
        assert_eq!(MobCategory::Monster.facts().no_despawn_distance, 32);
        assert_eq!(MobCategory::WaterAmbient.facts().despawn_distance, 64);
        assert!(!MobCategory::SPAWNING.contains(&MobCategory::Misc));
    }

    #[test]
    fn plains_and_desert_tables_are_exported() {
        let plains = for_biome_id(registries::biome::PLAINS);
        assert_eq!(plains.name, "minecraft:plains");
        let creatures = plains.mobs_to_spawn(MobCategory::Creature);
        assert!(
            creatures
                .iter()
                .any(|entry| entry.entity_type == registries::entity_type::COW)
        );
        assert_eq!(plains.creature_spawn_probability, 0.1);
        assert!(
            BIOME_MOB_SPAWNS
                .iter()
                .any(|biome| biome.creature_spawn_probability < 0.1),
            "少数群系把生成期刷怪概率覆盖得更低"
        );
        let monsters = plains.mobs_to_spawn(MobCategory::Monster);
        assert!(
            monsters
                .iter()
                .any(|entry| entry.entity_type == registries::entity_type::ZOMBIE)
        );
        // 平原没有刷怪代价。
        assert!(plains.spawn_cost(registries::entity_type::ZOMBIE).is_none());

        // 灵魂沙峡谷给恶魂、末影人、骷髅和炽足兽记了代价。
        let nether = by_biome_name("minecraft:soul_sand_valley").expect("soul sand valley table");
        assert!(!nether.costs.is_empty());
        let cost = nether
            .costs
            .iter()
            .find(|cost| cost.entity_type == registries::entity_type::GHAST)
            .expect("ghast cost");
        assert!(cost.charge > 0.0);
        assert!(cost.energy_budget > 0.0);
    }

    #[test]
    fn entity_types_without_any_spawn_cost_have_none_in_every_biome() {
        let types = (-1..=registries::entity_type::TOTAL as i32).chain([i32::MIN, i32::MAX]);
        let biomes = || (-1..=registries::biome::TOTAL as i32).chain([i32::MIN, i32::MAX]);
        let mut charged = 0;
        for entity_type in types {
            let somewhere = biomes().any(|id| for_biome_id(id).spawn_cost(entity_type).is_some());
            assert_eq!(any_spawn_cost(entity_type), somewhere, "{entity_type}");
            charged += usize::from(somewhere);
        }
        // 恶魂、末影人、骷髅、炽足兽在下界群系里有代价。
        assert!(charged >= 4, "{charged}");
        assert!(any_spawn_cost(registries::entity_type::GHAST));
        assert!(!any_spawn_cost(registries::entity_type::ZOMBIE));
    }

    #[test]
    fn indexed_spawn_lists_preserve_every_biome_and_category_slice() {
        for id in (-1..=registries::biome::TOTAL as i32).chain([i32::MIN, i32::MAX]) {
            for category in MobCategory::ALL {
                let expected = for_biome_id(id).mobs_to_spawn(category);
                let indexed = mobs_for_biome_id(id, category);
                assert!(std::ptr::eq(indexed, expected), "{id} {category:?}");
            }
        }
    }

    #[test]
    fn override_categories_include_empty_replacement_lists() {
        for category in MobCategory::ALL {
            assert_eq!(
                has_structure_spawn_override(category),
                STRUCTURE_SPAWN_OVERRIDES
                    .iter()
                    .any(|row| row.category == category),
                "{category:?}",
            );
        }
    }

    #[test]
    fn unknown_biomes_get_the_empty_table() {
        assert_eq!(for_biome_id(-1).name, "");
        assert!(for_biome_id(-1).categories.is_empty());
        assert!(by_biome_name("minecraft:not_a_biome").is_none());
    }

    /// 生成的结构覆盖表：前哨站和女巫小屋不变，神殿三类（含两张空表）齐全。
    ///
    /// Generated structure overrides: the outpost and swamp hut are unchanged, and
    /// the monument has all three rows, including the two empty lists.
    #[test]
    fn structure_overrides_are_generated_from_the_data_pack() {
        let outpost =
            structure_spawn_override_row("minecraft:pillager_outpost", MobCategory::Monster)
                .expect("outpost monster override");
        assert_eq!(outpost.bounding, SpawnOverrideBox::Structure);
        assert_eq!(outpost.spawns.len(), 1);
        assert_eq!(
            outpost.spawns[0].entity_type,
            registries::entity_type::PILLAGER
        );
        assert_eq!(outpost.spawns[0].weight, 1);
        assert_eq!((outpost.spawns[0].min, outpost.spawns[0].max), (1, 1));

        let hut = structure_spawn_override_row("minecraft:swamp_hut", MobCategory::Monster)
            .expect("hut monster override");
        assert_eq!(hut.bounding, SpawnOverrideBox::Piece);
        assert_eq!(hut.spawns[0].entity_type, registries::entity_type::WITCH);
        let cat = structure_spawn_override_row("minecraft:swamp_hut", MobCategory::Creature)
            .expect("hut creature override");
        assert_eq!(cat.bounding, SpawnOverrideBox::Piece);
        assert_eq!(cat.spawns[0].entity_type, registries::entity_type::CAT);

        let monument = structure_spawn_override_row("minecraft:monument", MobCategory::Monster)
            .expect("monument monster override");
        assert_eq!(monument.bounding, SpawnOverrideBox::Structure);
        assert_eq!(monument.spawns.len(), 1);
        assert_eq!(
            monument.spawns[0].entity_type,
            registries::entity_type::GUARDIAN
        );
        assert_eq!(monument.spawns[0].weight, 1);
        assert_eq!((monument.spawns[0].min, monument.spawns[0].max), (2, 4));
        for category in [MobCategory::Axolotls, MobCategory::UndergroundWaterCreature] {
            let empty = structure_spawn_override_row("minecraft:monument", category)
                .unwrap_or_else(|| panic!("monument {category:?} override"));
            assert_eq!(empty.bounding, SpawnOverrideBox::Structure);
            assert!(empty.spawns.is_empty());
        }
        assert!(
            structure_spawn_override_row("minecraft:monument", MobCategory::WaterAmbient).is_none()
        );
        let fortress = structure_spawn_override_row("minecraft:fortress", MobCategory::Monster)
            .expect("fortress monster override");
        assert_eq!(fortress.bounding, SpawnOverrideBox::Piece);
        assert_eq!(fortress.spawns.len(), 5);
        assert!(has_structure_spawn_override(MobCategory::Creature));
        assert_eq!(STRUCTURE_SPAWN_OVERRIDES.len(), 23);
    }
}
