//! 玩家间配对增量和改动之前的整个重判（`entity_sync::reference`）逐字节对拍，外加
//! 「只跳过输入没变的对」的边界：旁观、镜头、视距、换维度、区块晚发、区块内瞬移、边界上
//! 一点点走。最后是交替计时的微基准。
//!
//! Incremental player pairing against the old full pass
//! (`entity_sync::reference`), byte for byte, plus the edges of "skip only
//! pairs whose inputs did not change", and an alternating micro benchmark.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

use mc_bamboo_core::Vec3;
use mc_bamboo_protocol::packet::play::{ClientInformation, GameMode};
use uuid::Uuid;

use crate::{
    entity_sync::{self, reference},
    inbound::{PlayerId, PlayerSink},
    outgoing::Outgoing,
    player::Player,
    region::Region,
};

/// 一名玩家收到的全部字节。 / Every byte one player received.
type Bytes = Arc<Mutex<Vec<u8>>>;

#[derive(Default)]
struct RecordingSink(Bytes);

impl PlayerSink for RecordingSink {
    fn send(&mut self, frames: Outgoing) -> bool {
        self.0
            .lock()
            .expect("假 sink 不会被别的线程同时写")
            .extend(frames.to_raw_bytes());
        true
    }

    fn close(&mut self) {}
}

fn player(id: i32, x: f64, z: f64, view_distance: i8) -> Player {
    let client = ClientInformation {
        view_distance,
        ..ClientInformation::default()
    };
    Player::new(
        PlayerId(id),
        Uuid::from_u128(id as u128),
        format!("P{id}"),
        GameMode::Creative,
        client,
        Vec3::new(x, -60.0, z),
    )
}

/// 线性同余的伪随机序列。
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0 >> 33
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    /// [0, 1) 的小数。
    fn unit(&mut self) -> f64 {
        self.next() as f64 / (1_u64 << 31) as f64
    }

    fn chance(&mut self, percent: u64) -> bool {
        self.below(100) < percent
    }
}

/// 两份相同的世界：`old` 用改动之前的整个重判，`new` 用增量配对。所有改动两边都做一遍。
///
/// Two identical worlds: `old` pairs by the old full pass, `new` incrementally.
struct Pair {
    old: Region,
    new: Region,
    sinks: BTreeMap<PlayerId, (Bytes, Bytes)>,
}

impl Pair {
    fn new(view_distance: i32) -> Self {
        Self {
            old: Region::new(view_distance, 100, false),
            new: Region::new(view_distance, 100, false),
            sinks: BTreeMap::new(),
        }
    }

    fn regions(&mut self) -> [&mut Region; 2] {
        [&mut self.old, &mut self.new]
    }

    fn join(&mut self, id: i32, x: f64, z: f64, view_distance: i8) {
        let a = Arc::new(Mutex::new(Vec::new()));
        let b = Arc::new(Mutex::new(Vec::new()));
        self.old
            .links
            .add(PlayerId(id), Box::new(RecordingSink(a.clone())));
        self.new
            .links
            .add(PlayerId(id), Box::new(RecordingSink(b.clone())));
        for region in self.regions() {
            region.insert_player(player(id, x, z, view_distance));
        }
        self.sinks.insert(PlayerId(id), (a, b));
    }

    /// 正式的离开顺序：先 `on_leave`（发移除包），再从岛上拿掉。
    fn leave(&mut self, id: PlayerId) {
        for region in self.regions() {
            entity_sync::on_leave(region, id);
            region.links.flush();
            region.remove_player(id);
            region.links.remove(id);
        }
        let (a, b) = self.sinks.remove(&id).expect("玩家在场");
        assert_eq!(
            *a.lock().expect("锁"),
            *b.lock().expect("锁"),
            "离开时 {id:?} 收到的字节必须相同"
        );
    }

    fn with_player(&mut self, id: PlayerId, f: impl Fn(&mut Player, &mut Region)) {
        for region in self.regions() {
            let mut player = region.players.remove(&id).expect("玩家在场");
            f(&mut player, region);
            region.players.insert(id, player);
        }
    }

