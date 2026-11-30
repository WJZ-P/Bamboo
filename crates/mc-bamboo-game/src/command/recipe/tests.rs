//! `/recipe` 的单元测试。
//!
//! Unit tests for `/recipe`.

use crate::command::test_support::Scene;

fn knows(scene: &Scene, index: usize, recipe: &str) -> bool {
    scene.region.players[&scene.id(index)]
        .recipe_book
        .contains(recipe)
}

#[test]
fn give_and_take_one_recipe_count_its_displays() {
    let mut scene = Scene::new(&[("Kitten", 2)]);
    assert_eq!(
        scene.run("recipe give @s minecraft:crafting_table"),
        (
            vec!["commands.recipe.give.success.single(1, Kitten)".to_owned()],
            Some(1)
        )
    );
    assert!(knows(&scene, 0, "minecraft:crafting_table"));
    assert_eq!(
        scene.run("recipe give @s crafting_table"),
        (vec!["commands.recipe.give.failed".to_owned()], None)
    );
    // `map_cloning` 一个配方有 8 个显示条目。
    // `map_cloning` alone has 8 display entries.
    assert_eq!(scene.run("recipe give @s map_cloning").1, Some(8));
    assert_eq!(
        scene.run("recipe take @s minecraft:map_cloning"),
        (
            vec!["commands.recipe.take.success.single(8, Kitten)".to_owned()],
            Some(8)
        )
    );
    assert!(!knows(&scene, 0, "minecraft:map_cloning"));
    assert_eq!(
        scene.run("recipe take @s map_cloning"),
        (vec!["commands.recipe.take.failed".to_owned()], None)
    );
}

#[test]
fn special_and_unknown_recipes_are_not_found() {
    let mut scene = Scene::new(&[("Kitten", 2)]);
    assert_eq!(
        scene.run("recipe give @s minecraft:repair_item"),
        (
            vec!["recipe.notFound(minecraft:repair_item)".to_owned()],
            None
        )
    );
    assert_eq!(
        scene.run("recipe give @s bamboo:nothing"),
        (vec!["recipe.notFound(bamboo:nothing)".to_owned()], None)
    );
}

#[test]
fn everything_goes_to_every_target() {
    let mut scene = Scene::new(&[("Kitten", 2), ("Mochi", 0)]);
    scene.run("recipe give Mochi crafting_table");
    // 全部可学的配方共 1746 个显示条目；Mochi 已经会了一个，少 1。
    // All learnable recipes have 1746 display entries; Mochi already knows one, so 1 less.
    assert_eq!(
        scene.run("recipe give @a *"),
        (
            vec!["commands.recipe.give.success.multiple(3491, 2)".to_owned()],
            Some(3491)
        )
    );
    assert!(knows(&scene, 1, "minecraft:stone_bricks"));
    assert_eq!(scene.run("recipe take Kitten *").1, Some(1746));
    assert!(!knows(&scene, 0, "minecraft:stone_bricks"));
}

#[test]
fn the_book_survives_a_save_and_the_predicate_reads_it() {
    let mut scene = Scene::new(&[("Kitten", 2)]);
    scene.run("recipe give @s minecraft:oak_planks");
    let player = &scene.region.players[&scene.id(0)];
    let data = crate::player_save::runtime_player_data(player);
    let mut restored = crate::player::Player::new(
        player.id,
        player.uuid,
        player.name.clone(),
        mc_bamboo_protocol::packet::play::GameMode::Creative,
        mc_bamboo_protocol::packet::play::ClientInformation::default(),
        mc_bamboo_core::Vec3::default(),
    );
    let decoded = mc_bamboo_storage::player_data::PlayerData::decode(&data.encode())
        .expect("player data decodes");
    crate::player_save::restore_inventory(&mut restored, &decoded);
    assert!(restored.recipe_book.contains("minecraft:oak_planks"));
    scene.run("scoreboard objectives add r dummy");
    let check = |recipe: &str| {
        format!(
            "execute store success score #k r if predicate {{type:\"entity_properties\",entity:\"this\",predicate:{{\"type_specific/player\":{{recipes:{{\"{recipe}\":true}}}}}}}}"
        )
    };
    scene.run(&check("minecraft:oak_planks"));
    assert_eq!(scene.global.scoreboard().score_value("#k", "r"), Some(1));
    scene.run(&check("minecraft:stone_bricks"));
    assert_eq!(scene.global.scoreboard().score_value("#k", "r"), Some(0));
}

#[test]
fn recipe_needs_level_two() {
    let mut scene = Scene::new(&[("Mochi", 0)]);
    let (messages, result) = scene.run("recipe give @s *");
    assert_eq!(result, None);
    assert!(
        messages[0].starts_with("command.unknown.command"),
        "{messages:?}"
    );
}
