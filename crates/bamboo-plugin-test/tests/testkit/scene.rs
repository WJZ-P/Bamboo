//! 布置场景、控制台、实体和玩家身上的东西。
//! Setting the scene: console, entities and what players carry.
use crate::{probe, probed};
use bamboo_plugin::abi;
use bamboo_plugin_test::{Dimension, GameMode, World};
use std::panic::{AssertUnwindSafe, catch_unwind};

/// 失败时的话。 / The message of a failure.
fn message(run: impl FnOnce()) -> String {
    let panic = catch_unwind(AssertUnwindSafe(run)).expect_err("this should have failed");
    let text = panic.downcast_ref::<String>().cloned();
    text.or_else(|| panic.downcast_ref::<&str>().map(|text| (*text).to_owned()))
        .expect("a text")
}

#[test]
fn the_console_answers_and_plugins_can_refuse_it() {
    probed(|world| {
        assert_eq!(world.console("/say hello"), "");
        let answer = world.console("time query gametime");
        assert!(
            answer.contains(&world.time().to_string()) || answer.contains("time"),
            "{answer}"
        );
        assert!(
            world.console("nonsense").contains("Unknown"),
            "{}",
            world.console("nonsense")
        );
        assert_eq!(world.try_console("forbidden"), None);
        let refused = message(|| _ = world.console("forbidden"));
        assert!(
            refused.contains("a plugin refused the console command `forbidden`"),
            "{refused}"
        );
    });
}

#[test]
fn blocks_keep_their_properties_and_mistakes_are_named() {
    probed(|world| {
        world.set_block([3, -50, 3], "oak_stairs[facing=east,half=top]");
        let stairs = world.block([3, -50, 3]).unwrap();
        assert_eq!(stairs.name, "minecraft:oak_stairs");
        assert_eq!(stairs.property("half").as_deref(), Some("top"));
        assert_eq!(stairs.property("shape").as_deref(), Some("straight"));
        assert_eq!(stairs.property("colour"), None);
        world.set_block([4, -50, 3], &stairs.text());
        assert_eq!(world.block([4, -50, 3]), Some(stairs));
        let unknown = message(|| _ = world.set_block([0, 0, 0], "oak_stairs[facing=up]"));
        assert!(
            unknown.contains("`oak_stairs[facing=up]` is no block state"),
            "{unknown}"
        );
        let outside = message(|| _ = world.set_block([0, 900, 0], "stone"));
        assert!(outside.contains("outside the Overworld"), "{outside}");
    });
}

#[test]
fn containers_and_block_entities() {
    probed(|world| {
        let at = [5, -50, 5];
        world.set_block(at, "barrel");
        world.put(at, 2, r#"diamond_sword[custom_name="Zap",damage=3]"#, 1);
        let sword = world.container(at).remove(&2).unwrap();
        assert_eq!(sword.name, "minecraft:diamond_sword");
        assert_eq!(sword.title().as_deref(), Some("Zap"));
        assert_eq!(sword.component("damage").unwrap(), 3);
        assert_eq!(world.block_entity(at).unwrap()["Items"][0]["Slot"], 2);
        world.put(at, 2, "air", 1);
        assert!(world.container(at).is_empty());
        assert_eq!(world.block_entity([5, -49, 5]), None);
        assert!(message(|| _ = world.container([5, -49, 5])).contains("no container"));
        assert!(message(|| world.put(at, 0, "dimond", 1)).contains("`dimond` is not an item"));
        assert!(message(|| world.put(at, 99, "stone", 1)).contains("slot 99"));
    });
}

#[test]
fn entities_are_spawned_read_and_followed() {
    probed(|world| {
        let data = r#"{CustomName:"Guard",Tags:["npc","shop"],NoAI:1b,
            equipment:{mainhand:{id:"minecraft:iron_sword",count:1}}}"#;
        let zombie = world.spawn_with("zombie", [8.5, -60.0, 20.5], data);
        assert_eq!(zombie.kind, "minecraft:zombie");
        assert_eq!(zombie.position, [8.5, -60.0, 20.5]);
        assert_eq!(zombie.health, Some(20.0));
        assert_eq!(zombie.name.as_deref(), Some("Guard"));
        assert_eq!(zombie.tags, ["npc", "shop"]);
        assert_eq!(
            zombie.equipment("mainhand").unwrap().name,
            "minecraft:iron_sword"
        );
        assert_eq!(zombie.equipment("head"), None);
        assert_eq!((zombie.vehicle, zombie.passengers.len()), (None, 0));
        let cart = world.spawn_with(
            "minecart",
            [8.5, -60.0, 24.5],
            r#"{Passengers:[{id:"minecraft:pig"}]}"#,
        );
        assert_eq!(cart.passengers.len(), 1);
        assert_eq!(world.entities_of("pig")[0].vehicle, Some(cart.id));
        world.console("damage @e[type=zombie,limit=1] 4");
        assert!(world.entity(&zombie).unwrap().health < Some(20.0));
        world.console("kill @e[type=zombie]");
        world.tick(25);
        assert_eq!(world.entity(&zombie), None);
        assert!(
            message(|| _ = world.spawn("zombi", [0.0; 3])).contains("no entity is called `zombi`")
        );
    });
}

