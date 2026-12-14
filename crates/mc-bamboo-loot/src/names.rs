//! 注册表名字和数字 ID 之间的换算。
//!
//! 战利品表的数据包里到处是 `"minecraft:stone"` 这样的名字，官方的 ID 就是注册表
//! 里的位置。名字写错时必须报错，不能悄悄变成 0，所以这里所有查找都返回 `Option`
//! 或 `Result`。

use std::collections::HashMap;
use std::sync::OnceLock;

use mc_bamboo_data::{blocks, items, registries};
use serde_json::Value;

use crate::Result;
use crate::json::{holder_name, invalid, string};

/// 战利品表会引用到的注册表。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Registry {
    Item,
    Block,
    EntityType,
    Enchantment,
    DamageType,
    Biome,
    MobEffect,
    Potion,
    Instrument,
    Fluid,
}

impl Registry {
    /// 数据包里标签组用的注册表名字。
    fn tag_group(self) -> &'static str {
        match self {
            Registry::Item => "minecraft:item",
            Registry::Block => "minecraft:block",
            Registry::EntityType => "minecraft:entity_type",
            Registry::Enchantment => "minecraft:enchantment",
            Registry::DamageType => "minecraft:damage_type",
            Registry::Biome => "minecraft:worldgen/biome",
            Registry::MobEffect => "minecraft:mob_effect",
            Registry::Potion => "minecraft:potion",
            Registry::Instrument => "minecraft:instrument",
            Registry::Fluid => "minecraft:fluid",
        }
    }

    /// 单个条目的名字。
    fn id(self, name: &str) -> Option<i32> {
        match self {
            Registry::Item => item_id(name),
            Registry::Block => block_id(name),
            Registry::EntityType => id_in(registries::entity_type::NAMES, name),
            Registry::Enchantment => enchantment_id(name),
            Registry::DamageType => mc_bamboo_data::damage_type_id(name),
            Registry::Biome => biome_id(name),
            Registry::MobEffect => id_in(registries::mob_effect::NAMES, name),
            Registry::Potion => id_in(registries::potion::NAMES, name),
            Registry::Instrument => {
                mc_bamboo_data::keyed::id(mc_bamboo_data::keyed::INSTRUMENT, name)
            }
            Registry::Fluid => id_in(registries::fluid::NAMES, name),
        }
    }

    fn describe(self) -> &'static str {
        match self {
            Registry::Item => "item",
            Registry::Block => "block",
            Registry::EntityType => "entity type",
            Registry::Enchantment => "enchantment",
            Registry::DamageType => "damage type",
            Registry::Biome => "biome",
            Registry::MobEffect => "mob effect",
            Registry::Potion => "potion",
            Registry::Instrument => "instrument",
            Registry::Fluid => "fluid",
        }
    }
}

fn id_in(names: &[&str], name: &str) -> Option<i32> {
    names
        .iter()
        .position(|entry| *entry == name)
        .map(|index| index as i32)
}

fn item_map() -> &'static HashMap<&'static str, i32> {
    static MAP: OnceLock<HashMap<&'static str, i32>> = OnceLock::new();
    MAP.get_or_init(|| {
        items::ITEMS
            .iter()
            .enumerate()
            .map(|(index, item)| (item.name, index as i32))
            .collect()
    })
}

fn block_map() -> &'static HashMap<&'static str, i32> {
    static MAP: OnceLock<HashMap<&'static str, i32>> = OnceLock::new();
    MAP.get_or_init(|| {
        blocks::BLOCKS
            .iter()
            .enumerate()
            .map(|(index, block)| (block.name, index as i32))
            .collect()
    })
}

/// 物品名 → 物品注册表 ID。
pub fn item_id(name: &str) -> Option<i32> {
    item_map().get(name).copied()
}

/// 方块名 → 方块注册表 ID。
pub fn block_id(name: &str) -> Option<i32> {
    block_map().get(name).copied()
}

pub fn item_name(id: i32) -> Option<&'static str> {
    usize::try_from(id)
        .ok()
        .and_then(|index| items::ITEMS.get(index))
        .map(|item| item.name)
}

pub fn block_name(id: i32) -> Option<&'static str> {
    usize::try_from(id)
        .ok()
        .and_then(|index| blocks::BLOCKS.get(index))
        .map(|block| block.name)
}