    fn position(&self, id: PlayerId) -> Vec3 {
        self.new.players[&id].position()
    }

    fn move_to(&mut self, id: PlayerId, x: f64, z: f64) {
        self.with_player(id, |player, region| {
            player.set_position(&mut region.player_grid, Vec3::new(x, -60.0, z));
        });
    }

    fn set_game_mode(&mut self, id: PlayerId, mode: GameMode) {
        self.with_player(id, |player, _| player.game_mode = mode);
    }

    fn set_camera(&mut self, id: PlayerId, camera: Option<i32>) {
        self.with_player(id, |player, _| player.camera = camera);
    }

    fn set_client_view(&mut self, id: PlayerId, view_distance: i8) {
        self.with_player(id, |player, _| player.client.view_distance = view_distance);
    }

    fn change_dimension(&mut self, id: PlayerId) {
        for region in self.regions() {
            entity_sync::on_change_dimension(region, id);
        }
    }

    /// 给这名玩家确认一批：之后每刻最多发 `desired` 个区块。
    fn acknowledge(&mut self, id: PlayerId, desired: f32) {
        self.with_player(id, |player, _| {
            player.chunks.sender.acknowledge_for_test(desired);
        });
    }

    /// 一刻：视图跟上位置，配对和同步（两边各用自己的），发区块，刷出。逐名玩家比这一刻
    /// 收到的全部字节和每名玩家的观察者集合；返回这一刻的进入 / 离开个数。
    fn step(&mut self) -> usize {
        let before: Vec<(PlayerId, Vec<PlayerId>)> = seen_sets(&self.new);
        for region in self.regions() {
            crate::chunk_tracking::update_views(region);
        }
        reference::sync_entities(&mut self.old);
        entity_sync::sync_entities(&mut self.new);
        for region in self.regions() {
            crate::chunk_tracking::send_chunks(region);
            region.links.flush();
        }
        for (&id, (a, b)) in &self.sinks {
            let first = std::mem::take(&mut *a.lock().expect("锁"));
            let second = std::mem::take(&mut *b.lock().expect("锁"));
            assert!(first == second, "玩家 {id:?} 这一刻收到的字节必须逐位相同");
        }
        let after = seen_sets(&self.new);
        assert_eq!(seen_sets(&self.old), after, "观察者集合必须逐刻相同");
        let before: BTreeMap<_, _> = before.into_iter().collect();
        after
            .iter()
            .map(|(id, now)| {
                let was = before.get(id).cloned().unwrap_or_default();
                now.iter().filter(|viewer| !was.contains(viewer)).count()
                    + was.iter().filter(|viewer| !now.contains(viewer)).count()
            })
            .sum()
    }

    /// 一直确认、一直发，直到谁都没有待发的区块；中间每一刻照样对拍。
    fn settle(&mut self) {
        for _ in 0..100 {
            let ids: Vec<PlayerId> = self.sinks.keys().copied().collect();
            for id in ids {
                self.acknowledge(id, 64.0);
            }
            self.step();
            if self
                .new
                .players
                .values()
                .all(|player| player.chunks.sender.pending_is_empty_for_test())
            {
                return;
            }
        }
        panic!("区块一直没发完");
    }

    fn sees(&self, viewer: PlayerId, target: PlayerId) -> bool {
        self.new.players[&target].sync.seen_by().contains(&viewer)
    }
}

fn seen_sets(region: &Region) -> Vec<(PlayerId, Vec<PlayerId>)> {
    region
        .players
        .iter()
        .map(|(&id, player)| (id, player.sync.seen_by().iter().copied().collect()))
        .collect()
}

