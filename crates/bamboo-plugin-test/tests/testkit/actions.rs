//! 玩家做的每件事插件都收得到。 / Plugins hear of everything a player does.
use crate::probed;
use bamboo_plugin::abi;
use bamboo_plugin_test::{
    Click, Face, GameMode, Join, MenuClick, PlayRequest, Player, Received, World,
};

/// 这段时间里发出的事件。 / Events dispatched since the last look.
fn kinds(world: &mut World) -> Vec<u16> {
    world.tick(1);
    world.take_events().iter().map(|event| event.kind).collect()
}

#[track_caller]
fn heard(world: &mut World, kind: u16) {
    let kinds = kinds(world);
    assert!(
        kinds.contains(&kind),
        "expected event {kind}, got {kinds:?}"
    );
}

fn alice(world: &mut World) -> Player {
    let player = world.join("Alice").unwrap();
    world.tick(2);
    world.take_events();
    player
}

#[test]
fn turning_keys_slots_and_hands() {
    probed(|world| {
        let alice = alice(world);
        world.look(alice, 90.0, -30.0);
        world.tick(1);
        let state = world.state(alice);
        assert_eq!((state.yaw, state.pitch), (90.0, -30.0));
        let [x, y, z] = state.position;
        world.look_at(alice, [x, y + 1.62, z + 5.0]);
        world.tick(1);
        assert_eq!(world.state(alice).yaw.abs(), 0.0);
        world.look_at(alice, [x + 5.0, y + 1.62 - 5.0, z]);
        world.tick(1);
        let state = world.state(alice);
        assert!((state.yaw + 90.0).abs() < 0.01 && (state.pitch - 45.0).abs() < 0.01);

        world.take_events();
        world.sneak(alice, true);
        heard(world, abi::PLAYER_TOGGLE);
        // 按住潜行再跳，潜行不能松开。 / Jumping while sneaking must not release sneak.
        world.jump(alice, true);
        assert_eq!(kinds(world), [abi::PLAYER_INPUT]);
        world.jump(alice, false);
        world.sneak(alice, false);
        heard(world, abi::PLAYER_TOGGLE);
        world.sprint(alice, true);
        heard(world, abi::PLAYER_TOGGLE);
        world.sprint(alice, false);
        heard(world, abi::PLAYER_TOGGLE);

        world.select_slot(alice, 4);
        heard(world, abi::HELD_SLOT_CHANGE);
        assert_eq!(world.state(alice).held_slot, 4);
        world.swing(alice);
        heard(world, abi::PLAYER_ANIMATION);
        world.give(alice, "stick", 5);
        world.select_slot(alice, 0);
        world.use_item(alice);
        heard(world, abi::USE_AIR);
        world.swap_hands(alice);
        heard(world, abi::PLAYER_SWAP_HANDS);
        assert_eq!(world.inventory_slot(alice, 40).unwrap().count, 5);
        world.use_offhand(alice);
        heard(world, abi::USE_AIR);
        world.swap_hands(alice);
        world.drop_item(alice);
        heard(world, abi::ITEM_DROP);
        assert_eq!(world.inventory_slot(alice, 0).unwrap().count, 4);
        world.drop_stack(alice);
        heard(world, abi::ITEM_DROP);
        assert_eq!(world.inventory_slot(alice, 0), None);
        let mut dropped: Vec<_> = world
            .entities_of("item")
            .iter()
            .map(|entity| entity.item().unwrap().count)
            .collect();
        dropped.sort_unstable();
        assert_eq!(dropped, [1, 4]);
    });
}

#[test]
fn a_bow_is_drawn_and_loosed_where_the_player_looks() {
    probed(|world| {
        let alice = alice(world);
        world.give(alice, "bow", 1);
        world.set_slot(alice, 9, "arrow", 3);
        world.look(alice, -90.0, 0.0);
        world.use_item(alice);
        world.tick(25);
        world.take_events();
        world.release_use(alice);
        heard(world, abi::PLAYER_STOP_USING_ITEM);
        let arrow = &world.entities_of("arrow")[0];
        assert!(arrow.position[0] > world.position(alice).unwrap()[0]);
        assert_eq!(world.slot(alice, 9).unwrap().count, 2);
    });
}

#[test]
fn hitting_and_clicking_players_and_entities() {
    probed(|world| {
        let alice = alice(world);
        let near = |join: Join| join.beside(alice).vulnerable();
        let bob = world.join_with("Bob", near).unwrap();
        world.tick(2);
        world.take_events();
        world.attack(alice, bob);
        let heard_kinds = kinds(world);
        assert!(heard_kinds.contains(&abi::PLAYER_HURT), "{heard_kinds:?}");
        assert_eq!(world.state(bob).health, 19.0);
        let id = |player| (world.handle(player) - 1) as i32;
        let (hurt, by) = (id(bob), Some(id(alice)));
        let received = world.received(bob);
        assert!(
            received.contains(&Received::Hurt {
                entity: hurt,
                cause: by,
                direct: by
            }),
            "{received:?}"
        );
        world.interact(alice, bob);
        heard(world, abi::USE_ENTITY);

        let [x, y, z] = world.position(alice).unwrap();
        let cow = world.spawn("cow", [x, y, z + 2.0]);
        world.tick(12);
        world.take_events();
        world.attack(alice, &cow);
        heard(world, abi::PLAYER_ATTACK_ENTITY);
        assert!(world.entity(&cow).unwrap().health < cow.health);
        world.interact(alice, &cow);
        heard(world, abi::USE_ENTITY);
    });
}

