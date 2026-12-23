//! 真的世界里的实况：每种驱动、岛拆了合了、人换岛和离开、岛回不来、点一个岛数一数。
//!
//! Live data of real worlds: every drive, islands splitting and merging, players crossing and
//! leaving, islands that stay out, and counting what is on one.

use std::{
    collections::BTreeSet,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use mc_bamboo_core::{ChunkPos, DimId, Vec3};
use mc_bamboo_protocol::packet::play::PlayRequest;
use mc_bamboo_world::director::{HOME_REGION, RegionId};

use crate::{
    inbound::{Inbound, PlayerId},
    island::IslandTestHook,
    lag::{LagEvent, LagPlace, STUCK},
    live::{Frame, IslandRow, IslandState, IslandSurvey, LiveFeed, PlayerRow},
    world::{
        World,
        island_crossing_tests::{first_of, name_of},
        island_hybrid_tests::{bounded, console, island_of_group, prepare, scene, tick_within},
        island_split_tests::{Scene, set_up},
        tests::Harness,
    },
};

/// 像主循环那样跑一刻。 / One tick the way the main loop runs it.
fn tick(server: &mut Harness) {
    server.tick();
    server.world.tick_live(Instant::now());
}

fn look(server: &mut Harness, players: bool, islands: bool) -> Arc<LiveFeed> {
    let feed = Arc::new(LiveFeed::new(|| {}));
    server.world.feed_live(Arc::clone(&feed));
    feed.watch(players, islands);
    server.world.tick_live(Instant::now());
    feed
}

/// 到点了：这一刻末尾开始请岛抄。 / A frame is due: from the end of this tick, islands are asked.
fn begin_round(server: &mut Harness) {
    server.world.master.live.as_mut().unwrap().hurry();
    tick(server);
}

fn next_frame(server: &mut Harness, feed: &LiveFeed) -> Arc<Frame> {
    let before = feed.latest().frame;
    begin_round(server);
    tick(server);
    new_frame(feed, before)
}

fn new_frame(feed: &LiveFeed, before: Option<Arc<Frame>>) -> Arc<Frame> {
    let frame = feed.latest().frame.expect("有人在看就有");
    assert!(
        before.is_none_or(|before| !Arc::ptr_eq(&before, &frame)),
        "这是新的一帧"
    );
    frame
}

/// 头两个岛合成一个，或者把第一个拆开，不碰 `spared`。
/// Merge the first two islands, or split the first, leaving `spared` alone.
fn regroup(world: &mut World, merge: bool, spared: Option<RegionId>) {
    let partition = world.master.host.partition_mut().expect("多岛开着");
    let mut ids = partition.island_ids();
    ids.retain(|&id| Some(id) != spared);
    if merge {
        assert!(partition.force_merge(ids[0], ids[1]));
    } else {
        assert!(!partition.force_split(ids[0]).is_empty());
    }
    world.master.host.take_partition_ops();
    world.settle_islands();
}

/// 这一帧和世界对得上：在线的人每人一行，在他现在的岛、现在的位置；每个有东西的岛一行，形状
/// 就是它加载着的区块。
///
/// The frame agrees with the world: one row for everyone, on the island and at the place they are
/// now, and one for every island that holds anything, shaped like its loaded chunks.
fn assert_shows_the_world(world: &World, frame: &Frame, what: &str) {
    let players = frame.players.as_ref().expect("看着玩家");
    let mut there: Vec<(PlayerId, RegionId, Vec3)> = Vec::new();
    let mut islands = Vec::new();
    for island in world.islands.iter() {
        let region = &island.region;
        let on_it = region.players.values();
        there.extend(on_it.map(|player| (player.id, island.id, player.position())));
        let chunks = region.chunks.loaded_positions();
        let members: Vec<PlayerId> = region.players.keys().copied().collect();
        if !(chunks.is_empty() && members.is_empty() && region.entities.is_empty()) {
            islands.push((island.id, members, Some(region.entities.len()), chunks));
        }
    }
    let rows = players.rows.iter();
    let mut shown: Vec<_> = rows.map(|row| (row.id, row.island, row.position)).collect();
    there.sort_by_key(|row| row.0);
    shown.sort_by_key(|row| row.0);
    assert_eq!(shown, there, "{what}：谁在哪");
    assert!(players.stale.is_empty(), "{what}：岛都回来了");
    let rows = &frame.islands.as_ref().expect("看着岛").rows;
    let shown: Vec<_> = rows
        .iter()
        .map(|row| {
            let mut chunks = row.shape.as_deref().expect("有形状").clone();
            chunks.sort_unstable();
            assert_eq!(row.chunks, chunks.len(), "{what}");
            assert_eq!((row.age, row.debt), (Duration::ZERO, 0), "{what}");
            (row.id, row.players.clone(), row.entities, chunks)
        })
        .collect();
    assert_eq!(shown, islands, "{what}：岛");
}

/// 多岛、只有一个岛，岛在自己的线程上跑、在世界线程上跑，看到的都一样全。
/// Several islands or one, on threads of their own or on the world's: all is shown either way.
#[test]
fn every_drive_shows_everyone_and_every_island() {
    bounded(|| {
        for (several, threads) in [(true, 4), (true, 0), (false, 1), (false, 0)] {
            let what = format!("多岛 {several}，{threads} 条线程");
            let server = if several {
                Harness::new_islands(2, threads)
            } else {
                Harness::new_with_island_threads(2, true, threads)
            };
            let mut scene = set_up(54, server);
            let feed = look(&mut scene.server, true, true);
            for _ in 0..3 {
                let frame = next_frame(&mut scene.server, &feed);
                assert_shows_the_world(&scene.server.world, &frame, &what);
                let islands = frame.islands.as_ref().unwrap();
                assert_eq!(islands.rows.len(), if several { 3 } else { 1 }, "{what}");
                assert_eq!(islands.threads, threads.max(1), "{what}");
                assert_eq!(islands.budget, Duration::from_millis(50));
                for row in &islands.rows {
                    assert!(row.tps > 0.0, "{what}：{row:?}");
                    assert!(Duration::ZERO < row.busy && row.busy <= row.peak, "{what}");
                    assert_eq!(row.state, IslandState::Ok);
                }
            }
            let live = scene.server.world.master.live.as_ref().unwrap();
            assert_eq!(live.copied_by_master, 0, "{what}：都是岛自己抄好带回来的");
            // 只看玩家就不带岛，反过来也一样。 / Only what is watched is in the frame.
            feed.watch(true, false);
            tick(&mut scene.server);
            let frame = next_frame(&mut scene.server, &feed);
            assert!(frame.islands.is_none() && frame.players.is_some(), "{what}");
        }
    });
}

/// 抄好了还没拼的那一瞬间岛合了、拆了：同一块地不画两次，也不漏。
/// Islands merge and split between the copying and the frame: no area shows twice or not at all.
#[test]
fn merges_and_splits_leave_nothing_out_and_nothing_twice() {
    bounded(|| {
        let mut scene = scene(54, 4);
        let feed = look(&mut scene.server, true, true);
        let first = next_frame(&mut scene.server, &feed);
        assert_eq!(first.islands.as_ref().unwrap().rows.len(), 3);
        for merge in [true, false] {
            let before = feed.latest().frame;
            begin_round(&mut scene.server);
            scene.server.tick();
            let world = &mut scene.server.world;
            regroup(world, merge, None);
            world.tick_live(Instant::now());
            let frame = new_frame(&feed, before);
            assert_shows_the_world(&scene.server.world, &frame, "刚拆合完");
            let count = frame.islands.as_ref().unwrap().rows.len();
            assert_eq!(count, if merge { 2 } else { 3 });
            let frame = next_frame(&mut scene.server, &feed);
            assert_shows_the_world(&scene.server.world, &frame, "拆合完再跑一会儿");
        }
    });
}

/// 换岛的人跟到新岛，走了的人不留影子。
/// Someone who crosses shows on the new island, and someone who left leaves no shadow.
#[test]
fn crossing_and_leaving_players_are_where_the_world_has_them() {
    bounded(|| {
        let mut scene = scene(54, 4);
        let feed = look(&mut scene.server, true, true);
        feed.follow_roster();
        next_frame(&mut scene.server, &feed);
        let traveller = first_of(&scene, 0);
        let start = island_of_group(&mut scene, 0);
        let target = scene.centers[1];
        let there = Vec3::new(
            f64::from(target.x * 16) + 3.5,
            -59.0,
            f64::from(target.z * 16) + 3.5,
        );
        scene.server.move_to_position(&traveller, there);
        let mut crossed = false;
        for _ in 0..4 {
            let frame = next_frame(&mut scene.server, &feed);
            assert_shows_the_world(&scene.server.world, &frame, "传送到别的岛");
            let rows = &frame.players.as_ref().unwrap().rows;
            let row = rows.iter().find(|row| row.id == traveller.id).unwrap();
            assert_eq!((row.position.x, row.position.z), (there.x, there.z));
            crossed |= row.island != start;
        }
        assert!(crossed, "搬到了那边的岛");

        let online = feed.latest().roster.len();
        let before = feed.latest().frame;
        begin_round(&mut scene.server);
        // 抄的时候还在，拼的时候已经走了。 / There when copied, gone when the frame is made.
        scene.server.leave(&traveller);
        tick(&mut scene.server);
        let frame = new_frame(&feed, before);
        assert_shows_the_world(&scene.server.world, &frame, "刚走");
        let latest = feed.latest();
        assert_eq!(latest.roster.len(), online - 1);
        assert!(latest.roster.iter().all(|online| online.id != traveller.id));
        let rows = &frame.players.as_ref().unwrap().rows;
        assert!(rows.iter().all(|row| row.id != traveller.id));
    });
}

/// 换维度在刻尾落地，正好在岛抄完以后、拼之前。两边都还有人，岛没有拆合，抄好的都还作数，
/// 过去的那个人也不能用旧维度的坐标。
///
/// Dimension changes land at the tail of a tick, after the islands' copies and before the frame.
/// With others staying on both sides no island splits or merges and the copies still count, yet
/// whoever went over must not be shown at the other dimension's coordinates.
#[test]
fn whoever_just_changed_dimension_is_shown_in_the_new_one() {
    bounded(|| {
        let mut server = Harness::new_islands(2, 4);
        let ids = ["Stays", "First", "Second"].map(|name| server.join_and_settle(name).id);
        let feed = look(&mut server, true, true);
        let go = |server: &Harness, name: &str| {
            let line = format!("execute in minecraft:the_nether run tp {name} 8.5 100 8.5");
            let sent = server.inbox_sender().send(Inbound::ConsoleCommand(line));
            assert!(sent.is_ok());
        };
        let dims = |frame: &Frame| {
            let rows = &frame.players.as_ref().unwrap().rows;
            ids.map(|id| rows.iter().find(|row| row.id == id).unwrap().dim)
        };
        go(&server, "First");
        let mut before = next_frame(&mut server, &feed);
        while dims(&before)[1] != DimId::Nether {
            before = next_frame(&mut server, &feed);
        }
        let copied = |server: &Harness| {
            let live = server.world.master.live.as_ref().unwrap();
            live.copied_by_master
        };
        let by_master = copied(&server);
        begin_round(&mut server);
        go(&server, "Second");
        tick(&mut server);
        let frame = new_frame(&feed, Some(before));
        assert_eq!(
            dims(&frame),
            [DimId::Overworld, DimId::Nether, DimId::Nether]
        );
        assert_eq!(copied(&server), by_master, "岛没有拆合，用的是抄好的");
        assert_shows_the_world(&server.world, &frame, "刚换了维度");
    });
}

/// 岛没回来：别的岛照常，它用上一次的样子，写明多久以前；卡久了标出来，回来就恢复。
/// An island stays out: the others go on, it shows as it last was with the age of that, is marked
/// once it is out for long, and recovers when it is back.
#[test]
fn an_island_that_stays_out_is_shown_as_it_last_was() {
    bounded(|| {
        let mut scene = scene(54, 4);
        let feed = look(&mut scene.server, true, true);
        let victim = island_of_group(&mut scene, 1);
        let stuck = first_of(&scene, 1);
        let free = first_of(&scene, 0);
        let before = next_frame(&mut scene.server, &feed);
        let find = |frame: &Frame, id: PlayerId| {
            let rows = &frame.players.as_ref().unwrap().rows;
            *rows.iter().find(|row| row.id == id).expect("还在线")
        };
        let island = |frame: &Frame| {
            let rows = &frame.islands.as_ref().unwrap().rows;
            rows.iter().find(|row| row.id == victim).unwrap().clone()
        };

        // 另外两个岛刚合过，它的样子不能跟着丢。
        // The two others have just merged, which must not lose how this one looked.
        regroup(&mut scene.server.world, true, Some(victim));
        scene.server.world.stall_island(victim, 1, 12);
        std::thread::sleep(Duration::from_millis(20));
        next_frame(&mut scene.server, &feed);
        let from = find(&before, free.id).position;
        let aside = Vec3::new(from.x + 1.0, from.y, from.z);
        scene.server.move_to_position(&free, aside);
        let frame = next_frame(&mut scene.server, &feed);
        assert_eq!(find(&frame, stuck.id), find(&before, stuck.id));
        assert_ne!(find(&frame, free.id), find(&before, free.id), "别的岛照常");
        let [(late, age)] = frame.players.as_ref().unwrap().stale[..] else {
            panic!("{frame:?}")
        };
        assert!(
            late == victim && age >= Duration::from_millis(20),
            "{age:?}"
        );
        let row = island(&frame);
        assert_eq!((row.tps, row.state), (0.0, IslandState::Ok));
        assert!(row.age >= age && row.busy > Duration::ZERO && row.debt > 0);
        assert_eq!(row.chunks, island(&before).chunks);
        assert_eq!(row.players, island(&before).players);

        // 又过了好几秒还没回来。 / Still out many seconds later.
        begin_round(&mut scene.server);
        scene.server.tick();
        let later = Instant::now() + Duration::from_secs(9);
        scene.server.world.tick_live(later);
        let row = island(&feed.latest().frame.unwrap());
        assert_eq!(row.state, IslandState::Stuck);
        assert!(row.peak >= Duration::from_secs(8), "{row:?}");

        for _ in 0..12 {
            tick(&mut scene.server);
        }
        // 刚才把钟拨快了 9 秒，这一轮要重新开始才会照新的抄。
        // The clock was moved nine seconds ahead; start over so that new copies count again.
        feed.watch(false, false);
        tick(&mut scene.server);
        feed.watch(true, true);
        tick(&mut scene.server);
        let frame = next_frame(&mut scene.server, &feed);
        assert_shows_the_world(&scene.server.world, &frame, "回来了");
        assert_eq!(island(&frame).state, IslandState::Ok);
    });
}

fn row_of(frame: &Frame, id: PlayerId) -> PlayerRow {
    let rows = &frame.players.as_ref().unwrap().rows;
    *rows.iter().find(|row| row.id == id).expect("有一行")
}

/// 主控替卡住的岛填的：人在他那个区块中间，形状就是岛拿着的区块，数不了的说不知道。
/// What the master fills in for a stuck island: players in the middle of their chunk, the chunks
/// the island holds as its shape, and the unknown as unknown.
fn assert_filled_in(frame: &Frame, island: RegionId, player: PlayerId, at: Vec3) -> IslandRow {
    let row = row_of(frame, player);
    assert!(row.only_chunk && row.island == island, "{row:?}");
    let middle = |along: f64| (along / 16.0).floor() * 16.0 + 8.0;
    assert_eq!(
        (row.position.x, row.position.z),
        (middle(at.x), middle(at.z))
    );
    let stale = &frame.players.as_ref().unwrap().stale;
    let (_, age) = stale.iter().find(|(late, _)| *late == island).unwrap();
    let rows = &frame.islands.as_ref().unwrap().rows;
    let row = rows.iter().find(|row| row.id == island).unwrap();
    assert_eq!((row.entities, row.age), (None, *age));
    assert!(row.players.contains(&player));
    row.clone()
}

/// 岛先卡住、之后才有人来看，这才是最要看的时候：它在哪、上面有谁都看得到。
/// An island gets stuck and only then does someone look, which is when it matters most: where it
/// is and who is on it still show.
#[test]
fn an_island_stuck_before_anyone_looked_is_still_shown() {
    bounded(|| {
        // 之前只看过玩家的，手里也没有形状。 / Having watched only players leaves no shape either.
        for watched_players in [false, true] {
            let mut scene = scene(54, 4);
            let feed = look(&mut scene.server, watched_players, false);
            if watched_players {
                next_frame(&mut scene.server, &feed);
            }
            let victim = island_of_group(&mut scene, 1);
            let stuck = first_of(&scene, 1);
            let region = &scene.server.world.islands.get(victim).unwrap().region;
            let place = region.players[&stuck.id].position();
            let mut chunks = region.chunks.loaded_positions();
            chunks.sort_unstable();
            scene.server.world.stall_island(victim, 1, 12);
            for _ in 0..3 {
                tick(&mut scene.server);
            }
            feed.watch(true, true);
            tick(&mut scene.server);
            for _ in 0..3 {
                let frame = next_frame(&mut scene.server, &feed);
                let row = if watched_players {
                    let row = row_of(&frame, stuck.id);
                    assert_eq!((row.position, row.only_chunk), (place, false));
                    let rows = &frame.islands.as_ref().unwrap().rows;
                    let row = rows.iter().find(|row| row.id == victim).unwrap();
                    assert!(row.entities.is_some());
                    row.clone()
                } else {
                    assert_filled_in(&frame, victim, stuck.id, place)
                };
                let mut shape = row.shape.as_deref().unwrap().clone();
                shape.sort_unstable();
                assert_eq!((row.chunks, shape), (chunks.len(), chunks.clone()));
            }
            while scene.server.world.islands.away(victim).is_some() {
                tick(&mut scene.server);
            }
            for _ in 0..12 {
                tick(&mut scene.server);
            }
            let frame = next_frame(&mut scene.server, &feed);
            assert_shows_the_world(&scene.server.world, &frame, "回来了");
        }
    });
}

/// 不分岛的世界卡住时世界线程一直等着，没有下一刻：等的时候照样有帧，来看的人看得到卡住，
/// 别的维度已经跑完，不跟着说卡。
///
/// While a world in one piece is stuck, the world thread waits and there is no next tick. Frames
/// come all the same, for those who start looking only then too, and other dimensions, done with
/// their tick, are not called stuck.
#[test]
fn a_stuck_world_in_one_piece_is_shown_while_it_is_waited_for() {
    bounded(|| {
        let mut server = Harness::new_with_island_threads(2, true, 2);
        let [stays, goes] = ["Stays", "Goes"].map(|name| server.join_and_settle(name).id);
        let line = "execute in minecraft:the_nether run tp Goes 8.5 100 8.5".to_owned();
        let sent = server.inbox_sender().send(Inbound::ConsoleCommand(line));
        assert!(sent.is_ok());
        let nether = crate::island::home_of(DimId::Nether);
        let there = |server: &Harness| {
            let island = server.world.islands.get(nether);
            island.is_some_and(|island| island.region.players.contains_key(&goes))
        };
        while !there(&server) {
            tick(&mut server);
        }
        // 下界头几刻慢，等它平稳。 / The nether's first ticks are slow; let it settle.
        for _ in 0..20 {
            tick(&mut server);
        }
        let feed = look(&mut server, false, false);
        let island = server.world.islands.get_mut(HOME_REGION).unwrap();
        let place = island.region.players[&stays].position();
        let (enter, entered) = std::sync::mpsc::channel();
        let release = Arc::new(AtomicBool::new(false));
        island.test_hook = Some(IslandTestHook::StallNotifying {
            entered: enter,
            release: Arc::clone(&release),
        });
        let watcher = {
            let feed = Arc::clone(&feed);
            std::thread::spawn(move || {
                entered.recv().unwrap();
                feed.watch(true, true);
                let mut frames = Vec::<Arc<Frame>>::new();
                let began = Instant::now();
                let state = |frame: &Frame| {
                    let rows = &frame.islands.as_ref().unwrap().rows;
                    rows.iter().find(|row| row.id == HOME_REGION).unwrap().state
                };
                while began.elapsed() < STUCK * 4
                    && frames
                        .last()
                        .is_none_or(|last| state(last) != IslandState::Stuck)
                {
                    std::thread::sleep(Duration::from_millis(20));
                    let frame = feed.latest().frame;
                    let known = frames.last();
                    frames.extend(
                        frame.filter(|frame| known.is_none_or(|known| !Arc::ptr_eq(known, frame))),
                    );
                }
                release.store(true, Ordering::Release);
                frames
            })
        };
        tick(&mut server);
        let frames = watcher.join().unwrap();
        assert!(frames.len() >= 3, "约每秒一帧：{}", frames.len());
        for frame in &frames {
            let row = assert_filled_in(frame, HOME_REGION, stays, place);
            assert!(row.chunks > 0 && row.busy >= Duration::from_secs(1));
            // 下界早就跑完了，在旁边等着。 / The nether is long done and stands by.
            let other = row_of(frame, goes);
            assert!(!other.only_chunk && other.dim == DimId::Nether);
            assert_eq!(frame.players.as_ref().unwrap().stale.len(), 1);
            let rows = &frame.islands.as_ref().unwrap().rows;
            let other = rows.iter().find(|row| row.id == nether).unwrap();
            assert_eq!((other.state, other.age), (IslandState::Ok, Duration::ZERO));
        }
        let ages = frames
            .iter()
            .map(|frame| frame.players.as_ref().unwrap().stale[0].1);
        assert!(ages.is_sorted(), "一直在涨");
        let last = frames.last().unwrap().islands.as_ref().unwrap();
        let home = last.rows.iter().find(|row| row.id == HOME_REGION).unwrap();
        assert_eq!(home.state, IslandState::Stuck);

        let frame = next_frame(&mut server, &feed);
        assert_shows_the_world(&server.world, &frame, "缓过来了");
    });
}

/// 切到不看玩家的页面再切回来，岛正好卡住：不能拿切走之前的坐标当现在的。
/// Going to a page without players and back while the island is stuck must not show where players
/// were before leaving.
#[test]
fn places_from_before_looking_away_are_not_shown_again() {
    bounded(|| {
        let mut scene = scene(54, 4);
        let feed = look(&mut scene.server, true, true);
        let victim = island_of_group(&mut scene, 1);
        let walker = first_of(&scene, 1);
        let start = row_of(&next_frame(&mut scene.server, &feed), walker.id).position;
        feed.watch(false, true);
        tick(&mut scene.server);
        let away = Vec3::new(start.x + 32.0, start.y, start.z);
        scene.server.move_to_position(&walker, away);
        for _ in 0..3 {
            next_frame(&mut scene.server, &feed);
        }
        let region = &scene.server.world.islands.get(victim).unwrap().region;
        let place = region.players[&walker.id].position();
        assert_eq!(place.x, away.x);
        scene.server.world.stall_island(victim, 1, 8);
        tick(&mut scene.server);
        feed.watch(true, true);
        tick(&mut scene.server);
        for _ in 0..2 {
            let row = row_of(&next_frame(&mut scene.server, &feed), walker.id);
            assert!(row.only_chunk, "{row:?}");
            assert!((row.position.x - place.x).abs() <= 8.0, "{row:?}");
        }
    });
}

/// 每刻都迟到的岛到拼的时候从来不在主控手里，它上面的人照样是最近的样子。
/// An island that is late every tick is never at hand when a frame is made, yet its players show
/// as they were a moment ago.
#[test]
fn an_island_that_is_always_late_is_still_up_to_date() {
    bounded(|| {
        let mut scene = scene(121, 4);
        let slow = island_of_group(&mut scene, 1);
        let walker = first_of(&scene, 1);
        let feed = look(&mut scene.server, true, true);
        let frame = next_frame(&mut scene.server, &feed);
        let find = |frame: &Frame| {
            let rows = &frame.players.as_ref().unwrap().rows;
            *rows.iter().find(|row| row.id == walker.id).unwrap()
        };
        let start = find(&frame).position;
        let island = scene.server.world.islands.get_mut(slow).unwrap();
        island.test_hook = Some(IslandTestHook::Lag(Duration::from_millis(25)));
        let mut last = frame;
        let (mut steps, mut places) = (0, BTreeSet::new());
        for _ in 0..60 {
            steps += 1;
            scene.server.request(
                &walker,
                PlayRequest::MovePlayer {
                    position: Some(Vec3::new(
                        start.x + f64::from(steps) * 0.05,
                        start.y,
                        start.z,
                    )),
                    rotation: None,
                    on_ground: true,
                    horizontal_collision: false,
                },
            );
            scene.server.client_tick_end(&walker);
            assert!(tick_within(&mut scene.server, Duration::from_millis(10)).is_continue());
            let world = &mut scene.server.world;
            assert!(world.islands.away(slow).is_some(), "每刻都迟到");
            world.master.live.as_mut().unwrap().hurry();
            world.tick_live(Instant::now());
            let frame = feed.latest().frame.unwrap();
            if Arc::ptr_eq(&frame, &last) {
                continue;
            }
            let row = find(&frame);
            assert_eq!(row.island, slow);
            places.insert(((row.position.x - start.x) * 20.0).round() as i64);
            // 机器忙的时候别的岛也会迟到。 / On a busy machine others are late too.
            for (_, age) in &frame.players.as_ref().unwrap().stale {
                assert!(*age < Duration::from_secs(5), "{age:?}");
            }
            last = frame;
        }
        assert!(places.len() > 5, "一直在变：{places:?}");
        assert!(places.iter().is_sorted() && *places.last().unwrap() > 40);
    });
}

/// 地图和「有点卡」说的是同一回事，一起开始、一起结束：报一个岛就是那一个，报整台就是全部。
/// 报着的岛并进了别的岛，两边都跟过去。
/// The map and the lag report agree from the same moment to the same moment: one island when it
/// names one, all of them when it is the whole server. When the reported island merges into another
/// both follow.
#[test]
fn islands_are_slow_exactly_while_they_are_reported() {
    bounded(|| {
        let mut scene = scene(54, 4);
        let (send, events) = std::sync::mpsc::channel();
        scene.server.world.watch_lag(move |event| {
            let _ = send.send(event);
        });
        let feed = look(&mut scene.server, false, true);
        let victim = island_of_group(&mut scene, 1);
        let per_island = scene
            .server
            .world
            .islands
            .get(victim)
            .unwrap()
            .region
            .players
            .len();
        // 假的刻钟，跳过开服那一段。 / A made-up clock, past the settling time.
        let step = Duration::from_millis(50);
        let mut now = Instant::now() + Duration::from_secs(60);
        // 正在报的是哪个岛；`Some(None)` 是整台。 / What is reported; `Some(None)` is the server.
        let mut reported: Option<Option<RegionId>> = None;
        let mut tick = |scene: &mut Scene, work: Duration| {
            scene.server.tick();
            scene.server.world.watch_tick(now, now, now + work);
            now += step.max(work);
            for event in events.try_iter() {
                match event {
                    LagEvent::Slow(evidence) => {
                        let area = matches!(evidence.place, LagPlace::Area { .. });
                        assert_eq!(evidence.island.is_some(), area, "{evidence:?}");
                        reported = Some(evidence.island);
                    }
                    LagEvent::Merged { from, into, place } => {
                        assert_eq!(reported, Some(Some(from)));
                        let LagPlace::Area { player_count, .. } = place else {
                            panic!("{place:?}")
                        };
                        assert_eq!(player_count, 2 * per_island, "两边的人都算上");
                        reported = Some(Some(into));
                    }
                    LagEvent::Calm(_) => reported = None,
                    _ => {}
                }
            }
            reported
        };
        for _ in 0..460 {
            assert_eq!(tick(&mut scene, step / 10), None);
        }
        scene.server.world.stall_island(victim, 1, 130);
        let mut story = Vec::new();
        let mut merged = None;
        for round in 0..900 {
            let islands = &scene.server.world.islands;
            if merged.is_none()
                && story.last() == Some(&Some(Some(victim)))
                && islands.away(victim).is_none()
            {
                regroup(&mut scene.server.world, true, None);
                assert!(!scene.server.world.islands.contains(victim), "并进了前一个");
                merged = Some(HOME_REGION);
            }
            // 岛回来以后，再让主控自己每刻都超时。
            // Once the island is back, the master itself overruns every tick.
            let master_is_slow = (500..600).contains(&round);
            let work = if master_is_slow { step * 3 } else { step / 10 };
            let reported = tick(&mut scene, work);
            if story.last() != Some(&reported) {
                story.push(reported);
            }
            // 取样用真的钟：岛才出去没多久，还不算卡住。
            // Samples go by the real clock, by which the island is not out for long enough to be
            // stuck.
            if let Some(Some(id)) = reported {
                assert!(
                    scene.server.world.islands.contains(id),
                    "第 {round} 刻报 {id}"
                );
            }
            let real = Instant::now();
            scene.server.world.master.live.as_mut().unwrap().hurry();
            scene.server.world.tick_live(real);
            scene.server.world.tick_live(real);
            let frame = feed.latest().frame.unwrap();
            for row in &frame.islands.as_ref().unwrap().rows {
                let named = reported.is_some_and(|island| island.is_none_or(|id| id == row.id));
                let away = scene.server.world.islands.away(row.id);
                let expected = if away.is_some_and(|away| real - away.dispatched >= STUCK) {
                    // 机器忙得不像话时才会到这里。 / Only on an absurdly busy machine.
                    IslandState::Stuck
                } else if named {
                    IslandState::Slow
                } else {
                    IslandState::Ok
                };
                assert_eq!(row.state, expected, "第 {round} 刻，在报 {reported:?}");
            }
        }
        let (before, after) = (Some(Some(victim)), Some(merged));
        assert_eq!(story, [None, before, after, None, Some(None), None]);
    });
}

type Answers = Arc<Mutex<Vec<Option<IslandSurvey>>>>;

fn survey(feed: &LiveFeed, id: RegionId) -> Answers {
    let answers = Answers::default();
    let answer = Arc::clone(&answers);
    feed.survey(id, move |found| answer.lock().unwrap().push(found));
    answers
}

/// 点一个岛数一数：它自己的下一刻就有答案，不等卡住的那个；没了的马上说没了。
/// Counting one island: its own next tick answers, whatever another one is stuck on, and an
/// island that is gone is said to be gone at once.
#[test]
fn a_survey_is_answered_by_the_islands_own_next_tick() {
    bounded(|| {
        for (several, threads) in [(true, 4), (true, 0), (false, 1), (false, 0)] {
            let what = format!("多岛 {several}，{threads} 条线程");
            let server = if several {
                Harness::new_islands(2, threads)
            } else {
                Harness::new_with_island_threads(2, true, threads)
            };
            let mut scene = set_up(54, server);
            prepare(&mut scene);
            let feed = look(&mut scene.server, false, false);
            let island = if several {
                island_of_group(&mut scene, 0)
            } else {
                0
            };
            let center = scene.centers[0];
            let (x, z) = (center.x * 16 + 4, center.z * 16 + 4);
            for _ in 0..30 {
                console(&scene, &format!("summon cow {x} -60 {z}"));
            }
            tick(&mut scene.server);
            tick(&mut scene.server);
            let other = (several && threads > 0).then(|| island_of_group(&mut scene, 1));
            if let Some(other) = other {
                scene.server.world.stall_island(other, 1, 6);
                tick(&mut scene.server);
            }
            let asked = survey(&feed, island);
            let stalled = other.map(|other| survey(&feed, other));
            let gone = survey(&feed, 999);
            tick(&mut scene.server);
            assert_eq!(gone.lock().unwrap().as_slice(), [None], "{what}");
            tick(&mut scene.server);
            let found = asked.lock().unwrap()[0].clone().expect("数过了");
            assert!(found.entities >= 30, "{what}：{found:?}");
            let cows = found.kinds.iter().find(|kind| kind.id == "minecraft:cow");
            assert_eq!(cows.unwrap().count, 30, "{what}");
            let counts: Vec<usize> = found.kinds.iter().map(|kind| kind.count).collect();
            assert!(counts.is_sorted_by(|a, b| a >= b), "{what}：多的在前");
            assert_eq!(counts.iter().sum::<usize>(), found.entities, "{what}");
            if let Some(stalled) = stalled {
                assert!(stalled.lock().unwrap().is_empty(), "它还没回来");
                for _ in 0..8 {
                    tick(&mut scene.server);
                }
                assert!(stalled.lock().unwrap()[0].is_some(), "回来以后数了");
            }
            assert!(scene.server.world.master.live.as_ref().unwrap().idle());
        }
    });
}

/// 空服暂停时岛不跑，界面照样有东西看，也照样数得了。
/// Islands do not run while an empty server pauses, yet there is still something to show and count.
#[test]
fn a_paused_server_still_shows_its_islands() {
    let mut server = Harness::new_islands(2, 2);
    server.ensure_loaded(&[ChunkPos::new(3, 3), ChunkPos::new(4, 3)]);
    server
        .world
        .master
        .global
        .properties
        .pause_when_empty_seconds = 1;
    for _ in 0..25 {
        tick(&mut server);
    }
    assert!(server.world.master.paused);
    let feed = look(&mut server, true, true);
    let frame = next_frame(&mut server, &feed);
    assert_shows_the_world(&server.world, &frame, "暂停着");
    let rows = &frame.islands.as_ref().unwrap().rows;
    assert!(!rows.is_empty() && rows.iter().all(|row| row.tps == 0.0));
    let answers = survey(&feed, rows[0].id);
    tick(&mut server);
    assert!(answers.lock().unwrap()[0].is_some());
}

/// 名单来自世界里的名册：进来、改模式、改权限、离开各换一版，编号不重用。
/// The list is the world's own: coming in, changing mode or permission and leaving each make a
/// new one, and numbers are never used again.
#[test]
fn the_list_changes_with_who_is_in_the_world_and_what_they_may_do() {
    bounded(|| {
        let mut scene = scene(54, 4);
        let changes = Arc::new(Mutex::new(0));
        let counter = Arc::clone(&changes);
        let feed = Arc::new(LiveFeed::new(move || *counter.lock().unwrap() += 1));
        scene.server.world.feed_live(Arc::clone(&feed));
        tick(&mut scene.server);
        assert_eq!(*changes.lock().unwrap(), 0, "没人要就不给");
        feed.follow_roster();
        let mut seen = BTreeSet::new();
        let mut next = |scene: &mut Scene| {
            let before = *changes.lock().unwrap();
            for _ in 0..3 {
                tick(&mut scene.server);
            }
            assert_eq!(*changes.lock().unwrap() - before, 1, "变了一次就叫一次");
            let roster = feed.latest().roster;
            seen.extend(roster.iter().map(|online| online.id));
            roster
        };
        let first = next(&mut scene);
        assert_eq!(first.len(), scene.clients.len());
        assert!(first.iter().all(|online| online.op_level == 0));
        let now = crate::admin::now_millis();
        assert!(
            first
                .iter()
                .all(|online| (0..600_000).contains(&(now - online.joined_ms)))
        );

        let client = first_of(&scene, 1);
        let name = name_of(&mut scene, &client);
        let entry = |roster: &[crate::live::Online]| {
            let entry = roster.iter().find(|online| online.id == client.id);
            entry.cloned().unwrap()
        };
        let mode = entry(&first).mode;
        assert_ne!(mode, "spectator");
        console(&scene, &format!("gamemode spectator {name}"));
        let roster = next(&mut scene);
        assert_eq!(entry(&roster).mode, "spectator");
        assert_eq!(
            (&entry(&roster).name, entry(&roster).uuid),
            (&name, client.uuid)
        );
        console(&scene, &format!("op {name}"));
        assert_eq!(entry(&next(&mut scene)).op_level, 4);

        scene.server.leave(&client);
        let roster = next(&mut scene);
        assert_eq!(roster.len(), first.len() - 1);
        scene.server.join("Latecomer");
        let roster = next(&mut scene);
        assert_eq!(roster.len(), first.len());
        assert_eq!(seen.len(), first.len() + 1, "新来的是没用过的编号");
        assert!(roster.is_sorted_by_key(|online| online.id), "顺序固定");
    });
}

/// 没人看：一帧也没有，岛的便签上什么也不加，每刻不分配内存。
/// Nobody looks: no frame, nothing on the islands' notes, and no allocation in a tick.
#[test]
fn nobody_looking_costs_nothing() {
    bounded(|| {
        let mut scene = scene(54, 4);
        let feed = look(&mut scene.server, true, true);
        feed.follow_roster();
        next_frame(&mut scene.server, &feed);
        feed.watch(false, false);
        tick(&mut scene.server);
        assert!(feed.latest().frame.is_none(), "旧的一帧收走了");
        for _ in 0..30 {
            scene.server.tick();
            let world = &mut scene.server.world;
            assert!(world.master.errand(0).is_none());
            let now = Instant::now() + Duration::from_secs(5);
            let ((), count) = crate::alloc_count::allocations(|| world.tick_live(now));
            assert_eq!(count, 0);
        }
        assert!(feed.latest().frame.is_none());

        // 世界没了：等着数的不会有答案，也不会一直压着。
        // The world ends: whoever still waits for a count is let go.
        let waiting = survey(&feed, 0);
        assert_eq!(Arc::strong_count(&waiting), 2);
        drop(scene);
        assert_eq!(Arc::strong_count(&waiting), 1);
        let late = survey(&feed, 0);
        assert_eq!(Arc::strong_count(&late), 1);
    });
}
