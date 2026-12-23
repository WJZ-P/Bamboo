//! 插件出错、装不上、卡住，还有玩家被踢。 / Plugins that err, do not load or hang, and kicks.
use crate::{probe, probed};
use bamboo_plugin::{Api, Plugin, Registrar, Status, abi, export_plugin};
use bamboo_plugin_test::{Mode, World};
use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    sync::atomic::Ordering::Relaxed,
    time::Duration,
};

/// 测试会怎样失败。 / How a test would fail.
fn failure(test: impl FnOnce()) -> String {
    let panic = catch_unwind(AssertUnwindSafe(test)).expect_err("this should have failed");
    panic
        .downcast_ref::<String>()
        .expect("a formatted message")
        .clone()
}

/// 两种模式各开一个探针世界。 / A probe world in each mode.
fn worlds(mut test: impl FnMut(World)) {
    for mode in [Mode::Lockstep, Mode::ParallelIslands(2)] {
        let builder = World::builder().plugin("probe", probe::bamboo_plugin_v1);
        test(
            builder
                .mode(mode)
                .hang_limit(Duration::from_secs(2))
                .build()
                .unwrap(),
        );
    }
}

#[test]
fn an_error_nobody_looked_at_fails_the_test_and_says_which_call() {
    worlds(|mut world| {
        let text = failure(move || {
            let alice = world.join("Alice").unwrap();
            world.run(alice, "probe:do missing");
        });
        assert!(text.contains("plugin `probe` returned 1 error"), "{text}");
        assert!(text.contains("message returned"), "{text}");
        assert!(text.contains("expect_failures"), "{text}");
    });
}

#[test]
fn a_panicking_plugin_fails_the_test_and_its_logs_are_there() {
    worlds(|mut world| {
        let alice = world.join("Alice").unwrap();
        world.run(alice, "probe:do log saved 3 homes");
        let logs = world.logs();
        assert!(
            logs.iter()
                .any(|log| log.own && log.text == "saved 3 homes"),
            "{logs:?}"
        );
        assert!(logs.iter().any(|log| log.level == "DEBUG"), "{logs:?}");
        world.run(alice, "probe:do panic");
        let failures = world.failures();
        assert_eq!(failures.len(), 1);
        assert!(
            failures[0]
                .disabled
                .as_ref()
                .unwrap()
                .contains("probe gives up"),
            "{failures:?}"
        );
        assert!(
            world
                .logs()
                .iter()
                .any(|log| !log.own && log.plugin == "probe")
        );
        let text = failure(move || drop(world));
        assert!(
            text.contains("was disabled") && text.contains("probe gives up"),
            "{text}"
        );
    });
}

#[test]
fn accepted_errors_pass_and_later_ones_do_not() {
    worlds(|mut world| {
        assert!(failure_text(|| _ = world.expect_failures()).contains("no plugin has failed"));
        let alice = world.join("Alice").unwrap();
        world.run(alice, "probe:do refuse");
        let failures = world.expect_failures();
        assert_eq!(
            (failures[0].plugin.as_str(), failures[0].errors),
            ("probe", 1)
        );
        assert!(failures[0].disabled.is_none());
        assert!(world.failures().is_empty());
        world.run(alice, "probe:do refuse");
        world.run(alice, "probe:do refuse");
        assert_eq!(world.failures()[0].errors, 2);
        world.restart();
        assert_eq!(
            world.failures()[0].errors,
            2,
            "errors before a restart still count"
        );
        world.expect_failures();
    });
}

fn failure_text(test: impl FnOnce()) -> String {
    let panic = catch_unwind(AssertUnwindSafe(test)).unwrap_err();
    match panic.downcast_ref::<&str>() {
        Some(text) => (*text).to_owned(),
        None => panic.downcast_ref::<String>().unwrap().clone(),
    }
}

#[test]
fn the_check_can_be_turned_off() {
    let builder = World::builder().plugin("probe", probe::bamboo_plugin_v1);
    let mut world = builder.allow_failures().build().unwrap();
    let alice = world.join("Alice").unwrap();
    world.run(alice, "probe:do refuse");
    assert_eq!(world.failures().len(), 1);
}