#[test]
fn blocks_are_placed_and_dug_to_the_end() {
    probed(|world| {
        let alice = alice(world);
        let [x, _, z] = world.position(alice).unwrap().map(|v| v.floor() as i32);
        let ground = [x + 2, -61, z];
        world.give(alice, "oak_log", 1);
        assert!(world.click_block(alice, ground, Face::Up, Click::Right));
        heard(world, abi::USE_BLOCK);
        let log = [x + 2, -60, z];
        assert_eq!(
            world.block(log).unwrap().text(),
            "minecraft:oak_log[axis=y]"
        );
        world.set_slot(alice, 0, "diamond_axe", 1);
        assert!(world.break_block(alice, log));
        assert_eq!(world.block(log).unwrap().name, "minecraft:air");
        assert!(
            world
                .take_events()
                .iter()
                .any(|event| event.kind == abi::BLOCK_BREAK)
        );
        world.set_block(log, "bedrock");
        assert!(!world.break_block(alice, log));
    });
}

#[test]
fn walking_arrives_or_says_that_it_did_not() {
    probed(|world| {
        let alice = alice(world);
        let [x, y, z] = world.position(alice).unwrap();
        assert!(world.walk(alice, [x, y, z + 2.25]));
        assert_eq!(world.position(alice), Some([x, y, z + 2.25]));
        for height in 0..2 {
            world.set_block(
                [x.floor() as i32 - 3, -60 + height, z.floor() as i32 + 2],
                "stone",
            );
        }
        assert!(
            !world.walk(alice, [x - 5.0, y, z + 2.25]),
            "a wall is in the way"
        );
        assert!(world.position(alice).unwrap()[0] > x - 3.0);
        if x < 9.0 {
            assert!(
                !world.walk(alice, [x + 6.0, y, z + 2.25]),
                "the plugin forbids x = 12"
            );
            assert!(world.position(alice).unwrap()[0] < 12.0);
        }
        assert!(world.kicked(alice).is_none());
    });
}

#[test]
fn riding_a_boat_there_and_getting_off() {
    probed(|world| {
        let alice = alice(world);
        let [x, y, z] = world.position(alice).unwrap();
        let boat = world.spawn("oak_boat", [x, y, z + 1.5]);
        world.interact(alice, &boat);
        heard(world, abi::ENTITY_RIDE);
        let vehicle = world.vehicle(alice).unwrap();
        assert_eq!(vehicle.uuid, boat.uuid);
        assert_eq!(vehicle.passengers.len(), 1);
        let [bx, by, bz] = vehicle.position;
        assert!(world.ride(alice, [bx, by, bz + 3.0]));
        assert!(world.position(alice).unwrap()[2] > z + 3.0);
        world.dismount(alice);
        assert_eq!(world.vehicle(alice), None);
        let pig = world.spawn("pig", [x, y, z - 2.0]);
        world.mount(alice, &pig);
        assert_eq!(world.vehicle(alice).unwrap().uuid, pig.uuid);
    });
}

#[test]
fn chests_and_the_own_inventory_are_clicked_without_ids() {
    probed(|world| {
        let alice = alice(world);
        let [x, _, z] = world.position(alice).unwrap().map(|v| v.floor() as i32);
        let chest = [x + 1, -60, z];
        world.set_block(chest, "chest[facing=west]");
        world.put(chest, 3, "diamond", 7);
        world.click_block(alice, chest, Face::Up, Click::Right);
        world.tick(1);
        let menu = world.menu(alice).unwrap();
        assert_eq!(
            (menu.kind, menu.title.plain()),
            ("minecraft:generic_9x3", "Chest".into())
        );
        assert_eq!(menu.own_slots().len(), 27);
        assert_eq!(menu.find("diamond"), Some(3));
        world.click_menu_with(alice, 3, MenuClick::Right);
        world.tick(1);
        assert_eq!(world.menu(alice).unwrap().cursor.unwrap().count, 4);
        world.click_menu(alice, 0);
        world.tick(1);
        world.click_menu_with(alice, 3, MenuClick::ShiftLeft);
        world.tick(1);
        let left = world.container(chest);
        assert_eq!(left.len(), 1);
        assert_eq!(left[&0].count, 4);
        world.close_screen(alice);
        world.tick(1);
        assert_eq!(world.menu(alice), None);
        let slot = *world.inventory(alice).keys().next().unwrap();
        world.click_inventory(alice, slot as usize, MenuClick::Number(5));
        world.tick(1);
        assert_eq!(world.slot(alice, 5).unwrap().count, 3);
    });
}

#[test]
fn dying_and_respawning() {
    probed(|world| {
        let alice = alice(world);
        world.set_health(alice, 0.0);
        world.tick(1);
        assert!(world.state(alice).dead);
        world.respawn(alice);
        let state = world.state(alice);
        assert!(!state.dead);
        assert_eq!(state.health, 20.0);
    });
}

#[test]
fn chat_and_raw_requests() {
    probed(|world| {
        let alice = alice(world);
        let bob = world
            .join_with("Bob", |join| join.game_mode(GameMode::Creative))
            .unwrap();
        assert!(world.chat(alice, "hi there"));
        assert_eq!(world.expect_line(bob, "hi"), "<Alice> hi there");
        world.request(alice, PlayRequest::Punch);
        heard(world, abi::PLAYER_ANIMATION);
    });
}
