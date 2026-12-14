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

    /// 包新增的附魔进了本世界的附魔表和标签：附魔台候选（`#in_enchanting_table`）、能附在哪些
    /// 物品上、和谁互斥、战利品的附魔定义、交易用的 `#tradeable` 都看得到它；包覆盖的原版附魔
    /// （锋利）按包里的数字。
    ///
    /// A pack's new enchantment is in the world's enchantment table and tags: the enchanting
    /// table candidates (`#in_enchanting_table`), the items it applies to, what it excludes, the
    /// loot enchantment definitions and the `#tradeable` tag all see it; the vanilla enchantment
    /// the pack overrides (sharpness) uses the pack's numbers.
    #[test]
    fn a_pack_enchantment_reaches_the_table_loot_and_trades() {
        let root = std::env::temp_dir().join(format!(
            "bamboo-menu-pack-enchantment-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let write = |relative: &str, text: &str| {
            let path = root.join(relative);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write(
            "frost/pack.mcmeta",
            r#"{"pack": {"description": "x", "min_format": 121, "max_format": 121}}"#,
        );
        write(
            "frost/data/probe/enchantment/frostbite.json",
            r##"{"description":"Frostbite","supported_items":"#minecraft:enchantable/weapon","primary_items":"#minecraft:enchantable/sharp_weapon","exclusive_set":"#minecraft:exclusive_set/damage","weight":7,"max_level":3,"min_cost":{"base":5,"per_level_above_first":8},"max_cost":{"base":25,"per_level_above_first":8},"anvil_cost":4,"slots":["mainhand"],"effects":{"minecraft:post_attack":[{"enchanted":"attacker","affected":"victim","effect":{"type":"minecraft:apply_mob_effect","to_apply":"minecraft:slowness","min_duration":2,"max_duration":{"type":"minecraft:linear","base":2,"per_level_above_first":1},"min_amplifier":1,"max_amplifier":1}}]}}"##,
        );
        write(
            "frost/data/minecraft/enchantment/sharpness.json",
            r##"{"description":"Keen","supported_items":"#minecraft:enchantable/sharp_weapon","weight":3,"max_level":2,"min_cost":{"base":1,"per_level_above_first":11},"max_cost":{"base":21,"per_level_above_first":11},"anvil_cost":2,"slots":["mainhand"],"exclusive_set":"#minecraft:exclusive_set/damage"}"##,
        );
        for tag in ["in_enchanting_table", "tradeable", "exclusive_set/damage"] {
            write(
                &format!("frost/data/minecraft/tags/enchantment/{tag}.json"),
                r#"{"values":["probe:frostbite"]}"#,
            );
        }
        let config = mc_bamboo_datapack::PackConfig {
            enabled: vec!["vanilla".to_owned(), "file/frost".to_owned()],
            disabled: Vec::new(),
        };
        let packs = crate::datapack::PackState::open(Some(root.clone()), &config, 2).unwrap();
        let _bound = packs.data.bind();

        // 官方按 `Identifier` 排序注册（先比路径）：`frostbite` 排在 `frost_walker` 之后、
        // `impaling` 之前，后面的原版附魔都往后挪一位。
        // Official registration sorts by `Identifier` (path first): `frostbite` lands after
        // `frost_walker` and before `impaling`, shifting the later vanilla enchantments by one.
        let frostbite = mc_bamboo_loot::enchantment_id("probe:frostbite").expect("registered");
        assert_eq!(frostbite, 15);
        assert_eq!(
            mc_bamboo_loot::enchantment_id("minecraft:impaling"),
            Some(16)
        );
        let sharpness = mc_bamboo_loot::enchantment_id("minecraft:sharpness").expect("有锋利");
        assert_eq!(
            mc_bamboo_loot::enchantment_name(frostbite).as_deref(),
            Some("probe:frostbite")
        );

        // 附魔台和铁砧的定义表。 / The enchanting table and anvil definitions.
        let definition = get(frostbite);
        assert_eq!(definition.weight, 7);
        assert_eq!(definition.max_level, 3);
        assert_eq!(definition.anvil_cost, 4);
        assert_eq!(definition.min_at(2), 13);
        assert_eq!(definition.max_at(3), 41);
        assert!(with(|table| table.in_table().contains(&frostbite)));
        assert!(can_enchant(frostbite, items::DIAMOND_AXE));
        assert!(with(
            |table| table.is_primary(frostbite, items::DIAMOND_SWORD)
        ));
        assert!(!can_enchant(frostbite, items::BOW));
        assert!(!compatible(frostbite, sharpness));
        let keen = get(sharpness);
        assert_eq!((keen.weight, keen.max_level, keen.anvil_cost), (3, 2, 2));

        // 战利品附魔（附魔书、宝箱）的定义。 / Loot enchantment definitions (books, chests).
        let loot = &packs.data.loot;
        let def = loot
            .enchantment_def(frostbite)
            .expect("loot sees the enchantment");
        assert_eq!(def.name, "probe:frostbite");
        assert_eq!((def.weight, def.max_level), (7, 3));
        assert!(def.is_supported(items::DIAMOND_SWORD));
        assert_eq!(loot.enchantment_defs().len(), 44);

        // 交易的 `#tradeable` 与随机附魔的服务端效果。 / `#tradeable` for trades and the
        // server-side effects of the definition.
        assert!(mc_bamboo_data::in_tag(
            ENCHANTMENT_REGISTRY,
            "minecraft:tradeable",
            frostbite
        ));
        mc_bamboo_blocks::enchantment::with_enchantment(frostbite, |enchantment| {
            assert_eq!(enchantment.effects.post_attack.len(), 1);
        })
        .expect("the server parsed the definition");
        drop(_bound);
        let _ = std::fs::remove_dir_all(&root);
    }
}
