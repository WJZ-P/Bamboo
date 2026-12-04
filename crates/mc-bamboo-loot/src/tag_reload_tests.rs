//! 每一代数据各有一份战利品族（[`LootData`]）：标签、数据包的层和解析缓存都归那一代，
//! 两代同时存在时互不相干。
//!
//! Every data generation owns its loot family ([`LootData`]): tags, data pack layers and
//! the parse cache belong to that generation, and two generations alive at once do not
//! see each other.

use std::sync::Arc;

use mc_bamboo_data::tag_snapshot::TagSnapshot;

use crate::{
    LootData, LootStack, LootTable,
    data::{Kind, Layers},
    enchantment_id, item_id,
};

/// 内置标签，外加把 `item` 放进物品标签 `tag`。
///
/// The built-in tags plus `item` added to item tag `tag`.
fn tags_with(tag: &str, item: i32) -> Arc<TagSnapshot> {
    let mut tags = TagSnapshot::default();
    let mut items = tags
        .find("minecraft:item", tag)
        .expect("内置有这个标签")
        .to_vec();
    items.push(item);
    tags.bind("minecraft:item", [(tag.to_owned(), items)].into());
    Arc::new(tags)
}

/// 附魔定义里的 `supported_items` 按各自那一代的标签展开，两代并存时各看各的。
///
/// `supported_items` of an enchantment definition expands in each generation's own tags;
/// two generations alive at once each see their own.
#[test]
fn enchantment_definitions_belong_to_their_generation() {
    let sharpness = enchantment_id("minecraft:sharpness").expect("有锋利");
    let bush = item_id("minecraft:dead_bush").expect("有枯萎的灌木");
    let changed = LootData::new(
        tags_with("minecraft:enchantable/sharp_weapon", bush),
        Layers::default(),
    );
    let supports = |data: &LootData| {
        data.enchantment_def(sharpness)
            .expect("有定义")
            .is_supported(bush)
    };
    assert!(!supports(LootData::built_in()));
    assert!(supports(&changed));
    assert!(!supports(LootData::built_in()));
    assert!(
        !crate::enchantment_def(sharpness)
            .unwrap()
            .is_supported(bush)
    );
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

/// 按名字缓存的战利品表、交易归各自那一代：同一代里是同一个 `Arc`，换一代重新解析
/// （解析时 `#标签` 当场展开）。
///
/// Loot tables and trades cached by name belong to their generation: one `Arc` within a
/// generation, parsed again in another (parsing expands `#tag` on the spot).
#[test]
fn tables_and_trades_are_cached_per_generation() {
    let bush = item_id("minecraft:dead_bush").expect("有枯萎的灌木");
    let name = "minecraft:blocks/stone";
    let trade_name = mc_bamboo_data::villager::VILLAGER_TRADES[0].0;
    let built_in = LootData::built_in();
    let table = built_in.table(name).expect("有表");
    let first_trade = built_in.trade(trade_name).expect("有交易");
    assert!(Arc::ptr_eq(&table, &LootTable::from_name(name).unwrap()));
    assert!(Arc::ptr_eq(
        &first_trade,
        &built_in.trade(trade_name).unwrap()
    ));
    let changed = LootData::new(
        tags_with("minecraft:logs_that_burn", bush),
        Layers::default(),
    );
    let other = changed.table(name).expect("有表");
    assert!(!Arc::ptr_eq(&table, &other));
    assert!(Arc::ptr_eq(&other, &changed.table(name).unwrap()));
    assert!(!Arc::ptr_eq(
        &first_trade,
        &changed.trade(trade_name).unwrap()
    ));
    assert!(Arc::ptr_eq(&table, &built_in.table(name).unwrap()));
}

/// 一张用 `#标签` 的表在两代里展开成各自的成员。
///
/// A table using a `#tag` expands to each generation's own members.
#[test]
fn tag_entries_expand_in_the_generation_being_parsed() {
    let bush = item_id("minecraft:dead_bush").expect("有枯萎的灌木");
    let mut layers = Layers::default();
    layers.layer_mut(Kind::Table).insert(
        "test:logs".to_owned(),
        r##"{"pools":[{"rolls":1,"entries":[{"type":"minecraft:tag","name":"minecraft:logs_that_burn","items":"#minecraft:logs_that_burn"}]}]}"##,
    );
    let plain = LootData::new(Arc::default(), layers.clone());
    let changed = LootData::new(tags_with("minecraft:logs_that_burn", bush), layers);
    let has_bush = |data: &LootData| format!("{:?}", data.table("test:logs").unwrap());
    assert_ne!(has_bush(&plain), has_bush(&changed));
    assert!(LootData::built_in().table("test:logs").is_err());
}

/// 数据包的层：覆盖内置条目、新增条目、过滤掉内置条目，名字表跟着变。
///
/// The data pack layers: overriding a built-in element, adding one and hiding a built-in
/// one, with the name list following.
#[test]
fn layers_override_add_and_hide_elements() {
    let mut layers = Layers::default();
    layers
        .layer_mut(Kind::Table)
        .insert("minecraft:blocks/stone".to_owned(), r#"{"pools":[]}"#);
    layers
        .layer_mut(Kind::Table)
        .remove("minecraft:blocks/dirt".to_owned());
    layers.layer_mut(Kind::Modifier).insert(
        "test:three".to_owned(),
        r#"{"type":"minecraft:set_count","count":3}"#,
    );
    layers
        .layer_mut(Kind::IntProvider)
        .insert("test:seven".to_owned(), "7");
    let data = LootData::new(Arc::default(), layers);
    let built_in = LootData::built_in();
    assert_ne!(
        format!("{:?}", data.table("minecraft:blocks/stone").unwrap()),
        format!("{:?}", built_in.table("minecraft:blocks/stone").unwrap())
    );
    assert!(data.table("minecraft:blocks/dirt").is_err());
    assert!(built_in.table("minecraft:blocks/dirt").is_ok());
    assert!(!data.contains(Kind::Table, "minecraft:blocks/dirt"));
    assert!(data.contains(Kind::Modifier, "test:three"));
    assert!(!built_in.contains(Kind::Modifier, "test:three"));
    let first = data.item_modifier("test:three").expect("解析得出来");
    assert!(Arc::ptr_eq(
        &first,
        &data.item_modifier("test:three").unwrap()
    ));
    let names = data.names(Kind::Table);
    assert!(names.contains(&"minecraft:blocks/stone".to_owned()));
    assert!(!names.contains(&"minecraft:blocks/dirt".to_owned()));
    assert_eq!(names.len() + 1, built_in.names(Kind::Table).len());
    assert_eq!(data.names(Kind::Modifier), ["test:three"]);
    // 数字提供器按名字引用，解析时内联：这一代认得 `test:seven`，内置的不认得。
    // Number providers are referred to by name and inlined while parsing: this
    // generation knows `test:seven`, the built-in one does not.
    let seven = serde_json::json!("test:seven");
    assert!(
        data.scope(|| crate::parse_int_provider(&seven, "count"))
            .is_ok()
    );
    assert!(crate::parse_int_provider(&seven, "count").is_err());
    data.validate().expect("这一份没有问题");
}

/// 校验照官方：解不出来、引用不到、递归引用都让整个候选作废；内置数据不用校验。
///
/// Validation after the official loader: an undecodable element, an unbound reference and
/// a recursive reference each void the whole candidate; built-in data needs no check.
#[test]
fn validation_rejects_bad_elements_unbound_and_recursive_references() {
    let check = |kind: Kind, files: &[(&str, &str)]| {
        let mut layers = Layers::default();
        for (name, text) in files {
            layers.layer_mut(kind).insert((*name).to_owned(), *text);
        }
        LootData::new(Arc::default(), layers).validate()
    };
    LootData::built_in().validate().unwrap();
    let nested = |name: &str| {
        format!(
            r#"{{"pools":[{{"rolls":1,"entries":[{{"type":"minecraft:loot_table","value":"{name}"}}]}}]}}"#
        )
    };
    check(
        Kind::Table,
        &[("test:a", &nested("minecraft:blocks/stone"))],
    )
    .unwrap();
    let error = check(Kind::Table, &[("test:a", "{")]).unwrap_err();
    assert!(error.contains("Failed to parse test:a"), "{error}");
    let error = check(Kind::Table, &[("test:a", &nested("test:missing"))]).unwrap_err();
    assert!(error.contains("test:missing"), "{error}");
    let error = check(
        Kind::Table,
        &[("test:a", &nested("test:b")), ("test:b", &nested("test:a"))],
    )
    .unwrap_err();
    assert!(error.contains("recursively called"), "{error}");
    let error = check(Kind::Table, &[("test:a", &nested("test:a"))]).unwrap_err();
    assert!(error.contains("recursively called"), "{error}");
    // 修饰器按名字引用别的修饰器：引用不到、绕回自己。
    // Modifiers referring to modifiers by name: unbound and recursive.
    let sequence =
        |name: &str| format!(r#"{{"type":"minecraft:sequence","functions":["{name}"]}}"#);
    let error = check(Kind::Modifier, &[("test:m", &sequence("test:missing"))]).unwrap_err();
    assert!(error.contains("Unbound values"), "{error}");
    let error = check(
        Kind::Modifier,
        &[
            ("test:m", &sequence("test:n")),
            ("test:n", &sequence("test:m")),
        ],
    )
    .unwrap_err();
    assert!(error.contains("recursively called"), "{error}");
    // 注册表里的谓词和修饰器文件只收带 `type` 的对象。
    // Predicate and item modifier files of the registries only take typed objects.
    assert!(check(Kind::Predicate, &[("test:p", "[]")]).is_err());
    assert!(check(Kind::Modifier, &[("test:m", "[]")]).is_err());
    check(Kind::IntProvider, &[("test:i", "7")]).unwrap();
    assert!(check(Kind::IntProvider, &[("test:i", r#""test:missing""#)]).is_err());
}

/// 过滤器屏蔽了一个内置谓词时，引用它的内置表也绑不上，候选作废。
///
/// When a filter hides a built-in predicate, built-in tables referring to it no longer
/// bind and the candidate is void.
#[test]
fn hiding_a_referenced_built_in_element_voids_the_candidate() {
    let Some((name, _)) = mc_bamboo_data::loot::LOOT_PREDICATES.first() else {
        return;
    };
    let quoted = format!("\"{name}\"");
    let referenced = [
        mc_bamboo_data::loot::LOOT_TABLES,
        mc_bamboo_data::loot::CONTEXT_INT_PROVIDERS,
        mc_bamboo_data::loot::CONTEXT_FLOAT_PROVIDERS,
    ]
    .iter()
    .any(|files| files.iter().any(|(_, text)| text.contains(&quoted)));
    let mut layers = Layers::default();
    layers.layer_mut(Kind::Predicate).remove((*name).to_owned());
    let result = LootData::new(Arc::default(), layers).validate();
    assert_eq!(result.is_err(), referenced, "{name}: {result:?}");
}
