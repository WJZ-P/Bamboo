//! 睡觉人数的提示和跳夜：按整个维度数人、发给整个维度，玩家分在几个岛上也一样；人数够了
//! 换成「正在跳过夜晚」。齐步和混合驱动都跑，混合驱动再加上一个迟迟不回来的岛。
//!
//! The sleeping notice and the night skip: players are counted and told per dimension, however
//! many islands they are on, and the text becomes "Sleeping through this night" once enough
//! sleep. Both the lockstep and the hybrid drive run, the latter also with an island that is late.

use mc_bamboo_blocks::{
    BlockState,
    state::{BED_PART, BedPart, HORIZONTAL_FACING, OCCUPIED},
};
use mc_bamboo_core::{BlockPos, DimId, Direction, Hand};
use mc_bamboo_data::{blocks, gamerules, packets::play::clientbound};
use mc_bamboo_protocol::{
    packet::{
        ClientboundPacket,
        play::{PlayRequest, SystemChat},
    },
    text::Component,
};

use super::{
    dimension_change_tests::confirm_latest_teleport,
    island_hybrid_tests::bounded,
    island_split_tests::region_of_player,
    tests::{Client, Harness, SPAWN_X, SPAWN_Z, frames_with_id},
};

/// 午夜，`names` 各在一处；`apart` 时每人自己一个岛。
///
/// Midnight with one player per name; with `apart` each has an island of their own.
fn night(threads: usize, apart: bool, names: &[&str]) -> (Harness, Vec<Client>) {
    let mut server = Harness::new_islands(2, threads);
    {
        let global = &mut server.world.master.global;
        global
            .clock_named_mut("minecraft:overworld")
            .unwrap()
            .total_ticks = 18_000;
        let _ = global.rules_mut().assign(gamerules::SPAWN_MOBS, "false");
    }
    server.world.publish_global();
    let mut clients = Vec::new();
    for (index, name) in names.iter().enumerate() {
        let client = server.join_and_settle(name);
        let step = if apart { 640.0 } else { 6.0 };
        server.move_to(&client, SPAWN_X + 1.0 + step * index as f64, SPAWN_Z);
        server.receive_all_chunks(&client);
        clients.push(client);
    }
    for _ in 0..3 {
        server.tick();
    }
    let mut islands: Vec<_> = clients
        .iter()
        .map(|client| server.world.islands.island_of_player(client.id).unwrap())
        .collect();
    islands.sort_unstable();
    islands.dedup();
    assert_eq!(islands.len(), if apart { names.len() } else { 1 });
    for client in &clients {
        client.take_frames();
    }
    (server, clients)
}

/// 在玩家脚边放一张床，让他睡下。他上一次睡的床先收走。
///
/// Put a bed at the player's feet and lie down, clearing the bed he used before.
fn lie_down(server: &mut Harness, client: &Client) {
    let region = region_of_player(&mut server.world, client.id);
    let foot = BlockPos::containing(region.players[&client.id].position());
    for dx in -2..=2 {
        for dz in -2..=2 {
            let at = foot.offset(dx, 0, dz);
            let state = region.chunks.block(at);
            if state.is_some_and(|state| BlockState(state).is(blocks::RED_BED)) {
                region.chunks.set_block(at, blocks::AIR);
            }
        }
    }
    let bed = BlockState(blocks::RED_BED).with(HORIZONTAL_FACING, Direction::South);
    region.chunks.set_block(foot, bed.0);
    region
        .chunks
        .set_block(foot.south(), bed.with(BED_PART, BedPart::Head).0);
    crate::interaction::on_use_item_on(
        region,
        client.id,
        crate::interaction::UseItemOn {
            hand: Hand::Main,
            pos: foot,
            face: Direction::Up,
            cursor: (0.5, 0.5, 0.5),
            inside: false,
            sequence: 1,
        },
    );
    assert!(asleep(server, client), "the player should be asleep");
}

