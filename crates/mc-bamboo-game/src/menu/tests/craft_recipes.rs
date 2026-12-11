//! 取出合成结果时的 `awardUsedRecipes`：工作台、玩家 2×2、切石机、锻造台的结果容器
//! （`ResultContainer`，一个 `RecipeCraftingHolder`）先 `triggerRecipeCrafted`，不是特殊配方
//! 的再解锁进配方书。
//!
//! `awardUsedRecipes` when a crafted result is taken: the result container of the crafting
//! table, the player 2×2, the stonecutter and the smithing table (`ResultContainer`, a
//! `RecipeCraftingHolder`) runs `triggerRecipeCrafted` and then unlocks a non-special
//! recipe into the recipe book.

use super::*;

/// 生存模式、进度监听已建好的玩家，站在一个刚放下的 `state` 方块旁边并打开它。
///
/// A survival player with advancement listeners built, next to a freshly placed `state`
/// block that is then opened.
fn open_station(state: u32) -> Fixture {
    let mut fixture = Fixture::new();
    if let Some(player) = fixture.region.players.get_mut(&fixture.id) {
        player.game_mode = GameMode::Survival;
        player
            .advancements
            .rebuild_listeners(mc_bamboo_advancements::AdvancementTree::global());
    }
    let pos = Fixture::chest_pos();
    fixture.place(pos, state);
    fixture.open(pos);
    fixture
}

/// 把快捷栏第 `hotbar` 格的整堆拿起来放进菜单的 `slot`。`first_hotbar` 是这个菜单里
/// 快捷栏第 0 格的槽位。
///
/// Pick up the whole stack in hotbar `hotbar` and put it into menu `slot`. `first_hotbar` is
/// this menu's slot for hotbar 0.
fn put(fixture: &mut Fixture, first_hotbar: i16, hotbar: usize, stack: ItemStack, slot: i16) {
    *fixture.inventory_slot(36 + hotbar) = stack;
    fixture.click(first_hotbar + hotbar as i16, 0, ContainerInput::Pickup);
    fixture.click(slot, 0, ContainerInput::Pickup);
    assert!(
        fixture.menu().carried().is_empty(),
        "the stack went into {slot}"
    );
}

fn station_slot(fixture: &Fixture, index: usize) -> ItemStack {
    fixture
        .menu()
        .station
        .as_ref()
        .expect("a station menu is open")
        .slot_item(index)
}

fn advancement_done(fixture: &Fixture, id: &str) -> bool {
    let tree = mc_bamboo_advancements::AdvancementTree::global();
    let index = tree.index(id).expect("advancement exists");
    fixture
        .player()
        .advancements
        .progress
        .get(&index)
        .is_some_and(|progress| progress.is_done())
}

/// 工作台：取出木板就把 `oak_planks` 解锁进配方书。
///
/// Crafting table: taking the planks unlocks `oak_planks` into the recipe book.
#[test]
fn a_crafting_table_take_unlocks_the_recipe() {
    let mut fixture = open_station(blocks::CRAFTING_TABLE);
    put(&mut fixture, 37, 0, ItemStack::new(items::OAK_LOG, 2), 1);
    assert!(
        !fixture
            .player()
            .recipe_book
            .contains("minecraft:oak_planks")
    );
    fixture.click(0, 0, ContainerInput::Pickup);
    assert_eq!(
        fixture.menu().carried(),
        &ItemStack::new(items::OAK_PLANKS, 4)
    );
    assert!(
        fixture
            .player()
            .recipe_book
            .contains("minecraft:oak_planks")
    );
}

/// 装饰陶罐是特殊配方：不进配方书，但 `recipe_crafted` 照样触发，四块陶片拼的就完成
/// `craft_decorated_pot_using_only_sherds`。
///
/// The decorated pot is a special recipe: it never enters the recipe book, yet
/// `recipe_crafted` still fires, and four sherds complete
/// `craft_decorated_pot_using_only_sherds`.
#[test]
fn a_decorated_pot_of_sherds_fires_recipe_crafted() {
    let mut fixture = open_station(blocks::CRAFTING_TABLE);
    let sherds = [
        items::ANGLER_POTTERY_SHERD,
        items::ARCHER_POTTERY_SHERD,
        items::ARMS_UP_POTTERY_SHERD,
        items::BLADE_POTTERY_SHERD,
    ];
    // 官方 `DecoratedPotRecipe`：背面 (1,0)、左 (0,1)、右 (2,1)、正面 (1,2)。
    for (hotbar, (sherd, slot)) in sherds.into_iter().zip([2, 4, 6, 8]).enumerate() {
        put(&mut fixture, 37, hotbar, ItemStack::new(sherd, 1), slot);
    }
    assert_eq!(station_slot(&fixture, 0).item, items::DECORATED_POT);
    let advancement = "minecraft:adventure/craft_decorated_pot_using_only_sherds";
    assert!(!advancement_done(&fixture, advancement));
    fixture.click(0, 0, ContainerInput::Pickup);
    assert_eq!(fixture.menu().carried().item, items::DECORATED_POT);
    assert!(advancement_done(&fixture, advancement));
    assert!(
        !fixture
            .player()
            .recipe_book
            .contains("minecraft:decorated_pot")
    );
}