/// 当前世界里一个附魔的键。
///
/// The key of an enchantment in the bound world.
pub fn enchantment_name(id: i32) -> Option<std::borrow::Cow<'static, str>> {
    mc_bamboo_data::keyed::key(mc_bamboo_data::keyed::ENCHANTMENT, id)
}

pub fn entity_type_name(id: i32) -> Option<&'static str> {
    usize::try_from(id)
        .ok()
        .and_then(|index| registries::entity_type::NAMES.get(index))
        .copied()
}

pub fn potion_name(id: i32) -> Option<&'static str> {
    usize::try_from(id)
        .ok()
        .and_then(|index| registries::potion::NAMES.get(index))
        .copied()
}

pub fn mob_effect_name(id: i32) -> Option<&'static str> {
    usize::try_from(id)
        .ok()
        .and_then(|index| registries::mob_effect::NAMES.get(index))
        .copied()
}

/// 当前世界里一种乐器的键。
///
/// The key of an instrument in the bound world.
pub fn instrument_name(id: i32) -> Option<std::borrow::Cow<'static, str>> {
    mc_bamboo_data::keyed::key(mc_bamboo_data::keyed::INSTRUMENT, id)
}

/// 绑定世界里位置谓词和命令用的群系编号。
/// Biome id for location predicates and commands in the bound world.
pub fn biome_id(name: &str) -> Option<i32> {
    mc_bamboo_data::keyed::id(mc_bamboo_data::keyed::BIOME, name)
}

pub fn entity_type_id(name: &str) -> Option<i32> {
    id_in(registries::entity_type::NAMES, name)
}

/// 当前世界里一个附魔的 ID。
///
/// The id of an enchantment in the bound world.
pub fn enchantment_id(name: &str) -> Option<i32> {
    mc_bamboo_data::keyed::id(mc_bamboo_data::keyed::ENCHANTMENT, name)
}

/// 一个标签组里某个标签的条目 ID，顺序和官方一样。按正在解析的那一代查（见
/// [`crate::LootData::scope`]），不在任何作用域里时是内置的标签。
///
/// The entry ids of one tag of a tag group, in official order. Looked up in the
/// generation being parsed for (see [`crate::LootData::scope`]); the built-in tags outside
/// any scope.
pub fn tag_ids(registry: &str, name: &str) -> Option<Vec<i32>> {
    crate::data::current(|data| data.tags().find(registry, name).map(<[i32]>::to_vec))
}

/// 解析 `HolderSet`：单个名字、`#标签`、或者它们的数组。
///
/// 返回条目的注册表 ID，标签按数据包里的顺序展开。
pub fn holder_set(value: &Value, registry: Registry, what: &str) -> Result<Vec<i32>> {
    let mut result = Vec::new();
    for raw in super::json::string_or_list(value, what)? {
        let (name, is_tag) = holder_name(raw);
        // `Identifier.parse`：没写命名空间等于 `minecraft:`（命令里的内联谓词常这么写）。
        // `Identifier.parse`: a missing namespace is `minecraft:`, as inline predicates
        // in commands often write it.
        let name = &crate::entity_parts::namespaced(name);
        if is_tag {
            let ids = tag_ids(registry.tag_group(), name).ok_or_else(|| {
                invalid(format!(
                    "unknown {} tag `{raw}` in {what}",
                    registry.describe()
                ))
            })?;
            result.extend_from_slice(&ids);
        } else {
            let id = registry.id(name).ok_or_else(|| {
                invalid(format!("unknown {} `{raw}` in {what}", registry.describe()))
            })?;
            result.push(id);
        }
    }
    Ok(result)
}

/// 可选的 `HolderSet`。
pub fn opt_holder_set(
    object: &serde_json::Map<String, Value>,
    name: &str,
    registry: Registry,
    what: &str,
) -> Result<Option<Vec<i32>>> {
    match crate::json::field(object, name) {
        Some(value) => holder_set(value, registry, what).map(Some),
        None => Ok(None),
    }
}

