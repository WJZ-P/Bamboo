//! 1.4 的接口从组件里调一遍，单岛和两座岛各跑一次；共用的数据、合岛和旧 SDK 编的组件。
//! Every kind of 1.4 call made from a component, on one island and on several; shared data, merging
//! islands and a component built with an earlier SDK.
use bamboo_plugin_test::{Click, ContainerInput, Face, Mode, Output};
use bamboo_wasm_host_tests::{
    Plugins, expect, guest_stats, loaded, logs, messages, one_world, run,
};

const MODES: [Mode; 2] = [Mode::Lockstep, Mode::ParallelIslands(2)];

#[test]
fn a_component_uses_what_1_4_added() {
    let _turn = one_world();
    logs();
    for mode in MODES {
        let plugins = Plugins::new();
        plugins.guest("modern", None).guest("solo", None);
        let mut w = plugins.world(mode);
        let alice = w.join("Alice").unwrap();
        let _bob = w.join("Bob").unwrap();
        w.tick(5);
        assert_eq!(run(&mut w, alice, "modern kit"), ["kit 64 0"]);
        assert_eq!(run(&mut w, alice, "modern feedback"), ["feedback"]);
        assert!(w.command(alice, "modern build"));
        expect(&mut w, alice, "built true", 5);
        expect(&mut w, alice, "placed", 100);
        assert!(w.command(alice, "modern wait"));
        expect(&mut w, alice, "loaded", 400);
        assert_eq!(run(&mut w, alice, "modern outside"), ["outside 2"]);
        let stats = guest_stats(&w, "modern");
        assert_eq!(
            (&stats["state"], &stats["faults"]),
            (&"enabled".into(), &0.into()),
            "{stats}"
        );

        // 窗口：打开、点、换格、关。 / A window opened, clicked, changed and closed.
        w.take_output(alice);
        assert!(w.command(alice, "modern window"));
        w.tick(2);
        let output = w.take_output(alice);
        let opened = output.iter().find_map(|output| match output {
            Output::MenuContent {
                container, state, ..
            } if *container > 0 => Some((*container, *state)),
            _ => None,
        });
        let (container, state) = opened.unwrap_or_else(|| panic!("{output:?}"));
        assert!(w.click_slot(alice, container, state, 4, 0, ContainerInput::Pickup));
        w.tick(2);
        assert_eq!(messages(&mut w, alice), ["clicked 4", "closed 2"]);

        // 只听自己圈的地方；进出都有事件。 / Heard only inside its region, with crossings.
        let [x, y, z] = w.position(alice).unwrap().map(|v| v.floor() as i32);
        assert_eq!(run(&mut w, alice, "modern claim"), ["claimed"]);
        w.tick(3);
        for (at, heard) in [([x - 1, y - 1, z], false), ([x + 2, y - 1, z], true)] {
            assert!(w.click_block(alice, at, Face::Up, Click::Right));
            w.tick(2);
            let heard_now = messages(&mut w, alice).contains(&"inside 7".to_owned());
            assert_eq!(heard_now, heard, "{at:?}");
        }
        assert!(w.command(alice, "modern hop"));
        w.tick(3);
        let mut seen = messages(&mut w, alice);
        for _ in 0..20 {
            w.tick(1);
            seen.extend(messages(&mut w, alice));
        }
        for line in ["teleported by a plugin", "crossed 77 1", "hopped"] {
            assert!(seen.iter().any(|m| m == line), "{line}: {seen:?}");
        }
    }
    let lines = logs();
    for line in ["[modern] started 1 times", "[modern] a warning"] {
        assert!(lines.iter().any(|l| l.contains(line)), "{line}: {lines:?}");
    }
}