/// 砖块拼的陶罐也是 `decorated_pot` 配方，但凑不齐四块陶片，进度不完成。
///
/// A pot with bricks is the same `decorated_pot` recipe, but without four sherds the
/// advancement stays open.
#[test]
fn a_decorated_pot_with_bricks_does_not_complete_the_advancement() {
    let mut fixture = open_station(blocks::CRAFTING_TABLE);
    let faces = [
        items::BRICK,
        items::ARCHER_POTTERY_SHERD,
        items::BRICK,
        items::BLADE_POTTERY_SHERD,
    ];
    for (hotbar, (face, slot)) in faces.into_iter().zip([2, 4, 6, 8]).enumerate() {
        put(&mut fixture, 37, hotbar, ItemStack::new(face, 1), slot);
    }
    fixture.click(0, 0, ContainerInput::Pickup);
    assert_eq!(fixture.menu().carried().item, items::DECORATED_POT);
    assert!(!advancement_done(
        &fixture,
        "minecraft:adventure/craft_decorated_pot_using_only_sherds"
    ));
}

/// 玩家自己的 2×2 合成格：菜单每次点击现造，结果格里的配方照样解锁。
///
/// The player's own 2×2 grid: the menu is rebuilt per click, and the recipe behind the
/// result is still unlocked.
#[test]
fn the_inventory_grid_take_unlocks_the_recipe() {
    let mut fixture = Fixture::new();
    if let Some(player) = fixture.region.players.get_mut(&fixture.id) {
        player.game_mode = GameMode::Survival;
    }
    *fixture.inventory_slot(36) = ItemStack::new(items::OAK_LOG, 1);
    click_inventory(&mut fixture, 36, 0, ContainerInput::Pickup);
    click_inventory(&mut fixture, 1, 0, ContainerInput::Pickup);
    assert_eq!(
        fixture.player().inventory.slots[0],
        ItemStack::new(items::OAK_PLANKS, 4)
    );
    assert!(
        !fixture
            .player()
            .recipe_book
            .contains("minecraft:oak_planks")
    );
    click_inventory(&mut fixture, 0, 0, ContainerInput::Pickup);
    assert_eq!(
        fixture.player().inventory_cursor.carried(),
        &ItemStack::new(items::OAK_PLANKS, 4)
    );
    assert!(
        fixture
            .player()
            .recipe_book
            .contains("minecraft:oak_planks")
    );
}

/// 切石机：选中的配方在取出时解锁。
///
/// Stonecutter: the selected recipe is unlocked on take.
#[test]
fn a_stonecutter_take_unlocks_the_selected_recipe() {
    let mut fixture = open_station(blocks::STONECUTTER);
    put(&mut fixture, 29, 0, ItemStack::new(items::STONE, 2), 0);
    let recipe = mc_bamboo_recipes::stonecutter_recipes(items::STONE)
        .next()
        .expect("stone has stonecutter recipes");
    let container_id = fixture.menu().container_id;
    crate::menu::on_button(&mut fixture.region, fixture.id, container_id, 0);
    assert!(!station_slot(&fixture, 1).is_empty());
    assert!(!fixture.player().recipe_book.contains(recipe.id));
    fixture.click(1, 0, ContainerInput::Pickup);
    assert!(!fixture.menu().carried().is_empty());
    assert!(fixture.player().recipe_book.contains(recipe.id));
}