fn asleep(server: &mut Harness, client: &Client) -> bool {
    region_of_player(&mut server.world, client.id).players[&client.id]
        .sleep
        .is_some()
}

fn body(content: &Component) -> Vec<u8> {
    let mut out = Vec::new();
    SystemChat {
        content,
        overlay: true,
    }
    .write_body(&mut out);
    out
}

fn sleeping(now: i32, needed: i32) -> String {
    format!("{now}/{needed}")
}

const SKIPPING: &str = "skipping";

/// 收到的睡觉提示，写成 `1/2` 或 [`SKIPPING`]。
///
/// The sleeping notices received, as `1/2` or [`SKIPPING`].
fn notices(client: &Client) -> Vec<String> {
    let skipping = body(&Component::translate("sleep.skipping_night", []));
    let counts: Vec<_> = (0..5)
        .flat_map(|now| (1..5).map(move |needed| (now, needed)))
        .map(|(now, needed)| {
            (
                body(&Component::translate(
                    "sleep.players_sleeping",
                    [now.into(), needed.into()],
                )),
                sleeping(now, needed),
            )
        })
        .collect();
    frames_with_id(&client.take_frames(), clientbound::SYSTEM_CHAT)
        .into_iter()
        .filter_map(|frame| {
            if frame.body == skipping {
                return Some(SKIPPING.to_owned());
            }
            counts
                .iter()
                .find(|(body, _)| *body == frame.body)
                .map(|(_, text)| text.clone())
        })
        .collect()
}

fn day_time(server: &Harness) -> i64 {
    server.world.master.global.clocks()[0]
        .1
        .total_ticks
        .rem_euclid(24_000)
}

/// 全岛都是同一组玩家的走法：躺下一个、起来、再躺下、全躺下，直到天亮。
///
/// One player lies down, gets up and lies down again, then everybody does, until morning.
fn everybody_hears_the_whole_dimension(threads: usize, apart: bool) {
    let (mut server, clients) = night(threads, apart, &["Alice", "Bob"]);
    let (alice, bob) = (&clients[0], &clients[1]);
    lie_down(&mut server, alice);
    server.tick();
    server.tick();
    assert_eq!(notices(alice), ["1/2"]);
    assert_eq!(notices(bob), ["1/2"]);

    crate::sleep::stop_sleeping(region_of_player(&mut server.world, alice.id), alice.id);
    server.tick();
    server.tick();
    confirm_latest_teleport(&mut server, alice);
    server.tick();
    assert_eq!(notices(alice), ["0/2"]);
    assert_eq!(notices(bob), ["0/2"]);

    lie_down(&mut server, alice);
    for _ in 0..120 {
        server.tick();
    }
    assert_eq!(notices(alice), ["1/2"], "said once, not every tick");
    assert_eq!(notices(bob), ["1/2"]);
    assert!(day_time(&server) > 18_000, "one of two is not enough");

    lie_down(&mut server, bob);
    server.tick();
    server.tick();
    assert_eq!(notices(alice), [SKIPPING]);
    assert_eq!(notices(bob), [SKIPPING]);
    for _ in 0..105 {
        server.tick();
    }
    assert!(day_time(&server) < 1000, "{}", day_time(&server));
    for client in &clients {
        assert!(!asleep(&mut server, client));
        assert_eq!(
            notices(client),
            [""; 0],
            "waking everyone up says nothing more"
        );
    }
}

#[test]
fn enough_sleepers_on_one_island_are_told_the_night_is_skipped() {
    bounded(|| everybody_hears_the_whole_dimension(0, false));
}

#[test]
fn sleepers_on_two_islands_count_together_in_lockstep() {
    bounded(|| everybody_hears_the_whole_dimension(0, true));
}

#[test]
fn sleepers_on_two_islands_count_together_on_tick_threads() {
    bounded(|| everybody_hears_the_whole_dimension(2, true));
}

