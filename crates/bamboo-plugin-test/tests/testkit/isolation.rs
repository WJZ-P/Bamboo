//! 几个测试在一个进程里并行。 / Tests running in parallel within one process.
use crate::probe;
use bamboo_plugin::{Plugin, Registrar, Status, export_plugin};
use bamboo_plugin_test::World;
use std::sync::{
    Barrier,
    atomic::{AtomicUsize, Ordering::SeqCst},
};

/// 数自己同时在几个世界里。 / Counts how many worlds it is in at once.
static LIVE: AtomicUsize = AtomicUsize::new(0);

struct Counted;
impl Plugin for Counted {
    fn on_load(_: &Registrar) -> Result<Self, Status> {
        Ok(Self)
    }
    fn on_enable(&self) -> Status {
        assert_eq!(LIVE.fetch_add(1, SeqCst), 0, "in two worlds at once");
        Status::OK
    }
    fn on_disable(&self) -> Status {
        LIVE.fetch_sub(1, SeqCst);
        Status::OK
    }
}
export_plugin!(Counted, static_when = test);

#[test]
fn tests_sharing_a_plugin_take_turns() {
    std::thread::scope(|scope| {
        for _ in 0..6 {
            scope.spawn(|| {
                let mut world = World::open("counted", bamboo_plugin_v1);
                world.join("Alice").unwrap();
                world.tick(20);
            });
        }
    });
    assert_eq!(LIVE.load(SeqCst), 0);
}

#[test]
fn a_second_world_with_the_same_plugin_is_an_error() {
    let first = World::open("probe", probe::bamboo_plugin_v1);
    for id in ["probe", "other_name"] {
        let error = World::builder()
            .plugin(id, probe::bamboo_plugin_v1)
            .build()
            .err()
            .unwrap();
        assert!(
            error.contains("already in another world opened by this test"),
            "{error}"
        );
    }
    let twice = World::builder()
        .plugin("a", bamboo_plugin_v1)
        .plugin("b", bamboo_plugin_v1)
        .build();
    assert_eq!(twice.err().unwrap(), "b: added to this world twice");
    drop(first);
    drop(World::open("probe", probe::bamboo_plugin_v1));
}

mod left {
    use super::*;
    struct Left;
    impl Plugin for Left {
        fn on_load(_: &Registrar) -> Result<Self, Status> {
            Ok(Self)
        }
    }
    export_plugin!(Left, static_when = test);
}
mod right {
    use super::*;
    struct Right;
    impl Plugin for Right {
        fn on_load(_: &Registrar) -> Result<Self, Status> {
            Ok(Self)
        }
    }
    export_plugin!(Right, static_when = test);
}

#[test]
fn different_plugins_run_at_the_same_time() {
    let both = Barrier::new(2);
    std::thread::scope(|scope| {
        for (id, entry) in [
            ("left", left::bamboo_plugin_v1 as bamboo_plugin_test::Entry),
            ("right", right::bamboo_plugin_v1),
        ] {
            let both = &both;
            scope.spawn(move || {
                let mut world = World::open(id, entry);
                // 两个世界都开着才过得去。 / Only passes with both worlds open.
                both.wait();
                let alice = world.join("Alice").unwrap();
                world.console(&format!("tellraw Alice \"{id}\""));
                both.wait();
                assert_eq!(world.lines(alice).last().unwrap(), id);
            });
        }
    });
}
