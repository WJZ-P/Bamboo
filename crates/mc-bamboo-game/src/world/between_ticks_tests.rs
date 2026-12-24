//! 刻间处理请求（`between_ticks`）的测试。时间全是假的：[`Script`] 在世界线程等下一刻的时候
//! 按安排好的时刻投递消息、看客户端收到了什么，不靠真的睡眠。
//!
//! Tests for requests between ticks (`between_ticks`). Time is fake
//! throughout: while the world waits for the next tick, a [`Script`] delivers
//! messages and looks at what clients received at set moments, without real sleeps.

use std::{
    cell::Cell,
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use mc_bamboo_core::{BlockPos, Direction, Hand, Vec3};
use mc_bamboo_data::{
    blocks, items,
    packets::play::{clientbound, serverbound},
};
use mc_bamboo_protocol::{
    item::ItemStack,
    packet::play::{GameMode, PlayRequest, PlayerActionKind},
};

use super::{
    island_crossing_tests::first_of,
    island_hybrid_tests::{bounded, island_of_group, prepare, scene},
    island_split_tests::{ChunkHashes, fingerprint, region_of_player},
    tests::{Client, Frame, Harness, bed_scene},
};
use crate::{
    bell::Bell,
    inbound::Inbound,
    pacing::Timing,
    profiler::{Metric, Series},
};

const MS: Duration = Duration::from_millis(1);
const TICK: Duration = Duration::from_millis(50);

/// 假时钟加一张安排表：到了时刻就做那一步（投递或者检查）。睡觉和等铃都直接把时间拨过去；
/// 等铃时有一步按响了铃就停在那一刻。
///
/// A fake clock with a schedule: each step (a delivery or a check) runs at its
/// moment. Sleeping and waiting just move the clock; waiting stops at a step
/// that rings.
struct Script {
    start: Instant,
    now: Cell<Instant>,
    /// 每看一次钟过去多久，用来装作处理一条消息要花时间。
    ///
    /// How much passes per look at the clock, to make handling take time.
    per_look: Duration,
    steps: VecDeque<(Duration, Box<dyn FnOnce()>)>,
    /// 等铃被叫醒了几次。
    woken: usize,
}

impl Script {
    fn new() -> Self {
        let start = Instant::now();
        Self {
            start,
            now: Cell::new(start),
            per_look: Duration::ZERO,
            steps: VecDeque::new(),
            woken: 0,
        }
    }

    /// 安排一步，按时刻先后加。
    fn at(mut self, at: Duration, step: impl FnOnce() + 'static) -> Self {
        assert!(self.steps.back().is_none_or(|(last, _)| *last <= at));
        self.steps.push_back((at, Box::new(step)));
        self
    }

    fn run_steps_until(&mut self, until: Instant, bell: Option<&Bell>) {
        while let Some((at, _)) = self.steps.front()
            && self.start + *at <= until
        {
            let (at, step) = self.steps.pop_front().expect("刚看过");
            self.now.set(self.now.get().max(self.start + at));
            step();
            if bell.is_some_and(Bell::is_rung) {
                self.woken += 1;
                return;
            }
        }
        self.now.set(self.now.get().max(until));
    }

    /// 从头到尾等一刻，安排的步都做完。
    fn idle(mut self, server: &mut Harness) -> Self {
        server.world.idle_until(self.start + TICK, &mut self);
        assert!(self.steps.is_empty(), "安排的步都在这一刻里");
        self
    }
}

impl Timing for Script {
    fn now(&self) -> Instant {
        let now = self.now.get();
        self.now.set(now + self.per_look);
        now
    }

    fn sleep(&mut self, duration: Duration) {
        self.run_steps_until(self.now.get() + duration, None);
    }

    fn wait(&mut self, until: Instant, bell: &Bell) {
        self.run_steps_until(until, Some(bell));
    }
}

fn dig(action: PlayerActionKind, pos: BlockPos, sequence: i32) -> PlayRequest {
    PlayRequest::PlayerAction {
        action,
        pos,
        face: Direction::Up,
        sequence,
    }
}

fn walk_to(position: Vec3) -> PlayRequest {
    PlayRequest::MovePlayer {
        position: Some(position),
        rotation: None,
        on_ground: true,
        horizontal_collision: false,
    }
}

/// 客户端对收到的最后一次传送的确认：照做，把号和位置报回来。
///
/// The client's confirmation of the last teleport in `frames`, at the position it was given.
fn confirm(frames: &[Frame]) -> PlayRequest {
    let teleport = frames
        .iter()
        .rfind(|frame| frame.id == clientbound::PLAYER_POSITION)
        .expect("有传送");
    let at = |index: usize| {
        f64::from_be_bytes(
            teleport.body[1 + index * 8..][..8]
                .try_into()
                .expect("够长"),
        )
    };
    PlayRequest::AcceptTeleportation {
        id: i32::from(teleport.body[0]),
        x: at(0),
        y: at(1),
        z: at(2),
        yaw: 0.0,
        pitch: 0.0,
    }
}

fn ids(frames: &[Frame]) -> Vec<i32> {
    frames.iter().map(|frame| frame.id).collect()
}

fn has_text(frames: &[Frame], text: &str) -> bool {
    frames.iter().any(|frame| {
        frame
            .body
            .windows(text.len())
            .any(|window| window == text.as_bytes())
    })
}

/// 做了几轮刻间的请求。
fn rounds(server: &mut Harness) -> u64 {
    server
        .world
        .profiler()
        .histogram(Series::Metric(Metric::BetweenTicks))
        .count()
}

/// 齐步单岛的世界和两名创造模式的管理员。
fn two_admins(mut server: Harness) -> (Harness, Client, Client) {
    let first = server.join_and_settle("Ada");
    let second = server.join_and_settle("Ben");
    for client in [&first, &second] {
        let player = region_of_player(&mut server.world, client.id)
            .players
            .get_mut(&client.id)
            .expect("刚进服");
        player.permission_level = 4;
        player.game_mode = GameMode::Creative;
    }
    server.tick();
    server.tick();
    first.take_frames();
    second.take_frames();
    (server, first, second)
}

/// 齐步（一个岛）和分离（tick 线程）各跑一遍。
fn both_drives(test: fn(Harness)) {
    bounded(move || {
        test(Harness::new_with_island_threads(2, false, 0));
        test(Harness::new_with_island_threads(2, false, 2));
    });
}

/// 刻间挖一格：挖的人马上收到方块变化、紧跟着确认，旁人要到下一刻；下一刻不再确认第二次。
/// 改坏确认：先确认再广播，第一条断言失败；刷给所有人，第二条失败。
///
/// A block dug between ticks: the digger gets the block change and then the
/// acknowledgement at once, a bystander with the next tick, and the tick does
/// not acknowledge again. Break-it: acknowledging before broadcasting fails
/// the first assertion, flushing to everyone the second.
#[test]
fn a_dig_is_answered_between_ticks() {
    both_drives(|server| {
        let (mut server, digger, bystander) = two_admins(server);
        let courier = server.courier();
        let pos = BlockPos::new(10, -61, 8);
        let seen = Arc::new(Mutex::new((Vec::new(), Vec::new())));
        let script = Script::new()
            .at(10 * MS, {
                let digger = digger.clone();
                move || {
                    courier.request(&digger, dig(PlayerActionKind::StartDestroyBlock, pos, 7));
                }
            })
            .at(11 * MS, {
                let (digger, bystander) = (digger.clone(), bystander.clone());
                let seen = Arc::clone(&seen);
                move || {
                    *seen.lock().unwrap() = (digger.take_frames(), bystander.take_frames());
                }
            })
            .idle(&mut server);
        assert_eq!(script.woken, 1);
        assert_eq!(rounds(&mut server), 1);
        let (own, others) = std::mem::take(&mut *seen.lock().unwrap());
        let own: Vec<i32> = ids(&own)
            .into_iter()
            .filter(|id| [clientbound::BLOCK_UPDATE, clientbound::BLOCK_CHANGED_ACK].contains(id))
            .collect();
        assert_eq!(
            own,
            [clientbound::BLOCK_UPDATE, clientbound::BLOCK_CHANGED_ACK],
            "先是方块变化，再是确认"
        );
        assert!(others.is_empty(), "旁人的包等到刻末");
        assert_eq!(server.region().chunks.block(pos), Some(blocks::AIR));

        server.tick();
        assert!(
            !ids(&digger.take_frames()).contains(&clientbound::BLOCK_CHANGED_ACK),
            "已经确认过了"
        );
        assert!(ids(&bystander.take_frames()).contains(&clientbound::BLOCK_UPDATE));
        assert_eq!(rounds(&mut server), 1);
    });
}

/// 停手时还没挖够、转成延迟破坏的那次不在刻间确认，照旧由刻里确认。改坏确认：去掉
/// `breaks_later` 的判断，刻间就会看到确认。
///
/// A dig let go too early becomes a delayed destroy and is not acknowledged
/// between ticks; the tick still does it. Break-it: without the `breaks_later`
/// check the acknowledgement shows up between ticks.
#[test]
fn a_delayed_destroy_is_acknowledged_by_the_tick() {
    both_drives(|server| {
        let (mut server, digger, _) = two_admins(server);
        region_of_player(&mut server.world, digger.id)
            .players
            .get_mut(&digger.id)
            .expect("在线")
            .game_mode = GameMode::Survival;
        let courier = server.courier();
        let pos = BlockPos::new(10, -61, 8);
        let early = Arc::new(Mutex::new(Vec::new()));
        Script::new()
            .at(MS, {
                let digger = digger.clone();
                move || {
                    courier.request(&digger, dig(PlayerActionKind::StartDestroyBlock, pos, 1));
                    courier.request(&digger, dig(PlayerActionKind::StopDestroyBlock, pos, 2));
                }
            })
            .at(20 * MS, {
                let digger = digger.clone();
                let early = Arc::clone(&early);
                move || *early.lock().unwrap() = digger.take_ids()
            })
            .idle(&mut server);
        assert!(
            !early
                .lock()
                .unwrap()
                .contains(&clientbound::BLOCK_CHANGED_ACK)
        );
        server.tick();
        let frames = digger.take_frames();
        let acks: Vec<&[u8]> = frames
            .iter()
            .filter(|frame| frame.id == clientbound::BLOCK_CHANGED_ACK)
            .map(|frame| &frame.body[..])
            .collect();
        assert_eq!(acks, [&[2_u8][..]], "刻里一次确认到最后那个");
    });
}

/// 移动这类包不叫醒世界线程，等到下一刻；有别的请求叫醒它时一起按先后做掉。
///
/// Moves do not wake the world thread and wait for the tick; when something
/// else wakes it they are handled along with it, in order.
#[test]
fn moves_wait_for_the_tick_or_ride_along() {
    both_drives(|server| {
        let (mut server, client, _) = two_admins(server);
        let courier = server.courier();
        let start = server.region().players[&client.id].position();
        let step =
            move |n: i32| walk_to(Vec3::new(start.x + 0.05 * f64::from(n), start.y, start.z));
        let mut script = Script::new();
        for n in 1..=40 {
            let (courier, client) = (courier.clone(), client.clone());
            script = script.at(MS * n, move || {
                courier.request(&client, step(n as i32));
                courier.request(&client, PlayRequest::Other(serverbound::CLIENT_TICK_END));
            });
        }
        let script = script.idle(&mut server);
        assert_eq!(script.woken, 0, "移动不叫醒");
        assert_eq!(rounds(&mut server), 0);
        assert_eq!(server.region().players[&client.id].position(), start);
        server.tick();
        let after = server.region().players[&client.id].position();
        assert!((after.x - start.x - 2.0).abs() < 1e-9, "{after:?}");

        let back = Arc::new(Mutex::new(false));
        Script::new()
            .at(MS, {
                let (courier, client) = (courier.clone(), client.clone());
                move || {
                    courier.request(&client, walk_to(start));
                    courier.request(&client, PlayRequest::unsigned_command("tp @s ~ ~3 ~"));
                }
            })
            .at(5 * MS, {
                let (client, back) = (client.clone(), Arc::clone(&back));
                move || {
                    *back.lock().unwrap() =
                        client.take_ids().contains(&clientbound::PLAYER_POSITION);
                }
            })
            .idle(&mut server);
        assert!(*back.lock().unwrap());
        let there = server.region().players[&client.id].position();
        assert_eq!(
            (there.x, there.y),
            (start.x, start.y + 3.0),
            "先走回去，再从那里传送"
        );
        server.tick();
    });
}

/// 刻间上床，客户端在同一段空闲里就确认了传送：官方两者之间隔着一次连接刻，速度检查的起点已经
/// 换成床上，所以不能再传送一次。改坏确认：去掉 `reset_origin_of_relocated`，多出一次传送。
///
/// A bed clicked between ticks whose teleport the client confirms within the same wait.
/// Vanilla has a connection tick in between that moves the origin of the speed check onto
/// the bed, so there must be no second teleport. Break-it: without
/// `reset_origin_of_relocated` there is one.
#[test]
fn a_teleport_confirmed_before_the_next_tick_stands() {
    bounded(|| {
        let (mut server, client, foot, _) = bed_scene();
        let courier = server.courier();
        let script = Script::new()
            .at(5 * MS, {
                let (courier, client) = (courier.clone(), client.clone());
                move || {
                    courier.request(
                        &client,
                        PlayRequest::UseItemOn {
                            hand: Hand::Main,
                            pos: foot,
                            face: Direction::Up,
                            cursor: (0.5, 0.5, 0.5),
                            inside: false,
                            world_border_hit: false,
                            sequence: 1,
                        },
                    );
                }
            })
            .at(15 * MS, {
                let (courier, client) = (courier.clone(), client.clone());
                move || courier.request(&client, confirm(&client.take_frames()))
            })
            .idle(&mut server);
        assert_eq!(script.woken, 1, "确认不叫醒，等下一刻");
        server.tick();
        let player = &server.region().players[&client.id];
        assert!(player.sleep.is_some(), "还睡着");
        assert!(player.teleport.awaiting_position.is_none(), "确认过了");
        assert!(!client.take_ids().contains(&clientbound::PLAYER_POSITION));
    });
}

/// 移动被拒、在刻间拉回原处，不给新的速度检查起点：不然一刻里每拉回一次就能多走一段。
/// 改坏确认：`reset_origin_of_relocated` 不看 `last_good`，第二次就走成了。
///
/// A move rejected and pulled back between ticks does not grant a new origin for the speed
/// check, or each pull-back in a tick would allow more distance. Break-it: when
/// `reset_origin_of_relocated` ignores `last_good`, the second move goes through.
#[test]
fn a_pull_back_grants_no_extra_distance() {
    both_drives(|server| {
        let (mut server, client, _) = two_admins(server);
        region_of_player(&mut server.world, client.id)
            .players
            .get_mut(&client.id)
            .expect("在线")
            .game_mode = GameMode::Survival;
        let courier = server.courier();
        let start = server.region().players[&client.id].position();
        let away = move |blocks: f64| walk_to(Vec3::new(start.x + blocks, start.y, start.z));
        Script::new()
            .at(5 * MS, {
                let (courier, client) = (courier.clone(), client.clone());
                move || {
                    for request in [
                        away(9.0),
                        PlayRequest::Other(serverbound::CLIENT_TICK_END),
                        away(29.0),
                        PlayRequest::Other(serverbound::CLIENT_TICK_END),
                        PlayRequest::unsigned_command("help"),
                    ] {
                        courier.request(&client, request);
                    }
                }
            })
            .at(15 * MS, {
                let (courier, client) = (courier.clone(), client.clone());
                move || {
                    courier.request(&client, confirm(&client.take_frames()));
                    courier.request(&client, PlayRequest::Other(serverbound::CLIENT_TICK_END));
                    courier.request(&client, away(25.0));
                    courier.request(&client, PlayRequest::Other(serverbound::CLIENT_TICK_END));
                }
            })
            .idle(&mut server);
        assert_eq!(
            server.region().players[&client.id].position().x,
            start.x + 9.0
        );
        server.tick();
        assert_eq!(
            server.region().players[&client.id].position().x,
            start.x + 9.0,
            "从这一刻的起点算太远，还是被拒"
        );
    });
}

/// 刻间一次次零碎地做，和攒到下一刻开头一次做完，世界和每个客户端看到的先后都一样。
/// 改坏确认：把一轮里的次序倒过来，指纹就不同。
///
/// Handling requests piecemeal between ticks leaves the world as handling
/// them all at the next tick start does. Break-it: reverse the order within a
/// round and the fingerprints differ.
#[test]
fn between_ticks_equals_the_next_tick_start() {
    bounded(|| {
        for threads in [0, 4] {
            let run = |between: bool| {
                let mut scene = scene(33, threads);
                prepare(&mut scene);
                for (_, client) in &scene.clients {
                    let player = region_of_player(&mut scene.server.world, client.id)
                        .players
                        .get_mut(&client.id)
                        .expect("在线");
                    player.game_mode = GameMode::Creative;
                }
                for _ in 0..3 {
                    scene.server.tick();
                }
                let courier = scene.server.courier();
                let clients: Vec<Client> = scene
                    .clients
                    .iter()
                    .map(|(_, client)| client.clone())
                    .collect();
                let feet: Vec<Vec3> = clients
                    .iter()
                    .map(|client| {
                        region_of_player(&mut scene.server.world, client.id).players[&client.id]
                            .position()
                    })
                    .collect();
                let requests = |round: usize| {
                    let mut out: Vec<(Option<usize>, PlayRequest)> = Vec::new();
                    for (index, at) in feet.iter().enumerate() {
                        let block = |dx: i32, dy: i32| {
                            BlockPos::new(
                                at.x.floor() as i32 + dx,
                                at.y.floor() as i32 + dy,
                                at.z.floor() as i32,
                            )
                        };
                        let n = round as i32;
                        out.push((
                            Some(index),
                            walk_to(Vec3::new(at.x + 0.02 * f64::from(n), at.y, at.z)),
                        ));
                        out.push((
                            Some(index),
                            dig(
                                PlayerActionKind::StartDestroyBlock,
                                block(1 + n % 2, -1 - n / 2),
                                n + 1,
                            ),
                        ));
                        let place = block(2, 1);
                        out.push((
                            Some(index),
                            PlayRequest::unsigned_command(format!(
                                "setblock {} {} {} {}",
                                place.x,
                                place.y + n,
                                place.z,
                                ["stone", "sand", "torch", "redstone_block"][round % 4]
                            )),
                        ));
                        out.push((
                            Some(index),
                            PlayRequest::unsigned_command("summon cow ~ ~ ~2"),
                        ));
                    }
                    out
                };
                for tick in 0..6 {
                    let mut script = Script::new();
                    for part in 0..3_u32 {
                        let batch = requests(tick);
                        let third = batch.len().div_ceil(3);
                        let mut batch: Vec<_> = batch
                            .into_iter()
                            .skip(third * part as usize)
                            .take(third)
                            .collect();
                        let (courier, clients) = (courier.clone(), clients.clone());
                        script = script.at(7 * MS * (part + 1), move || {
                            for (index, request) in batch.drain(..) {
                                courier.request(&clients[index.expect("都是玩家")], request);
                            }
                        });
                    }
                    if between {
                        script.idle(&mut scene.server);
                    } else {
                        script.sleep(TICK);
                    }
                    scene.server.tick();
                }
                let done = rounds(&mut scene.server);
                assert_eq!(done > 0, between);
                let centers = scene.centers.clone();
                let mut hashes = ChunkHashes::new();
                let prints: Vec<Vec<String>> = scene
                    .server
                    .world
                    .islands
                    .iter_mut()
                    .map(|island| fingerprint(&island.region, &centers, true, &mut hashes))
                    .collect();
                prints
            };
            let (piecemeal, whole) = (run(true), run(false));
            assert_eq!(piecemeal.len(), whole.len());
            for (island, (a, b)) in piecemeal.iter().zip(&whole).enumerate() {
                for (group, (a, b)) in a.iter().zip(b).enumerate() {
                    assert!(a == b, "threads={threads} 岛 {island} 组 {group} 不同");
                }
            }
        }
    });
}

/// 离开、进服留在刻里做：刻间做到它前面为止，它和后面的都等到刻首，一条也不越过去。
/// 改坏确认：离开也在刻间做，或者跳过它接着做后面的，第二句话就会提前出现。
///
/// Leaves and joins stay with the tick: a round stops in front of them, and
/// they and everything behind wait for the tick start, nothing overtaking.
/// Break-it: handling the leave between ticks, or skipping past it, makes the
/// second line show early.
#[test]
fn leaves_and_joins_hold_back_what_follows_them() {
    both_drives(|server| {
        let (mut server, ada, ben) = two_admins(server);
        let courier = server.courier();
        let heard = Arc::new(Mutex::new(Vec::new()));
        let script = Script::new()
            .at(2 * MS, {
                let (courier, ada, ben) = (courier.clone(), ada.clone(), ben.clone());
                move || {
                    courier.request(&ada, PlayRequest::unsigned_chat("before-leave"));
                    courier.leave(&ben);
                    courier.send(Inbound::ConsoleCommand("say after-leave".to_owned()));
                }
            })
            .at(20 * MS, {
                let (courier, ada) = (courier.clone(), ada.clone());
                move || courier.request(&ada, PlayRequest::unsigned_chat("later-still"))
            })
            .at(40 * MS, {
                let (ada, heard) = (ada.clone(), Arc::clone(&heard));
                move || *heard.lock().unwrap() = ada.take_frames()
            })
            .idle(&mut server);
        assert_eq!(script.woken, 1, "停下以后不再管铃");
        let heard = std::mem::take(&mut *heard.lock().unwrap());
        assert!(has_text(&heard, "before-leave"));
        assert!(!has_text(&heard, "after-leave") && !has_text(&heard, "later-still"));
        assert!(server.region().players.contains_key(&ben.id), "还没离开");

        server.tick();
        assert!(!server.region().players.contains_key(&ben.id));
        let rest = ada.take_frames();
        let order: Vec<&str> = rest
            .iter()
            .flat_map(|frame| {
                ["after-leave", "later-still"]
                    .into_iter()
                    .filter(|text| has_text(std::slice::from_ref(frame), text))
            })
            .collect();
        assert_eq!(order, ["after-leave", "later-still"]);

        // 进服也一样：人到刻里才进来，他后面的话跟着他。
        // Joins alike: the player enters in the tick and what follows waits along.
        let cleo = server.join("Cleo");
        courier.send(Inbound::ConsoleCommand("say after-join".to_owned()));
        Script::new().idle(&mut server);
        assert!(!server.region().players.contains_key(&cleo.id));
        assert!(!has_text(&ada.take_frames(), "after-join"));
        server.tick();
        assert!(server.region().players.contains_key(&cleo.id));
        assert!(has_text(&ada.take_frames(), "after-join"));
    });
}

/// 刻间收到关服：这时不动，下一刻开头照常关服。控制台的 `stop` 在刻间执行，下一刻末尾关服。
///
/// A shutdown message between ticks does nothing until the next tick start
/// shuts down as usual; a console `stop` runs between ticks and the next tick
/// ends the world.
#[test]
fn shutdown_happens_in_the_tick() {
    both_drives(|server| {
        let threads = server.world.master.drive;
        let (mut server, ada, _) = two_admins(server);
        let courier = server.courier();
        Script::new()
            .at(3 * MS, {
                let (courier, ada) = (courier.clone(), ada.clone());
                move || {
                    courier.send(Inbound::Shutdown);
                    courier.request(&ada, PlayRequest::unsigned_chat("too-late"));
                }
            })
            .idle(&mut server);
        assert!(!ada.is_closed());
        assert!(server.world.tick().is_break());
        assert!(ada.is_closed());
        assert!(!has_text(&ada.take_frames(), "too-late"));

        let detached = threads == crate::island::IslandDrive::Detached;
        let (mut server, ada, _) = two_admins(Harness::new_with_island_threads(
            2,
            false,
            if detached { 2 } else { 0 },
        ));
        let courier = server.courier();
        Script::new()
            .at(3 * MS, move || {
                courier.send(Inbound::ConsoleCommand("stop".to_owned()));
            })
            .idle(&mut server);
        assert_eq!(rounds(&mut server), 1);
        assert!(!ada.is_closed(), "踢人和存盘在刻里");
        assert!(server.world.tick().is_break());
        assert!(ada.is_closed());
    });
}

/// `/tick freeze`、`step`、`unfreeze` 刻间执行，从紧接着的那一刻起算，走的刻数一个不多一个不少；
/// 冻结时挖方块照样当场回应。
///
/// `/tick freeze`, `step` and `unfreeze` run between ticks and count from the
/// very next tick, exactly as many as asked for; digging is still answered at
/// once while frozen.
#[test]
fn freeze_and_step_take_hold_on_the_next_tick() {
    both_drives(|server| {
        let (mut server, ada, _) = two_admins(server);
        let courier = server.courier();
        let mut between = |line: &'static str, ticks: u32| {
            let sent = courier.clone();
            Script::new()
                .at(5 * MS, move || {
                    sent.send(Inbound::ConsoleCommand(line.to_owned()));
                })
                .idle(&mut server);
            let before = server.world.master.global.time().0;
            for _ in 0..ticks {
                server.tick();
                Script::new().idle(&mut server);
            }
            server.world.master.global.time().0 - before
        };
        assert_eq!(between("tick freeze", 5), 0);
        assert_eq!(between("tick step 3", 6), 3);
        assert_eq!(between("list", 4), 0, "还冻着");
        let pos = BlockPos::new(10, -61, 8);
        let acked = Arc::new(Mutex::new(false));
        ada.take_frames();
        Script::new()
            .at(5 * MS, {
                let (courier, ada) = (courier.clone(), ada.clone());
                move || courier.request(&ada, dig(PlayerActionKind::StartDestroyBlock, pos, 3))
            })
            .at(6 * MS, {
                let (ada, acked) = (ada.clone(), Arc::clone(&acked));
                move || {
                    *acked.lock().unwrap() =
                        ada.take_ids().contains(&clientbound::BLOCK_CHANGED_ACK);
                }
            })
            .idle(&mut server);
        assert!(*acked.lock().unwrap());
        let sent = courier.clone();
        Script::new()
            .at(5 * MS, move || {
                sent.send(Inbound::ConsoleCommand("tick unfreeze".to_owned()));
            })
            .idle(&mut server);
        let before = server.world.master.global.time().0;
        for _ in 0..4 {
            server.tick();
        }
        assert_eq!(server.world.master.global.time().0 - before, 4);
    });
}