/// 用命令去另一个维度，到了再过两刻。
///
/// Travel to another dimension by command, then two more ticks.
fn send_to(server: &mut Harness, client: &Client, dim: DimId, at: &str) {
    region_of_player(&mut server.world, client.id)
        .players
        .get_mut(&client.id)
        .unwrap()
        .permission_level = 4;
    let command = format!("execute in {} run tp @s {at}", dim.key());
    server.request(client, PlayRequest::unsigned_command(command));
    let arrived = |server: &Harness| {
        server
            .world
            .islands
            .island_of_player(client.id)
            .is_some_and(|id| crate::island::dim_of(id) == dim)
    };
    for _ in 0..20 {
        server.tick();
        if arrived(server) {
            break;
        }
    }
    assert!(arrived(server), "never reached {dim}");
    server.tick();
    server.tick();
}

/// 醒着的人离开服务器或去了别的维度，剩下的人就够了；进来一个人又不够。比例按规则算。
///
/// When the one awake leaves the server or the dimension, those left are enough; someone coming
/// in changes that. The percentage rule applies.
fn coming_and_going_changes_the_count(threads: usize) {
    let (mut server, clients) = night(threads, true, &["Alice", "Bob", "Carol"]);
    let (alice, bob, carol) = (&clients[0], &clients[1], &clients[2]);
    lie_down(&mut server, alice);
    server.tick();
    server.tick();
    for client in &clients {
        assert_eq!(notices(client), ["1/3"]);
    }

    server.leave(carol);
    server.tick();
    server.tick();
    assert_eq!(notices(alice), ["1/2"]);
    assert_eq!(notices(bob), ["1/2"]);

    let home = region_of_player(&mut server.world, bob.id).players[&bob.id].position();
    send_to(&mut server, bob, DimId::Nether, "8.5 70 8.5");
    assert_eq!(notices(alice), [SKIPPING], "the only one left sleeps");
    assert_eq!(notices(bob), [""; 0], "another dimension hears nothing");
    let home = format!("{} {} {}", home.x, home.y, home.z);
    send_to(&mut server, bob, DimId::Overworld, &home);
    assert_eq!(notices(alice), ["1/2"]);
    assert_eq!(notices(bob), ["1/2"]);

    region_of_player(&mut server.world, bob.id)
        .players
        .get_mut(&bob.id)
        .unwrap()
        .game_mode = mc_bamboo_protocol::packet::play::GameMode::Spectator;
    server.tick();
    server.tick();
    assert_eq!(notices(alice), [SKIPPING], "spectators do not count");
    assert_eq!(notices(bob), [SKIPPING], "but they are told");

    let _ = server
        .world
        .master
        .global
        .rules_mut()
        .assign(gamerules::PLAYERS_SLEEPING_PERCENTAGE, "101");
    server.world.publish_global();
    region_of_player(&mut server.world, bob.id)
        .players
        .get_mut(&bob.id)
        .unwrap()
        .game_mode = mc_bamboo_protocol::packet::play::GameMode::Survival;
    server.tick();
    server.tick();
    assert_eq!(notices(alice), [""; 0], "no notices above 100 percent");
}

#[test]
fn leaving_and_spectating_change_the_count_in_lockstep() {
    bounded(|| coming_and_going_changes_the_count(0));
}

#[test]
fn leaving_and_spectating_change_the_count_on_tick_threads() {
    bounded(|| coming_and_going_changes_the_count(2));
}

