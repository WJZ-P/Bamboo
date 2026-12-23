//! These tests use release components and the real wasm_host dynamic library.
use bamboo_plugin::abi;
use bamboo_plugin_test::Mode;
use bamboo_wasm_host_tests::{Plugins, guest_stats, messages, one_world};
use mc_bamboo_plugin::{Lease, LoginCheck};

#[test]
fn network_replies_channels_and_permissions_are_component_specific() {
    let _turn = one_world();
    let plugins = Plugins::new();
    plugins.guest("gateway", None);
    let hooks = mc_bamboo_plugin::discover(&plugins.path()).expect("plugins");
    hooks.enable();
    assert!(hooks.plugins().iter().any(|p| p.id() == "wasm.gateway"));
    assert!(hooks.tracks_channel("bamboo", "gate"));
    let uuid = abi::Uuid { high: 1, low: 2 };
    let lease = Lease::default();
    assert_eq!(
        hooks.pre_login(uuid, "Alice", "localhost", &lease),
        LoginCheck::Allow
    );
    assert_eq!(
        hooks.pre_login(uuid, "Blocked", "localhost", &lease),
        LoginCheck::Deny(r#"{"text":"Denied by gateway"}"#.to_owned())
    );
    let ping = || {
        hooks.server_list(
            "{}".to_owned(),
            &|_, _, reply| {
                serde_json::from_str::<serde_json::Value>(reply).ok()?;
                Some(reply.to_owned())
            },
            &lease,
        )
    };
    assert_eq!(ping().as_deref(), Some(r#"{"motd":"ready"}"#));
    hooks.plugin_message(10, "bamboo:other", &[0, 255, 1], &mut (), None);
    assert_eq!(ping().as_deref(), Some(r#"{"motd":"ready"}"#));
    hooks.plugin_message(10, "bamboo:gate", &[0, 255, 1], &mut (), None);
    assert_eq!(ping().as_deref(), Some(r#"{"motd":"message"}"#));
    assert_eq!(hooks.permission_level("gate.enter"), Some(3));
    assert!(hooks.allows(10, uuid, "Alice", 0, 0, "gate.enter"));
    assert!(!hooks.allows(10, uuid, "Bob", 4, 0, "gate.enter"));
    assert!(hooks.prepare_dev_restart().unwrap());
    hooks.disable();
    drop(hooks);
    let state = plugins.path().join(".dev-state/wasm.gateway.bin");
    assert_eq!(std::fs::read(&state).unwrap(), [1]);
    let hooks = mc_bamboo_plugin::discover(&plugins.path()).unwrap();
    hooks.enable();
    assert!(!state.exists());
    assert_eq!(
        hooks
            .server_list("{}".into(), &|_, _, reply| Some(reply.into()), &lease)
            .as_deref(),
        Some(r#"{"motd":"message"}"#)
    );
    hooks.disable();
    assert!(!state.exists());
}

/// 只有一个实例的封禁组件，很多人同时登录：排不上队也不能当成查过了，正常的人也不误拒。
/// 查出错的只拒绝那一次，组件停用以后谁也不放行。
/// A ban list with a single instance and many logins at once: waiting for the instance never
/// counts as having been checked, and nobody else is refused by mistake. Once the component is
/// disabled nobody gets in. One that goes wrong refuses that login only.
#[test]
fn a_single_instance_checks_every_login_of_a_crowd() {
    let _turn = one_world();
    let plugins = Plugins::new();
    // 一次大约一毫秒。 / About a millisecond each.
    plugins.guest("gateway", Some("turns = 1000000"));
    let hooks = mc_bamboo_plugin::discover(&plugins.path()).expect("plugins");
    hooks.enable();
    let check = |name: &str| {
        let uuid = abi::Uuid { high: 1, low: 2 };
        hooks.pre_login(uuid, name, "localhost", &Lease::default())
    };
    let started = std::time::Instant::now();
    std::thread::scope(|scope| {
        for thread in 0..32 {
            let check = &check;
            scope.spawn(move || {
                for round in 0..20 {
                    let banned = (thread + round) % 2 == 0;
                    let answer = check(if banned { "Blocked" } else { "Alice" });
                    let expected = if banned {
                        LoginCheck::Deny(r#"{"text":"Denied by gateway"}"#.to_owned())
                    } else {
                        LoginCheck::Allow
                    };
                    assert_eq!(answer, expected, "thread {thread}, round {round}");
                }
            });
        }
    });
    println!("640 checks took {:?}", started.elapsed());
    // 出一次错换个实例接着查。 / After one fault a new instance goes on checking.
    let refused = |name: &str| {
        let answer = check(name);
        assert!(
            matches!(&answer, LoginCheck::Unfinished { plugin, .. } if plugin == "wasm.gateway"),
            "{name}: {answer:?}"
        );
    };
    refused("Crash");
    assert_eq!(check("Alice"), LoginCheck::Allow);
    for _ in 0..5 {
        refused("Crash");
    }
    refused("Alice");
    hooks.disable();
}

#[test]
fn two_components_have_separate_accounts_services_and_entity_controls() {
    let _turn = one_world();
    for mode in [Mode::Lockstep, Mode::ParallelIslands(2)] {
        let plugins = Plugins::new();
        plugins.guest("parity", None).guest("peer", None);
        let mut w = plugins.world(mode);
        let p = w.join("Alex").unwrap();
        let _other = w.join("Other").unwrap();
        w.move_player(p, [8.5, -60., 4.5], true);
        for z in 7..=9 {
            for y in -60..=-59 {
                assert!(w.set_block([8, y, z], "minecraft:stone"));
            }
        }
        for cmd in [
            "parity spawn",
            "parity equip",
            "peer order",
            "parity reply",
            "peer receipt",
            "parity fire",
            "parity result",
        ] {
            if cmd == "parity fire" {
                w.tick(130)
            }
            assert!(w.command(p, cmd));
            w.tick(3);
            let expected = cmd.split_once(' ').unwrap().1;
            let output = messages(&mut w, p);
            assert!(
                output.iter().any(|m| m == expected),
                "{mode:?}: {cmd} got {output:?}, parity {}, peer {}",
                guest_stats(&w, "parity"),
                guest_stats(&w, "peer")
            );
        }
        assert!(w.command(p, "peer async"));
        let mut delivered = false;
        for _ in 0..100 {
            w.tick(1);
            if messages(&mut w, p).iter().any(|m| m == "async-complete") {
                delivered = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert!(
            delivered,
            "async result did not reach main: {}",
            guest_stats(&w, "peer")
        );
        assert!(w.command(p, "peer menu"));
        w.tick(3);
        assert!(
            messages(&mut w, p).iter().any(|m| m == "menu"),
            "{}",
            guest_stats(&w, "peer")
        );
        assert!(w.command(p, "peer fail"));
        w.tick(3);
        assert_eq!(guest_stats(&w, "peer")["state"], "disabled");
        assert!(w.command(p, "parity cleanup"));
        w.tick(3);
        assert!(
            messages(&mut w, p).iter().any(|m| m == "cleanup"),
            "{}",
            guest_stats(&w, "parity")
        );
    }
}