/// 随机场景：十来名玩家分在几堆（离视距边界很近的、很远的），每刻随机小步走、跨区块走、
/// 在区块里瞬移、远距离传送、改视距、切旁观、换镜头、换维度、进服和离开；区块按随机的速度
/// 一点点发。两份实现逐刻比每名玩家收到的全部字节和观察者集合。
///
/// Random scene: a dozen players in a few groups (near the range edge and far
/// away) take small steps, cross chunks, jump inside a chunk, teleport, change
/// view distance, toggle spectator, switch cameras, change dimension, join and
/// leave, while chunks trickle out at random rates. Every byte and observer set
/// must match the old full pass tick by tick.
#[test]
fn incremental_pairing_matches_the_full_pass_byte_for_byte() {
    const CENTERS: [(f64, f64); 4] = [(8.5, 8.5), (118.0, 3.0), (5.0, 66.0), (420.0, -380.0)];
    let mut changes = 0;
    for (seed, server_view) in [(1_u64, 8), (7, 4), (42, 10), (1337, 8), (2026, 6)] {
        let mut rng = Rng(seed);
        let mut pair = Pair::new(server_view);
        let mut next_id = 1;
        for index in 0..12 {
            let (cx, cz) = CENTERS[index % CENTERS.len()];
            let x = cx + rng.unit() * 24.0 - 12.0;
            let z = cz + rng.unit() * 24.0 - 12.0;
            pair.join(next_id, x, z, (2 + rng.below(11)) as i8);
            next_id += 1;
        }
        pair.settle();
        for _tick in 0..160 {
            let ids: Vec<PlayerId> = pair.sinks.keys().copied().collect();
            for &id in &ids {
                let at = pair.position(id);
                let roll = rng.below(100);
                let (x, z) = if roll < 40 {
                    (at.x + rng.unit() * 0.8 - 0.4, at.z + rng.unit() * 0.8 - 0.4)
                } else if roll < 60 {
                    (at.x, at.z)
                } else if roll < 80 {
                    (at.x + rng.unit() * 8.0 - 4.0, at.z + rng.unit() * 8.0 - 4.0)
                } else if roll < 90 {
                    (
                        at.x + rng.unit() * 40.0 - 20.0,
                        at.z + rng.unit() * 40.0 - 20.0,
                    )
                } else if roll < 95 {
                    // 在自己的区块里瞬移到任意一点。
                    // Jump anywhere inside the own chunk.
                    (
                        (at.x / 16.0).floor() * 16.0 + rng.unit() * 16.0,
                        (at.z / 16.0).floor() * 16.0 + rng.unit() * 16.0,
                    )
                } else {
                    let (cx, cz) = CENTERS[rng.below(CENTERS.len() as u64) as usize];
                    (cx + rng.unit() * 60.0 - 30.0, cz + rng.unit() * 60.0 - 30.0)
                };
                pair.move_to(id, x, z);
                if rng.chance(3) {
                    pair.set_client_view(id, (2 + rng.below(11)) as i8);
                }
                if rng.chance(3) {
                    let mode = if pair.new.players[&id].game_mode == GameMode::Spectator {
                        GameMode::Creative
                    } else {
                        GameMode::Spectator
                    };
                    pair.set_game_mode(id, mode);
                }
                if rng.chance(3) {
                    let camera = if pair.new.players[&id].camera.is_some() {
                        None
                    } else {
                        Some(ids[rng.below(ids.len() as u64) as usize].0)
                    };
                    pair.set_camera(id, camera);
                }
                if rng.chance(50) {
                    let desired = [1.0, 3.0, 9.0, 64.0][rng.below(4) as usize];
                    pair.acknowledge(id, desired);
                }
            }
            if rng.chance(2) {
                let id = ids[rng.below(ids.len() as u64) as usize];
                pair.change_dimension(id);
            }
            if ids.len() > 6 && rng.chance(3) {
                pair.leave(ids[rng.below(ids.len() as u64) as usize]);
            }
            if ids.len() < 16 && rng.chance(4) {
                let (cx, cz) = CENTERS[rng.below(CENTERS.len() as u64) as usize];
                pair.join(
                    next_id,
                    cx + rng.unit() * 30.0 - 15.0,
                    cz + rng.unit() * 30.0 - 15.0,
                    (2 + rng.below(11)) as i8,
                );
                next_id += 1;
            }
            changes += pair.step();
        }
    }
    assert!(
        changes > 500,
        "随机场景要真的产生很多进入 / 离开（{changes}）"
    );
}

