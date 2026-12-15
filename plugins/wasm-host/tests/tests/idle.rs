//! 没有回调时计时的时钟线程睡下去，下一次回调把它叫醒。
//! The clock thread sleeps while no callback runs and the next callback wakes it.
use bamboo_plugin_test::Mode;
use bamboo_wasm_host_tests::{Plugins, guest_stats, host_stats, one_world};
use std::{
    thread::sleep,
    time::{Duration, Instant},
};

fn clock(world: &bamboo_plugin_test::World) -> (u64, u64) {
    let stats = host_stats(world);
    (
        stats["clock_ticks"].as_u64().unwrap(),
        stats["clock_wakeups"].as_u64().unwrap(),
    )
}

#[test]
fn the_clock_sleeps_while_idle() {
    let _turn = one_world();
    let plugins = Plugins::new();
    plugins.guest("quiet", None);
    let mut world = plugins.world(Mode::Lockstep);
    let alice = world.join("Alice").unwrap();
    assert!(world.chat(alice, "hello"));
    world.tick(2);
    let calls = guest_stats(&world, "quiet")["calls"].as_u64().unwrap();

    // 服务器照常推进、没有 guest 回调：两秒多以后时钟停下。
    // The server keeps ticking with no guest callback; the clock stops after two seconds.
    let started = Instant::now();
    let (ticks, wakeups) = loop {
        let before = clock(&world);
        world.tick(1);
        sleep(Duration::from_millis(300));
        let after = clock(&world);
        if before == after {
            break after;
        }
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "the clock never stopped: {after:?}"
        );
    };
    println!(
        "the clock stopped {:?} after the last callback at tick {ticks}",
        started.elapsed()
    );
    sleep(Duration::from_secs(1));
    world.tick(20);
    assert_eq!(clock(&world), (ticks, wakeups));
    assert_eq!(guest_stats(&world, "quiet")["calls"], calls);

    // 下一次回调把它叫醒。 / The next callback wakes it.
    assert!(world.chat(alice, "again"));
    world.tick(2);
    sleep(Duration::from_millis(100));
    let (later, woken) = clock(&world);
    assert_eq!(woken, wakeups + 1);
    assert!(later > ticks, "{later} > {ticks}");
    assert_eq!(guest_stats(&world, "quiet")["calls"], calls + 1);
}