/// 解析单个名字，不接受标签。
pub fn single_registry_id(value: &Value, registry: Registry, what: &str) -> Result<i32> {
    let raw = string(value, what)?;
    if raw.starts_with('#') {
        return Err(invalid(format!("{what} must not be a tag")));
    }
    registry
        .id(&crate::entity_parts::namespaced(raw))
        .ok_or_else(|| invalid(format!("unknown {} `{raw}` in {what}", registry.describe())))
}

/// 附魔定义里附魔台、铁砧、战利品函数和命令要的部分，标签按一代数据展开。
///
/// The parts of an enchantment definition the enchanting table, the anvil, loot functions and
/// commands need, with tags expanded in one data generation.
#[derive(Debug)]
pub struct EnchantmentDef {
    pub name: String,
    pub weight: i32,
    /// 官方 `Enchantment.getMinLevel()` 恒为 1。
    /// Official `Enchantment.getMinLevel()` is always 1.
    pub min_level: i32,
    pub max_level: i32,
    /// `min_cost` 的 `base` 和 `per_level_above_first`。
    pub min_cost: (i32, i32),
    pub max_cost: (i32, i32),
    pub anvil_cost: i32,
    pub supported_items: Vec<i32>,
    pub primary_items: Option<Vec<i32>>,
    pub exclusive_set: Option<Vec<i32>>,
    /// 能附上这个附魔的装备槽组，官方 `EquipmentSlotGroup` 的名字，没有 `minecraft:` 前缀。
    pub slots: Vec<String>,
}

impl EnchantmentDef {
    /// `Enchantment.Cost.calculate(level)`。
    pub fn min_cost_at(&self, level: i32) -> i32 {
        self.min_cost
            .0
            .wrapping_add(self.min_cost.1.wrapping_mul(level.wrapping_sub(1)))
    }

    pub fn max_cost_at(&self, level: i32) -> i32 {
        self.max_cost
            .0
            .wrapping_add(self.max_cost.1.wrapping_mul(level.wrapping_sub(1)))
    }

    /// `Enchantment.isSupportedItem`。
    pub fn is_supported(&self, item: i32) -> bool {
        self.supported_items.contains(&item)
    }

    /// `Enchantment.isPrimaryItem`：支持这个物品，并且没写 `primary_items` 或者写在里面。
    pub fn is_primary(&self, item: i32) -> bool {
        self.is_supported(item)
            && self
                .primary_items
                .as_ref()
                .is_none_or(|items| items.contains(&item))
    }

    /// `Enchantment.areCompatible` 里判断 `other` 的部分。
    pub fn excludes(&self, other: i32) -> bool {
        self.exclusive_set
            .as_ref()
            .is_some_and(|set| set.contains(&other))
    }
}

/// 附魔定义，来自 `table`（本世界的附魔表）。`supported_items` / `primary_items` /
/// `exclusive_set` 里的标签按正在解析的那一代展开；每一代的 [`crate::LootData`] 各算一份。
/// 标签里没有的名字当成空集合（数据包可以删掉一个内置标签）。
///
/// The enchantment definitions of `table` (the world's enchantment table). Tags in
/// `supported_items` / `primary_items` / `exclusive_set` expand in the generation being parsed
/// for; every generation's [`crate::LootData`] computes its own. A tag name that is gone counts
/// as empty (a data pack may remove a built-in tag).
pub(crate) fn parse_enchantments(
    table: &mc_bamboo_data::enchantment::EnchantmentTable,
) -> Vec<EnchantmentDef> {
    use mc_bamboo_data::enchantment::HolderSet;
    let expand = |set: &HolderSet, registry: Registry| -> Vec<i32> {
        match set {
            HolderSet::Tag(tag) => tag_ids(registry.tag_group(), tag).unwrap_or_default(),
            HolderSet::Ids(ids) => ids.clone(),
        }
    };
    table
        .enchantments
        .iter()
        .map(|definition| EnchantmentDef {
            name: definition.key.clone(),
            weight: definition.weight,
            min_level: 1,
            max_level: definition.max_level,
            min_cost: (
                definition.min_cost.base,
                definition.min_cost.per_level_above_first,
            ),
            max_cost: (
                definition.max_cost.base,
                definition.max_cost.per_level_above_first,
            ),
            anvil_cost: definition.anvil_cost,
            supported_items: expand(&definition.supported_items, Registry::Item),
            primary_items: definition
                .primary_items
                .as_ref()
                .map(|set| expand(set, Registry::Item)),
            exclusive_set: match &definition.exclusive_set {
                HolderSet::Ids(ids) if ids.is_empty() => None,
                set => Some(expand(set, Registry::Enchantment)),
            },
            slots: definition
                .slots
                .iter()
                .map(|group| group.name().to_owned())
                .collect(),
        })
        .collect()
}

