//! 慢 tick 下的移动校验：一刻里排了好几个移动包时，判法和官方
//! `ServerGamePacketListenerImpl.handleMovePlayer` 一样（按这一刻起点量距离，
//! 超过 5 包就按 1 包算）；补全回执排在同一刻里更早的拉回后面，探针拿它当 tick 栅栏。
//!
//! Movement checks under a slow tick: several move packets queued for one tick
//! are judged like vanilla `ServerGamePacketListenerImpl.handleMovePlayer`
//! (distance from the tick's start, more than 5 packets count as 1). A
//! suggestion reply follows an earlier pull-back from the same tick, which the
//! probe uses as its tick barrier.

use mc_bamboo_core::Vec3;
use mc_bamboo_data::packets::play::clientbound;
use mc_bamboo_protocol::packet::play::PlayRequest;

use crate::world::tests::{Client, Harness, SPAWN_X, SPAWN_Y, SPAWN_Z, frames_with_id};

/// 探针走路的一步，和 `Probe.java` 的 `WALK_STEP` 一样。
///
/// The probe's walking step, equal to `WALK_STEP` in `Probe.java`.
const WALK_STEP: f64 = 0.2137;

/// 探针 `stepTowards` 的一步：4 格。
///
/// One `stepTowards` step in the probe: 4 blocks.
const STRIDE: f64 = 4.0;

fn settled() -> (Harness, Client) {
    let mut server = Harness::new(8);
    let client = server.join_and_settle("Kitten");
    server.tick();
    client.take_frames();
    (server, client)
}

/// 只排进队列，不走 `move_to_position` 的「远了就直接放过去」。
///
/// Queue the packet only, without `move_to_position`'s direct placement for long moves.
fn queue_move(server: &Harness, client: &Client, position: Vec3) {
    server.request(
        client,
        PlayRequest::MovePlayer {
            position: Some(position),
            rotation: None,
            on_ground: true,
            horizontal_collision: false,
        },
    );
    server.client_tick_end(client);
}

fn position_of(server: &mut Harness, client: &Client) -> Vec3 {
    server
        .region()
        .players
        .get(&client.id)
        .expect("在线")
        .position()
}

fn spawn() -> Vec3 {
    Vec3::new(SPAWN_X, SPAWN_Y, SPAWN_Z)
}

#[test]
fn twenty_walking_steps_in_one_slow_tick_are_all_accepted() {
    let (mut server, client) = settled();
    let start = spawn();
    for step in 1..=20 {
        queue_move(
            &server,
            &client,
            start.add(Vec3::new(0.0, 0.0, WALK_STEP * f64::from(step))),
        );
    }
    server.tick();

    let frames = client.take_frames();
    assert!(frames_with_id(&frames, clientbound::PLAYER_POSITION).is_empty());
    assert_eq!(
        position_of(&mut server, &client),
        start.add(Vec3::new(0.0, 0.0, WALK_STEP * 20.0))
    );
}

/// 官方：第 k 包（k ≤ 5）的上限是 100·k，离这一刻起点 4k 格，平方 16k² 不超过。
///
/// Vanilla: packet k (k <= 5) may move 100·k; 4k blocks from the tick's start is 16k².
#[test]
fn five_four_block_steps_in_one_slow_tick_are_accepted() {
    let (mut server, client) = settled();
    let start = spawn();
    for step in 1..=5 {
        queue_move(
            &server,
            &client,
            start.add(Vec3::new(STRIDE * f64::from(step), 0.0, 0.0)),
        );
    }
    server.tick();

    let frames = client.take_frames();
    assert!(frames_with_id(&frames, clientbound::PLAYER_POSITION).is_empty());
    assert_eq!(
        position_of(&mut server, &client),
        start.add(Vec3::new(STRIDE * 5.0, 0.0, 0.0))
    );
}

/// 官方：第 6 包超过 5 包，按 1 包算，上限回到 100；离起点 24 格就是「移动太快」。
/// 拉回到第 5 包之后的位置，后面排着的包在等确认期间都不算。
///
/// Vanilla: the sixth packet is over 5 and counts as one, so the limit is back
/// to 100 and 24 blocks from the start is "moved too quickly". The pull-back
/// goes to the fifth packet's position and later packets wait for the ack.
#[test]
fn the_sixth_four_block_step_in_one_slow_tick_is_pulled_back() {
    let (mut server, client) = settled();
    let start = spawn();
    for step in 1..=8 {
        queue_move(
            &server,
            &client,
            start.add(Vec3::new(STRIDE * f64::from(step), 0.0, 0.0)),
        );
    }
    server.tick();

    let frames = client.take_frames();
    assert_eq!(
        frames_with_id(&frames, clientbound::PLAYER_POSITION).len(),
        1
    );
    assert_eq!(
        position_of(&mut server, &client),
        start.add(Vec3::new(STRIDE * 5.0, 0.0, 0.0))
    );
    assert!(!client.is_closed());
}

/// 同样的 8 步，每步之间过一刻：每刻只有一包，全部接受。
///
/// The same 8 steps with a tick between each: one packet per tick, all accepted.
#[test]
fn four_block_steps_one_tick_apart_are_all_accepted() {
    let (mut server, client) = settled();
    let start = spawn();
    for step in 1..=8 {
        queue_move(
            &server,
            &client,
            start.add(Vec3::new(STRIDE * f64::from(step), 0.0, 0.0)),
        );
        server.tick();
    }

    let frames = client.take_frames();
    assert!(frames_with_id(&frames, clientbound::PLAYER_POSITION).is_empty());
    assert_eq!(
        position_of(&mut server, &client),
        start.add(Vec3::new(STRIDE * 8.0, 0.0, 0.0))
    );
}

/// 探针的 tick 栅栏：补全回执排在同一刻里更早那个包引起的拉回后面。
///
/// The probe's tick barrier: the suggestion reply comes after the pull-back
/// caused by an earlier packet in the same tick.
#[test]
fn a_suggestion_reply_follows_the_pull_back_of_an_earlier_move() {
    let (mut server, client) = settled();
    queue_move(&server, &client, spawn().add(Vec3::new(100.0, 0.0, 0.0)));
    server.request(
        &client,
        PlayRequest::CommandSuggestion {
            id: 1 << 30,
            command: "/probe-sync".to_owned(),
        },
    );
    server.tick();

    let ids: Vec<i32> = client.take_frames().iter().map(|frame| frame.id).collect();
    let pull_back = ids
        .iter()
        .position(|&id| id == clientbound::PLAYER_POSITION)
        .expect("100 格被拉回");
    let reply = ids
        .iter()
        .position(|&id| id == clientbound::COMMAND_SUGGESTIONS)
        .expect("补全有回执");
    assert!(pull_back < reply, "{ids:?}");
}