/// 空服暂停时控制台、远程命令照样当场做完、当场回，世界一刻都不走。
///
/// While paused for an empty server console and remote commands are still run
/// and answered at once, and the world does not advance.
#[test]
fn a_paused_empty_server_answers_the_console() {
    both_drives(|mut server| {
        server
            .world
            .master
            .global
            .properties
            .pause_when_empty_seconds = 1;
        for _ in 0..25 {
            server.tick();
            Script::new().idle(&mut server);
        }
        assert!(server.world.master.paused);
        let ticks = server.world.master.global.server_ticks();
        let courier = server.courier();
        let answer = Arc::new(Mutex::new(None));
        let at_ten = Arc::new(Mutex::new(None));
        Script::new()
            .at(9 * MS, {
                let answer = Arc::clone(&answer);
                move || {
                    courier.send(Inbound::RconCommand(
                        "list".to_owned(),
                        Box::new(move |text| *answer.lock().unwrap() = Some(text)),
                    ));
                }
            })
            .at(10 * MS, {
                let (answer, at_ten) = (Arc::clone(&answer), Arc::clone(&at_ten));
                move || *at_ten.lock().unwrap() = answer.lock().unwrap().clone()
            })
            .idle(&mut server);
        assert!(at_ten.lock().unwrap().is_some(), "1 ms 以后就有回话");
        server.tick();
        assert!(server.world.master.paused);
        assert_eq!(server.world.master.global.server_ticks(), ticks);
    });
}

