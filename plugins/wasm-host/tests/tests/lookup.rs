//! `load` 里就能查编在程序里的表，每个实例查到的都一样。
//! Compiled-in tables can be looked up in `load`, and every instance finds the same.
use bamboo_plugin::abi;
use bamboo_plugin_test::{Click, Face, Mode};
use bamboo_wasm_host_tests::{Plugins, guest_stats, one_world};

#[test]
fn every_instance_finds_the_same_names_while_loading() {
    let _turn = one_world();
    for mode in [Mode::Lockstep, Mode::ParallelIslands(4)] {
        let plugins = Plugins::new();
        plugins.guest("lookup", None);
        let mut world = plugins.world(mode);
        let players: Vec<_> = (0..8)
            .map(|index| world.join(&format!("P{index}")).unwrap())
            .collect();
        let under: Vec<[i32; 3]> = players
            .iter()
            .map(|&player| {
                let [x, y, z] = world.position(player).unwrap();
                [x.floor() as i32, y.floor() as i32 - 1, z.floor() as i32]
            })
            .collect();
        for &at in &under {
            assert!(world.set_block(at, "minecraft:stone"));
        }
        world.tick(2);
        world.take_events();
        let mut uses = 0;
        loop {
            for (&player, &at) in players.iter().zip(&under) {
                assert!(world.click_block(player, at, Face::Up, Click::Right));
            }
            world.tick(1);
            uses += players.len();
            let stats = guest_stats(&world, "lookup");
            assert_eq!(stats["state"], "enabled", "{stats}");
            // 单线程的世界只用得到一个实例。 / A single-threaded world only ever uses one.
            if stats["live"].as_u64().unwrap() > 1 || (mode == Mode::Lockstep && uses > 8) {
                break;
            }
            assert!(uses < 8000, "no second instance was created: {stats}");
        }
        world.tick(2);
        let events = world.take_events();
        assert!(
            events
                .iter()
                .all(|event| event.kind == abi::USE_BLOCK && event.cancelled)
        );
        assert_eq!(events.len(), uses);
    }
}