fn enchantment_defs() -> &'static [EnchantmentDef] {
    crate::LootData::built_in().enchantment_defs()
}

/// 按注册表 ID 取**内置标签下**的附魔定义。和标签有关的字段（`supported_items` 等）在
/// 游戏里要按世界那一代取，见 [`crate::LootData::enchantment_def`]。
///
/// An enchantment definition by registry id **under the built-in tags**. The game reads
/// the tag-dependent fields (`supported_items` and friends) from its world's generation
/// through [`crate::LootData::enchantment_def`].
pub fn enchantment_def(id: i32) -> Option<&'static EnchantmentDef> {
    usize::try_from(id)
        .ok()
        .and_then(|index| enchantment_defs().get(index))
}

/// 所有**内置标签下**的附魔定义，顺序就是注册表顺序。
///
/// Every enchantment definition **under the built-in tags**, in registry order.
pub fn enchantment_defs_all() -> &'static [EnchantmentDef] {
    enchantment_defs()
}

/// 这个附魔有没有 `minecraft:repair_with_xp` 效果（官方
/// `EnchantmentHelper.getRandomItemWith` 的候选条件）。
///
/// Whether an enchantment has the `minecraft:repair_with_xp` effect, the
/// official `EnchantmentHelper.getRandomItemWith` candidate condition.
pub fn has_repair_with_xp(enchantment: i32) -> bool {
    mc_bamboo_blocks::enchantment::item::has_effect(enchantment, |effects| &effects.repair_with_xp)
}

/// `EnchantmentHelper.modifyDurabilityToRepairFromXp`：物品上每个附魔的
/// `minecraft:repair_with_xp` 效果依次改经验点数，`MutableFloat.intValue()` 截断后不小于 0。
///
/// `EnchantmentHelper.modifyDurabilityToRepairFromXp`: every enchantment on the stack changes the
/// experience points with its `minecraft:repair_with_xp` effects in turn, truncated by
/// `MutableFloat.intValue()` and kept at least 0.
pub fn repair_from_xp(stack: &mc_bamboo_protocol::item::ItemStack, amount: i32) -> i32 {
    let value = mc_bamboo_blocks::enchantment::item::modify_item_value(
        stack,
        |effects| &effects.repair_with_xp,
        None,
        amount as f32,
    );
    (value as i32).max(0)
}

/// `EnchantmentHelper.processBlockExperience(level, tool, amount)`：`MutableFloat` 从 `amount`
/// 起，按 `ENCHANTMENTS`（含物品默认组件）里的顺序让每个附魔的 `minecraft:block_experience`
/// 效果改值，最后 `intValue()` 截断。26.3 里只有精准采集的 `set(0)`；空手和没有这类效果的
/// 附魔原样返回。
///
/// `EnchantmentHelper.processBlockExperience(level, tool, amount)`: a `MutableFloat` starting at
/// `amount` is changed by each enchantment's `minecraft:block_experience` effects in
/// `ENCHANTMENTS` order (item defaults included), then truncated by `intValue()`. In 26.3 only
/// silk touch's `set(0)` exists; an empty hand or other enchantments keep the amount.
pub fn process_block_experience(tool: &mc_bamboo_protocol::item::ItemStack, amount: i32) -> i32 {
    mc_bamboo_blocks::enchantment::item::modify_item_value(
        tool,
        |effects| &effects.block_experience,
        None,
        amount as f32,
    ) as i32
}

#[cfg(test)]
mod biome_tests {
    use super::*;

