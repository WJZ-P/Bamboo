//! 故障隔离：死循环、trap 和无效返回都只停用出故障的那个 guest；同时装着的其他 guest、
//! 原生插件和 `wasm_host` 自己照常工作。
//! Fault isolation: an endless loop, a trap and an invalid return each disable only the
//! guest at fault while the other guests, a native plugin and `wasm_host` itself carry on.
use bamboo_plugin::abi;
use bamboo_plugin_test::{EventOutcome, Item, Mode, Player, World};
use bamboo_wasm_host_tests::{Plugins, guest_stats, messages, native_guard, one_world};
use mc_bamboo_plugin::PluginState;
use std::time::{Duration, Instant};

const GUARD_MANIFEST: &str = include_str!("../../../../tools/mc-bamboo-plugin-example/plugin.toml");

/// 发一条聊天并推进两刻，返回玩家收到的消息、聊天事件是否被取消和这两刻用的时间。
/// Send one chat line and tick twice; returns the player's messages, whether the chat event
/// ended cancelled and how long the two ticks took.
fn say(world: &mut World, player: Player, text: &str) -> (Vec<String>, bool, Duration) {
    world.take_events();
    assert!(world.chat(player, text));
    let started = Instant::now();
    world.tick(2);
    let elapsed = started.elapsed();
    let events = world.take_events();
    let [EventOutcome { kind, cancelled }] = events[..] else {
        panic!("expected one chat event, got {events:?}");
    };
    assert_eq!(kind, abi::PLAYER_CHAT);
    (messages(world, player), cancelled, elapsed)
}

fn state(world: &World, id: &str) -> (String, String) {
    let stats = guest_stats(world, id);
    (
        stats["state"].as_str().unwrap().to_owned(),
        stats["reason"].as_str().unwrap().to_owned(),
    )
}

#[test]
fn a_failing_guest_is_disabled_alone() {
    let _turn = one_world();
    let plugins = Plugins::new();
    plugins.native("guard", native_guard(), GUARD_MANIFEST);
    for guest in ["quiet", "rival", "spin", "trap", "invalid"] {
        plugins.guest(guest, None);
    }
    let mut world = plugins.world(Mode::Lockstep);
    let alice = world.join("Alice").unwrap();
    world.tick(2);
    world.take_output(alice);

    // 都正常时：按装载顺序各回一句，谁也没取消。 / All healthy: one echo each in load order.
    let (heard, cancelled, _) = say(&mut world, alice, "hi");
    assert_eq!(
        heard,
        ["invalid heard hi", "spin heard hi", "trap heard hi"]
    );
    assert!(!cancelled);

    // 死循环被打断。出故障前发出的消息不回滚，取消位被丢掉，排在后面的监听器照常执行。
    // The endless loop is interrupted. The message sent before the fault stays, the
    // cancelled flag is dropped and the listeners after it still run.
    let (heard, cancelled, elapsed) = say(&mut world, alice, "spin");
    assert_eq!(
        heard,
        [
            "invalid heard spin",
            "spin is about to fail",
            "trap heard spin"
        ]
    );
    assert!(!cancelled);
    println!("interrupting the endless loop took {elapsed:?} for two ticks");
    assert!(elapsed < Duration::from_millis(500), "{elapsed:?}");
    let (spin, reason) = state(&world, "spin");
    assert_eq!(spin, "disabled");
    assert!(
        reason.contains("interrupted after exceeding its 5 ms budget"),
        "{reason}"
    );

    let (heard, cancelled, _) = say(&mut world, alice, "trap");
    assert_eq!(heard, ["invalid heard trap", "trap is about to fail"]);
    assert!(!cancelled);
    let (trap, reason) = state(&world, "trap");
    assert_eq!(trap, "disabled");
    assert!(reason.contains("trapped"), "{reason}");

    // 返回约定外的值只算这一次没做成：取消位丢掉，组件没有停用。
    // A value outside the contract fails that call only: the cancelled flag is dropped and
    // the guest stays enabled.
    let (heard, cancelled, _) = say(&mut world, alice, "invalid");
    assert_eq!(heard, ["invalid is about to fail"]);
    assert!(!cancelled);

    // 停用的两个不再被调用。 / The two disabled guests are not called again.
    let (heard, cancelled, _) = say(&mut world, alice, "spin trap invalid");
    assert_eq!(heard, ["invalid heard spin trap invalid"]);
    assert!(!cancelled);

    // 其余 guest 照常工作。 / The other guests keep working.
    for guest in ["quiet", "rival", "invalid"] {
        assert_eq!(state(&world, guest), ("enabled".into(), String::new()));
    }
    assert!(world.command(alice, "/rival"));
    world.tick(2);
    let heard = messages(&mut world, alice);
    assert_eq!(heard.len(), 1, "{heard:?}");
    assert!(heard[0].contains("visits 1"), "{heard:?}");

    // 原生插件照常工作，`wasm_host` 自己没有被停用。
    // The native plugin keeps working and `wasm_host` itself is not disabled.
    assert!(world.command(alice, "/hello"));
    world.tick(2);
    assert_eq!(messages(&mut world, alice), ["Hello!"]);
    for plugin in world.plugins() {
        assert_eq!(plugin.state, PluginState::Enabled, "{}", plugin.id);
        // 组件返回的错误算在宿主名下，看得出是哪一个。
        // An error a component returned counts towards the host and names the component.
        if plugin.id == "wasm_host" {
            assert_eq!(plugin.errors, 1, "{}", plugin.last_error);
            assert!(
                plugin.last_error.starts_with("wasm.invalid (1): "),
                "{}",
                plugin.last_error
            );
        }
    }
}

#[test]
fn a_command_another_guest_holds_is_refused() {
    let _turn = one_world();
    let plugins = Plugins::new();
    plugins.guest("guard", None).guest("rival", None);
    let mut world = plugins.world(Mode::Lockstep);
    let alice = world.join("Alice").unwrap();
    world.tick(2);
    world.take_output(alice);

    // 先装的 guard 占着 /hello；rival 的登记被拒绝，自己的命令照常登记。
    // guard loaded first and holds /hello; rival's registration is refused while its own
    // command registers.
    assert!(world.command(alice, "/hello"));
    assert!(world.command(alice, "/rival"));
    world.tick(2);
    assert_eq!(
        messages(&mut world, alice),
        [
            "Hello!",
            "hello Err(Status(8)), visits 1, note Some(\"visit 1 ✓\"), seen 1, kills false"
        ]
    );
    assert!(world.command(alice, "/rival"));
    world.tick(2);
    assert_eq!(
        messages(&mut world, alice),
        ["hello Err(Status(8)), visits 2, note Some(\"visit 2 ✓\"), seen 2, kills false"]
    );
    assert!(matches!(
        world.inventory_slot(alice, 1),
        Some(Item { count: 2, .. })
    ));
    let host = world
        .plugins()
        .into_iter()
        .find(|plugin| plugin.id == "wasm_host")
        .unwrap();
    assert_eq!(host.state, PluginState::Enabled);
    assert!(host.commands.iter().any(|command| command == "hello"));
    assert!(host.commands.iter().any(|command| command == "rival"));
}
