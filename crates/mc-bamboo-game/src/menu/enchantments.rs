//! 附魔注册表的数据，给铁砧和附魔台共用。
//!
//! 数字来自本世界的附魔表（原版世界是核心表，包改过附魔的世界是开世界时解析的那一份），
//! 标签按这份标签展开。
//!
//! Enchantment registry data shared by the anvil and the enchanting table. Numbers come from the
//! world's enchantment table (the core table in vanilla worlds, the one parsed when the world
//! opened when packs changed enchantments); tags expand against this tag set.

use mc_bamboo_data::{DerivedSlot, TagSet, enchantment::HolderSet};

const ENCHANTMENT_REGISTRY: &str = "minecraft:enchantment";
const ITEM_REGISTRY: &str = "minecraft:item";

/// 一条附魔定义在官方 JSON 里能被菜单用到的数字。
#[derive(Debug, Clone, Copy)]
pub(super) struct Definition {
    /// `anvil_cost`：铁砧合并附魔时的单价。
    pub anvil_cost: i32,
    /// `weight`：附魔台加权抽取的权重。
    pub weight: i32,
    /// `max_level`。
    pub max_level: i32,
    /// `min_cost` 的 base / per_level_above_first。
    pub min_cost: (i32, i32),
    /// `max_cost` 的 base / per_level_above_first。
    pub max_cost: (i32, i32),
}

impl Definition {
    /// 下标越界时用的全 0 定义。
    const EMPTY: Self = Self {
        anvil_cost: 0,
        weight: 0,
        max_level: 1,
        min_cost: (0, 0),
        max_cost: (0, 0),
    };

    /// `Enchantment.Cost.calculate(level)`。
    pub fn min_at(self, level: i32) -> i32 {
        let (base, per) = self.min_cost;
        base + per * (level - 1)
    }

    /// `Enchantment.Cost.calculate(level)`。
    pub fn max_at(self, level: i32) -> i32 {
        let (base, per) = self.max_cost;
        base + per * (level - 1)
    }
}

/// 一条定义里按标签展开的那几组 ID。
#[derive(Debug, Default)]
struct Sets {
    /// `exclusive_set` 标签里的附魔 ID；没有这个字段时是空表。
    exclusive: Vec<i32>,
    /// `supported_items` 里的物品 ID。
    supported: Vec<i32>,
    /// `primary_items` 里的物品 ID；没有这个字段时 `supported` 全是 primary。
    primary: Option<Vec<i32>>,
}

/// 一份标签下的全部附魔定义：数字来自本世界的附魔表，标签按这份标签展开。归这份标签所有
/// （[`TagSet::derived`]），第一次用到时算一次，标签换代后新的一代重算自己的。包改过附魔的
/// 世界有自己的一份标签，所以不会和别的世界共用这张表。
///
/// Every enchantment definition under one tag set: numbers from the world's enchantment table,
/// tags expanded against that set. The set owns it ([`TagSet::derived`]); it is built on first
/// use, and a new tag generation builds its own. A world whose packs changed enchantments has its
/// own tag set, so it never shares this table with another world.
pub(super) struct Table {
    definitions: Vec<Definition>,
    sets: Vec<Sets>,
    in_table: Vec<i32>,
}

impl Table {
    /// 注册表 ID → 定义。下标越界时给一份全 0 的定义。
    pub fn get(&self, id: i32) -> Definition {
        usize::try_from(id)
            .ok()
            .and_then(|id| self.definitions.get(id))
            .copied()
            .unwrap_or(Definition::EMPTY)
    }

    fn sets(&self, id: i32) -> Option<&Sets> {
        usize::try_from(id).ok().and_then(|id| self.sets.get(id))
    }

    /// `minecraft:in_enchanting_table` 标签里的附魔 ID，顺序照标签。
    pub fn in_table(&self) -> &[i32] {
        &self.in_table
    }

    /// `Enchantment.areCompatible`：相同 ID 或任一 `exclusive_set` 含对方时不兼容。
    pub fn compatible(&self, a: i32, b: i32) -> bool {
        let excludes = |from: i32, other: i32| {
            self.sets(from)
                .is_some_and(|sets| sets.exclusive.contains(&other))
        };
        a != b && !excludes(a, b) && !excludes(b, a)
    }

    /// `Enchantment.canEnchant`：只看 `supported_items`。
    pub fn can_enchant(&self, id: i32, item: i32) -> bool {
        self.sets(id)
            .is_some_and(|sets| sets.supported.contains(&item))
    }

    /// `Enchantment.isPrimaryItem`：没有 `primary_items` 时所有 supported 都是 primary。
    pub fn is_primary(&self, id: i32, item: i32) -> bool {
        self.sets(id).is_some_and(|sets| match &sets.primary {
            Some(primary) => primary.contains(&item),
            None => sets.supported.contains(&item),
        })
    }

