//! 配方书点配方（`place_recipe`）和 `limited_crafting`，照官方 `handlePlaceRecipe`。
//!
//! Recipe book placement (`place_recipe`) and `limited_crafting`, after official
//! `handlePlaceRecipe`.

use mc_bamboo_recipes::{RecipeDisplays, RecipeManager};

use super::*;

/// 这个配方的第一个显示 ID。
fn display_of(id: &str) -> i32 {
    let index = RecipeManager::global().index(id).expect(id);
    RecipeDisplays::global().ids_of(index).start as i32
}

fn learn(fixture: &mut Fixture, id: &str) {
    let recipe = RecipeManager::global().recipe(id).expect(id);
    crate::recipe_book::add_recipes(&mut fixture.region, fixture.id, [recipe]);
}

fn place(fixture: &mut Fixture, container_id: i32, id: &str, use_max_items: bool) {
    on_place_recipe(
        &mut fixture.region,
        fixture.id,
        container_id,
        display_of(id),
        use_max_items,
    );
}

fn grid(fixture: &Fixture) -> Vec<ItemStack> {
    let station = fixture.menu().station.as_ref().expect("a station menu");
    (0..10).map(|index| station.slot_item(index)).collect()
}

fn survival_table() -> Fixture {
    let mut fixture = Fixture::new();
    if let Some(player) = fixture.region.players.get_mut(&fixture.id) {
        player.game_mode = GameMode::Survival;
    }
    let pos = Fixture::chest_pos();
    fixture.place(pos, blocks::CRAFTING_TABLE);
    fixture.open(pos);
    fixture.take_frames();
    fixture
}

/// 学过的配方摆进工作台；没学过的、容器 ID 不对的、显示 ID 越界的都不动。
///
/// A known recipe is placed on the crafting table; an unknown recipe, a wrong container
/// id or an out-of-range display id change nothing.
#[test]
fn only_known_recipes_on_the_open_menu_are_placed() {
    let mut fixture = survival_table();
    *fixture.inventory_slot(36) = ItemStack::new(items::OAK_LOG, 5);
    let container = fixture.menu().container_id;
    place(&mut fixture, container, "minecraft:oak_planks", false);
    assert!(grid(&fixture)[1].is_empty(), "not learned yet");

    learn(&mut fixture, "minecraft:oak_planks");
    fixture.take_frames();
    place(&mut fixture, container + 1, "minecraft:oak_planks", false);
    assert!(grid(&fixture)[1].is_empty(), "another container id");
    on_place_recipe(&mut fixture.region, fixture.id, container, 99_999, false);
    on_place_recipe(&mut fixture.region, fixture.id, container, -1, false);
    assert!(grid(&fixture)[1].is_empty(), "unknown display ids");

    place(&mut fixture, container, "minecraft:oak_planks", true);
    let after = grid(&fixture);
    assert_eq!(after[1], ItemStack::new(items::OAK_LOG, 5));
    assert_eq!(after[0], ItemStack::new(items::OAK_PLANKS, 4));
    assert!(fixture.player().inventory.slots[36].is_empty());
    // 结果格和两格变化都发了；没有虚影。
    let ids = fixture.take_ids();
    assert!(ids.contains(&clientbound::CONTAINER_SET_SLOT));
    assert!(!ids.contains(&clientbound::PLACE_GHOST_RECIPE));
}

/// 材料不够时回 `place_ghost_recipe`，内容是这个配方的 `RecipeDisplay`。
///
/// Missing ingredients answer with `place_ghost_recipe` carrying the recipe's
/// `RecipeDisplay`.
#[test]
fn missing_ingredients_send_a_ghost_recipe() {
    let mut fixture = survival_table();
    learn(&mut fixture, "minecraft:torch");
    fixture.take_frames();
    let container = fixture.menu().container_id;
    place(&mut fixture, container, "minecraft:torch", false);
    let frames = fixture.take_frames();
    let ghost: Vec<&Frame> = frames
        .iter()
        .filter(|frame| frame.id == clientbound::PLACE_GHOST_RECIPE)
        .collect();
    assert_eq!(ghost.len(), 1);
    let display = RecipeDisplays::global()
        .entry(display_of("minecraft:torch"))
        .expect("display")
        .display_bytes();
    let mut expected = Vec::new();
    mc_bamboo_protocol::codec::write_varint(&mut expected, container);
    expected.extend_from_slice(display);
    assert_eq!(ghost[0].body, expected);
}

/// 没开方块菜单时摆进玩家 2×2，容器 ID 是 0。
///
/// With no block menu open the 2×2 takes the recipe, under container id 0.
#[test]
fn the_inventory_grid_takes_recipes_under_container_zero() {
    let mut fixture = Fixture::new();
    learn(&mut fixture, "minecraft:oak_planks");
    *fixture.inventory_slot(40) = ItemStack::new(items::OAK_LOG, 2);
    fixture.take_frames();
    place(&mut fixture, 0, "minecraft:oak_planks", false);
    let slots = &fixture.player().inventory.slots;
    assert_eq!(slots[1], ItemStack::new(items::OAK_LOG, 1));
    assert_eq!(slots[0], ItemStack::new(items::OAK_PLANKS, 4));
    assert_eq!(slots[40], ItemStack::new(items::OAK_LOG, 1));
}

/// `limited_crafting` 开着时合成格只认学过的配方。
///
/// With `limited_crafting` on the grid only accepts known recipes.
#[test]
fn limited_crafting_needs_the_recipe_in_the_book() {
    let mut fixture = survival_table();
    let _ = std::sync::Arc::make_mut(&mut fixture.region.global.rules)
        .assign(mc_bamboo_data::gamerules::LIMITED_CRAFTING, "true");
    *fixture.inventory_slot(36) = ItemStack::new(items::OAK_LOG, 1);
    fixture.click(37, 0, ContainerInput::Pickup);
    fixture.click(1, 0, ContainerInput::Pickup);
    assert!(grid(&fixture)[0].is_empty(), "unknown recipe gives nothing");

    learn(&mut fixture, "minecraft:oak_planks");
    // 再放一下格子触发重算。
    fixture.click(1, 0, ContainerInput::Pickup);
    fixture.click(1, 0, ContainerInput::Pickup);
    assert_eq!(grid(&fixture)[0], ItemStack::new(items::OAK_PLANKS, 4));
}