/// 有岛还在自己线程上跑：别的岛的玩家照样当场得到回应；要全部岛的命令排着，等它回来才做；
/// 它自己的玩家的包原样留在队列里，回来以后做。
///
/// With an island still running on its thread, players of the others are
/// answered at once; commands needing every island are held until it is back;
/// its own players' packets stay queued and run after that.
#[test]
fn a_running_island_does_not_hold_up_the_others() {
    bounded(|| {
        let mut scene = scene(61, 4);
        for _ in 0..3 {
            scene.server.tick();
        }
        prepare(&mut scene);
        let (near, away) = (first_of(&scene, 0), first_of(&scene, 1));
        let mut targets = Vec::new();
        for client in [&near, &away] {
            let player = region_of_player(&mut scene.server.world, client.id)
                .players
                .get_mut(&client.id)
                .expect("在线");
            player.game_mode = GameMode::Creative;
            let at = player.position();
            targets.push(BlockPos::new(
                at.x.floor() as i32 + 2,
                at.y.floor() as i32 - 1,
                at.z.floor() as i32,
            ));
        }
        let victim = island_of_group(&mut scene, 1);
        scene.server.world.stall_island(victim, 1, 3);
        scene.server.tick();
        assert!(!scene.server.world.islands.is_parked(victim));
        near.take_frames();
        away.take_frames();

        let courier = scene.server.courier();
        let seen = Arc::new(Mutex::new(Vec::new()));
        Script::new()
            .at(4 * MS, {
                let (courier, near, away) = (courier.clone(), near.clone(), away.clone());
                let (first, second) = (targets[0], targets[1]);
                move || {
                    courier.request(&near, dig(PlayerActionKind::StartDestroyBlock, first, 1));
                    courier.request(&away, dig(PlayerActionKind::StartDestroyBlock, second, 1));
                    courier.send(Inbound::ConsoleCommand("say everyone-here".to_owned()));
                }
            })
            .at(5 * MS, {
                let (near, seen) = (near.clone(), Arc::clone(&seen));
                move || *seen.lock().unwrap() = near.take_frames()
            })
            .idle(&mut scene.server);
        let seen = std::mem::take(&mut *seen.lock().unwrap());
        assert!(ids(&seen).contains(&clientbound::BLOCK_CHANGED_ACK));
        assert!(!has_text(&seen, "everyone-here"), "命令等全部岛");
        assert!(away.take_frames().is_empty());
        assert_eq!(scene.server.world.master.hybrid.held_len(), 1);

        let mut heard = 0;
        let mut acked = false;
        for _ in 0..5 {
            scene.server.tick();
            Script::new().idle(&mut scene.server);
            heard += usize::from(has_text(&near.take_frames(), "everyone-here"));
            acked |= ids(&away.take_frames()).contains(&clientbound::BLOCK_CHANGED_ACK);
        }
        assert!(scene.server.world.islands.all_parked());
        assert_eq!(heard, 1, "不丢也不重");
        assert!(acked);
        assert_eq!(
            region_of_player(&mut scene.server.world, away.id)
                .chunks
                .block(targets[1]),
            Some(blocks::AIR)
        );
    });
}