#[test]
fn waiting_in_vain_lists_what_was_seen_and_what_went_wrong() {
    worlds(|mut world| {
        let alice = world.join("Alice").unwrap();
        world.lines(alice);
        world.run(alice, "probe:do say almost");
        world.run(alice, "probe:do refuse");
        let text = failure(|| _ = world.expect_line(alice, "done"));
        assert!(text.contains(r#"Alice saw no line with "done""#), "{text}");
        assert!(
            text.contains("almost") && text.contains("plugin `probe` returned 1 error"),
            "{text}"
        );
        let text = failure(|| _ = world.wait_until("the moon falls", 3, |_| false));
        assert!(
            text.starts_with("the moon falls: still not so after 3 ticks"),
            "{text}"
        );
        world.expect_failures();
    });
}

#[test]
fn kicked_players_say_why() {
    worlds(|mut world| {
        let alice = world.join("Alice").unwrap();
        assert!(world.kicked(alice).is_none());
        world.run(alice, "probe:do kick Bad manners");
        world.tick(1);
        assert_eq!(world.kicked(alice).unwrap().plain(), "Bad manners");
        assert!(!world.chat(alice, "still here?"));
        let text = failure(|| world.swing(alice));
        assert_eq!(text, "Alice was kicked: Bad manners");
        let bob = world.join("Bob").unwrap();
        let at = world.position(bob).unwrap();
        world.move_player(bob, at, true);
        world.move_player(bob, at, true);
        world.tick(1);
        let text = failure(|| _ = world.run(bob, "probe:do say hi"));
        assert!(
            text.contains("Bob was kicked") && text.contains("at most one position"),
            "{text}"
        );
        let carol = world.join("Carol").unwrap();
        world.leave(carol);
        let text = failure(|| world.sneak(carol, true));
        assert!(text.contains("Carol has left this world"), "{text}");
        let other = World::builder().build().unwrap();
        assert!(failure_text(|| other.swing(carol)).contains("another world"));
    });
}

/// 装载时按环境变量出错的几种插件。 / Plugins failing in different ways while loading.
macro_rules! broken {
    ($name:ident, $load:expr, $enable:expr) => {
        mod $name {
            use super::*;
            struct Broken;
            impl Plugin for Broken {
                fn on_load(registrar: &Registrar) -> Result<Self, Status> {
                    let load: fn(Api) -> Result<(), Status> = $load;
                    registrar.logger().log(abi::LOG_WARN, "reading settings");
                    load(registrar.api()).map(|()| Self)
                }
                fn on_enable(&self) -> Status {
                    let enable: fn() -> Status = $enable;
                    enable()
                }
                fn on_disable(&self) -> Status {
                    Status::OK
                }
            }
            export_plugin!(Broken, static_when = test);
        }
    };
}
broken!(unloadable, |api| api.message(1, "too early"), || Status::OK);
broken!(unready, |_| Ok(()), || Status::REFUSED);
broken!(
    endless,
    |_| loop {
        std::thread::park()
    },
    || Status::OK
);
broken!(sleepy, |_| Ok(()), || loop {
    std::thread::park()
});

#[test]
fn a_plugin_that_does_not_load_is_named_with_the_reason() {
    let error = World::builder()
        .plugin("probe", probe::bamboo_plugin_v1)
        .plugin("unloadable", unloadable::bamboo_plugin_v1)
        .build()
        .err()
        .unwrap();
    assert!(error.starts_with("unloadable: on_load returned"), "{error}");
    assert!(error.contains("on_load can only register"), "{error}");
    assert!(error.contains("reading settings"), "{error}");
    let error = World::builder()
        .plugin("unready", unready::bamboo_plugin_v1)
        .build()
        .err()
        .unwrap();
    assert!(error.contains("plugin `unready` was disabled"), "{error}");
    // 前面那个没装成的世界把探针还回来了。 / The failed world gave the probe back.
    drop(World::open("probe", probe::bamboo_plugin_v1));
    extern "C" fn nothing() -> *const abi::PluginDescriptor {
        std::ptr::null()
    }
    let error = World::builder()
        .plugin("null", nothing)
        .build()
        .err()
        .unwrap();
    assert_eq!(error, "null: its entry returned a null pointer");
}

#[test]
fn hanging_while_loading_or_enabling_is_named() {
    let limit = Duration::from_millis(500);
    for (id, entry, stage) in [
        (
            "endless",
            endless::bamboo_plugin_v1 as bamboo_plugin_test::Entry,
            "endless on_load",
        ),
        ("sleepy", sleepy::bamboo_plugin_v1, "sleepy on_enable"),
    ] {
        let error = World::builder()
            .plugin(id, entry)
            .hang_limit(limit)
            .build()
            .err()
            .unwrap();
        assert!(
            error.contains(stage) && error.contains("did not return within"),
            "{error}"
        );
        assert!(error.contains(id), "{error}");
        let error = World::builder().plugin(id, entry).build().err().unwrap();
        assert!(error.contains("hanging inside a callback"), "{error}");
    }
}

/// 自己一个进程里的插件才能故意卡死：卡过的不会还回来。
/// A plugin of its own is needed to hang on purpose, for it is never given back.
mod stuck {
    use super::*;
    pub struct Stuck;
    impl Plugin for Stuck {
        fn on_load(registrar: &Registrar) -> Result<Self, Status> {
            registrar.event(abi::PLAYER_CHAT, abi::NORMAL, false, 0)?;
            Ok(Self)
        }
        fn on_enable(&self) -> Status {
            Status::OK
        }
        fn on_disable(&self) -> Status {
            Status::OK
        }
        fn on_event(&self, _: &mut bamboo_plugin::Event<'_>, _: u64) -> Result<(), Status> {
            loop {
                std::thread::park();
            }
        }
    }
    export_plugin!(Stuck, static_when = test);
}
mod stuck_apart {
    use super::*;
    export_plugin!(stuck::Stuck, static_when = test);
}

#[test]
fn a_hung_callback_fails_in_time_and_is_named() {
    for (id, entry, mode) in [
        (
            "stuck",
            stuck::bamboo_plugin_v1 as bamboo_plugin_test::Entry,
            Mode::Lockstep,
        ),
        (
            "stuck_apart",
            stuck_apart::bamboo_plugin_v1,
            Mode::ParallelIslands(2),
        ),
    ] {
        let begun = std::time::Instant::now();
        let builder = World::builder().plugin(id, entry).mode(mode);
        let mut world = builder.hang_limit(Duration::from_secs(1)).build().unwrap();
        let alice = world.join("Alice").unwrap();
        world.chat(alice, "hello");
        let text = failure(|| world.tick(1));
        assert!(
            text.contains("hung for 1s while ticking"),
            "{mode:?}: {text}"
        );
        assert!(
            text.contains(&format!("Not returned yet: {id} PlayerChat")),
            "{mode:?}: {text}"
        );
        assert!(
            begun.elapsed() < Duration::from_secs(20),
            "{:?}",
            begun.elapsed()
        );
        drop(world);
        let error = World::builder().plugin(id, entry).build().err().unwrap();
        assert!(error.contains("hanging inside a callback"), "{error}");
    }
}

/// 每次聊天睡一会儿。 / Sleeps a little on every chat line.
mod slow {
    use super::*;
    struct Slow;
    impl Plugin for Slow {
        fn on_load(registrar: &Registrar) -> Result<Self, Status> {
            registrar.event(abi::PLAYER_CHAT, abi::NORMAL, false, 0)?;
            Ok(Self)
        }
        fn on_event(&self, _: &mut bamboo_plugin::Event<'_>, _: u64) -> Result<(), Status> {
            std::thread::sleep(Duration::from_millis(700));
            Ok(())
        }
    }
    export_plugin!(Slow, static_when = test);
}

#[test]
fn slow_callbacks_and_long_runs_are_not_hangs() {
    let limit = Duration::from_secs(3);
    let builder = World::builder()
        .plugin("slow", slow::bamboo_plugin_v1)
        .hang_limit(limit);
    let mut world = builder.build().unwrap();
    let alice = world.join("Alice").unwrap();
    // 一次调用里推进得比期限久，每一刻都没超。
    // One call runs longer than the limit while no single tick does.
    world.chat(alice, "zzz");
    world.tick(1);
    let begun = std::time::Instant::now();
    world.tick(100);
    let each = begun.elapsed() / 100;
    world.tick((limit.as_nanos() * 5 / 4 / each.as_nanos().max(1)) as usize);
}

#[test]
fn background_work_is_waited_for() {
    probed(|world| {
        let alice = world.join("Alice").unwrap();
        probe::FINISH.store(false, Relaxed);
        world.run(alice, "probe:do async");
        world.tick(20);
        assert!(!world.heard(alice, "computed"));
        std::thread::spawn(|| {
            std::thread::sleep(Duration::from_millis(30));
            probe::FINISH.store(true, Relaxed);
        });
        world.settle_background();
        assert!(world.heard(alice, "computed"), "{:?}", world.lines(alice));
    });
}