/// 锻造台：纹饰配方取出时触发 `recipe_crafted`，完成 `trim_with_any_armor_pattern`，
/// 纹饰配方本身也解锁。
///
/// Smithing table: taking a trim fires `recipe_crafted`, completes
/// `trim_with_any_armor_pattern` and unlocks the trim recipe itself.
#[test]
fn a_smithing_trim_completes_the_trim_advancement() {
    let mut fixture = open_station(blocks::SMITHING_TABLE);
    put(
        &mut fixture,
        31,
        0,
        ItemStack::new(items::BOLT_ARMOR_TRIM_SMITHING_TEMPLATE, 1),
        0,
    );
    put(
        &mut fixture,
        31,
        1,
        ItemStack::new(items::IRON_CHESTPLATE, 1),
        1,
    );
    put(&mut fixture, 31, 2, ItemStack::new(items::IRON_INGOT, 1), 2);
    assert_eq!(station_slot(&fixture, 3).item, items::IRON_CHESTPLATE);
    let advancement = "minecraft:adventure/trim_with_any_armor_pattern";
    let recipe = "minecraft:bolt_armor_trim_smithing_template_smithing_trim";
    assert!(!advancement_done(&fixture, advancement));
    fixture.click(3, 0, ContainerInput::Pickup);
    assert_eq!(fixture.menu().carried().item, items::IRON_CHESTPLATE);
    assert!(advancement_done(&fixture, advancement));
    assert!(fixture.player().recipe_book.contains(recipe));
}

/// 这一下收到的 `level_event` 编号和 `sound` 的音效 ID（线上是 ID 加一）。
///
/// The `level_event` ids and `sound` event ids (one more on the wire) received since the
/// last read.
fn world_feedback(fixture: &mut Fixture) -> (Vec<i32>, Vec<i32>) {
    let mut events = Vec::new();
    let mut sounds = Vec::new();
    for frame in fixture.take_frames() {
        let mut reader = Reader::new(&frame.body);
        if frame.id == clientbound::LEVEL_EVENT {
            events.push(reader.i32().unwrap());
        } else if frame.id == clientbound::SOUND {
            sounds.push(reader.varint().unwrap() - 1);
        }
    }
    (events, sounds)
}

/// 真实世界里取出锻造、切石、织布的结果：锻造台 `levelEvent(1044)`，切石机和织布机放各自
/// 的取结果音（`BLOCKS`，方块中心）。
///
/// Taking smithing, stonecutter and loom results in a real world: the smithing table sends
/// `levelEvent(1044)`, the stonecutter and loom play their take sounds.
#[test]
fn taking_station_results_is_heard() {
    let mut fixture = open_station(blocks::SMITHING_TABLE);
    put(
        &mut fixture,
        31,
        0,
        ItemStack::new(items::NETHERITE_UPGRADE_SMITHING_TEMPLATE, 1),
        0,
    );
    put(
        &mut fixture,
        31,
        1,
        ItemStack::new(items::DIAMOND_SWORD, 1),
        1,
    );
    put(
        &mut fixture,
        31,
        2,
        ItemStack::new(items::NETHERITE_INGOT, 1),
        2,
    );
    assert_eq!(station_slot(&fixture, 3).item, items::NETHERITE_SWORD);
    fixture.take_frames();
    fixture.click(3, 0, ContainerInput::Pickup);
    assert_eq!(world_feedback(&mut fixture), (vec![1044], vec![]));

    let mut fixture = open_station(blocks::STONECUTTER);
    put(&mut fixture, 29, 0, ItemStack::new(items::STONE, 2), 0);
    let container_id = fixture.menu().container_id;
    crate::menu::on_button(&mut fixture.region, fixture.id, container_id, 0);
    fixture.take_frames();
    fixture.click(1, 0, ContainerInput::Pickup);
    let stonecutter = i32::from(mc_bamboo_data::sounds::sound_event(
        "minecraft:ui.stonecutter.take_result",
    ));
    assert_eq!(world_feedback(&mut fixture), (vec![], vec![stonecutter]));

    let mut fixture = open_station(blocks::LOOM);
    put(
        &mut fixture,
        31,
        0,
        ItemStack::new(items::WHITE_BANNER, 1),
        0,
    );
    put(&mut fixture, 31, 1, ItemStack::new(items::RED_DYE, 1), 1);
    let container_id = fixture.menu().container_id;
    crate::menu::on_button(&mut fixture.region, fixture.id, container_id, 0);
    assert!(!station_slot(&fixture, 3).is_empty());
    fixture.take_frames();
    fixture.click(3, 0, ContainerInput::Pickup);
    let loom = i32::from(mc_bamboo_data::sounds::sound_event(
        "minecraft:ui.loom.take_result",
    ));
    assert_eq!(world_feedback(&mut fixture), (vec![], vec![loom]));
}