/// 同步服务：别的组件、装载以后才发布的、正忙的单实例；叫不进去的权限提供者算没有意见。
/// Synchronous services: another component's, one published after loading, a busy single instance;
/// and a permission provider that cannot be entered counts as having no opinion.
#[test]
fn services_and_permissions_reach_components() {
    let _turn = one_world();
    for mode in MODES {
        let plugins = Plugins::new();
        plugins.guest("modern", None).guest("solo", None);
        let mut w = plugins.world(mode);
        let alice = w.join("Alice").unwrap();
        w.tick(5);
        for (command, answer) in [
            ("modern call solo.echo hi", r#"answer Ok("solo hi")"#),
            (
                "modern call modern.echo hi",
                r#"answer Ok("wasm.modern 11 hi")"#,
            ),
            ("modern call modern.echo refuse", "answer Err(Status(8))"),
            ("modern call nobody.home hi", "answer Err(Status(4))"),
            ("modern publish", r#"Ok("wasm.modern 12 x")"#),
            ("modern nodes", "nodes true false true"),
            ("solo self", "Err(Status(10)) true false"),
        ] {
            assert_eq!(run(&mut w, alice, command), [answer], "{command}");
        }
        assert_eq!(guest_stats(&w, "solo")["faults"], 0);
    }
}

/// 各实例的内存不互通，计数和名单却一个不少；重启以后只剩存盘的。
/// Instances share no memory, yet the count and the list miss nothing; a restart leaves only what
/// was saved.
#[test]
fn shared_data_is_one_for_all_instances() {
    let _turn = one_world();
    logs();
    let plugins = Plugins::new();
    plugins.guest("modern", None);
    let mut w = plugins.world(Mode::ParallelIslands(4));
    let players: Vec<_> = (0..4).map(|n| w.join(&format!("P{n}")).unwrap()).collect();
    w.tick(5);
    for _ in 0..25 {
        for &player in &players {
            assert!(w.command(player, "modern count"));
        }
        w.tick(25);
    }
    assert!(guest_stats(&w, "modern")["live"].as_u64().unwrap() > 1);
    // 启用时还加过一次。 / Enabling added one more.
    assert_eq!(run(&mut w, players[0], "modern total"), ["total 101 100"]);
    drop(w);

    let started = |times: u32| {
        let world = plugins.save();
        let hooks = mc_bamboo_plugin::discover_for_world(&plugins.path(), Some(&world), false)
            .hooks
            .expect("plugins");
        hooks.enable();
        hooks.disable();
        let lines = logs();
        let line = format!("started {times} times");
        assert!(lines.iter().any(|l| l.contains(&line)), "{lines:?}");
    };
    started(1);
    started(2);
    let file = mc_bamboo_plugin::world_directory(&plugins.save(), "wasm.modern").join("store.bin");
    let mut bytes = std::fs::read(&file).expect("saved data");
    // 坏了的留着备查，从头开始。 / A damaged file is kept aside and counting starts over.
    *bytes.last_mut().unwrap() ^= 1;
    std::fs::write(&file, &bytes).unwrap();
    started(1);
    let aside = std::fs::read_dir(file.parent().unwrap())
        .unwrap()
        .flatten()
        .filter(|entry| entry.file_name().to_string_lossy().contains("broken"))
        .count();
    assert_eq!(aside, 1);
}

#[test]
fn merging_islands_asks_the_component() {
    let _turn = one_world();
    let plugins = Plugins::new();
    plugins.guest("modern", None);
    let mut w = plugins.world(Mode::ParallelIslands(2));
    let (alice, bob) = (w.join("Alice").unwrap(), w.join("Bob").unwrap());
    w.tick(5);
    assert_ne!(w.island(alice), w.island(bob));
    run(&mut w, alice, "modern mark 100");
    run(&mut w, bob, "modern mark 20");
    let apart = w.position(bob).unwrap()[0] - w.position(alice).unwrap()[0];
    run(
        &mut w,
        alice,
        &format!("modern bridge {}", apart as i32 / 32),
    );
    for _ in 0..400 {
        for player in [alice, bob] {
            let at = w.position(player).unwrap();
            w.move_player(player, at, true);
        }
        w.tick(1);
        if w.island(alice) == w.island(bob) {
            break;
        }
    }
    assert_eq!(w.island(alice), w.island(bob));
    assert_eq!(run(&mut w, bob, "modern read"), ["mark 120"]);
}

/// 已发布的 SDK 编的组件原样装上，改过记录的事件照旧收得到。
/// A component built with a released SDK loads as it is and still gets the events whose records
/// changed.
#[test]
fn a_component_built_for_1_3_still_works() {
    let _turn = one_world();
    logs();
    for mode in MODES {
        let plugins = Plugins::new();
        plugins
            .sample("1.3.0", "veteran", "40")
            .guest("modern", None);
        let mut w = plugins.world(mode);
        let alice = w.join("Alice").unwrap();
        w.tick(5);
        assert!(loaded(&w, "veteran"));
        assert_eq!(run(&mut w, alice, "veteran visit"), ["visit 41 1"]);
        assert_eq!(run(&mut w, alice, "veteran visit"), ["visit 42 2"]);
        assert_eq!(run(&mut w, alice, "vet hello"), ["word hello"]);
        assert_eq!(run(&mut w, alice, "veteran rays"), ["rays 64"]);
        assert_eq!(run(&mut w, alice, "veteran ticket"), ["ticket true"]);
        let opened = run(&mut w, alice, "veteran chest");
        assert_eq!(opened, ["open 0"]);
        // 旧 SDK 的箱子没有事件说关了，这里由玩家自己关。 / The player closes it.
        assert!(w.command(alice, "veteran hop"));
        let mut seen = Vec::new();
        for _ in 0..20 {
            w.tick(1);
            seen.extend(messages(&mut w, alice));
        }
        for line in ["teleport 2 5", "task 41"] {
            assert!(seen.iter().any(|m| m == line), "{line}: {seen:?}");
        }
        let stats = guest_stats(&w, "veteran");
        assert_eq!(
            (&stats["state"], &stats["faults"]),
            (&"enabled".into(), &0.into()),
            "{stats}"
        );
    }
    let lines = logs();
    let wrong: Vec<_> = lines
        .iter()
        .filter(|line| line.starts_with("ERROR"))
        .collect();
    assert!(wrong.is_empty(), "{wrong:?}");
}
