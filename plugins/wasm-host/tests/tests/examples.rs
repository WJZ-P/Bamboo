//! 四个示例 guest 装在同一个 `wasm_host` 里，各自的事件、命令、任务和传送都走通。
//! The four example guests share one `wasm_host`; their events, commands, tasks and
//! teleports all work side by side.
use bamboo_plugin::abi;
use bamboo_plugin_test::{Click, EventOutcome, Face, Mode};
use bamboo_wasm_host_tests::{Plugins, guest_stats, loaded, messages, one_world};

const GUARD_CONFIG: &str = include_str!("../../../../tools/mc-bamboo-plugin-example/config.toml");

#[test]
fn example_guests_work_side_by_side() {
    let _turn = one_world();
    let plugins = Plugins::new();
    plugins
        .guest("guard", Some(GUARD_CONFIG))
        .guest("spawn_guard", None)
        .guest("entity_rules", None)
        .guest("warp", None)
        // 文件名和清单里的 id 不一致的组件被拒绝，不影响别的。
        // A component whose file name differs from its manifest id is refused alone.
        .guest_as("guard", "misnamed", None);
    let mut world = plugins.world(Mode::Lockstep);
    for id in ["guard", "spawn_guard", "entity_rules", "warp"] {
        assert!(loaded(&world, id), "{id}");
    }
    assert!(!loaded(&world, "misnamed"));

    let alice = world.join("Alice").unwrap();
    world.tick(2);
    assert!(messages(&mut world, alice).contains(&"Welcome, Alice!".to_owned()));
    world.take_events();

    // guard：原文命令、跟随玩家的任务和方块写入。 / guard: raw commands, a player task and a block write.
    assert!(world.command(alice, "/hello"));
    assert!(world.command(alice, "/guard"));
    assert!(world.command(alice, "/guard mark"));
    world.tick(2);
    assert_eq!(
        messages(&mut world, alice),
        ["Hello!", "Usage: /guard mark"]
    );
    let [x, y, z] = world.position(alice).unwrap();
    let under = [x.floor() as i32, y.floor() as i32 - 1, z.floor() as i32];
    assert_ne!(world.block(under).unwrap().name, "minecraft:gold_block");
    world.tick(24);
    assert_eq!(world.block(under).unwrap().name, "minecraft:gold_block");

    // spawn_guard：取消出生点里的交互。 / spawn_guard: interactions inside spawn are cancelled.
    world.take_events();
    assert!(world.click_block(alice, [10, -61, 8], Face::Up, Click::Right));
    world.tick(2);
    assert_eq!(
        world.take_events(),
        [EventOutcome {
            kind: abi::USE_BLOCK,
            cancelled: true
        }]
    );
    assert_eq!(messages(&mut world, alice), ["Spawn is protected."]);

    // entity_rules：按 guest 隔离的持久数据和岛内状态。 / entity_rules: persistent data and island state.
    assert!(world.command(alice, "/islandkills"));
    world.tick(2);
    assert_eq!(
        messages(&mut world, alice),
        ["Player kills: 0", "Island kills: 0"]
    );

    // warp：命令树、单实例里的共享内存和传送回执。 / warp: a command tree, shared memory and a teleport receipt.
    assert!(world.command(alice, "/warp go home"));
    assert!(world.command(alice, "/warp set home"));
    world.tick(2);
    assert_eq!(
        messages(&mut world, alice),
        ["Unknown warp.", "Saved warp."]
    );
    assert!(world.command(alice, "/spawn"));
    world.tick(6);
    assert_eq!(messages(&mut world, alice), ["Arrived at spawn."]);
    let [_, high, _] = world.position(alice).unwrap();
    assert!(high > y + 50.0, "{high}");
    assert!(world.command(alice, "/warp go home"));
    world.tick(6);
    assert_eq!(messages(&mut world, alice), ["Arrived at warp."]);
    let [back_x, back_y, back_z] = world.position(alice).unwrap();
    assert!((back_x - x).abs() < 0.01 && (back_z - z).abs() < 0.01 && (back_y - y).abs() < 1.5);

    for id in ["guard", "spawn_guard", "entity_rules", "warp"] {
        let stats = guest_stats(&world, id);
        assert_eq!(stats["state"], "enabled", "{stats}");
        assert_eq!(stats["timeouts"], 0, "{stats}");
        assert_eq!(stats["nested_skips"], 0, "{stats}");
    }
    let warp = guest_stats(&world, "warp");
    assert_eq!(
        (&warp["instances"], &warp["slots"]),
        (&"single".into(), &1.into())
    );
    assert_eq!(guest_stats(&world, "guard")["instances"], "pooled");
    // warp 在 enable 里取的加载票和排的独占任务：任务已经执行，不再挂着。
    // warp's exclusive task from enable has run and is no longer pending.
    assert_eq!(warp["pending_tasks"], 0, "{warp}");
}