/// 界面看一眼不等在外面跑的岛，也不叫醒世界线程，下一刻开头就有答；要改的排着等全部岛。
///
/// A look from the admin UI neither waits for an island that is still running nor wakes the world
/// thread, and is answered at the start of the next tick. A change is held for every island.
#[test]
fn the_admin_ui_looks_past_a_running_island_but_changes_wait_for_it() {
    use crate::management::panel;
    bounded(|| {
        let mut scene = scene(61, 4);
        for _ in 0..3 {
            scene.server.tick();
        }
        prepare(&mut scene);
        let victim = island_of_group(&mut scene, 1);
        scene.server.world.stall_island(victim, 1, 3);
        scene.server.tick();
        assert!(!scene.server.world.islands.is_parked(victim));

        let (seen, views) = std::sync::mpsc::channel();
        let (told, changes) = std::sync::mpsc::channel();
        let courier = scene.server.courier();
        let script = Script::new()
            .at(4 * MS, move || {
                courier.send(panel::look(move |view| seen.send(view).unwrap()));
                let night = panel::WorldChange::Time(13_000);
                courier.send(panel::change_world(night, move |done| {
                    told.send(done).unwrap();
                }));
            })
            .idle(&mut scene.server);
        assert_eq!(script.woken, 1, "只有要改的那件叫醒");
        scene.server.tick();
        let view = views.try_recv().expect("不等那个岛");
        assert_eq!(view.away, [victim]);
        assert!(!view.islands.is_empty());
        assert!(view.islands.iter().all(|island| island.id != victim));
        assert!(changes.try_recv().is_err(), "要改的等全部岛");

        for _ in 0..5 {
            scene.server.tick();
            Script::new().idle(&mut scene.server);
        }
        let done = changes.try_recv().expect("岛回来以后就做");
        assert_eq!(done.after.time.rem_euclid(24_000), 13_000);
        assert!(changes.try_recv().is_err(), "只做一次");
    });
}