/// 两人挨着站好、互相看得见。
fn two_close() -> (Pair, PlayerId, PlayerId) {
    let mut pair = Pair::new(8);
    pair.join(1, 8.5, 8.5, 8);
    pair.join(2, 10.5, 8.5, 8);
    pair.settle();
    let (a, b) = (PlayerId(1), PlayerId(2));
    assert!(pair.sees(a, b) && pair.sees(b, a));
    (pair, a, b)
}

/// 只切旁观、谁都不动：不旁观的人看不见旁观者，下一刻就离开；切回来再进入。
///
/// Only toggling spectator, nobody moving: the non-spectator loses the
/// spectator at once and gets him back after switching back.
#[test]
fn switching_to_spectator_in_place_is_judged_again() {
    let (mut pair, a, b) = two_close();
    for _ in 0..3 {
        pair.step();
    }
    pair.set_game_mode(a, GameMode::Spectator);
    assert_eq!(pair.step(), 1);
    assert!(!pair.sees(b, a), "不旁观的看不见旁观者");
    assert!(pair.sees(a, b), "旁观者照样看得见别人");
    pair.set_game_mode(a, GameMode::Creative);
    assert_eq!(pair.step(), 1);
    assert!(pair.sees(b, a));
}

/// 旁观的观察者看不见镜头不在自己身上的玩家：只换目标的镜头也要重判。
///
/// A spectating viewer cannot see a player whose camera is elsewhere: changing
/// only the target's camera is judged again.
#[test]
fn a_camera_change_in_place_is_judged_again() {
    let (mut pair, a, b) = two_close();
    pair.set_game_mode(a, GameMode::Spectator);
    pair.step();
    assert!(pair.sees(a, b));
    pair.set_camera(b, Some(a.0));
    assert_eq!(pair.step(), 1);
    assert!(!pair.sees(a, b));
    pair.set_camera(b, None);
    assert_eq!(pair.step(), 1);
    assert!(pair.sees(a, b));
}

/// 只改客户端视距：可见距离变了，重判。
///
/// Only the client view distance changes: the range changed, judge again.
#[test]
fn a_smaller_view_distance_in_place_is_judged_again() {
    let mut pair = Pair::new(8);
    pair.join(1, 8.5, 8.5, 8);
    pair.join(2, 8.5 + 100.0, 8.5, 8);
    pair.settle();
    let (a, b) = (PlayerId(1), PlayerId(2));
    assert!(pair.sees(a, b));
    pair.set_client_view(a, 4);
    pair.settle();
    assert!(!pair.sees(a, b), "视距 4 只有 64 格");
    pair.set_client_view(a, 8);
    pair.settle();
    assert!(pair.sees(a, b));
}

/// 换维度把两边的配对都清了：下一刻照整个重判的结果重新配上。
///
/// A dimension change clears both directions; the next tick pairs again exactly
/// as the full pass does.
#[test]
fn a_dimension_change_is_judged_again() {
    let (mut pair, a, b) = two_close();
    pair.change_dimension(a);
    assert!(!pair.sees(a, b) && !pair.sees(b, a));
    assert_eq!(pair.step(), 2);
    assert!(pair.sees(a, b) && pair.sees(b, a));
}

/// 观察者的区块晚几刻才发到：谁都不动，区块一到就进入（区块日志带出这一对）。
///
/// The viewer's chunk arrives a few ticks late: nobody moves, and the pair
/// enters as soon as the chunk is sent (the chunk log brings the pair up).
#[test]
fn a_chunk_sent_later_pairs_without_anyone_moving() {
    let mut pair = Pair::new(8);
    pair.join(1, 8.5, 8.5, 8);
    pair.settle();
    // 远处的人一刻只收 1 个区块，离他最远的区块（原点那边）最后才到。
    // The newcomer gets one chunk a tick; the origin side arrives last.
    pair.join(2, 8.5 + 60.0, 8.5, 8);
    let (a, b) = (PlayerId(1), PlayerId(2));
    let mut entered_at = None;
    for tick in 0..400 {
        pair.acknowledge(b, 1.0);
        pair.acknowledge(a, 64.0);
        pair.step();
        if entered_at.is_none() && pair.sees(b, a) {
            entered_at = Some(tick);
        }
    }
    let entered_at = entered_at.expect("区块发到之后要看得见");
    assert!(entered_at > 5, "区块要晚几刻才到（第 {entered_at} 刻）");
}

