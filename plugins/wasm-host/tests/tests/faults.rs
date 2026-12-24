//! 故障隔离：死循环、trap 只丢掉出事的那个实例，一分钟里太多次才停用那个 guest；同时装着的其他
//! guest、原生插件和 `wasm_host` 自己照常工作。
//! Fault isolation: an endless loop or a trap discards just that instance, and only too many within
//! a minute disable the guest; the others, a native plugin and `wasm_host` itself carry on.
use bamboo_plugin::abi;
use bamboo_plugin_test::{Click, EventOutcome, Face, Item, Mode, Player, World};
use bamboo_wasm_host_tests::{
    Plugins, expect, guest_stats, loaded, logs, messages, native_guard, one_world, run,
};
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
fn a_failing_guest_goes_on_with_a_new_instance() {
    let _turn = one_world();
    logs();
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
    // 日志说清超了什么、在哪个函数里。 / The log tells what was exceeded and in which function.
    let fault = |what: &str| {
        let lines = logs();
        let found = lines.iter().find(|line| line.contains(what));
        found
            .unwrap_or_else(|| panic!("no {what:?} in {lines:?}"))
            .clone()
    };
    let line = fault("guest spin: on-player-chat interrupted after exceeding its 5 ms budget");
    assert!(line.contains("spin::Faulty"), "{line}");
    assert!(
        line.contains("(1 of 5 faults allowed per minute)"),
        "{line}"
    );
    assert_eq!(state(&world, "spin"), ("enabled".into(), String::new()));
    assert_eq!(guest_stats(&world, "spin")["faults"], 1);

    let (heard, cancelled, _) = say(&mut world, alice, "trap");
    assert_eq!(
        heard,
        [
            "invalid heard trap",
            "spin heard trap",
            "trap is about to fail"
        ]
    );
    assert!(!cancelled);
    let line = fault("guest trap: on-player-chat trapped: ");
    assert!(line.contains("trap::Faulty"), "{line}");
    assert_eq!(state(&world, "trap"), ("enabled".into(), String::new()));

    // 返回约定外的值只算这一次没做成：取消位丢掉，组件没有停用。
    // A value outside the contract fails that call only: the cancelled flag is dropped and
    // the guest stays enabled.
    let (heard, cancelled, _) = say(&mut world, alice, "invalid");
    assert_eq!(
        heard,
        [
            "invalid is about to fail",
            "spin heard invalid",
            "trap heard invalid"
        ]
    );
    assert!(!cancelled);

    // 一分钟里第六次才停用，之后不再被调用。
    // The sixth within a minute disables it, and it is not called again.
    for time in 2..=6 {
        assert_eq!(state(&world, "trap").0, "enabled", "before fault {time}");
        world.tick(60);
        say(&mut world, alice, "trap");
    }
    let (trap, reason) = state(&world, "trap");
    assert_eq!(trap, "disabled");
    assert!(
        reason.starts_with("6 faults within a minute, the last one: on-player-chat trapped"),
        "{reason}"
    );
    let (heard, _, _) = say(&mut world, alice, "bye");
    assert_eq!(heard, ["invalid heard bye", "spin heard bye"]);

    // 其余 guest 照常工作。 / The other guests keep working.
    for guest in ["quiet", "rival", "invalid", "spin"] {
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
            // spin 一次、trap 五次（第六次是停用）、invalid 一次。
            // One of spin, five of trap (the sixth disabled it), one of invalid.
            assert_eq!(plugin.errors, 7, "{}", plugin.last_error);
            assert_eq!(plugin.stopped_components, 1);
            assert!(
                plugin
                    .last_error
                    .contains("wasm.trap (5): the component stopped in "),
                "{}",
                plugin.last_error
            );
            assert!(
                plugin.last_error.contains("wasm.invalid (1): "),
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

/// 单实例的组件换了实例，内存从头来；越界和无限递归都说得出在哪个函数。
/// A single-instance guest starts over with fresh memory; an index out of bounds and endless
/// recursion both name their function.
#[test]
fn a_single_guest_starts_over_after_a_fault() {
    let _turn = one_world();
    logs();
    let plugins = Plugins::new();
    plugins.guest("solo", None);
    let mut w = plugins.world(Mode::Lockstep);
    let alice = w.join("Alice").unwrap();
    w.tick(2);
    assert_eq!(run(&mut w, alice, "solo visit"), ["visit 1"]);
    assert_eq!(run(&mut w, alice, "solo visit"), ["visit 2"]);
    run(&mut w, alice, "solo panic");
    let lines = logs();
    let has = |lines: &[String], parts: &[&str]| {
        lines
            .iter()
            .any(|line| parts.iter().all(|part| line.contains(part)))
    };
    assert!(has(&lines, &["ERROR", "index out of bounds"]), "{lines:?}");
    let parts = [
        "guest solo: on-command trapped",
        "solo::Solo",
        "everything it kept in memory is gone, and the new one runs `load` but not `enable`",
    ];
    assert!(has(&lines, &parts), "{lines:?}");
    assert_eq!(run(&mut w, alice, "solo visit"), ["visit 1"]);
    run(&mut w, alice, "solo sink");
    let lines = logs();
    let parts = ["solo::sink (", "this looks like endless recursion"];
    assert!(has(&lines, &parts), "{lines:?}");
    assert_eq!(run(&mut w, alice, "solo visit"), ["visit 1"]);
    let stats = guest_stats(&w, "solo");
    assert_eq!(
        (&stats["state"], &stats["faults"]),
        (&"enabled".into(), &2.into())
    );
}

/// 只有出事的实例知道的结构模板由宿主替它放掉，不占着 256 份的名额；停用时也放。
/// Structures only the failed instance knew are freed by the host instead of filling the 256 a
/// plugin may hold; disabling frees them too.
#[test]
fn structures_of_a_lost_instance_are_freed() {
    let _turn = one_world();
    for mode in [Mode::Lockstep, Mode::ParallelIslands(2)] {
        let plugins = Plugins::new();
        plugins.guest("solo", None);
        let mut w = plugins.world(mode);
        let (alice, _bob) = (w.join("Alice").unwrap(), w.join("Bob").unwrap());
        w.tick(5);
        let held = |w: &World| guest_stats(w, "solo")["structures"].as_u64().unwrap();
        for _ in 0..2 {
            for round in 1..=4 {
                let answer = run(&mut w, alice, "solo hoard");
                assert_eq!(answer, [format!("holding {}", 39 * round)]);
                // 命令发得太快会被踢。 / Commands in quick succession get a player kicked.
                w.tick(18);
            }
            assert_eq!(held(&w), 156);
            run(&mut w, alice, "solo panic");
            assert_eq!(held(&w), 0);
        }
        run(&mut w, alice, "solo hoard");
        assert_eq!(held(&w), 39);
        run(&mut w, alice, "solo quit");
        assert_eq!((state(&w, "solo").0.as_str(), held(&w)), ("disabled", 0));
    }
}

/// 一次往标准输出塞几十兆要被拒绝，不能占着岛的线程慢慢写。
/// Tens of megabytes at standard output in one write are refused instead of holding the island's thread.
#[test]
fn a_huge_write_to_standard_output_is_refused() {
    let _turn = one_world();
    logs();
    let plugins = Plugins::new();
    plugins.guest("flood", None);
    let mut w = plugins.world(Mode::Lockstep);
    let alice = w.join("Alice").unwrap();
    w.tick(2);
    assert_eq!(run(&mut w, alice, "flood 4096"), ["wrote true"]);
    let started = Instant::now();
    let answer = run(&mut w, alice, "flood 40000000");
    assert!(
        !answer.iter().any(|line| line.contains("wrote")),
        "{answer:?}"
    );
    assert!(started.elapsed() < Duration::from_secs(5));
    let lines = logs();
    let what = "more than 4096 bytes in one write";
    assert!(lines.iter().any(|line| line.contains(what)), "{lines:?}");
    assert_eq!(run(&mut w, alice, "flood 10"), ["wrote true"]);
}

/// 占着唯一实例的回调卡在很久的宿主调用里时，别的岛上的事件加起来只白等一回。
/// While the only instance sits in a long host call, the events of another island wait in vain just
/// once altogether.
#[test]
fn one_long_callback_does_not_stall_every_event_elsewhere() {
    let _turn = one_world();
    let plugins = Plugins::new();
    plugins.guest("solo", None);
    let mut w = plugins.world(Mode::ParallelIslands(2));
    let (alice, bob) = (w.join("Alice").unwrap(), w.join("Bob").unwrap());
    w.tick(5);
    assert_ne!(w.island(alice), w.island(bob));
    let under = |w: &World, player| {
        let [x, y, z] = w.position(player).unwrap().map(|v| v.floor() as i32);
        [x, y - 1, z]
    };
    let (hers, his) = (under(&w, alice), under(&w, bob));
    // 两座岛要碰巧撞上，多试几次。 / The islands must happen to overlap, so try a few times.
    for _ in 0..20 {
        let before = guest_stats(&w, "solo");
        run(&mut w, alice, "solo hold");
        assert!(w.click_block(alice, hers, Face::Up, Click::Right));
        for _ in 0..40 {
            assert!(w.click_block(bob, his, Face::Up, Click::Right));
        }
        expect(&mut w, alice, "held", 5);
        let after = guest_stats(&w, "solo");
        let grown = |name: &str| after[name].as_u64().unwrap() - before[name].as_u64().unwrap();
        let (skipped, waited) = (grown("timeouts"), grown("wait_nanos"));
        println!("{skipped} skipped after {waited} ns");
        if skipped >= 10 {
            assert!(waited < skipped * 2_500_000, "{skipped} in {waited} ns");
            return;
        }
    }
    panic!("the islands never overlapped");
}

/// 返回 PANICKED 是主动要求停用。 / Returning PANICKED asks to be disabled.
#[test]
fn a_guest_can_ask_to_be_disabled() {
    let _turn = one_world();
    let plugins = Plugins::new();
    plugins.guest("solo", None);
    let mut w = plugins.world(Mode::Lockstep);
    let alice = w.join("Alice").unwrap();
    w.tick(2);
    run(&mut w, alice, "solo quit");
    let (solo, reason) = state(&w, "solo");
    assert_eq!(solo, "disabled");
    assert_eq!(reason, "on-command returned PANICKED");
}

/// 装不上的组件在统计里留着原因。 / Components that did not load stay listed with the reason.
#[test]
fn a_component_that_did_not_load_is_listed_with_its_reason() {
    let _turn = one_world();
    let plugins = Plugins::new();
    plugins
        .guest_as("quiet", "renamed", None)
        .guest_as("quiet", "Bad-Name", None)
        .guest("inspect", Some("nonsense"));
    std::fs::write(
        plugins.path().join("wasm_host/plugins/junk.wasm"),
        "not wasm",
    )
    .unwrap();
    let w = plugins.world(Mode::Lockstep);
    for (id, reason) in [
        ("renamed", "does not match the file name"),
        ("Bad-Name", "the file name must use lowercase letters"),
        ("inspect", "load returned INVALID (5)"),
        ("junk", ""),
    ] {
        assert!(!loaded(&w, id), "{id}");
        let (state, why) = state(&w, id);
        assert_eq!(state, "failed", "{id}");
        assert!(!why.is_empty() && why.contains(reason), "{id}: {why}");
    }
}

/// 不用 SDK、只写了几个导出的组件照样能用，缺的只是登记不了，日志说缺哪个。
/// A component without the SDK and with just a few exports works; what it lacks cannot be
/// registered and the log names it.
#[test]
fn a_component_with_few_exports_works() {
    let _turn = one_world();
    logs();
    let plugins = Plugins::new();
    plugins.guest("tiny", None);
    let mut w = plugins.world(Mode::Lockstep);
    let alice = w.join("Alice").unwrap();
    w.tick(2);
    assert!(w.chat(alice, "hi"));
    expect(&mut w, alice, "tiny heard hi Err(6)", 5);
    let lines = logs();
    for name in [
        "on-block-break",
        "on-command",
        "permission-check",
        "on-service-call",
        "on-islands-merged",
        "on-task",
    ] {
        let quoted = format!("`{name}`");
        assert!(
            lines.iter().any(|line| line.contains(&quoted)),
            "{name}: {lines:?}"
        );
    }
}
