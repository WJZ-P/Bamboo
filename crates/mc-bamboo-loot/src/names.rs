//! 注册表名字和数字 ID 之间的换算。
//!
//! 战利品表的数据包里到处是 `"minecraft:stone"` 这样的名字，官方的 ID 就是注册表
//! 里的位置。名字写错时必须报错，不能悄悄变成 0，所以这里所有查找都返回 `Option`
//! 或 `Result`。

use std::collections::HashMap;
use std::sync::OnceLock;

use mc_bamboo_data::{blocks, items, loot, registries};
use serde_json::Value;

use crate::Result;
use crate::json::{field, holder_name, invalid, object, opt_i32, required, string};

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
            Registry::DamageType => synced_id("minecraft:damage_type", name),
            Registry::Biome => id_in(registries::biome::NAMES, name),
            Registry::MobEffect => id_in(registries::mob_effect::NAMES, name),
            Registry::Potion => id_in(registries::potion::NAMES, name),
            Registry::Instrument => synced_id("minecraft:instrument", name),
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

fn synced_id(registry: &str, name: &str) -> Option<i32> {
    let synced = registries::SYNCED_REGISTRIES
        .iter()
        .find(|entry| entry.name == registry)?;
    id_in(synced.entries, name)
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

pub fn enchantment_name(id: i32) -> Option<&'static str> {
    usize::try_from(id)
        .ok()
        .and_then(|index| loot::ENCHANTMENTS.get(index))
        .map(|entry| entry.0)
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

pub fn instrument_name(id: i32) -> Option<&'static str> {
    registries::SYNCED_REGISTRIES
        .iter()
        .find(|entry| entry.name == "minecraft:instrument")
        .and_then(|entry| {
            usize::try_from(id)
                .ok()
                .and_then(|index| entry.entries.get(index).copied())
        })
}

pub fn biome_id(name: &str) -> Option<i32> {
    id_in(registries::biome::NAMES, name)
}

pub fn entity_type_id(name: &str) -> Option<i32> {
    id_in(registries::entity_type::NAMES, name)
}

pub fn enchantment_id(name: &str) -> Option<i32> {
    enchantment_map().get(name).copied()
}