/// 两人在各自的区块里沿对角线瞬移，区块不变，距离从可见距离以内跳到以外：只凭区块看不出
/// 有变化，要靠离锚点的距离重判。
///
/// Both players jump diagonally inside their own chunks, the chunks stay the
/// same and the distance jumps from inside the range to outside: only the
/// distance from the anchor reveals the change.
#[test]
fn jumping_inside_a_chunk_across_the_range_is_judged_again() {
    let mut pair = Pair::new(8);
    // 可见距离 128。锚点在区块 (0,0) 的 (15.9, 15.9) 和区块 (5,5) 的 (80.1, 80.1)，相距
    // 90.8 格，离边界超过 2·SKIN，这一对定了。
    // Range 128; anchors 90.8 blocks apart, more than 2·SKIN inside: settled.
    pair.join(1, 15.9, 15.9, 8);
    pair.join(2, 80.1, 80.1, 8);
    pair.settle();
    let (a, b) = (PlayerId(1), PlayerId(2));
    assert!(pair.sees(a, b) && pair.sees(b, a));
    // 各自跳到自己区块的另一个角：(0.1, 0.1) 和 (95.9, 95.9)，相距 135.5 格，看不见了。
    // Each jumps to the far corner of its own chunk: 135.5 blocks apart.
    pair.move_to(a, 0.1, 0.1);
    pair.move_to(b, 95.9, 95.9);
    assert_eq!(pair.step(), 2);
    assert!(!pair.sees(a, b) && !pair.sees(b, a));
}

/// 正好站在可见距离上（等于算看得见），一点点进出：每一刻都和整个重判相同。
///
/// Standing exactly at the range (equal counts as visible) and stepping in and
/// out by tiny amounts: every tick matches the full pass.
#[test]
fn tiny_steps_across_the_edge_follow_the_full_pass() {
    let mut pair = Pair::new(8);
    pair.join(1, 0.5, 0.5, 8);
    pair.join(2, 128.5, 0.5, 8);
    pair.settle();
    let (a, b) = (PlayerId(1), PlayerId(2));
    assert!(pair.sees(a, b), "正好 128 格算看得见");
    let mut flips = 0;
    for step in 0..40 {
        let offset = if step % 3 == 0 { 1.0e-9 } else { -1.0e-9 };
        pair.move_to(b, 128.5 + offset * f64::from(step % 5), 0.5);
        flips += pair.step();
    }
    assert!(flips > 10, "边界上要真的来回进出（{flips}）");
}

/// 离开的观察者：留下的人都要从 `seen_by` 里去掉他（整个重判时是「查无此人，离开」）。
///
/// A departed viewer: everyone left behind drops him from `seen_by`.
#[test]
fn a_departed_viewer_leaves_every_seen_by() {
    let mut pair = Pair::new(8);
    for id in 1..=5 {
        pair.join(id, 8.5 + f64::from(id), 8.5, 8);
    }
    pair.settle();
    pair.leave(PlayerId(3));
    pair.step();
    for id in [1, 2, 4, 5] {
        assert!(!pair.sees(PlayerId(3), PlayerId(id)));
    }
}

/// 站着不动的目标：观察者一下传送到远处，这一对只能靠「观察者变了」重判，两边都要离开。
///
/// A target standing still while its viewer teleports far away: only the
/// viewer having changed brings the pair up again, and both sides leave.
#[test]
fn a_viewer_teleporting_away_leaves_a_still_target() {
    let mut pair = Pair::new(8);
    pair.join(1, 8.5, 8.5, 8);
    pair.join(2, 40.5, 8.5, 8);
    pair.settle();
    let (a, b) = (PlayerId(1), PlayerId(2));
    assert!(pair.sees(a, b) && pair.sees(b, a));
    pair.move_to(b, 308.5, 8.5);
    assert_eq!(pair.step(), 2);
    assert!(!pair.sees(a, b) && !pair.sees(b, a));
}