    #[test]
    fn biome_holders_match_the_bound_world() {
        use mc_bamboo_data::{
            keyed::{BIOME, KeyedData, KeyedTable},
            world_registries::{WorldRegistries, WorldTables},
        };
        let tables = WorldTables {
            keyed: vec![KeyedTable::new(
                BIOME,
                vec!["probe:aaa".into(), "minecraft:badlands".into()],
                KeyedData::Keys,
            )],
            ..Default::default()
        };
        let world = mc_bamboo_data::WorldData {
            registries: WorldRegistries::new(&tables).unwrap().map(Into::into),
            ..Default::default()
        };
        let holders = serde_json::json!(["badlands", "probe:aaa"]);
        let read = || holder_set(&holders, Registry::Biome, "location");
        assert!(read().is_err());
        {
            let _bound = world.bind();
            assert_eq!(read().unwrap(), [1, 0]);
            assert_eq!(biome_id("minecraft:badlands"), Some(1));
        }
        assert!(read().is_err());
    }
}

#[cfg(test)]
mod repair_tests {
    use super::*;

    #[test]
    fn silk_touch_zeroes_block_experience_but_fortune_does_not() {
        let silk = enchantment_id("minecraft:silk_touch").unwrap();
        let fortune = enchantment_id("minecraft:fortune").unwrap();
        assert!(mc_bamboo_blocks::enchantment::item::has_effect(
            silk,
            |effects| { &effects.block_experience }
        ));
        assert!(!mc_bamboo_blocks::enchantment::item::has_effect(
            fortune,
            |effects| &effects.block_experience
        ));
    }

    /// 精准采集把抽到的经验清零，时运和空手不改。
    ///
    /// Silk touch zeroes the sampled experience; fortune and an empty hand keep it.
    #[test]
    fn process_block_experience_follows_the_tool_enchantments() {
        use mc_bamboo_protocol::components::{ComponentPatch, ComponentValue, PatchEntry};
        use mc_bamboo_protocol::item::ItemStack;
        let enchanted = |levels: Vec<(i32, i32)>| {
            let mut patch = ComponentPatch::new();
            patch.put(
                registries::data_component_type::ENCHANTMENTS,
                PatchEntry::Set(ComponentValue::Enchantments(levels)),
            );
            let (added, removed) = patch.to_opaque();
            ItemStack {
                item: items::IRON_PICKAXE,
                count: 1,
                bundle_selected: None,
                added,
                removed,
            }
        };
        let silk = enchantment_id("minecraft:silk_touch").unwrap();
        let fortune = enchantment_id("minecraft:fortune").unwrap();
        assert_eq!(process_block_experience(&ItemStack::empty(), 5), 5);
        assert_eq!(
            process_block_experience(&ItemStack::new(items::IRON_PICKAXE, 1), 5),
            5
        );
        assert_eq!(
            process_block_experience(&enchanted(vec![(fortune, 3)]), 5),
            5
        );
        assert_eq!(process_block_experience(&enchanted(vec![(silk, 1)]), 5), 0);
        assert_eq!(
            process_block_experience(&enchanted(vec![(fortune, 3), (silk, 1)]), 7),
            0
        );
    }

    /// `mending.json`：`repair_with_xp` 是 `multiply 2`，一点经验修两点耐久。
    ///
    /// `mending.json`: `repair_with_xp` is `multiply 2`, one experience point repairs two.
    #[test]
    fn mending_doubles_the_repair() {
        use mc_bamboo_protocol::components::{ComponentPatch, ComponentValue, PatchEntry};
        use mc_bamboo_protocol::item::ItemStack;
        let id = enchantment_id("minecraft:mending").unwrap();
        assert!(has_repair_with_xp(id), "{}", enchantment_name(id).unwrap());
        assert!(!has_repair_with_xp(
            enchantment_id("minecraft:sharpness").unwrap()
        ));
        let mut patch = ComponentPatch::new();
        patch.put(
            registries::data_component_type::ENCHANTMENTS,
            PatchEntry::Set(ComponentValue::Enchantments(vec![(id, 1)])),
        );
        let (added, removed) = patch.to_opaque();
        let boots = ItemStack {
            item: items::IRON_BOOTS,
            count: 1,
            bundle_selected: None,
            added,
            removed,
        };
        assert_eq!(repair_from_xp(&boots, 3), 6);
        assert_eq!(repair_from_xp(&ItemStack::new(items::IRON_BOOTS, 1), 3), 3);
    }
}