#[test]
fn what_players_carry_and_how_they_are() {
    probed(|world| {
        let alice = world.join("Alice").unwrap();
        assert_eq!(world.state(alice).game_mode, GameMode::Survival);
        world.give(alice, r#"diamond_sword[lore=["Old","Sharp"]]"#, 1);
        world.give(alice, "stone", 100);
        world.set_slot(alice, 39, "leather_helmet", 1);
        let carried = world.inventory(alice);
        assert_eq!(carried.keys().copied().collect::<Vec<_>>(), [0, 1, 2, 39]);
        assert_eq!(carried[&0].lore(), ["Old", "Sharp"]);
        assert_eq!((carried[&1].count, carried[&2].count), (64, 36));
        assert!(message(|| world.give(alice, "stone", 9999)).contains("no room"));

        world.take_events();
        world.set_mode(alice, GameMode::Adventure);
        assert!(
            world
                .take_events()
                .iter()
                .any(|e| e.kind == abi::CHANGE_GAME_MODE)
        );
        world.set_health(alice, 7.5);
        world.set_food(alice, 11);
        world.set_level(alice, 6, 0.5);
        world.add_effect(alice, "night_vision", 400, 0);
        let state = world.state(alice);
        assert_eq!(state.game_mode, GameMode::Adventure);
        assert_eq!((state.health, state.food), (7.5, 11));
        assert_eq!((state.level, state.progress), (6, 0.5));
        assert_eq!(state.effect("night_vision").unwrap().ticks, 400);
        assert_eq!(state.effect("speed"), None);
        for level in [2, 4, 0] {
            world.op(alice, level);
            assert_eq!(world.state(alice).permission_level, level);
        }
    });
}

#[test]
fn moving_players_between_places_and_dimensions() {
    probed(|world| {
        let alice = world.join("Alice").unwrap();
        world.teleport(alice, [3000.5, -60.0, 8.5]);
        assert_eq!(world.position(alice), Some([3000.5, -60.0, 8.5]));
        let mut nether = world.dimension(Dimension::Nether);
        nether.set_block([20, 40, 20], "chest");
        nether.put([20, 40, 20], 0, "gold_ingot", 2);
        assert_eq!(nether.container([20, 40, 20])[&0].count, 2);
        assert!(nether.block_entity([20, 40, 20]).is_some());
        let piglin = nether.spawn("piglin", [22.5, 10.0, 22.5]);
        assert_eq!(piglin.dimension, Dimension::Nether);
        assert_eq!(nether.entities().len(), 1);
        assert!(world.entities().is_empty());
        world
            .dimension(Dimension::Nether)
            .teleport(alice, [20.5, 10.0, 20.5]);
        assert_eq!(world.state(alice).dimension, Dimension::Nether);
        assert_eq!(Dimension::Nether.handle(), 1);
        world
            .dimension(Dimension::End)
            .set_block([1, 50, 1], "end_rod[facing=down]");
        let rod = world.dimension(Dimension::End).block([1, 50, 1]).unwrap();
        assert_eq!(rod.property("facing").as_deref(), Some("down"));
        world.teleport(alice, [8.5, -60.0, 8.5]);
        assert_eq!(world.state(alice).dimension, Dimension::Overworld);
    });
}

#[test]
fn the_clock_moves_without_the_game() {
    probed(|world| {
        let day = |world: &mut World| world.console("time query day");
        let (before, tick) = (day(world), world.time());
        world.advance_time(6000);
        assert_ne!(day(world), before);
        assert!(world.time() - tick < 5);
    });
}

#[test]
fn seed_view_distance_and_mode_are_the_builders() {
    for (seed, distance) in [(7, 3), (8, 5)] {
        let mut world = World::builder()
            .plugin("probe", probe::bamboo_plugin_v1)
            .seed(seed)
            .view_distance(distance)
            .game_mode(GameMode::Creative)
            .build()
            .unwrap();
        assert!(world.console("seed").contains(&format!("[{seed}]")));
        let alice = world.join("Alice").unwrap();
        assert_eq!(world.state(alice).game_mode, GameMode::Creative);
        world.tick(5);
        let edge = [8 + 16 * distance, -61, 8];
        let beyond = [8 + 16 * (distance + 4), -61, 8];
        assert!(world.block(edge).is_some());
        assert!(world.block(beyond).is_none());
    }
}