/// 交替计时：`BENCH_PLAYERS` 名玩家（缺省 80）在出生点半径 8 格里游走（和压测 wander 一样，
/// 每刻 0.215 格、方向慢慢偏），每刻按客户端的速度确认区块。两份世界每刻各配对一次，
/// 分别计时，`BENCH_ROUNDS` 轮（缺省 4）× `BENCH_TICKS` 刻（缺省 400）。
///
/// Alternating timing: players wander within 8 blocks of spawn like the load
/// test's wander pattern; each tick both worlds pair once and are timed apart.
#[test]
#[ignore = "基准，用 release 手动跑"]
fn pairing_bench_wander() {
    let number = |name: &str, default: usize| {
        std::env::var(name)
            .ok()
            .and_then(|text| text.trim().parse().ok())
            .unwrap_or(default)
    };
    let players = number("BENCH_PLAYERS", 80);
    let rounds = number("BENCH_ROUNDS", 4);
    let ticks = number("BENCH_TICKS", 400);
    let radius = number("BENCH_RADIUS", 8) as f64;
    let mut pair = Pair::new(8);
    let mut rng = Rng(99);
    let mut angles = Vec::new();
    for index in 0..players {
        let angle = std::f64::consts::TAU * index as f64 / players as f64;
        pair.join(index as i32 + 1, 8.5, 8.5, 8);
        angles.push(angle);
    }
    pair.settle();
    for round in 0..rounds {
        let mut old_nanos = 0_u128;
        let mut new_nanos = 0_u128;
        let mut changes = 0;
        for tick in 0..ticks {
            let ids: Vec<PlayerId> = pair.sinks.keys().copied().collect();
            for (index, &id) in ids.iter().enumerate() {
                let at = pair.position(id);
                angles[index] += (rng.unit() - 0.5) * 0.5;
                let dx = at.x - 8.5;
                let dz = at.z - 8.5;
                if (dx * dx + dz * dz).sqrt() > radius {
                    angles[index] = (-dz).atan2(-dx) + (rng.unit() - 0.5) * 0.5;
                }
                let step = 4.3 / 20.0;
                pair.move_to(
                    id,
                    at.x + angles[index].cos() * step,
                    at.z + angles[index].sin() * step,
                );
                pair.acknowledge(id, 64.0);
            }
            for region in pair.regions() {
                crate::chunk_tracking::update_views(region);
            }
            // 交替先后，抵消缓存冷热。
            // Alternate which goes first to cancel cache warmth.
            let time_old = |pair: &mut Pair| {
                let start = std::time::Instant::now();
                reference::update_pairings(&mut pair.old);
                start.elapsed().as_nanos()
            };
            let time_new = |pair: &mut Pair| {
                let start = std::time::Instant::now();
                super::update_pairings(&mut pair.new);
                start.elapsed().as_nanos()
            };
            if tick % 2 == 0 {
                old_nanos += time_old(&mut pair);
                new_nanos += time_new(&mut pair);
            } else {
                new_nanos += time_new(&mut pair);
                old_nanos += time_old(&mut pair);
            }
            for region in pair.regions() {
                for player in region.players.values_mut() {
                    super::super::send_changes(player, &mut region.links, &region.chunks);
                }
                crate::chunk_tracking::send_chunks(region);
                region.links.flush();
            }
            let before = changes;
            for (a, b) in pair.sinks.values() {
                let first = std::mem::take(&mut *a.lock().expect("锁"));
                let second = std::mem::take(&mut *b.lock().expect("锁"));
                assert!(first == second, "基准里两份世界发出的字节也要相同");
            }
            changes = before + usize::from(seen_sets(&pair.old) != seen_sets(&pair.new));
        }
        assert_eq!(changes, 0, "两份世界的观察者集合要一直相同");
        let unsettled = pair.new.player_pairing.unsettled_pairs();
        println!(
            "PAIRING-BENCH round={round} players={players} radius={radius} ticks={ticks} \
             full={:.3}us incremental={:.3}us ratio={:.2} unsettled_pairs={unsettled}",
            old_nanos as f64 / ticks as f64 / 1e3,
            new_nanos as f64 / ticks as f64 / 1e3,
            old_nanos as f64 / new_nanos.max(1) as f64,
        );
    }
}
