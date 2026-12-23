//! 多个岛同时触发同一个 guest：在真实宿主路径上量取实例的等待。每名玩家各占一个岛，各岛由
//! 真实的线程同时推进，每刻每名玩家右键若干次。数字打印出来给报告用（`--nocapture`）。
//!
//! Several islands hitting one guest at once: measures instance borrowing on the real host
//! path. Every player owns an island, real threads tick the islands concurrently and every
//! player uses a block several times per tick. Numbers are printed for the report
//! (`--nocapture`).
use bamboo_plugin::abi;
use bamboo_plugin_test::{Click, Face, Mode};
use bamboo_wasm_host_tests::{Plugins, guest_stats, one_world};
use std::time::Instant;

const PLAYERS: usize = 8;
const TICKS: usize = 100;
const CLICKS: usize = 16;

/// 等待有界：看平均，不看最长的一次。时限是 5 毫秒，但机器被别的程序占满时，刚烧过 CPU 的线程
/// 会被系统晚几十毫秒才叫醒，最长的一次量的是系统调度。时限本身由下面「确实有调用放弃」守着。
/// Waits are bounded on average, not at the maximum. The limit is 5 ms, but on a machine kept
/// busy by other programs a thread that just burned CPU can be resumed tens of milliseconds
/// late, so the longest wait measures the scheduler. The limit itself is covered by the check
/// below that some calls gave up.
fn assert_waits_are_bounded(stats: &serde_json::Value) {
    let field = |name: &str| stats[name].as_u64().unwrap();
    let waits = field("waited") + field("timeouts");
    assert!(field("wait_nanos") <= 20_000_000 * waits, "{stats}");
}

fn measure(guest: &str, threads: usize, turns: u32, ticks: usize) -> serde_json::Value {
    let plugins = Plugins::new();
    plugins.guest(guest, Some(&format!("turns = {turns}")));
    let mut world = plugins.world(Mode::ParallelIslands(threads));
    let players: Vec<_> = (0..PLAYERS)
        .map(|index| world.join(&format!("P{index}")).unwrap())
        .collect();
    let under: Vec<[i32; 3]> = players
        .iter()
        .map(|&player| {
            let [x, y, z] = world.position(player).unwrap();
            [x.floor() as i32, y.floor() as i32 - 1, z.floor() as i32]
        })
        .collect();
    world.tick(2);
    world.take_events();
    let before = guest_stats(&world, guest)["calls"].as_u64().unwrap();
    let started = Instant::now();
    for _ in 0..ticks {
        for (&player, &at) in players.iter().zip(&under) {
            for _ in 0..CLICKS {
                assert!(world.click_block(player, at, Face::Up, Click::Right));
            }
        }
        world.tick(1);
    }
    world.tick(2);
    let elapsed = started.elapsed();
    let events = world.take_events();
    let uses = events
        .iter()
        .filter(|event| event.kind == abi::USE_BLOCK)
        .count();
    let cancelled = events.iter().filter(|event| event.cancelled).count();
    let stats = guest_stats(&world, guest);
    let calls = stats["calls"].as_u64().unwrap() - before;
    let skipped = stats["timeouts"].as_u64().unwrap();
    println!(
        "{guest}: threads={threads} players={PLAYERS} ticks={ticks} turns={turns} \
         events={uses} calls={calls} slots={} live={} other_slot={} waited={} \
         wait_nanos={} wait_max_nanos={} timeouts={skipped} nested_skips={} elapsed={elapsed:?}",
        stats["slots"],
        stats["live"],
        stats["other_slot"],
        stats["waited"],
        stats["wait_nanos"],
        stats["wait_max_nanos"],
        stats["nested_skips"],
    );
    assert_eq!(uses, PLAYERS * ticks * CLICKS);
    // 没被跳过的回调都取消了交互；被跳过的保持原样。
    // Every callback that ran cancelled its interaction; skipped ones left it alone.
    assert_eq!(calls + skipped, uses as u64, "{stats}");
    assert_eq!(cancelled as u64, calls, "{stats}");
    assert_eq!(stats["state"], "enabled", "{stats}");
    stats
}

#[test]
fn islands_borrow_instances_concurrently() {
    let _turn = one_world();
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get().min(PLAYERS));
    // 齐步推进作对照：只有一个线程，谁也不用等。 / Lockstep as the baseline: one thread, no waits.
    let lockstep = measure("busy", 0, 20_000, TICKS);
    assert_eq!(lockstep["waited"], 0, "{lockstep}");
    assert_eq!(lockstep["other_slot"], 0, "{lockstep}");

    // 实例池：每个线程用自己的实例，不等也不跳过。
    // Pooled: every thread uses its own instance, with no wait and no skip.
    let pooled = measure("busy", threads, 20_000, TICKS);
    assert_eq!(pooled["timeouts"], 0, "{pooled}");
    assert_eq!(pooled["waited"], 0, "{pooled}");
    assert!(pooled["live"].as_u64().unwrap() > 1, "{pooled}");

    // 单实例：各岛排队用同一个实例，等待有界。
    // Single: the islands queue for one instance and every wait is bounded.
    let single = measure("busy_single", threads, 20_000, TICKS);
    assert_eq!(single["slots"], 1, "{single}");
    assert_waits_are_bounded(&single);

    // 单实例、每次回调一毫秒多：排在后面的岛等不到 5 ms 以内的空位，这些回调被跳过，事件保持
    // 原样；guest 不算出故障，跳过的次数记在统计里。
    // Single with callbacks above a millisecond: islands at the back of the queue find no
    // free instance within 5 ms, so those callbacks are skipped and their events stay as
    // they were. The guest is not at fault and the skips are counted.
    let crowded = measure("busy_single", threads, 400_000, 5);
    assert!(crowded["timeouts"].as_u64().unwrap() > 0, "{crowded}");
    assert_waits_are_bounded(&crowded);
}
