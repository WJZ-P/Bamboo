//! 测试世界自带的 `Inspection` 用例，换成组件版的同一个插件，经真实的动态库装载路径。
//! The test world's own `Inspection` case, run against the component build of the same
//! plugin through the real dynamic loading path.
use bamboo_plugin::abi;
use bamboo_plugin_test::{Click, EventOutcome, Face, Item, Mode, Output};
use bamboo_wasm_host_tests::{Plugins, guest_stats, one_world};

const REMOTE: [i32; 3] = [408, -61, 8];

#[test]
fn drives_inputs_and_observes_the_owners_output() {
    let _turn = one_world();
    for (mode, ownership) in [(Mode::Lockstep, "owned"), (Mode::MultiIsland, "not owned")] {
        let plugins = Plugins::new();
        plugins.guest(
            "inspect",
            Some(&format!("diamond = {}\n", mc_bamboo_data::items::DIAMOND)),
        );
        let mut world = plugins.world(mode);
        let first = world.join("First").unwrap();
        let second = world.join("Second").unwrap();
        assert_eq!(
            world.island(first) != world.island(second),
            mode == Mode::MultiIsland
        );
        assert!(world.set_block(REMOTE, "minecraft:stone"));
        assert_eq!(world.block(REMOTE).unwrap().name, "minecraft:stone");
        world.take_output(first);
        world.take_events();

        let [x, y, z] = world.position(first).unwrap();
        assert!(world.move_player(first, [x + 1.0, y, z], true));
        assert!(world.click_block(first, [10, -61, 8], Face::Up, Click::Right));
        assert!(world.chat(first, "silence"));
        assert!(world.chat(first, "let through"));
        assert!(world.command(first, "/reward"));
        world.tick(2);

        assert_eq!(world.position(first), Some([x + 1.0, y, z]));
        assert_eq!(
            world.take_events(),
            [
                EventOutcome {
                    kind: abi::USE_BLOCK,
                    cancelled: true
                },
                EventOutcome {
                    kind: abi::PLAYER_CHAT,
                    cancelled: true
                },
                EventOutcome {
                    kind: abi::PLAYER_CHAT,
                    cancelled: false
                },
            ],
        );
        let output = world.take_output(first);
        // 插件给的钻石和捡到的一样算进度，所以还有一条「钻石！」的公告。
        // Diamonds from a plugin count like picked-up ones, so "Diamonds!" is announced as well.
        assert_eq!(output.len(), 5, "{output:?}");
        assert!(output.iter().any(|message| matches!(
            message,
            Output::SystemMessage { text, overlay: false }
                if text.json().contains("advancements.story.mine_diamond.title")
        )));
        for message in &output[..2] {
            assert!(
                matches!(message, Output::SystemMessage { text, overlay: false } if text.literal() == Some(ownership))
            );
        }
        assert!(output.iter().any(
            |message| matches!(message, Output::Title(text) if text.literal() == Some("Reward"))
        ));
        assert!(output.iter().any(|message| matches!(message, Output::Subtitle(text) if text.literal() == Some("For testing"))));
        assert_eq!(
            world.inventory_slot(first, 0),
            Some(Item {
                name: "minecraft:diamond",
                count: 3
            })
        );
        assert_eq!(world.inventory_slot(second, 0), None);

        let stats = guest_stats(&world, "inspect");
        assert_eq!(stats["state"], "enabled", "{stats}");
        // enable、一次交互、两条聊天各两个监听器、一条命令。
        // enable, one interaction, two chats with two listeners each, one command.
        assert_eq!(stats["calls"], 7, "{stats}");
        assert_eq!(stats["timeouts"], 0, "{stats}");
        assert_eq!(world.inventory_slot(first, 1), None);
        world.tick(12);
        assert_eq!(
            world.inventory_slot(first, 1),
            Some(Item {
                name: "minecraft:diamond",
                count: 3
            })
        );
        let stats = guest_stats(&world, "inspect");
        assert_eq!(stats["state"], "enabled", "{stats}");
        assert_eq!(stats["calls"], 10, "{stats}");
    }
}