/// 看一个人身上的只等他自己的岛：别的岛卡着照样有答，不在线的当场说没有；卡住的那个岛回来以后
/// 再答，这期间不拦别的岛出发。
///
/// What someone carries waits for their island only: another island being stuck does not matter,
/// someone offline is answered at once, and the stuck one's players are answered once it is back.
#[test]
fn what_a_player_carries_waits_for_their_island_only() {
    use crate::management::panel;
    bounded(|| {
        let mut scene = scene(61, 4);
        for _ in 0..3 {
            scene.server.tick();
        }
        prepare(&mut scene);
        let (near, away) = (first_of(&scene, 0), first_of(&scene, 1));
        let [near, away] = [near.id, away.id].map(|id| {
            let player = region_of_player(&mut scene.server.world, id)
                .players
                .get_mut(&id)
                .expect("在线");
            player.inventory.slots[36] = ItemStack::new(items::BAMBOO, 7);
            player.uuid
        });
        let victim = island_of_group(&mut scene, 1);
        scene.server.world.stall_island(victim, 1, 3);
        scene.server.tick();
        assert!(!scene.server.world.islands.is_parked(victim));

        let (send, answers) = std::sync::mpsc::channel();
        let courier = scene.server.courier();
        for uuid in [away, near, uuid::Uuid::from_u128(u128::MAX)] {
            let send = send.clone();
            courier.send(panel::carried(uuid, move |found| {
                send.send((uuid, found.player)).unwrap();
            }));
        }
        scene.server.tick();
        let (who, found) = answers.try_recv().expect("他的岛在");
        assert_eq!(who, near);
        let slots = found.expect("在线").inventory;
        assert_eq!((slots[0].slot, slots[0].stack.count), (0, 7));
        let (who, nobody) = answers.try_recv().expect("不在线的当场答");
        assert!(nobody.is_none(), "{who}");
        assert!(answers.try_recv().is_err(), "他的岛还没回来");

        for _ in 0..5 {
            scene.server.tick();
            Script::new().idle(&mut scene.server);
        }
        let (who, found) = answers.try_recv().expect("岛回来就答");
        assert!(who == away && found.is_some());
    });
}

