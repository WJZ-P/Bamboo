//! 定位栏接进世界以后的行为：两名玩家互相收到 TRACK / UPDATE / UNTRACK，潜行、规则、离开、
//! 队伍颜色，以及两人在不同的岛上（齐步和混合驱动）也能互相看到。
//!
//! The locator bar wired into the world: two players get TRACK / UPDATE /
//! UNTRACK for each other; crouching, the game rule, leaving and team colours;
//! and players on different islands (lockstep and hybrid) still see each other.

use mc_bamboo_data::packets::play::clientbound;
use mc_bamboo_protocol::{
    codec::Reader,
    packet::play::{INPUT_FLAG_SHIFT, PlayRequest},
};
use uuid::Uuid;

use super::{
    island_split_tests::with_stack,
    tests::{Client, Frame, Harness, SPAWN_X, SPAWN_Z},
};

/// 客户端收到的一个路标包，按官方 `ClientboundTrackedWaypointPacket` 解开。
///
/// One waypoint packet a client received, decoded as the official one.
#[derive(Debug, Clone, PartialEq)]
struct Seen {
    operation: i32,
    uuid: Uuid,
    color: Option<[u8; 3]>,
    shape: Shape,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Shape {
    Empty,
    Block(i32, i32, i32),
    Chunk(i32, i32),
    Azimuth(f32),
}

const TRACK: i32 = 0;
const UNTRACK: i32 = 1;
const UPDATE: i32 = 2;

fn decode(frame: &Frame) -> Seen {
    let mut reader = Reader::new(&frame.body);
    let operation = reader.varint().unwrap();
    assert!(reader.bool().unwrap(), "服务端只发 UUID 标识");
    let uuid = reader.uuid().unwrap();
    assert_eq!(reader.string(32_767).unwrap(), "minecraft:default");
    let color = reader.bool().unwrap().then(|| {
        let bytes = reader.bytes(3).unwrap();
        [bytes[0], bytes[1], bytes[2]]
    });
    let shape = match reader.varint().unwrap() {
        0 => Shape::Empty,
        1 => Shape::Block(
            reader.varint().unwrap(),
            reader.varint().unwrap(),
            reader.varint().unwrap(),
        ),
        2 => Shape::Chunk(reader.varint().unwrap(), reader.varint().unwrap()),
        3 => Shape::Azimuth(reader.f32().unwrap()),
        other => panic!("unknown waypoint type {other}"),
    };
    assert!(reader.rest().is_empty(), "包后面没有多余的字节");
    Seen {
        operation,
        uuid,
        color,
        shape,
    }
}

fn waypoints(client: &Client) -> Vec<Seen> {
    client
        .take_frames()
        .iter()
        .filter(|frame| frame.id == clientbound::WAYPOINT)
        .map(decode)
        .collect()
}

fn about(seen: &[Seen], who: &Client) -> Vec<Seen> {
    seen.iter()
        .filter(|seen| seen.uuid == who.uuid)
        .cloned()
        .collect()
}

/// 走一步（移动包），再跑两刻：这一刻报给主控，下一刻接收方读到（发射方的变化一律晚一刻）。
///
/// One step (a move packet), then two ticks: reported to the master this tick,
/// read by receivers the next (a transmitter's change always lands a tick later).
fn step_to(server: &mut Harness, client: &Client, x: f64, z: f64) {
    server.move_to(client, x, z);
    server.tick();
    server.tick();
}

/// 这名玩家作为接收方连着谁（在他所在的岛上读）。
///
/// Whom this player is connected to as a receiver (read on their island).
fn connected(server: &mut Harness, client: &Client) -> Vec<crate::inbound::PlayerId> {
    server.player_region(client).players[&client.id]
        .waypoints
        .connected()
}

/// 一个岛的两名玩家，都站稳、都过了第一刻，各自走一步以后互相连上，收件箱清空。
///
/// Two players on one island, settled and past their first tick, connected to
/// each other after each took a step, with their inboxes drained.
fn two_connected(server: &mut Harness) -> (Client, Client) {
    let alice = server.join_and_settle("Alice");
    let bob = server.join_and_settle("Bob");
    step_to(server, &alice, SPAWN_X + 1.0, SPAWN_Z);
    step_to(server, &bob, SPAWN_X + 4.0, SPAWN_Z);
    assert_eq!(connected(server, &alice), [bob.id], "Alice 连上了 Bob");
    assert_eq!(connected(server, &bob), [alice.id], "Bob 连上了 Alice");
    alice.take_frames();
    bob.take_frames();
    (alice, bob)
}

#[test]
fn two_players_track_update_and_untrack_each_other() {
    let mut server = Harness::new_with_island_threads(8, false, 0);
    let (alice, bob) = two_connected(&mut server);
    let block = |x: f64, z: f64| {
        Shape::Block(
            x.floor() as i32,
            mc_bamboo_core::mth::floor(super::tests::SPAWN_Y),
            z.floor() as i32,
        )
    };

    // Bob 走一格：Alice 收到 UPDATE（方块坐标），Bob 自己什么都不收。
    // Bob steps one block: Alice gets an UPDATE (block position), Bob nothing.
    step_to(&mut server, &bob, SPAWN_X + 5.0, SPAWN_Z);
    assert_eq!(
        about(&waypoints(&alice), &bob),
        [Seen {
            operation: UPDATE,
            uuid: bob.uuid,
            color: None,
            shape: block(SPAWN_X + 5.0, SPAWN_Z),
        }]
    );
    assert!(about(&waypoints(&bob), &bob).is_empty(), "看不到自己");

    // 没人动：一个包都没有。
    // Nobody moves: no packet at all.
    server.tick();
    server.tick();
    assert!(waypoints(&alice).is_empty() && waypoints(&bob).is_empty());

    // Bob 潜行：发射距离乘 0，Alice 收到 UNTRACK；松开以后重新 TRACK。
    // Bob crouches: his transmit range drops to 0 and Alice gets UNTRACK; once
    // he lets go she gets TRACK again.
    server.request(
        &bob,
        PlayRequest::PlayerInput {
            flags: INPUT_FLAG_SHIFT,
        },
    );
    server.tick();
    server.tick();
    let untracked = about(&waypoints(&alice), &bob);
    assert_eq!(
        untracked,
        [Seen {
            operation: UNTRACK,
            uuid: bob.uuid,
            color: None,
            shape: Shape::Empty,
        }]
    );
    server.request(&bob, PlayRequest::PlayerInput { flags: 0 });
    // 松开后要等这一刻末尾的 `updatePlayerPose` 站起来，下一刻的 `updatePlayerAttributes` 才读到。
    // Letting go stands him up in `updatePlayerPose` at the end of the tick; the next tick's
    // `updatePlayerAttributes` reads it.
    server.tick();
    server.tick();
    server.tick();
    let back = about(&waypoints(&alice), &bob);
    assert_eq!(back.len(), 1, "{back:?}");
    assert_eq!(back[0].operation, TRACK);
    assert_eq!(back[0].shape, block(SPAWN_X + 5.0, SPAWN_Z));

    // 规则关掉：两边全部断开；打开：重新连上。
    // The rule goes off: everything disconnects; back on: reconnect.
    server
        .world
        .master
        .global
        .rules_mut()
        .assign(mc_bamboo_data::gamerules::LOCATOR_BAR, "false");
    server.world.publish_global();
    server.tick();
    assert_eq!(
        about(&waypoints(&alice), &bob)
            .iter()
            .map(|seen| seen.operation)
            .collect::<Vec<_>>(),
        [UNTRACK]
    );
    assert_eq!(
        about(&waypoints(&bob), &alice)
            .iter()
            .map(|seen| seen.operation)
            .collect::<Vec<_>>(),
        [UNTRACK]
    );
    // 规则关着时走动不发任何东西。
    // Walking with the rule off sends nothing.
    step_to(&mut server, &bob, SPAWN_X + 6.0, SPAWN_Z);
    assert!(waypoints(&alice).is_empty());
    server
        .world
        .master
        .global
        .rules_mut()
        .assign(mc_bamboo_data::gamerules::LOCATOR_BAR, "true");
    server.world.publish_global();
    server.tick();
    assert_eq!(
        about(&waypoints(&alice), &bob)
            .iter()
            .map(|seen| seen.operation)
            .collect::<Vec<_>>(),
        [TRACK]
    );
    assert_eq!(
        about(&waypoints(&bob), &alice)
            .iter()
            .map(|seen| seen.operation)
            .collect::<Vec<_>>(),
        [TRACK]
    );

    // Bob 下线：Alice 收到 UNTRACK。
    // Bob leaves: Alice gets UNTRACK.
    server.leave(&bob);
    server.tick();
    server.tick();
    assert_eq!(
        about(&waypoints(&alice), &bob)
            .iter()
            .map(|seen| seen.operation)
            .collect::<Vec<_>>(),
        [UNTRACK]
    );
}

#[test]
fn walking_out_of_view_and_far_away_changes_the_shape() {
    let mut server = Harness::new_with_island_threads(2, false, 0);
    let (alice, bob) = two_connected(&mut server);
    // 一步跳到 100 格外（视距 2 之外、332 格之内）：方块连接坏了，重建成区块连接。
    // One jump 100 blocks away (outside view distance 2, within 332): the block
    // connection breaks and comes back as a chunk connection.
    step_to(&mut server, &bob, SPAWN_X + 100.0, SPAWN_Z);
    server.tick();
    let seen = about(&waypoints(&alice), &bob);
    assert_eq!(seen.last().map(|seen| seen.operation), Some(TRACK));
    assert_eq!(
        seen.last().map(|seen| seen.shape),
        Some(Shape::Chunk(((SPAWN_X + 100.0) as i32) >> 4, 0))
    );
    // 再到 500 格外：方位角。
    // Then 500 blocks away: an azimuth.
    step_to(&mut server, &bob, SPAWN_X + 500.0, SPAWN_Z);
    server.tick();
    let seen = about(&waypoints(&alice), &bob);
    let last = seen.last().expect("收到了");
    assert_eq!(last.operation, TRACK);
    let Shape::Azimuth(angle) = last.shape else {
        panic!("expected an azimuth, got {seen:?}");
    };
    // Alice - Bob = (-499, 0, 0)，转 90 度是 (-0.0, 0, -499)：`Mth.atan2(-499, -0.0)`，
    // 也就是 Bob 在 Alice 正东。
    // Alice - Bob = (-499, 0, 0), rotated (-0.0, 0, -499): `Mth.atan2(-499, -0.0)`,
    // Bob due east of Alice.
    assert_eq!(angle, mc_bamboo_core::mth::atan2(-499.0, -0.0) as f32);
    assert!((angle + std::f32::consts::FRAC_PI_2).abs() < 0.01);
}

#[test]
fn a_team_colour_reaches_the_icon() {
    let mut server = Harness::new_with_island_threads(8, false, 0);
    let (alice, bob) = two_connected(&mut server);
    server
        .world
        .islands
        .region
        .players
        .get_mut(&alice.id)
        .expect("在世界里")
        .permission_level = 4;
    for command in [
        "team add red",
        "team modify red color red",
        "team join red Bob",
    ] {
        server.request(&alice, PlayRequest::unsigned_command(command.to_owned()));
        server.tick();
    }
    server.tick();
    let seen = about(&waypoints(&alice), &bob);
    let last = seen.last().expect("队伍变了要重连");
    assert_eq!(last.operation, TRACK);
    assert_eq!(last.color, Some([0xff, 0x55, 0x55]), "{seen:?}");
}

/// 两人放在两个岛上（相隔 40 个区块）：互相连着方位角；Bob 潜行，Alice 收到 UNTRACK，
/// 松开收到方位角的 TRACK；Bob 绕着 Alice 走一大步，Alice 收到 UPDATE。都是经主控的发射方表
/// 跨岛过去的。
///
/// Two players on two islands (40 chunks apart): connected by azimuth; Bob
/// crouches and Alice gets UNTRACK, he lets go and she gets the azimuth TRACK;
/// Bob takes a big step around Alice and she gets an UPDATE. All of it crosses
/// islands through the master's transmitter table.
fn players_on_two_islands_see_each_other(threads: usize) {
    let mut server = Harness::new_islands(2, threads);
    let alice = server.join_and_settle("Alice");
    let bob = server.join_and_settle("Bob");
    let far = SPAWN_X + 640.0;
    server.move_to(&bob, far, SPAWN_Z);
    server.receive_all_chunks(&bob);
    step_to(&mut server, &alice, SPAWN_X + 1.0, SPAWN_Z);
    step_to(&mut server, &bob, far + 1.0, SPAWN_Z);
    for _ in 0..3 {
        server.tick();
    }
    let here = server.world.islands.island_of_player(alice.id);
    let there = server.world.islands.island_of_player(bob.id);
    assert!(here.is_some() && there.is_some());
    assert_ne!(here, there, "两人在不同的岛上");
    assert_eq!(connected(&mut server, &alice), [bob.id], "Alice 连着 Bob");
    assert_eq!(connected(&mut server, &bob), [alice.id], "Bob 连着 Alice");
    alice.take_frames();
    bob.take_frames();

    server
        .world
        .islands
        .get_mut(here.unwrap())
        .unwrap()
        .region
        .players
        .get_mut(&alice.id)
        .unwrap()
        .permission_level = 4;
    for color in ["red", "red", "reset"] {
        server.request(
            &alice,
            PlayRequest::unsigned_command(format!("waypoint modify Bob color {color}")),
        );
    }
    server.tick();
    let changes: Vec<_> = about(&waypoints(&alice), &bob)
        .into_iter()
        .map(|v| (v.operation, v.color))
        .collect();
    let red = Some([255, 85, 85]);
    assert_eq!(
        changes,
        [
            (UNTRACK, None),
            (TRACK, red),
            (UNTRACK, None),
            (TRACK, red),
            (UNTRACK, None),
            (TRACK, None)
        ]
    );
    let settle = |server: &mut Harness| {
        for _ in 0..3 {
            server.tick();
        }
    };
    server.request(
        &bob,
        PlayRequest::PlayerInput {
            flags: INPUT_FLAG_SHIFT,
        },
    );
    settle(&mut server);
    assert_eq!(
        about(&waypoints(&alice), &bob),
        [Seen {
            operation: UNTRACK,
            uuid: bob.uuid,
            color: None,
            shape: Shape::Empty,
        }]
    );
    server.request(&bob, PlayRequest::PlayerInput { flags: 0 });
    settle(&mut server);
    let back = about(&waypoints(&alice), &bob);
    assert_eq!(back.len(), 1, "{back:?}");
    assert_eq!(back[0].operation, TRACK);
    let Shape::Azimuth(angle) = back[0].shape else {
        panic!("expected an azimuth, got {back:?}");
    };
    // Alice - Bob = (-640, 0, 0)：Bob 在 Alice 正东。
    // Alice - Bob = (-640, 0, 0): Bob is due east of Alice.
    assert_eq!(angle, mc_bamboo_core::mth::atan2(-640.0, -0.0) as f32);
    assert!(waypoints(&bob).is_empty(), "Alice 没动，Bob 什么都不收");

    // Bob 绕着 Alice 往北走一大步：角度变了，Alice 收到 UPDATE。
    // Bob takes a big step north around Alice: the angle changes and Alice gets
    // an UPDATE.
    step_to(&mut server, &bob, far + 1.0, SPAWN_Z - 200.0);
    settle(&mut server);
    let update = about(&waypoints(&alice), &bob);
    assert_eq!(update.len(), 1, "{update:?}");
    assert_eq!(update[0].operation, UPDATE);
    assert_eq!(
        update[0].shape,
        Shape::Azimuth(mc_bamboo_core::mth::atan2(-640.0, -200.0) as f32)
    );
    server.world.assert_island_invariants();
}

#[test]
fn players_on_two_islands_see_each_other_in_lockstep() {
    with_stack(|| players_on_two_islands_see_each_other(0));
}

#[test]
fn players_on_two_islands_see_each_other_on_tick_threads() {
    with_stack(|| players_on_two_islands_see_each_other(2));
}

/// 这些帧里 `kind` 第一次出现之后的路标包。
///
/// The waypoint packets after the first frame of `kind` in these frames.
fn waypoints_after(frames: &[Frame], kind: i32) -> Vec<Seen> {
    let start = frames
        .iter()
        .position(|frame| frame.id == kind)
        .expect("有这个包");
    frames[start..]
        .iter()
        .filter(|frame| frame.id == clientbound::WAYPOINT)
        .map(decode)
        .collect()
}

/// 重生：官方旧的 `ServerPlayer` 被 `removePlayer`、新的 `addPlayer`。重生的人在重生包之后先
/// 收到 UNTRACK、再收到 TRACK；别人那里他的点消失（下一刻），新的他过了第一刻、再动一下才重新
/// 出现。
///
/// Respawning: vanilla runs `removePlayer` on the old `ServerPlayer` and
/// `addPlayer` on the new one. After the respawn packet the respawned player
/// gets UNTRACK then TRACK; for the others his dot disappears (next tick) and
/// comes back only once the new him is past the first tick and moves.
#[test]
fn respawning_reconnects_like_a_new_player() {
    let mut server = Harness::new_with_island_threads(8, false, 0);
    let (alice, bob) = two_connected(&mut server);
    {
        let player = server.region().players.get_mut(&bob.id).expect("在世界里");
        player.permission_level = 4;
        player.game_mode = mc_bamboo_protocol::packet::play::GameMode::Survival;
    }
    server.request(&bob, PlayRequest::unsigned_command("kill @s".to_owned()));
    server.tick();
    alice.take_frames();
    bob.take_frames();
    server.request(
        &bob,
        PlayRequest::ClientCommand {
            action: mc_bamboo_protocol::packet::play::ClientCommandKind::PerformRespawn,
        },
    );
    server.tick();
    let frames = bob.take_frames();
    let after = waypoints_after(&frames, clientbound::RESPAWN);
    assert_eq!(
        after
            .iter()
            .map(|seen| (seen.operation, seen.uuid))
            .collect::<Vec<_>>(),
        [(UNTRACK, alice.uuid), (TRACK, alice.uuid)],
        "{after:?}"
    );
    server.tick();
    assert_eq!(
        about(&waypoints(&alice), &bob)
            .iter()
            .map(|seen| seen.operation)
            .collect::<Vec<_>>(),
        [UNTRACK]
    );
    // 第一刻还没过完、没人动：不连。
    // Not past the first tick, nobody moves: no connection.
    server.tick();
    assert!(about(&waypoints(&alice), &bob).is_empty());
    // 重生是一次传送，客户端还没确认，移动包不算数：直接把人放到 20 格外（测试框架的大步）。
    // The respawn is a teleport the client has not confirmed, so move packets do
    // not count: place him 20 blocks away directly (the harness's long step).
    step_to(&mut server, &bob, SPAWN_X + 20.0, SPAWN_Z);
    assert_eq!(
        about(&waypoints(&alice), &bob)
            .iter()
            .map(|seen| seen.operation)
            .collect::<Vec<_>>(),
        [TRACK]
    );
}

/// 换维度（官方 `removePlayer` 旧维度、`addPlayer` 新维度）：去下界的人在重生包之后收到
/// 留在主世界那人的 UNTRACK，留下的人收到他的 UNTRACK；回来以后两边重新 TRACK，不用等谁动。
///
/// Changing dimension (vanilla `removePlayer` in the old level, `addPlayer` in
/// the new): after the respawn packet the traveller gets UNTRACK for the one
/// who stayed, who gets UNTRACK for the traveller; back home both TRACK again
/// without anyone moving.
#[test]
fn changing_dimension_disconnects_and_coming_back_reconnects() {
    let mut server = Harness::new_loaded_with_drive(2, crate::island::IslandDrive::Lockstep);
    let (alice, bob) = two_connected(&mut server);
    server
        .player_region(&bob)
        .players
        .get_mut(&bob.id)
        .expect("在世界里")
        .permission_level = 4;
    // 换维度在刻尾（重生包也在那时发），接收方下一刻重算，发射方的新维度再下一刻到别人那里。
    // The change happens at the tick tail (with the respawn packet); the
    // receiver re-evaluates next tick and the new dimension reaches others the
    // tick after.
    let settle = |server: &mut Harness| {
        for _ in 0..3 {
            server.tick();
        }
    };
    server.request(
        &bob,
        PlayRequest::unsigned_command(
            "execute in minecraft:the_nether run tp @s 100.5 70 100.5".to_owned(),
        ),
    );
    settle(&mut server);
    let frames = bob.take_frames();
    let after = waypoints_after(&frames, clientbound::RESPAWN);
    assert_eq!(
        after
            .iter()
            .map(|seen| (seen.operation, seen.uuid))
            .collect::<Vec<_>>(),
        [(UNTRACK, alice.uuid)],
        "{after:?}"
    );
    assert_eq!(
        about(&waypoints(&alice), &bob)
            .iter()
            .map(|seen| seen.operation)
            .collect::<Vec<_>>(),
        [UNTRACK]
    );
    server.request(
        &bob,
        PlayRequest::unsigned_command(format!(
            "execute in minecraft:overworld run tp @s {} {} {}",
            SPAWN_X + 4.0,
            super::tests::SPAWN_Y,
            SPAWN_Z
        )),
    );
    settle(&mut server);
    let back = about(&waypoints(&alice), &bob);
    assert_eq!(
        back.iter().map(|seen| seen.operation).collect::<Vec<_>>(),
        [TRACK],
        "{back:?}"
    );
    let bob_back = about(&waypoints(&bob), &alice);
    assert_eq!(
        bob_back
            .iter()
            .map(|seen| seen.operation)
            .collect::<Vec<_>>(),
        [TRACK],
        "{bob_back:?}"
    );
}