/// 一个岛迟迟不回来：上面醒着的人照样算，夜不会提前跳过；提示等岛回来补上，一条不多。
///
/// An island that is late still counts with its players awake, so the night is not skipped
/// early; its players get the notices when it lands, none twice.
#[test]
fn a_late_island_still_counts() {
    bounded(|| {
        let (mut server, clients) = night(2, true, &["Alice", "Bob"]);
        let (alice, bob) = (&clients[0], &clients[1]);
        lie_down(&mut server, alice);
        let late = server.world.islands.island_of_player(bob.id).unwrap();
        for _ in 0..90 {
            server.tick();
        }
        assert_eq!(notices(alice), ["1/2"]);
        assert_eq!(notices(bob), ["1/2"]);

        server.world.stall_island(late, 1, 30);
        for tick in 0..30 {
            server.tick();
            assert!(!server.world.islands.is_parked(late));
            assert!(day_time(&server) > 18_000, "tick {tick}: skipped too early");
            if tick == 20 {
                let region = region_of_player(&mut server.world, alice.id);
                crate::sleep::stop_sleeping(region, alice.id);
            }
        }
        assert_eq!(notices(alice), ["0/2"]);
        assert_eq!(notices(bob), [""; 0], "nothing reaches a late island");
        for _ in 0..5 {
            server.tick();
        }
        assert!(server.world.islands.is_parked(late));
        assert_eq!(notices(bob), ["0/2"]);
        assert_eq!(notices(alice), [""; 0]);
    });
}

/// 跳过夜晚时睡着的人所在的岛正好没回来：岛回来时补上叫醒，不再冒出人数提示。
///
/// The night is skipped while an island with a sleeper is late: the wake-up is made up when it
/// lands, and no further count is announced.
///
/// 时间在走时天亮了人自己也会醒；`advance_time` 关掉时夜还在，全靠补的这一下。
///
/// With time running, daylight wakes them anyway; with `advance_time` off the night stays and
/// only the made-up wake-up does it.
fn a_late_sleeper_is_woken(advance_time: bool) {
    bounded(move || {
        let (mut server, clients) = night(2, true, &["Alice", "Bob"]);
        let (alice, bob) = (&clients[0], &clients[1]);
        let value = if advance_time { "true" } else { "false" };
        let rules = server.world.master.global.rules_mut();
        let _ = rules.assign(gamerules::ADVANCE_TIME, value);
        server.world.publish_global();
        // Bob 先睡满 100 刻，他的岛才不回来；Alice 后睡满，跳夜时 Bob 的岛还在外面。
        // Bob is done first and his island is held; Alice finishes while it is still away.
        lie_down(&mut server, bob);
        for _ in 0..20 {
            server.tick();
        }
        lie_down(&mut server, alice);
        for _ in 0..85 {
            server.tick();
        }
        for client in [alice, bob] {
            assert_eq!(notices(client), ["1/2", SKIPPING]);
        }
        let slept = region_of_player(&mut server.world, bob.id).players[&bob.id].sleep;
        assert_eq!(slept.map(|sleep| sleep.counter), Some(100));
        let late = server.world.islands.island_of_player(bob.id).unwrap();
        server.world.stall_island(late, 1, 30);
        for _ in 0..30 {
            server.tick();
            assert!(!server.world.islands.is_parked(late));
        }
        assert_eq!(day_time(&server) < 1000, advance_time);
        assert!(!asleep(&mut server, alice));
        for _ in 0..5 {
            server.tick();
        }
        assert!(server.world.islands.is_parked(late));
        assert!(!asleep(&mut server, bob));
        assert_eq!(notices(alice), [""; 0]);
        assert_eq!(notices(bob), [""; 0]);
        // 两张床都空出来了。
        // Both beds are free again.
        for client in [alice, bob] {
            let region = region_of_player(&mut server.world, client.id);
            let at = BlockPos::containing(region.players[&client.id].position());
            for dx in -3..=3 {
                for dz in -3..=3 {
                    for dy in -1..=1 {
                        let state = region.chunks.block(at.offset(dx, dy, dz));
                        assert!(!state.is_some_and(|state| {
                            BlockState(state).is(blocks::RED_BED) && BlockState(state).get(OCCUPIED)
                        }));
                    }
                }
            }
        }
    });
}

#[test]
fn a_late_island_wakes_its_sleepers_after_the_skip() {
    a_late_sleeper_is_woken(true);
}

#[test]
fn a_late_island_wakes_its_sleepers_while_the_night_stays() {
    a_late_sleeper_is_woken(false);
}
