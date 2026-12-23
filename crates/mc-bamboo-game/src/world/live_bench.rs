//! 实况取样花多少：没人看时每刻多多少，有人看时每秒在世界线程上、在岛自己的线程上各花多少。
//!
//! What live data costs: per tick while nobody looks, and per second on the world thread and on
//! the islands' own threads while someone does.
//!
//! ```sh
//! cargo test --release -p mc-bamboo-game --lib live_cost -- --ignored --nocapture
//! ```

use std::{
    hint::black_box,
    sync::Arc,
    time::{Duration, Instant},
};

use mc_bamboo_world::director::RegionId;

use crate::{
    lag::Errand,
    live::LiveFeed,
    world::{World, island_split_tests::with_stack, tests::Harness},
};

/// 重复 `times` 次，返回每次多少纳秒。 / Nanoseconds per call over `times` calls.
fn each(times: u32, mut work: impl FnMut()) -> f64 {
    let began = Instant::now();
    for _ in 0..times {
        work();
    }
    began.elapsed().as_nanos() as f64 / f64::from(times)
}

fn median(mut samples: Vec<Duration>) -> f64 {
    samples.sort_unstable();
    samples[samples.len() / 2].as_secs_f64() * 1e6
}

/// 主控派出、收回一个岛各要多花多少纳秒，合在一起。
/// Nanoseconds the master spends on sending out and taking back one island, together.
fn handling(world: &mut World, ids: &[RegionId]) -> f64 {
    let (run, now) = (Duration::from_millis(2), Instant::now());
    let round = each(300_000, || {
        for &id in ids {
            let mut errand = black_box(&mut world.master).errand(id);
            let live = world.master.live.as_mut().unwrap();
            live.island_ran(id, run, run, now, errand.as_deref_mut());
        }
    });
    round / ids.len() as f64
}

/// `players` 人每 `together` 个一堆，堆与堆隔得够远，各在各的岛上。
/// `players` in groups of `together`, far enough apart for an island each.
fn world(players: usize, together: usize, threads: usize) -> Harness {
    let mut server = Harness::new_islands(8, threads);
    let across = 8;
    for index in 0..players {
        let client = server.join_with(
            &format!("p{index}"),
            crate::world::harness::client_requesting(8),
        );
        server.confirm_teleport(&client);
        server.load_player(&client);
        server.tick();
        let group = index / together;
        let (x, z) = (group % across * 48, group / across * 48);
        let aside = (index % together) as f64 * 3.0;
        server.move_to(
            &client,
            (x * 16) as f64 + 8.5 + aside,
            (z * 16) as f64 + 8.5,
        );
        server.receive_all_chunks(&client);
    }
    for _ in 0..40 {
        server.tick();
    }
    server
}

#[test]
#[ignore = "测量用，release 下跑"]
fn live_cost() {
    with_stack(|| {
        println!(
            "人 | 岛 | 区块 | 没人看：ns/刻 | 派+收 ns/岛刻 | 有人看：ns/刻 | 派+收 ns/岛刻 | 拼一帧 us | 岛抄一份 us（最大）| 世界线程合计 us/秒 | 替卡住的岛查区块 us"
        );
        for (players, together) in [(60, 5), (200, 5), (200, 50), (1000, 25)] {
            let mut server = world(players, together, 7);
            let islands = server.world.islands.len();
            let chunks: usize = {
                let parked = server.world.islands.parked();
                parked
                    .map(|island| island.region.chunks.loaded_count().unwrap())
                    .sum()
            };
            let feed = Arc::new(LiveFeed::new(|| {}));
            server.world.feed_live(Arc::clone(&feed));
            feed.follow_roster();
            let world = &mut server.world;
            world.tick_live(Instant::now());
            let now = Instant::now();
            let ids = world.islands.ids();
            let unwatched = each(3_000_000, || {
                black_box(&mut *world).tick_live(black_box(now))
            });
            let idle = handling(world, &ids);

            feed.watch(true, true);
            world.tick_live(Instant::now());
            let watched = each(3_000_000, || {
                black_box(&mut *world).tick_live(black_box(now))
            });
            let handed = handling(world, &ids);

            // 真的一轮一轮来：岛带着抄好的回来，主控拼。 / Real rounds: islands bring copies.
            let mut frames = Vec::new();
            for _ in 0..60 {
                server.world.master.live.as_mut().unwrap().hurry();
                server.tick();
                server.world.tick_live(Instant::now());
                server.tick();
                let began = Instant::now();
                server.world.tick_live(began);
                frames.push(began.elapsed());
            }
            let live = server.world.master.live.as_mut().unwrap();
            assert_eq!(live.copied_by_master, 0);
            let mut copies = Vec::new();
            for island in server.world.islands.parked() {
                let times = (0..20).map(|_| {
                    let live = server.world.master.live.as_ref().unwrap();
                    let mut sample = live.blank_sample();
                    let began = Instant::now();
                    sample.take(&island.region);
                    let spent = began.elapsed();
                    black_box(Errand {
                        sample: Some(sample),
                        ..Errand::default()
                    });
                    spent
                });
                copies.push(Duration::from_secs_f64(median(times.collect()) * 1e-6));
            }
            let frame = median(frames);
            // 有岛在来看之前就卡住了：头一帧多过一遍全部区块。
            // Islands stuck since before anyone looked: the first frame goes through every chunk.
            let asked = &ids[..1];
            let lookups = (0..20).map(|_| {
                let began = Instant::now();
                black_box(server.world.chunks_away(asked));
                began.elapsed()
            });
            let lookup = median(lookups.collect());
            let second = 20.0 * (watched + handed * ids.len() as f64) * 1e-3 + frame;
            println!(
                "{players} | {islands} | {chunks} | {unwatched:.1} | {idle:.1} | {watched:.1} | {handed:.1} | {frame:.1} | {:.1} | {second:.1} | {lookup:.1}",
                copies.iter().max().unwrap().as_secs_f64() * 1e6
            );
        }
    });
}

/// 界面每秒看一眼世界，世界线程花多少。 / What the admin UI's once-a-second look at the world costs
/// the world thread.
#[test]
#[ignore = "测量用，release 下跑"]
fn look_cost() {
    use crate::{Inbound, management::panel};
    with_stack(|| {
        println!("人 | 岛 | 看一眼 us");
        for (players, together) in [(60, 5), (200, 5), (1000, 25)] {
            let server = world(players, together, 7);
            let look = each(20_000, || {
                let Inbound::Panel(ask) = panel::look(|view| drop(black_box(view))) else {
                    unreachable!()
                };
                server.world.answer_look(*ask);
            });
            let islands = server.world.islands.len();
            println!("{players} | {islands} | {:.2}", look * 1e-3);
        }
    });
}