fn enchantment_map() -> &'static HashMap<&'static str, i32> {
    static MAP: OnceLock<HashMap<&'static str, i32>> = OnceLock::new();
    MAP.get_or_init(|| {
        loot::ENCHANTMENTS
            .iter()
            .enumerate()
            .map(|(index, entry)| (entry.0, index as i32))
            .collect()
    })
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

/// 附魔定义里用到的部分，从生成器导出的官方 JSON 里读出来。
#[derive(Debug)]
pub struct EnchantmentDef {
    pub name: &'static str,
    pub weight: i32,
    pub min_level: i32,
    pub max_level: i32,
    /// `min_cost` 的 `base` 和 `per_level_above_first`。
    pub min_cost: (i32, i32),
    pub max_cost: (i32, i32),
    pub supported_items: Vec<i32>,
    pub primary_items: Option<Vec<i32>>,
    pub exclusive_set: Option<Vec<i32>>,
    /// 能附上这个附魔的装备槽组，官方 `EquipmentSlotGroup` 的名字，没有 `minecraft:` 前缀。
    pub slots: Vec<String>,
}

impl EnchantmentDef {
    /// `Enchantment.Cost.calculate(level)`。
    pub fn min_cost_at(&self, level: i32) -> i32 {
        self.min_cost.0 + self.min_cost.1 * (level - 1)
    }

    pub fn max_cost_at(&self, level: i32) -> i32 {
        self.max_cost.0 + self.max_cost.1 * (level - 1)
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

/// 附魔定义。`supported_items` / `primary_items` / `exclusive_set` 里的标签按正在解析的
/// 那一代展开；每一代的 [`crate::LootData`] 各算一份。标签里没有的名字当成空集合（数据包
/// 可以删掉一个内置标签）。
///
/// The enchantment definitions. Tags in `supported_items` / `primary_items` /
/// `exclusive_set` expand in the generation being parsed for; every generation's
/// [`crate::LootData`] computes its own. A tag name that is gone counts as empty (a data
/// pack may remove a built-in tag).
pub(crate) fn parse_enchantments() -> Vec<EnchantmentDef> {
    loot::ENCHANTMENTS
        .iter()
        .map(|(name, raw)| parse_enchantment(name, raw).expect("生成器导出的附魔数据必须能解析"))
        .collect()
}

fn enchantment_defs() -> &'static [EnchantmentDef] {
    crate::LootData::built_in().enchantment_defs()
}

fn parse_enchantment(name: &'static str, raw: &str) -> Result<EnchantmentDef> {
    let value: Value =
        serde_json::from_str(raw).map_err(|error| invalid(format!("{name}: {error}")))?;
    let map = object(&value, name)?;
    let cost = |field: &str| -> Result<(i32, i32)> {
        let value = required(map, field, name)?;
        let cost = object(value, field)?;
        Ok((
            opt_i32(cost, "base", field, 0)?,
            opt_i32(cost, "per_level_above_first", field, 0)?,
        ))
    };
    Ok(EnchantmentDef {
        name,
        weight: opt_i32(map, "weight", name, 1)?,
        // 官方的 `min_level` 缺省是 1，数据包里一般省略。
        min_level: opt_i32(map, "min_level", name, 1)?,
        max_level: opt_i32(map, "max_level", name, 1)?,
        min_cost: cost("min_cost")?,
        max_cost: cost("max_cost")?,
        supported_items: lenient_holder_set(
            required(map, "supported_items", name)?,
            Registry::Item,
        )?,
        primary_items: field(map, "primary_items")
            .map(|value| lenient_holder_set(value, Registry::Item))
            .transpose()?,
        exclusive_set: field(map, "exclusive_set")
            .map(|value| lenient_holder_set(value, Registry::Enchantment))
            .transpose()?,
        slots: super::json::string_list(required(map, "slots", name)?, "slots")?,
    })
}

/// 内置定义里的 `HolderSet`：标签在这一代被删掉时是空集合，别的照 [`holder_set`]。
///
/// A `HolderSet` of a built-in definition: a tag this generation removed is the empty
/// set; everything else is [`holder_set`].
fn lenient_holder_set(value: &Value, registry: Registry) -> Result<Vec<i32>> {
    let mut result = Vec::new();
    for raw in super::json::string_or_list(value, "holder set")? {
        let (name, is_tag) = holder_name(raw);
        let name = &crate::entity_parts::namespaced(name);
        if is_tag {
            result.extend(tag_ids(registry.tag_group(), name).unwrap_or_default());
        } else {
            result.push(
                registry
                    .id(name)
                    .ok_or_else(|| invalid(format!("unknown {} `{raw}`", registry.describe())))?,
            );
        }
    }
    Ok(result)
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
    static PRESENT: OnceLock<Vec<bool>> = OnceLock::new();
    let flags = PRESENT.get_or_init(|| {
        loot::ENCHANTMENTS
            .iter()
            .map(|(_, raw)| {
                let Ok(value) = serde_json::from_str::<Value>(raw) else {
                    return false;
                };
                value
                    .get("effects")
                    .and_then(|effects| effects.get("minecraft:repair_with_xp"))
                    .and_then(Value::as_array)
                    .is_some_and(|effects| !effects.is_empty())
            })
            .collect()
    });
    usize::try_from(enchantment)
        .ok()
        .and_then(|index| flags.get(index))
        .copied()
        .unwrap_or(false)
}

/// `Enchantment.modifyDurabilityToRepairFromXp`：把附魔的
/// `minecraft:repair_with_xp` 效果按等级乘到经验球的值上。数据包里目前只有
/// `minecraft:mending` 的一条 `minecraft:multiply`，因子 2.0；没有这个效果时返回 1。
///
/// `Enchantment.modifyDurabilityToRepairFromXp`: the product of the
/// enchantment's `minecraft:repair_with_xp` `multiply` effects, applied once
/// per level. Only `minecraft:mending` has one (factor 2.0); other
/// enchantments return 1.
pub fn repair_with_xp_factor(enchantment: i32, level: i32) -> f32 {
    static FACTORS: OnceLock<Vec<f32>> = OnceLock::new();
    let factors = FACTORS.get_or_init(|| {
        loot::ENCHANTMENTS
            .iter()
            .map(|(_, raw)| {
                let mut product = 1.0_f32;
                let Ok(value) = serde_json::from_str::<Value>(raw) else {
                    return product;
                };
                let Some(effects) = value
                    .get("effects")
                    .and_then(|v| v.get("minecraft:repair_with_xp"))
                    .and_then(Value::as_array)
                else {
                    return product;
                };
                for entry in effects {
                    if entry
                        .get("effect")
                        .and_then(|v| v.get("type"))
                        .and_then(Value::as_str)
                        != Some("minecraft:multiply")
                    {
                        continue;
                    }
                    if let Some(factor) = entry
                        .get("effect")
                        .and_then(|v| v.get("factor"))
                        .and_then(Value::as_f64)
                    {
                        product *= factor as f32;
                    }
                }
                product
            })
            .collect()
    });
    let base = usize::try_from(enchantment)
        .ok()
        .and_then(|index| factors.get(index))
        .copied()
        .unwrap_or(1.0);
    // 每个等级各跑一次 `runIterationOnItem`，`multiply` 逐次累乘。
    // `runIterationOnItem` runs once per level, multiplying each time.
    let mut result = 1.0_f32;
    for _ in 0..level.max(0) {
        result *= base;
    }
    result
}

/// `Enchantment.effects["minecraft:block_experience"]` 里的 `minecraft:set` 值。
/// 26.3 的数据包里只有精准采集写了 `0.0`（挖矿不掉经验）；时运没有这一项，
/// `EnchantmentHelper.processBlockExperience` 保持原值。
///
/// The `minecraft:set` value in `Enchantment.effects["minecraft:block_experience"]`.
/// In 26.3 only silk touch sets `0.0`; fortune has none and
/// `EnchantmentHelper.processBlockExperience` keeps the sampled amount.
pub fn block_experience_set(enchantment: i32) -> Option<f32> {
    static VALUES: OnceLock<Vec<Option<f32>>> = OnceLock::new();
    let values = VALUES.get_or_init(|| {
        loot::ENCHANTMENTS
            .iter()
            .map(|(_, raw)| {
                let Ok(value) = serde_json::from_str::<Value>(raw) else {
                    return None;
                };
                let effects = value
                    .get("effects")?
                    .get("minecraft:block_experience")?
                    .as_array()?;
                for entry in effects {
                    if entry
                        .get("effect")
                        .and_then(|effect| effect.get("type"))
                        .and_then(Value::as_str)
                        != Some("minecraft:set")
                    {
                        continue;
                    }
                    if let Some(set) = entry
                        .get("effect")
                        .and_then(|effect| effect.get("value"))
                        .and_then(Value::as_f64)
                    {
                        return Some(set as f32);
                    }
                }
                None
            })
            .collect()
    });
    usize::try_from(enchantment)
        .ok()
        .and_then(|index| values.get(index))
        .copied()
        .flatten()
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
    use mc_bamboo_protocol::components::{ComponentValue, defaults};
    if tool.is_empty() {
        return amount;
    }
    let patch = tool.patch();
    let Some(ComponentValue::Enchantments(levels)) = defaults::resolve(
        tool.item,
        &patch,
        registries::data_component_type::ENCHANTMENTS,
    ) else {
        return amount;
    };
    let mut value = amount as f32;
    for &(id, level) in levels.iter() {
        if level > 0
            && let Some(set) = block_experience_set(id)
        {
            value = set;
        }
    }
    value as i32
}

#[cfg(test)]
mod repair_tests {
    use super::*;

    #[test]
    fn silk_touch_zeroes_block_experience_but_fortune_does_not() {
        let silk = enchantment_id("minecraft:silk_touch").unwrap();
        let fortune = enchantment_id("minecraft:fortune").unwrap();
        assert_eq!(block_experience_set(silk), Some(0.0));
        assert_eq!(block_experience_set(fortune), None);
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

    #[test]
    fn mending_has_repair_with_xp() {
        let id = enchantment_id("minecraft:mending").unwrap();
        assert!(has_repair_with_xp(id), "{}", enchantment_name(id).unwrap());
        assert_eq!(repair_with_xp_factor(id, 1), 2.0);
    }
}
