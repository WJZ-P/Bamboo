//! 一个人身上和末影箱里的东西，说成给人看的样子。
//!
//! 世界线程只把物品抄一份（[`Carried`]），名字、附魔、耐久都在外面查。同一个编号在换过数据包的
//! 世界里可能是另一种附魔，所以抄的时候连那个世界的编号表一起带走。
//!
//! What a player carries and keeps in the ender chest, described for people.
//!
//! The world thread only copies the items ([`Carried`]); names, enchantments and durability are
//! looked up outside. With data packs the same number may be another enchantment, so the copy takes
//! that world's tables along.

use mc_bamboo_data::{
    items::ITEMS,
    keyed::{self, ENCHANTMENT},
    registries::data_component_type as kinds,
    world_data::WorldData,
};
use mc_bamboo_protocol::{
    components::{ComponentValue, defaults},
    item::ItemStack,
    text::append_until,
};
use mc_bamboo_storage::player_data::PlayerData;
use serde::Serialize;

use crate::item_names::{custom_name, hover_name};

/// 名字最多展开到这么长：书名和铁砧远用不到，命令能造出展开很多层的。
/// Names are expanded no further than this. Books and anvils stay far below it, but commands can
/// make names that unfold many times over.
const MAX_NAME: usize = 1024;

/// 从世界线程抄回来的。 / What the world thread copied.
pub struct Carried {
    /// 这个世界的编号表，读存档也要用它。 / This world's tables, also needed to read a save.
    pub world: WorldData,
    /// 不在线时是空的。 / `None` when not online.
    pub player: Option<Box<PlayerData>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Item {
    pub id: &'static str,
    pub count: i32,
    pub name: String,
    pub renamed: bool,
    pub enchantments: Vec<Enchantment>,
    pub durability: Option<Durability>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Enchantment {
    pub id: String,
    pub level: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Durability {
    pub left: i32,
    pub max: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Slot {
    pub slot: i32,
    #[serde(flatten)]
    pub item: Item,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Worn {
    pub head: Option<Item>,
    pub chest: Option<Item>,
    pub legs: Option<Item>,
    pub feet: Option<Item>,
    pub offhand: Option<Item>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Belongings {
    /// 快捷栏第几格，0–8。 / The selected hotbar slot, 0 to 8.
    pub selected: i32,
    pub equipment: Worn,
    /// 0–8 快捷栏，9–35 背包。空格子不列。 / Hotbar 0–8, then 9–35. Empty slots are left out.
    pub items: Vec<Slot>,
    pub ender_chest: Vec<Slot>,
    /// 读不出来、没列上的有几件。 / How many could not be read and are missing.
    pub unreadable: usize,
}

impl Belongings {
    /// 当前线程要绑着 `player` 那个世界的编号表。 / The thread must be bound to `player`'s world.
    pub fn of(player: &PlayerData) -> Self {
        let mut unreadable = player.problems.len();
        let mut item = |stack: &ItemStack| {
            if stack.is_empty() {
                return None;
            }
            let item = describe(stack);
            unreadable += usize::from(item.is_none());
            item
        };
        let worn = &player.equipment;
        let equipment = Worn {
            head: item(&worn.head),
            chest: item(&worn.chest),
            legs: item(&worn.legs),
            feet: item(&worn.feet),
            offhand: item(&worn.offhand),
        };
        let [items, ender_chest] = [&player.inventory, &player.ender_items].map(|slots| {
            let mut slots: Vec<_> = slots
                .iter()
                .filter_map(|slot| {
                    Some(Slot {
                        slot: slot.slot,
                        item: item(&slot.stack)?,
                    })
                })
                .collect();
            slots.sort_unstable_by_key(|slot| slot.slot);
            slots
        });
        Self {
            selected: player.selected_item_slot.clamp(0, 8),
            equipment,
            items,
            ender_chest,
            unreadable,
        }
    }
}

fn describe(stack: &ItemStack) -> Option<Item> {
    let id = ITEMS.get(usize::try_from(stack.item).ok()?)?.name;
    let patch = stack.patch();
    let resolve = |kind| defaults::resolve(stack.item, &patch, kind);
    let mut name = String::new();
    append_until::<MAX_NAME>(&hover_name(stack).into_tag(), &mut name);
    let levels = |kind| match resolve(kind) {
        Some(ComponentValue::Enchantments(levels) | ComponentValue::StoredEnchantments(levels)) => {
            &levels[..]
        }
        _ => &[],
    };
    let enchantments = [kinds::ENCHANTMENTS, kinds::STORED_ENCHANTMENTS]
        .into_iter()
        .flat_map(levels)
        .filter_map(|&(id, level)| {
            Some(Enchantment {
                id: keyed::key(ENCHANTMENT, id)?.into_owned(),
                level,
            })
        })
        .collect();
    let durability = match (resolve(kinds::MAX_DAMAGE), resolve(kinds::UNBREAKABLE)) {
        (Some(&ComponentValue::MaxDamage(max)), None) => {
            let damage = match resolve(kinds::DAMAGE) {
                Some(&ComponentValue::Damage(damage)) => damage.clamp(0, max.max(0)),
                _ => 0,
            };
            Some(Durability {
                left: max - damage,
                max,
            })
        }
        _ => None,
    };
    Some(Item {
        id,
        count: stack.count,
        name,
        renamed: custom_name(stack).is_some(),
        enchantments,
        durability,
    })
}

#[cfg(test)]
mod tests {
    use mc_bamboo_data::items;
    use mc_bamboo_protocol::{components::archive::slots::SlottedItem, text::Component};

    use super::*;

    fn with(item: i32, values: Vec<(i32, ComponentValue)>) -> ItemStack {
        let mut stack = ItemStack::new(item, 1);
        for (kind, value) in values {
            let mut bytes = Vec::new();
            value.write(&mut bytes);
            stack.added.push((kind, bytes));
        }
        stack
    }

    fn sharpness() -> i32 {
        (0..)
            .find(|&id| keyed::key(ENCHANTMENT, id).unwrap() == "minecraft:sharpness")
            .unwrap()
    }

    #[test]
    fn items_are_told_by_name_enchantments_and_wear() {
        let sword = with(
            items::DIAMOND_SWORD,
            vec![
                (kinds::DAMAGE, ComponentValue::Damage(61)),
                (
                    kinds::CUSTOM_NAME,
                    ComponentValue::CustomName(Component::text("竹刀")),
                ),
                (
                    kinds::ENCHANTMENTS,
                    ComponentValue::Enchantments(vec![(sharpness(), 5)]),
                ),
            ],
        );
        let found = describe(&sword).unwrap();
        assert_eq!(
            (found.id, &*found.name),
            ("minecraft:diamond_sword", "竹刀")
        );
        assert!(found.renamed);
        let sharp = Enchantment {
            id: "minecraft:sharpness".into(),
            level: 5,
        };
        assert_eq!(found.enchantments, std::slice::from_ref(&sharp));
        assert_eq!(
            found.durability,
            Some(Durability {
                left: 1500,
                max: 1561
            })
        );

        let book = with(
            items::ENCHANTED_BOOK,
            vec![(
                kinds::STORED_ENCHANTMENTS,
                ComponentValue::StoredEnchantments(vec![(sharpness(), 5)]),
            )],
        );
        let found = describe(&book).unwrap();
        assert_eq!((&*found.name, found.renamed), ("Enchanted Book", false));
        assert_eq!((found.enchantments, found.durability), (vec![sharp], None));

        let lasting = with(
            items::DIAMOND_SWORD,
            vec![(kinds::UNBREAKABLE, ComponentValue::Unbreakable)],
        );
        assert_eq!(describe(&lasting).unwrap().durability, None);
    }

    #[test]
    fn a_bad_item_is_counted_and_the_rest_is_shown_in_order() {
        let slot = |slot, item| SlottedItem {
            slot,
            stack: ItemStack::new(item, 2),
        };
        let mut player = PlayerData {
            selected_item_slot: 77,
            inventory: vec![
                slot(9, items::STONE),
                slot(3, i32::MAX),
                slot(0, items::DIRT),
            ],
            ender_items: vec![slot(26, items::STONE)],
            ..PlayerData::default()
        };
        player.equipment.offhand = ItemStack::new(items::SHIELD, 1);
        let found = Belongings::of(&player);
        let at = |slots: &[Slot]| slots.iter().map(|slot| slot.slot).collect::<Vec<_>>();
        assert_eq!(
            (at(&found.items), at(&found.ender_chest)),
            (vec![0, 9], vec![26])
        );
        assert_eq!((found.unreadable, found.selected), (1, 8));
        assert_eq!(found.equipment.offhand.unwrap().name, "Shield");
        assert_eq!(found.equipment.head, None);
        assert_eq!(
            serde_json::to_value(&found.items[1]).unwrap(),
            serde_json::json!({
                "slot": 9, "id": "minecraft:stone", "count": 2, "name": "Stone",
                "renamed": false, "enchantments": [], "durability": null
            })
        );
    }
}