    fn build(tags: &TagSet) -> Self {
        let expand = |set: &HolderSet, registry: &str| match set {
            HolderSet::Tag(tag) => tags.ids(registry, tag).to_vec(),
            HolderSet::Ids(ids) => ids.clone(),
        };
        mc_bamboo_blocks::enchantment::with_table(|table| {
            let mut definitions = Vec::with_capacity(table.enchantments.len());
            let mut sets = Vec::with_capacity(table.enchantments.len());
            for enchantment in &table.enchantments {
                definitions.push(Definition {
                    anvil_cost: enchantment.anvil_cost,
                    weight: enchantment.weight,
                    max_level: enchantment.max_level,
                    min_cost: (
                        enchantment.min_cost.base,
                        enchantment.min_cost.per_level_above_first,
                    ),
                    max_cost: (
                        enchantment.max_cost.base,
                        enchantment.max_cost.per_level_above_first,
                    ),
                });
                sets.push(Sets {
                    exclusive: expand(&enchantment.exclusive_set, ENCHANTMENT_REGISTRY),
                    supported: expand(&enchantment.supported_items, ITEM_REGISTRY),
                    primary: enchantment
                        .primary_items
                        .as_ref()
                        .map(|set| expand(set, ITEM_REGISTRY)),
                });
            }
            Self {
                definitions,
                sets,
                in_table: tags
                    .ids(ENCHANTMENT_REGISTRY, "minecraft:in_enchanting_table")
                    .to_vec(),
            }
        })
    }
}

/// 读当前线程绑定的那个世界的附魔定义表。一次要查好几条定义的调用方（附魔台选附魔）
/// 在闭包里查，只取一次表。
///
/// Read the enchantment definitions of the world bound to this thread. A caller that looks
/// up several definitions (the enchanting table's selection) does so inside the closure and
/// fetches the table once.
pub(super) fn with<R>(read: impl FnOnce(&Table) -> R) -> R {
    let tags = mc_bamboo_data::active_tags();
    read(tags.derived(DerivedSlot::EnchantmentDefinitions, Table::build))
}

/// 注册表 ID → 定义。下标越界时给一份全 0 的定义。
pub(super) fn get(id: i32) -> Definition {
    with(|table| table.get(id))
}

/// `Enchantment.areCompatible`：相同 ID 或任一 `exclusive_set` 含对方时不兼容。
pub(super) fn compatible(a: i32, b: i32) -> bool {
    with(|table| table.compatible(a, b))
}

/// `Enchantment.canEnchant`：只看 `supported_items`。
pub(super) fn can_enchant(id: i32, item: i32) -> bool {
    with(|table| table.can_enchant(id, item))
}

#[allow(dead_code)]
/// 物品默认组件里的 `enchantable.value`，不在补丁里时来自静态表。
pub(super) fn enchantability(item: i32) -> Option<i32> {
    use mc_bamboo_data::registries::data_component_type as kinds;
    use mc_bamboo_protocol::components::{ComponentValue, defaults};
    match defaults::of_item(item).get(kinds::ENCHANTABLE) {
        Some(ComponentValue::Enchantable(value)) => Some(*value),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use mc_bamboo_data::{items, registries};

    use super::*;

    #[test]
    fn sharpness_comes_from_the_generated_json() {
        let id = registries::SYNCED_REGISTRIES
            .iter()
            .find(|registry| registry.name == ENCHANTMENT_REGISTRY)
            .and_then(|registry| {
                registry
                    .entries
                    .iter()
                    .position(|e| *e == "minecraft:sharpness")
            })
            .expect("sharpness is registered") as i32;
        let sharpness = get(id);
        assert_eq!(sharpness.anvil_cost, 1);
        assert_eq!(sharpness.weight, 10);
        assert_eq!(sharpness.max_level, 5);
        assert_eq!(sharpness.min_at(3), 23);
        assert!(!compatible(id, id));
        assert!(can_enchant(id, items::DIAMOND_SWORD));
    }

    #[test]
    fn an_enchantable_item_has_its_default_value() {
        assert_eq!(enchantability(items::DIAMOND_SWORD), Some(10));
        assert_eq!(enchantability(items::BOOK), Some(1));
        assert_eq!(enchantability(items::STONE), None);
    }

    /// 附魔台和铁砧用的定义按当前线程绑定的那份标签展开：绑了改过标签的一代就跟着变，
    /// 守卫析构后回到原来那一份，两份各有各的表。
    ///
    /// The definitions the enchanting table and the anvil use expand against the tag set
    /// bound to this thread: they follow a generation whose tags changed while it is bound
    /// and return once the guard is dropped, each set with its own table.
    #[test]
    fn definitions_follow_the_bound_tags() {
        let sharpness = mc_bamboo_loot::enchantment_id("minecraft:sharpness").expect("有锋利");
        let bush = items::DEAD_BUSH;
        assert!(!can_enchant(sharpness, bush));
        let mut table = mc_bamboo_data::tag_set::built_in_table();
        let (_, tags) = table
            .iter_mut()
            .find(|(registry, _)| registry == "minecraft:item")
            .expect("有物品标签");
        tags.iter_mut()
            .find(|(name, _)| name == "minecraft:enchantable/sharp_weapon")
            .expect("内置有这个标签")
            .1
            .push(bush);
        let changed = mc_bamboo_data::WorldData {
            tags: std::sync::Arc::new(TagSet::from_table(table).expect("内置标签都在原位")),
            registries: None,
        };
        {
            let _bound = changed.bind();
            assert!(can_enchant(sharpness, bush));
            assert!(with(|table| table.can_enchant(sharpness, bush)));
        }
        assert!(!can_enchant(sharpness, bush));
    }
}
