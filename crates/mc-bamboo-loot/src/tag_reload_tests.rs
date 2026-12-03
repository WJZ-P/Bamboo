//! 标签换代（`/reload` 改了标签）以后，按标签算好的缓存跟着重算。
//!
//! Caches computed from tags follow a tag change (a `/reload` that changes tags).

use std::sync::Arc;

use mc_bamboo_data::{install_tags, reset_tags, tag_set::built_in_table, tag_set::tag_test_lock};

use crate::{LootStack, LootTable, enchantment_def, enchantment_id, item_id, overlay, trade};

/// 内置标签，外加把 `item` 放进物品标签 `tag`，装上去生效。
///
/// The built-in tags plus `item` added to item tag `tag`, put in effect.
fn install_with(tag: &str, item: i32) {
    let mut table = built_in_table();
    let (_, tags) = table
        .iter_mut()
        .find(|(registry, _)| registry == "minecraft:item")
        .expect("有物品标签");
    let (_, ids) = tags
        .iter_mut()
        .find(|(name, _)| name == tag)
        .expect("内置有这个标签");
    ids.push(item);
    install_tags(table).expect("内置标签都在原位");
}

/// 附魔定义里的 `supported_items` 按现在的标签展开。
///
/// `supported_items` of an enchantment definition expands against the tags in effect.
#[test]
fn enchantment_definitions_follow_a_tag_change() {
    let _guard = tag_test_lock();
    let sharpness = enchantment_id("minecraft:sharpness").expect("有锋利");
    let bush = item_id("minecraft:dead_bush").expect("有枯萎的灌木");
    let def = |id| enchantment_def(id).expect("有定义");
    assert!(!def(sharpness).is_supported(bush));
    install_with("minecraft:enchantable/sharp_weapon", bush);
    assert!(def(sharpness).is_supported(bush));
    reset_tags();
    assert!(!def(sharpness).is_supported(bush));
}

/// 熔炉配方的标签原料按现在的标签展开（`furnace_smelt`）。
///
/// Tag ingredients of smelting recipes expand against the tags in effect
/// (`furnace_smelt`).
#[test]
fn smelting_ingredients_follow_a_tag_change() {
    use mc_bamboo_data::tag_snapshot::TagSnapshot;
    use mc_bamboo_recipes::{RecipeFile, RecipeManager, RecipeRegistry};
    let bush = item_id("minecraft:dead_bush").expect("有枯萎的灌木");
    let charcoal = item_id("minecraft:charcoal").expect("有木炭");
    let smelt = |recipes: &RecipeManager<'_>| {
        crate::function::smelt(LootStack::new(bush, 1), true, recipes)
            .unwrap()
            .item
    };
    assert_eq!(smelt(RecipeManager::global()), bush);
    let mut tags = TagSnapshot::default();
    let key = "minecraft:logs_that_burn";
    let mut items = tags.find("minecraft:item", key).unwrap().to_vec();
    items.push(bush);
    tags.bind("minecraft:item", [(key.to_owned(), items)].into());
    let (id, json) = mc_bamboo_data::loot::SMELTING_RECIPES
        .iter()
        .find(|(name, _)| *name == "minecraft:charcoal")
        .unwrap();
    let registry = RecipeRegistry::load(
        &[RecipeFile {
            id: (*id).to_owned(),
            pack: "fixture".to_owned(),
            contents: json.as_bytes().to_vec(),
        }],
        &tags,
    )
    .unwrap();
    assert_eq!(smelt(registry.manager()), charcoal);
    assert_eq!(smelt(RecipeManager::global()), bush);
}

/// 按名字缓存的战利品表、交易在标签换代以后重新解析（解析时 `#标签` 当场展开）。
///
/// Loot tables and trades cached by name are parsed again after a tag change (parsing
/// expands `#tag` on the spot).
#[test]
fn tables_and_trades_cached_by_name_are_parsed_again_after_a_tag_change() {
    let _guard = tag_test_lock();
    let bush = item_id("minecraft:dead_bush").expect("有枯萎的灌木");
    let name = "minecraft:blocks/stone";
    let trade_name = mc_bamboo_data::villager::VILLAGER_TRADES[0].0;
    let table = LootTable::from_name(name).expect("有表");
    let first_trade = trade::trade(trade_name).expect("有交易");
    assert!(Arc::ptr_eq(&table, &LootTable::from_name(name).unwrap()));
    assert!(Arc::ptr_eq(
        &first_trade,
        &trade::trade(trade_name).unwrap()
    ));
    install_with("minecraft:logs_that_burn", bush);
    assert!(!Arc::ptr_eq(&table, &LootTable::from_name(name).unwrap()));
    assert!(!Arc::ptr_eq(
        &first_trade,
        &trade::trade(trade_name).unwrap()
    ));
    reset_tags();
}

/// 数据包的物品修饰器同样跟着标签换代重新解析。
///
/// Data pack item modifiers are parsed again after a tag change too.
#[test]
fn item_modifiers_are_parsed_again_after_a_tag_change() {
    let _guard = tag_test_lock();
    let bush = item_id("minecraft:dead_bush").expect("有枯萎的灌木");
    let mut layer = overlay::Overlay::default();
    layer.item_modifiers.insert(
        "test:tag_reload".to_owned(),
        r#"{"type": "minecraft:set_count", "count": 2}"#.to_owned(),
    );
    overlay::install(layer);
    let first = overlay::item_modifier("test:tag_reload").expect("解析得出来");
    assert!(Arc::ptr_eq(
        &first,
        &overlay::item_modifier("test:tag_reload").unwrap()
    ));
    install_with("minecraft:logs_that_burn", bush);
    assert!(!Arc::ptr_eq(
        &first,
        &overlay::item_modifier("test:tag_reload").unwrap()
    ));
    reset_tags();
    overlay::install(overlay::Overlay::default());
}
