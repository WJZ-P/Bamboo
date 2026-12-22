use super::*;
use mc_bamboo_data::items;
use serde_json::json;

/// 每种物品刚变时，按物品找出来的判据和把一千九百多条逐条比一遍的一样。
///
/// For every item, the criteria found through the index are the ones a comparison with all
/// nineteen hundred finds.
#[test]
fn a_changed_item_concerns_the_criteria_that_match_it() {
    let tree = AdvancementTree::global();
    let criteria = InventoryCriteria::compile(tree);
    let listed = &crate::advancements::Listeners::of(tree).by_trigger[INVENTORY_CHANGED];
    assert_eq!(criteria.all.len(), listed.len(), "every criterion parses");
    let advancements = PlayerAdvancements::default();
    let mut named = 0;
    for item in 1..items::ITEMS.len() as i32 {
        let mut inventory = Inventory::default();
        let stack = ItemStack::new(item, 1);
        inventory.slots[36] = stack.clone();
        let held: Vec<&ItemStack> = contents(&inventory).collect();
        let mut expected: Vec<Listener> = criteria
            .all
            .iter()
            .filter(|criterion| {
                criterion.conditions.match_change(
                    &stack,
                    || SlotCounts::of(contents(&inventory)),
                    &held,
                )
            })
            .map(|criterion| criterion.listener)
            .collect();
        let mut found = criteria.matching(
            tree,
            &advancements,
            &inventory,
            std::slice::from_ref(&stack),
        );
        let order = |l: &Listener| listed.iter().position(|other| other == l);
        expected.sort_by_key(order);
        found.sort_by_key(order);
        assert_eq!(found, expected, "item {item}");
        named += found.len();
    }
    assert!(
        named > listed.len(),
        "tags name several items each: {named}"
    );
}

/// 官方 `TriggerInstance.matches` 的三种写法：格子数、单条谓词只看变化的那一堆、
/// 多条谓词看整个物品栏。
///
/// The three forms of vanilla `TriggerInstance.matches`: slot counts, a single predicate looking
/// only at the changed stack, and several looking at the whole inventory.
#[test]
fn conditions_follow_the_official_matches() {
    let event = |stacks: Value, changed: usize| json!({"items": stacks, "changed": changed});
    let one = json!({"items": [{"items": "minecraft:stone"}]});
    assert!(matches_event(&one, &event(json!(["minecraft:stone"]), 0)));
    assert!(!matches_event(
        &one,
        &event(json!(["minecraft:stone", "minecraft:dirt"]), 1)
    ));
    let count = json!({"items": [{"items": "minecraft:stone", "count": {"min": 32}}]});
    assert!(!matches_event(
        &count,
        &event(json!(["minecraft:stone"]), 0)
    ));
    assert!(matches_event(
        &count,
        &event(json!([{"id": "minecraft:stone", "count": 32}]), 0)
    ));
    let two = json!({"items": [{"items": "minecraft:stone"}, {"items": "minecraft:dirt"}]});
    assert!(!matches_event(&two, &event(json!(["minecraft:stone"]), 0)));
    assert!(matches_event(
        &two,
        &event(
            json!(["minecraft:stone", "minecraft:dirt", "minecraft:sand"]),
            2
        )
    ));
    // 43 格里两格有东西，一格是满的。
    // Of 43 slots two are occupied and one is full.
    let stacks = json!([{"id": "minecraft:stone", "count": 64}, "minecraft:dirt"]);
    for (slots, expected) in [
        (json!({"occupied": 2, "empty": 41, "full": 1}), true),
        (json!({"occupied": {"min": 3}}), false),
        (json!({"empty": {"max": 40}}), false),
        (json!({"full": 0}), false),
    ] {
        assert_eq!(
            matches_event(&json!({"slots": slots}), &event(stacks.clone(), 0)),
            expected,
            "{slots}"
        );
    }
}

/// 每一格各报一次；没变的不报；打开菜单时背包里每一堆再报一次，盔甲不报。
///
/// Each changed slot is reported once and an unchanged one never; opening a menu reports every
/// stack in storage again, but not armour.
#[test]
fn changes_are_reported_once_and_again_when_a_menu_opens() {
    let mut inventory = Inventory::default();
    let mut seen = SeenInventory::default();
    let item = |stacks: Vec<ItemStack>| stacks.iter().map(|s| s.item).collect::<Vec<_>>();
    // 0 到 4 是合成格，不属于官方的 `Inventory`。
    // 0 to 4 are the crafting slots, not part of vanilla's `Inventory`.
    inventory.slots[1] = ItemStack::new(items::OAK_LOG, 1);
    inventory.slots[5] = ItemStack::new(items::DIAMOND_HELMET, 1);
    inventory.slots[36] = ItemStack::new(items::STONE, 1);
    assert_eq!(
        item(seen.changes(&mut inventory, 0)),
        [items::DIAMOND_HELMET, items::STONE]
    );
    assert!(seen.changes(&mut inventory, 0).is_empty());
    inventory.slots[36].count = 2;
    assert_eq!(item(seen.changes(&mut inventory, 0)), [items::STONE]);
    inventory.slots[36].count = 2;
    assert!(seen.changes(&mut inventory, 0).is_empty());
    assert_eq!(item(seen.changes(&mut inventory, 1)), [items::STONE]);
    assert!(seen.changes(&mut inventory, 1).is_empty());
    // 清空也是变化，报的是空堆。
    // Clearing a slot is a change too; the stack reported is empty.
    inventory.slots[36] = ItemStack::empty();
    let cleared = seen.changes(&mut inventory, 1);
    assert_eq!(cleared.len(), 1);
    assert!(cleared[0].is_empty());
}
