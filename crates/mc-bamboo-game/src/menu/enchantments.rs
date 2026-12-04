//! 附魔注册表的数据，给铁砧和附魔台共用。
//!
//! 数字全部来自生成的数据包 JSON 和生成的注册表、标签，不在这里写死版本相关的表。
//! JSON 只挑需要的几个整数字段和标签名，和 `grindstone.rs` 的做法一样。

use mc_bamboo_data::{DerivedSlot, TagSet, loot, registries::SYNCED_REGISTRIES};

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

/// 一份标签下的全部附魔定义：数字来自生成的 JSON，标签按这份标签展开。归这份标签所有
/// （[`TagSet::derived`]），第一次用到时算一次，标签换代后新的一代重算自己的。
///
/// Every enchantment definition under one tag set: numbers from the generated JSON, tags
/// expanded against that set. The set owns it ([`TagSet::derived`]); it is built on first
/// use, and a new tag generation builds its own.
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
        let names = SYNCED_REGISTRIES
            .iter()
            .find(|registry| registry.name == ENCHANTMENT_REGISTRY)
            .map(|registry| registry.entries)
            .unwrap_or(&[]);
        let tag_of = |registry: &str, json: &str, key: &str| {
            field_string(json, key)
                .map(|name| tags.ids(registry, name.trim_start_matches('#')).to_vec())
        };
        let mut definitions = vec![Definition::EMPTY; names.len()];
        let mut sets: Vec<Sets> = names.iter().map(|_| Sets::default()).collect();
        for (name, json) in loot::ENCHANTMENTS {
            let Some(id) = names.iter().position(|entry| entry == name) else {
                continue;
            };
            definitions[id] = Definition {
                anvil_cost: field_int(json, "\"anvil_cost\""),
                weight: field_int(json, "\"weight\""),
                max_level: field_int(json, "\"max_level\""),
                min_cost: cost(json, "\"min_cost\""),
                max_cost: cost(json, "\"max_cost\""),
            };
            sets[id] = Sets {
                exclusive: tag_of(ENCHANTMENT_REGISTRY, json, "\"exclusive_set\"")
                    .unwrap_or_default(),
                supported: tag_of(ITEM_REGISTRY, json, "\"supported_items\"").unwrap_or_default(),
                primary: tag_of(ITEM_REGISTRY, json, "\"primary_items\""),
            };
        }
        Self {
            definitions,
            sets,
            in_table: tags
                .ids(ENCHANTMENT_REGISTRY, "minecraft:in_enchanting_table")
                .to_vec(),
        }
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

/// 从 JSON 里读一个整数字段；字段不存在时是 0。
fn field_int(json: &str, key: &str) -> i32 {
    let Some(at) = json.find(key) else {
        return 0;
    };
    number_after(&json[at + key.len()..])
}

/// 读 JSON 里的一个字符串字段；字段不存在时是 `None`。
fn field_string<'a>(json: &'a str, key: &str) -> Option<&'a str> {
    let at = json.find(key)?;
    let rest = &json[at + key.len()..];
    let start = rest.find(": \"")? + 3;
    let value = &rest[start..];
    let end = value.find('"')?;
    Some(&value[..end])
}

/// 从 `{"base":..,"per_level_above_first":..}` 里读两个整数。
fn cost(json: &str, key: &str) -> (i32, i32) {
    let Some(at) = json.find(key) else {
        return (0, 0);
    };
    let rest = &json[at + key.len()..];
    let rest = rest.strip_prefix("\\\"").unwrap_or(rest);
    let close = rest.find('}').unwrap_or(rest.len());
    let body = &rest[..close];
    (
        field_int(body, "\"base\""),
        field_int(body, "\"per_level_above_first\""),
    )
}

fn number_after(text: &str) -> i32 {
    let number: String = text
        .chars()
        .skip_while(|c| !c.is_ascii_digit() && *c != '-')
        .take_while(|c| c.is_ascii_digit() || *c == '-')
        .collect();
    number.parse().unwrap_or(0)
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