/// 一大批请求做到快开刻就停，剩下的下一刻做完，一条不丢。
///
/// A flood of requests stops just before the tick and the tick does the rest,
/// losing none.
#[test]
fn a_flood_stops_before_the_tick() {
    both_drives(|server| {
        let (mut server, ada, _) = two_admins(server);
        let courier = server.courier();
        let mut script = Script::new().at(20 * MS, {
            let ada = ada.clone();
            move || {
                for n in 1..=400 {
                    let pos = BlockPos::new(6 + n % 5, -61 - n % 3, 6 + n / 7 % 5);
                    courier.request(&ada, dig(PlayerActionKind::StartDestroyBlock, pos, n));
                }
            }
        });
        // 每条看一次钟，算 0.1 ms：400 条要 40 ms，只剩 29.5 ms。
        // One look at the clock per message counts 0.1 ms: 400 need 40 ms with 29.5 left.
        script.per_look = MS / 10;
        let start = script.start;
        let script = script.idle(&mut server);
        assert_eq!(rounds(&mut server), 1);
        let over = script.now.get() - (start + TICK);
        assert!(over < MS, "没有推迟开刻：{over:?}");
        let last_ack = |frames: &[Frame]| {
            frames
                .iter()
                .filter(|frame| frame.id == clientbound::BLOCK_CHANGED_ACK)
                .map(|frame| {
                    mc_bamboo_protocol::codec::Reader::new(&frame.body)
                        .varint()
                        .unwrap()
                })
                .next_back()
        };
        let first = last_ack(&ada.take_frames()).expect("先回了一部分");
        assert!((200..400).contains(&first), "{first}");
        server.tick();
        assert_eq!(last_ack(&ada.take_frames()), Some(400));
    });
}

/// 这一刻开头已经收走的请求不会让刻间再白做一轮。
///
/// Requests already taken by the tick start cause no empty round afterwards.
#[test]
fn a_handled_request_leaves_the_bell_quiet() {
    both_drives(|server| {
        let (mut server, ada, _) = two_admins(server);
        server.request(&ada, PlayRequest::unsigned_chat("hello"));
        server.tick();
        let script = Script::new().idle(&mut server);
        assert_eq!((script.woken, rounds(&mut server)), (0, 0));
    });
}

/// Director 线程开着：每一轮先收回宿主再做，要碰宿主的命令（强制加载）照样能做，做完又借出去。
///
/// With the Director thread on, each round recalls the host first, so commands
/// that touch it (force-loading) work, and lends it again afterwards.
#[test]
fn rounds_take_the_host_back_from_the_director_thread() {
    bounded(|| {
        let dir = super::tests::D6TempDir::new("between-ticks-director");
        let mut server = Harness::new_islands_hybrid_with_save(2, &dir.0, 2, 2, true);
        let ada = server.join_and_settle("Ada");
        region_of_player(&mut server.world, ada.id)
            .players
            .get_mut(&ada.id)
            .expect("在线")
            .permission_level = 4;
        server.tick();
        let courier = server.courier();
        for round in 0..10 {
            let (forced, ada) = (courier.clone(), ada.clone());
            Script::new()
                .at(5 * MS, move || {
                    forced.request(
                        &ada,
                        PlayRequest::unsigned_command(format!("forceload add {} 4096", round * 16)),
                    );
                })
                .at(15 * MS, {
                    let courier = courier.clone();
                    move || courier.send(Inbound::ConsoleCommand("forceload query".to_owned()))
                })
                .idle(&mut server);
            server.tick();
        }
        assert_eq!(rounds(&mut server), 20);
        assert!(server.world.directors.iter().any(|(_, on)| on.is_some()));
        server.shut_down();
    });
}
