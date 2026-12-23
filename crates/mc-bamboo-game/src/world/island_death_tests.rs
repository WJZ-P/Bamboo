//! 判死的测试（岛的实施计划 5.6）。
//!
//! 卡死用测试专用的 `World::stall_island(岛, 1, u64::MAX)`（闸永远不开，主控不等它），
//! 「卡了多久」用 `World::age_island` 把线程池里的开跑时刻往前拨，不靠睡眠。只有最后的
//! 烟雾测试用真的卡死的线程、真的截止时间和很短的判死时限。
//!
//! Tests for declaring an island dead (island plan 5.6). A stuck island is
//! the test-only `World::stall_island(island, 1, u64::MAX)` (the gate never
//! opens and the master does not wait for it); "how long it has been stuck"
//! is `World::age_island`, which moves the start of its tick back in the
//! pool, never a sleep. Only the smoke test at the end uses a really stuck
//! thread, a real deadline and a very short timeout.

use std::time::{Duration, Instant};

use mc_bamboo_core::{BlockPos, ChunkPos};
use mc_bamboo_data::packets::play::clientbound;
use mc_bamboo_world::director::{HOME_REGION, Owner, RegionId, TicketOp};

use super::{
    island_crossing_tests::{Act, act, first_of},
    island_death::DeathCause,
    island_hybrid_tests::{
        block_on_disk, bounded, clients_of, command, console, count_marker, island_of_group,
        prepare, scene, tick_within,
    },
    island_split_tests::{Scene, at, set_up},
    tests::{Frame, Harness},
};
use crate::island::IslandTestHook;

/// `/save-all` 成功的反馈。
const SAVED: &str = "commands.save.success";

/// 一句只在死岛的断开原因里出现的话。
const DEAD_TEXT: &str = "stopped responding";

/// 判死时限再多一秒：拨这么久，下一次判定就超时。
fn overdue(scene: &Scene) -> Duration {
    scene.server.world.master.island_dead_timeout + Duration::from_secs(1)
}

/// 每名玩家各自收到的帧，按 `scene.clients` 的顺序。
fn take_all(scene: &Scene, into: &mut [Vec<Frame>]) {
    for (index, (_, client)) in scene.clients.iter().enumerate() {
        into[index].extend(client.take_frames());
    }
}

/// 改一个方块并记成要存（和玩家改的一样会被存盘名单拍到）。
fn edit(scene: &mut Scene, pos: BlockPos, state: u32) {
    let chunk = ChunkPos::new(pos.x.div_euclid(16), pos.z.div_euclid(16));
    let world = &mut scene.server.world;
    let island = world.islands.island_of_chunk(chunk).expect("有岛");
    let region = &mut world.islands.get_mut(island).expect("停放着").region;
    region.chunks.set_block(pos, state);
    region.touch(pos);
    region.chunks.finish_light_updates();
}

/// 现在加载着 `pos` 的岛上那一格的方块。
fn loaded_block(scene: &Scene, pos: BlockPos) -> Option<u32> {
    let chunk = ChunkPos::new(pos.x.div_euclid(16), pos.z.div_euclid(16));
    let world = &scene.server.world;
    let island = world.islands.island_of_chunk(chunk)?;
    world.islands.get(island)?.region.chunks.block(pos)
}

/// 一个岛卡死被判死以后世界照常运转（岛的实施计划 5.6.2 的每一条），`come_back` 时
/// 那条线程之后又回来了，它交回的岛被整个丢掉。
///
/// 场景：三组各一个岛，带存档；第 1 组中心挂一张强加载票（判死后要重新加载）。第 1 组
/// 中心的一格先改成金块并存盘，再改成钻石块（存盘以后的改动，判死会丢）。第 1 组的岛
/// 卡死以后：一条控制台命令和一条玩家命令排着等全部岛；家岛和它的合并排着；第 0 组的
/// 聊天攒进它的出站队列。然后把它判死。
///
/// After an island gets stuck and is declared dead the world goes on (each
/// item of island plan 5.6.2); with `come_back` the thread returns later and
/// the island it hands back is discarded whole.
fn run_death(seed: u64, come_back: bool) {
    let root = std::env::temp_dir().join(format!(
        "bamboo-island-death-{}-{seed}-{come_back}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    let spot;
    {
        let mut scene = set_up(seed, Harness::new_islands_with_save(2, &root, 4));
        let center = scene.centers[1];
        scene.server.apply_ticket_for_test(TicketOp::Forced {
            pos: center,
            forced: true,
        });
        for _ in 0..6 {
            scene.server.tick();
        }
        prepare(&mut scene);
        let victim = island_of_group(&mut scene, 1);
        assert_ne!(victim, HOME_REGION, "第 1 组不在家岛上");
        assert_eq!(island_of_group(&mut scene, 0), HOME_REGION);
        spot = at(center, 4, -60, 4);
        let (gold, diamond) = (
            mc_bamboo_data::blocks::GOLD_BLOCK,
            mc_bamboo_data::blocks::DIAMOND_BLOCK,
        );
        edit(&mut scene, spot, gold);
        command(&scene, 0, "save-all flush");
        for _ in 0..3 {
            scene.server.tick();
        }
        scene.server.world.master.host.flush_io();
        assert_eq!(block_on_disk(&root, spot), Some(gold), "金块存盘了");
        edit(&mut scene, spot, diamond);
        let victims = clients_of(&scene, 1);
        let victim_ids: Vec<_> = victims.iter().map(|client| client.id).collect();
        let mut frames: Vec<Vec<Frame>> = vec![Vec::new(); scene.clients.len()];
        take_all(&scene, &mut frames);
        frames.iter_mut().for_each(Vec::clear);

        scene.server.world.stall_island(victim, 1, u64::MAX);
        scene.server.tick();
        let world = &mut scene.server.world;
        assert!(!world.islands.is_parked(victim), "卡住了");
        let partition = world.master.host.partition_mut().expect("多岛开着");
        assert!(partition.force_merge(HOME_REGION, victim));
        world.master.host.take_partition_ops();
        world.settle_islands();
        assert!(world.master.host.has_topology(), "和卡死的岛的合并排着");
        console(&scene, "say MARK-HELD-CONSOLE");
        command(&scene, 2, "tellraw @a {\"text\":\"MARK-HELD-CMD\"}");
        act(&mut scene, &Act::Chat(0, "MARK-FAN-OUT"));
        command(&scene, 0, "save-all");
        for _ in 0..3 {
            scene.server.tick();
        }
        take_all(&scene, &mut frames);
        let world = &scene.server.world;
        assert!(world.master.hybrid.held_len() >= 2, "要全部岛的事排着");
        assert!(
            world
                .master
                .hybrid
                .fan_out
                .get(&victim)
                .is_some_and(|queue| !queue.is_empty()),
            "给它的出站投递攒着"
        );
        for got in &frames {
            assert_eq!(count_marker(got, "MARK-HELD-CONSOLE"), 0);
            assert_eq!(count_marker(got, "MARK-HELD-CMD"), 0);
            assert_eq!(count_marker(got, SAVED), 0, "`/save-all` 等着全部岛");
        }
        let threads_before = world.master.pool.as_ref().expect("分离驱动").threads();

        // 判死。
        // The verdict.
        let (send, told) = std::sync::mpsc::channel();
        scene
            .server
            .world
            .watch_lag(move |event| drop(send.send(event)));
        let by = overdue(&scene);
        assert!(scene.server.world.age_island(victim, by), "它在线程上跑着");
        scene.server.tick();
        scene.server.tick();
        take_all(&scene, &mut frames);
        let world = &mut scene.server.world;
        let death = world
            .master
            .hybrid
            .death
            .deaths
            .last()
            .expect("判死了")
            .clone();
        assert_eq!(world.master.hybrid.death.deaths.len(), 1);
        assert_eq!(death.island, victim);
        assert_eq!(death.cause, DeathCause::Timeout);
        assert!(death.running_for.is_some_and(|time| time >= by));
        assert!(death.ticks_owed >= 3, "记下了欠的刻");
        let mut expected_players = victim_ids.clone();
        expected_players.sort_unstable();
        let mut players = death.players.clone();
        players.sort_unstable();
        assert_eq!(players, expected_players, "记下了它上面的玩家");
        assert!(death.chunks.contains(&center), "记下了它拿着的区块");
        // 大事记靠这一声：在哪、谁在上面。 / The timeline hears where it was and who was on it.
        let dead = told.try_iter().find_map(|event| match event {
            crate::lag::LagEvent::IslandDead(island) => Some(island),
            _ => None,
        });
        let dead = dead.expect("告诉了收证据的那一头");
        assert_eq!(dead.dimension, "minecraft:overworld");
        assert_eq!(dead.players.len(), victim_ids.len());
        for (at, chunk) in [(dead.x, center.x), (dead.z, center.z)] {
            assert!((at - chunk * 16).abs() < 320, "{dead:?} {center:?}");
        }
        // 线程池少了一条、补了一条。
        // The pool lost a thread and started a replacement.
        let pool = world.master.pool.as_ref().expect("分离驱动");
        assert_eq!(pool.threads(), threads_before + 1, "补了一条线程");
        assert_eq!(pool.live_threads(), threads_before, "活着的线程数不变");
        // 等全部岛的事做了，被它挡住的合并做了，它的出站队列丢了。
        // Work waiting for every island ran, the merge it blocked happened,
        // and its outbound queue was dropped.
        assert_eq!(world.master.hybrid.held_len(), 0, "排着的事都做了");
        assert!(!world.master.host.has_topology(), "被它挡住的合并做了");
        assert!(!world.master.hybrid.fan_out.contains_key(&victim));
        assert!(world.master.hybrid.death.fan_out_bytes.is_empty());
        assert!(world.islands.all_parked(), "剩下的岛都停放着");
        // 它的玩家从主控的全部名单里拿掉了。
        // Its players are gone from every list the master keeps.
        for id in &victim_ids {
            assert!(world.islands.island_of_player(*id).is_none());
            assert!(world.master.global.roster_name(*id).is_none(), "名单里没了");
            assert!(!world.master.ticket_centers.contains_key(id), "票撤了");
            assert!(!world.master.transit.contains_key(id));
            assert!(!world.master.hybrid.death.exits.contains_key(id));
        }
        for (index, (group, client)) in scene.clients.iter().enumerate() {
            let got = &frames[index];
            if *group == 1 {
                assert!(client.is_closed(), "死岛上的玩家被断开了");
                let disconnects = super::tests::frames_with_id(got, clientbound::DISCONNECT);
                assert_eq!(disconnects.len(), 1, "收到一个断开包");
                assert_eq!(count_marker(got, DEAD_TEXT), 1, "断开原因说清楚了");
                continue;
            }
            assert!(!client.is_closed());
            assert_eq!(
                count_marker(got, "MARK-HELD-CONSOLE"),
                1,
                "控制台命令做了一次"
            );
            assert_eq!(count_marker(got, "MARK-HELD-CMD"), 1, "玩家命令做了一次");
            if client.id == first_of(&scene, 0).id {
                assert_eq!(count_marker(got, SAVED), 1, "`/save-all` 做了");
            }
            assert_eq!(
                count_marker(got, "multiplayer.player.left"),
                victims.len(),
                "别的玩家看到他们离开"
            );
            assert!(
                !super::tests::frames_with_id(got, clientbound::PLAYER_INFO_REMOVE).is_empty(),
                "Tab 名单移除了他们"
            );
        }
        // 它的区块从上次存盘重新加载（强加载票还要它）：金块在，钻石块丢了。
        // Its chunks reload from the last save (the forced ticket still wants
        // them): the gold block is back, the diamond is lost.
        for _ in 0..40 {
            if loaded_block(&scene, spot).is_some() {
                break;
            }
            scene.server.tick();
        }
        assert_eq!(
            loaded_block(&scene, spot),
            Some(gold),
            "重新加载的是上次存盘"
        );
        let world = &mut scene.server.world;
        assert!(matches!(
            world.master.host.director().owner_at(center),
            Some(Owner::Region(_))
        ));
        world.assert_island_invariants();

        if come_back {
            // 那条线程回来了：交回的岛对不上任何槽位，整个丢掉。
            // The thread comes back: its island matches no slot and is
            // discarded whole.
            scene.server.world.release_stalls_for_test();
            let waited = Instant::now();
            while scene.server.world.master.hybrid.death.zombies == 0 {
                assert!(waited.elapsed() < Duration::from_secs(60), "死岛一直没回来");
                std::thread::sleep(Duration::from_millis(5));
                scene.server.tick();
            }
            for _ in 0..3 {
                scene.server.tick();
            }
            let world = &mut scene.server.world;
            assert_eq!(
                world.master.hybrid.death.deaths.len(),
                1,
                "回来不算第二次死"
            );
            assert!(!world.islands.contains(victim) || world.islands.is_parked(victim));
            for id in &victim_ids {
                assert!(
                    world.islands.island_of_player(*id).is_none(),
                    "它的玩家没被带回来"
                );
            }
            assert_eq!(
                loaded_block(&scene, spot),
                Some(gold),
                "它的钻石块没被带回来"
            );
            let world = &mut scene.server.world;
            world.assert_island_invariants();
            let pool = world.master.pool.as_ref().expect("分离驱动");
            assert_eq!(
                pool.live_threads(),
                threads_before,
                "回来的线程退出了，不再接活"
            );
        }
        // 关服照常（存盘名单里没有死岛的东西）。
        // Shutdown works as usual (nothing of the dead island on the save lists).
        scene.server.world.master.island_stop_timeout = Duration::from_millis(300);
        scene.server.shut_down();
        scene.server.world.release_stalls_for_test();
    }
    assert_eq!(
        block_on_disk(&root, spot),
        Some(mc_bamboo_data::blocks::GOLD_BLOCK),
        "盘上留着上次存盘的金块，死岛的钻石块没写进去"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_stuck_island_is_declared_dead_and_the_world_goes_on() {
    bounded(|| run_death(301, false));
}

#[test]
fn a_dead_island_that_comes_back_is_discarded() {
    bounded(|| run_death(302, true));
}

/// 混合驱动 W2 借出窗口里判死：`bury` 必须先把真宿主收回来，否则票、`Lost`、
/// `set_player_demand` 全落在占位宿主上，真正的 Director 永远不知道死岛的区块没了。
/// 手工复刻 `run_hybrid_round` 在 `await_islands` 期间的借出窗口（窗口里调的就是
/// `bury_overdue`），让判死确定地发生在窗口里，不依赖线程时序。修复前调试构建会在
/// `assert_real_host` 上失败。
///
/// Death judged inside the hybrid W2 lend window: `bury` must recall the real
/// host first, or tickets, `Lost` and `set_player_demand` land on the
/// placeholder and the real Director never learns the dead island's chunks are
/// gone. Reproduce `run_hybrid_round`'s lend around `await_islands` by hand (it
/// is `bury_overdue` that runs inside that window), so the death deterministically
/// happens inside a lend, without thread-timing dependence. Before the fix the
/// debug build fails at `assert_real_host`.
#[test]
fn director_thread_lend_window_death_reaches_the_real_host() {
    bounded(|| {
        let root = std::env::temp_dir().join(format!(
            "bamboo-director-window-death-{}-361",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        // 多岛 + 混合驱动 + 计算池 + Director 线程（缺一不可）。
        // Multi-island + hybrid drive + compute pool + Director thread (all required).
        let mut scene = set_up(
            361,
            Harness::new_islands_hybrid_with_save(2, &root, 4, 4, true),
        );
        // 异步计算池下 `set_up` 可能在生成还没回来时就收工；先排空在途任务与邮筒，
        // 让下面的 owner / 票快照是稳定的（参考 `settle_multi` 的排空判定）。
        // With an async compute pool `set_up` can finish before generation returns;
        // drain in-flight tasks and the postbox first so the owner / ticket
        // snapshot below is stable (cf. `settle_multi`'s drain check).
        let settled = Instant::now() + Duration::from_secs(60);
        loop {
            scene.server.tick();
            if scene.server.world.master.host.compute_in_flight() == 0
                && scene.server.world.master.host.posted_len() == 0
            {
                break;
            }
            assert!(Instant::now() < settled, "区块平面 60 秒内没有安定下来");
        }
        prepare(&mut scene);
        let victim = island_of_group(&mut scene, 1);
        assert_ne!(victim, HOME_REGION, "第 1 组不在家岛上");

        // 判死前：真宿主里死岛拥有的区块，和玩家的票。
        // Before the verdict: chunks the victim owns on the real host, and the
        // players' tickets.
        let (owned, centers_before) = {
            let host = &scene.server.world.master.host;
            let owned: Vec<ChunkPos> = host
                .director()
                .owner_records()
                .into_iter()
                .filter(|record| record.owner == Owner::Region(victim))
                .map(|record| record.pos)
                .collect();
            (owned, host.director().tickets().player_centers().len())
        };
        assert!(!owned.is_empty(), "死岛在真宿主里拿着区块");
        assert!(centers_before > 0, "玩家挂着票");

        // 现成的判死写法：卡住它、把开跑时刻往前拨过判死时限。
        // Existing death-judgment setup: stall it and backdate its start past
        // the timeout.
        scene.server.world.stall_island(victim, 1, u64::MAX);
        scene.server.tick();
        let by = overdue(&scene);
        assert!(scene.server.world.age_island(victim, by), "它在线程上跑着");

        // W2 借出窗口：窗口里 `bury_overdue` -> `bury` 判死。
        // W2 lend window: `bury_overdue` -> `bury` judges the death inside it.
        scene.server.world.lend_director();
        scene.server.world.bury_overdue();
        scene.server.world.recall_director();

        let world = &scene.server.world;
        let death = world
            .master
            .hybrid
            .death
            .deaths
            .last()
            .cloned()
            .expect("判死了");
        assert_eq!(death.island, victim, "死的是卡住的岛");
        assert!(!death.players.is_empty(), "死岛上有玩家");
        assert!(!world.master.host.is_placeholder(), "收回后是真宿主");
        // Lost 真的落到真宿主：死岛的区块不再归那个岛。
        // Lost really reached the real host: those chunks no longer belong to it.
        let still = owned
            .iter()
            .filter(|&&pos| {
                world.master.host.director().owner_at(pos) == Some(Owner::Region(victim))
            })
            .count();
        assert_eq!(still, 0, "死岛的区块在 Director 里不再归它");
        // 死岛玩家的票撤了。
        // The dead island's players' tickets were withdrawn.
        let centers_after = world
            .master
            .host
            .director()
            .tickets()
            .player_centers()
            .len();
        assert_eq!(
            centers_after,
            centers_before - death.players.len(),
            "死岛玩家的票撤了"
        );

        // 放闸让判死的线程回来，照常关服。
        // Open the gates so the buried thread can return, then shut down as usual.
        scene.server.world.release_stalls_for_test();
        scene.server.world.master.island_stop_timeout = Duration::from_millis(300);
        scene.server.shut_down();
        scene.server.world.release_stalls_for_test();
        let _ = std::fs::remove_dir_all(&root);
    });
}

/// 多岛 + 混合驱动 + 计算池 + Director 线程的场景：先把在途的生成和邮筒排空，
/// 让之后的 owner / 票快照是稳定的。
///
/// A multi-island + hybrid drive + compute pool + Director thread scene, with
/// in-flight generation and the postbox drained first so later owner / ticket
/// snapshots are stable.
fn director_scene(seed: u64, root: &std::path::Path) -> Scene {
    let _ = std::fs::remove_dir_all(root);
    let mut scene = set_up(
        seed,
        Harness::new_islands_hybrid_with_save(2, root, 4, 4, true),
    );
    let settled = Instant::now() + Duration::from_secs(60);
    loop {
        scene.server.tick();
        let host = &scene.server.world.master.host;
        if host.compute_in_flight() == 0 && host.posted_len() == 0 {
            break;
        }
        assert!(Instant::now() < settled, "区块平面 60 秒内没有安定下来");
    }
    prepare(&mut scene);
    scene
}

/// 真的走 `World::tick`：开着 Director 线程，一个岛真的卡在线程上（主控不知道的闸，
/// 所以主控在等它），不带截止时间的一刻里它只能在 `run_hybrid_round` 的借出窗口
/// （`await_islands` 的时间片）里超时被判死。判死必须落在真宿主上，这一刻照常收尾，
/// 之后的刻照常跑，死岛回来被丢掉，关服不挂。
///
/// Through the real `World::tick`: with the Director thread on, one island is
/// really stuck on its thread (a gate the master knows nothing about, so the
/// master waits for it). In a tick without a deadline it can only time out
/// inside `run_hybrid_round`'s lend window (the slices of `await_islands`).
/// The verdict must land on the real host, the tick finishes as usual, later
/// ticks run, the dead island is discarded when it returns, and shutdown does
/// not hang.
#[test]
fn director_thread_tick_judges_a_stuck_island_inside_the_lend_window() {
    bounded(|| {
        let root = std::env::temp_dir().join(format!(
            "bamboo-director-window-tick-{}-362",
            std::process::id()
        ));
        let mut scene = director_scene(362, &root);
        let victim = island_of_group(&mut scene, 1);
        assert_ne!(victim, HOME_REGION, "第 1 组不在家岛上");
        let (owned, centers_before) = {
            let host = &scene.server.world.master.host;
            let owned: Vec<ChunkPos> = host
                .director()
                .owner_records()
                .into_iter()
                .filter(|record| record.owner == Owner::Region(victim))
                .map(|record| record.pos)
                .collect();
            (owned, host.director().tickets().player_centers().len())
        };
        assert!(!owned.is_empty(), "死岛在真宿主里拿着区块");
        let gate = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let world = &mut scene.server.world;
        world.master.island_dead_timeout = Duration::from_millis(300);
        world.islands.get_mut(victim).expect("停放着").test_hook =
            Some(IslandTestHook::Stall(std::sync::Arc::clone(&gate)));
        assert!(world.master.hybrid.death.deaths.is_empty());

        // 这一刻派出它、借出宿主、等它；判死只能发生在这个窗口里。
        // This tick dispatches it, lends the host and waits; the verdict can
        // only happen inside that window.
        assert!(scene.server.world.tick().is_continue());

        let world = &scene.server.world;
        let death = world
            .master
            .hybrid
            .death
            .deaths
            .last()
            .cloned()
            .expect("这一刻里判死了");
        assert_eq!((death.island, death.cause), (victim, DeathCause::Timeout));
        assert!(!world.master.host.is_placeholder(), "刻末宿主已收回");
        let director = world.master.host.director();
        let still = owned
            .iter()
            .filter(|&&pos| director.owner_at(pos) == Some(Owner::Region(victim)))
            .count();
        assert_eq!(still, 0, "死岛的区块在 Director 里不再归它");
        assert_eq!(
            director.tickets().player_centers().len(),
            centers_before - death.players.len(),
            "死岛玩家的票撤了"
        );
        for client in clients_of(&scene, 1) {
            assert!(client.is_closed(), "死岛的玩家被断开");
        }

        // 之后的刻照常借出 / 收回；开闸后死岛回来被丢掉。
        // Later ticks lend / recall as usual; the dead island is discarded
        // once the gate opens.
        for _ in 0..3 {
            assert!(scene.server.world.tick().is_continue());
        }
        gate.store(true, std::sync::atomic::Ordering::Release);
        let waited = Instant::now();
        while scene.server.world.master.hybrid.death.zombies == 0 {
            assert!(waited.elapsed() < Duration::from_secs(60), "死岛没回来");
            std::thread::sleep(Duration::from_millis(5));
            scene.server.tick();
        }
        scene.server.world.assert_island_invariants();
        scene.server.shut_down();
        let _ = std::fs::remove_dir_all(&root);
    });
}

/// 借出窗口里收到关服、有岛卡着回不来：`await_islands` 等够 `island_stop_timeout`
/// 后直接在窗口里走 `shut_down`。关服第一步必须把宿主收回并停掉 Director 线程，
/// 之后的判死（原因是关服）、存盘、排空都落在真宿主上，世界循环照常结束。
///
/// A shutdown request arrives inside the lend window while an island is stuck:
/// after `island_stop_timeout`, `await_islands` runs `shut_down` right inside
/// the window. Its first step must recall the host and stop the Director
/// thread, so the verdict (cause: shutdown), the save and the drain all land on
/// the real host and the loop ends as usual.
#[test]
fn director_thread_shutdown_inside_the_lend_window_uses_the_real_host() {
    bounded(|| {
        let root = std::env::temp_dir().join(format!(
            "bamboo-director-window-stop-{}-363",
            std::process::id()
        ));
        let mut scene = director_scene(363, &root);
        let victim = island_of_group(&mut scene, 1);
        let center = scene.centers[0];
        let spot = at(center, 4, -60, 4);
        edit(&mut scene, spot, mc_bamboo_data::blocks::GOLD_BLOCK);
        let gate = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let world = &mut scene.server.world;
        world.master.island_stop_timeout = Duration::from_millis(300);
        world.master.island_dead_timeout = Duration::from_secs(300);
        let (entered, reached) = std::sync::mpsc::channel();
        world.islands.get_mut(victim).expect("停放着").test_hook =
            Some(IslandTestHook::StallNotifying {
                entered,
                release: std::sync::Arc::clone(&gate),
            });
        // 岛真的卡到线程上之后才发关服：这时这一刻的入站阶段已经过了，关服请求只能
        // 被借出窗口里的 `await_islands` 看到。
        // Send the shutdown only once the island is really stuck on its
        // thread: this tick's inbound phase is over by then, so only
        // `await_islands`, inside the lend window, can see the request.
        let sender = scene.server.inbox_sender();
        let stopper = std::thread::spawn(move || {
            reached.recv().expect("岛开跑了");
            sender
                .send(crate::inbound::Inbound::Shutdown)
                .expect("世界还在");
        });

        assert!(scene.server.world.tick().is_break(), "关服结束世界循环");

        let world = &scene.server.world;
        assert!(!world.master.host.is_placeholder(), "关服后手里是真宿主");
        let death = world.master.hybrid.death.deaths.last().expect("判死了");
        assert_eq!((death.island, death.cause), (victim, DeathCause::Shutdown));
        assert!(world.islands.all_parked(), "剩下的都停放着");
        assert_eq!(
            block_on_disk(&root, spot),
            Some(mc_bamboo_data::blocks::GOLD_BLOCK),
            "按时的岛的改动在关服时经真宿主存盘了"
        );
        stopper.join().expect("发关服的线程结束");
        gate.store(true, std::sync::atomic::Ordering::Release);
        let _ = std::fs::remove_dir_all(&root);
    });
}

/// 家岛卡死被判死：槽位里当场换上一个空的家岛（时钟是它没卡住的话现在该有的，和按时的
/// 岛相同），控制台命令照常，控制台 `/stop` 能关服。
///
/// The home island is declared dead: an empty home takes its slot at once
/// (with the clock it would have had, equal to the islands on time), console
/// commands work, and a console `/stop` shuts down.
#[test]
fn a_dead_home_island_is_replaced_by_an_empty_one() {
    bounded(|| {
        let mut scene = scene(311, 4);
        for _ in 0..3 {
            scene.server.tick();
        }
        prepare(&mut scene);
        assert_eq!(island_of_group(&mut scene, 0), HOME_REGION);
        let other = island_of_group(&mut scene, 1);
        scene.server.world.stall_island(HOME_REGION, 1, u64::MAX);
        scene.server.tick();
        assert!(!scene.server.world.islands.is_parked(HOME_REGION));
        console(&scene, "say MARK-HOME-HELD");
        for _ in 0..3 {
            scene.server.tick();
        }
        let mut frames: Vec<Vec<Frame>> = vec![Vec::new(); scene.clients.len()];
        take_all(&scene, &mut frames);
        assert!(
            frames
                .iter()
                .all(|got| count_marker(got, "MARK-HOME-HELD") == 0)
        );
        let by = overdue(&scene);
        assert!(scene.server.world.age_island(HOME_REGION, by));
        scene.server.tick();
        take_all(&scene, &mut frames);
        let world = &scene.server.world;
        let death = world.master.hybrid.death.deaths.last().expect("判死了");
        assert_eq!(death.island, HOME_REGION);
        assert!(world.islands.is_parked(HOME_REGION), "家岛一直在");
        let home = world.islands.get(HOME_REGION).expect("停放着");
        assert!(home.region.players.is_empty(), "换上的家岛是空的");
        assert_eq!(
            home.region.tick.game_time(),
            world
                .islands
                .get(other)
                .expect("停放着")
                .region
                .tick
                .game_time(),
            "换上的家岛的时钟和按时的岛相同"
        );
        for (index, (group, client)) in scene.clients.iter().enumerate() {
            if *group == 0 {
                assert!(client.is_closed());
                assert_eq!(count_marker(&frames[index], DEAD_TEXT), 1);
            } else {
                assert_eq!(count_marker(&frames[index], "MARK-HOME-HELD"), 1);
            }
        }
        scene.server.world.assert_island_invariants();
        console(&scene, "stop");
        let mut stopped = false;
        for _ in 0..3 {
            scene.server.world.master.host.flush_io();
            if scene.server.world.tick().is_break() {
                stopped = true;
                break;
            }
        }
        assert!(stopped, "控制台的 /stop 关了服");
        scene.server.world.release_stalls_for_test();
    });
}

/// 出站队列满了提前判死（岛的实施计划 5.6.5），不丢包：上限以内一直活着，过了上限
/// 下一个判定点判死，原因记成出站队列满。条数和字节数两种上限各跑一遍。聊天每 10 刻
/// 一条（再快会被当成刷屏踢掉）。
///
/// A full outbound queue declares the island dead early (island plan 5.6.5)
/// instead of dropping packets: alive within the limit, dead at the next
/// check past it, with the full queue as the cause. Once with an item limit
/// and once with a byte limit. One chat every 10 ticks (faster is kicked as spam).
fn run_overflow(seed: u64, items: usize, bytes: usize) {
    let mut scene = scene(seed, 4);
    for _ in 0..3 {
        scene.server.tick();
    }
    prepare(&mut scene);
    let victim = island_of_group(&mut scene, 1);
    scene.server.world.master.hybrid.death.fan_out_limit = Some((items, bytes));
    scene.server.world.stall_island(victim, 1, u64::MAX);
    scene.server.tick();
    let sender = first_of(&scene, 0);
    let mut chats = 0;
    let mut tick = 0;
    while scene.server.world.master.hybrid.death.deaths.is_empty() {
        let world = &scene.server.world;
        let queued = world.master.hybrid.fan_out.get(&victim).map_or(0, Vec::len);
        let size = world
            .master
            .hybrid
            .death
            .fan_out_bytes
            .get(&victim)
            .copied()
            .unwrap_or(0);
        assert!(
            queued <= items && size <= bytes,
            "队列过了上限还活着：{queued} 条 {size} 字节"
        );
        assert!(chats < 40, "一直没判死（出站队列 {queued} 条 {size} 字节）");
        if tick % 10 == 0 {
            chats += 1;
            scene.server.request(
                &sender,
                mc_bamboo_protocol::packet::play::PlayRequest::unsigned_chat(format!(
                    "MARK-FLOOD-{chats}"
                )),
            );
        }
        tick += 1;
        scene.server.tick();
    }
    assert!(chats > 1, "上限以内没有判死");
    assert!(
        !first_of(&scene, 0).is_closed(),
        "发聊天的人没被当成刷屏踢掉"
    );
    let world = &mut scene.server.world;
    let death = world.master.hybrid.death.deaths.last().expect("判死了");
    assert_eq!(death.island, victim);
    assert_eq!(death.cause, DeathCause::OutboundFull);
    assert!(!world.master.hybrid.fan_out.contains_key(&victim));
    for client in clients_of(&scene, 1) {
        assert!(client.is_closed());
    }
    scene.server.tick();
    scene.server.world.assert_island_invariants();
    scene.server.world.release_stalls_for_test();
}

#[test]
fn an_overflowing_outbound_queue_declares_the_island_dead_early() {
    bounded(|| {
        run_overflow(321, 4, usize::MAX);
        run_overflow(322, usize::MAX, 600);
    });
}

/// 关服时还没回来的岛按同一套判死（岛的实施计划 5.6.6）：最多等 `island_stop_timeout`，
/// 原因记成关服，它的玩家收到的是关服的断开原因，世界循环照常结束。
///
/// Islands still away at shutdown are declared dead the same way (island
/// plan 5.6.6): after at most `island_stop_timeout`, with shutdown as the
/// cause and the shutdown reason for its players, and the loop ends as usual.
#[test]
fn islands_still_away_at_shutdown_are_declared_dead() {
    bounded(|| {
        let mut scene = scene(331, 4);
        for _ in 0..3 {
            scene.server.tick();
        }
        let victim = island_of_group(&mut scene, 2);
        scene.server.world.master.island_stop_timeout = Duration::from_millis(300);
        scene.server.world.stall_island(victim, 1, u64::MAX);
        scene.server.tick();
        for (_, client) in &scene.clients {
            let _ = client.take_frames();
        }
        scene
            .server
            .inbox_sender()
            .send(crate::inbound::Inbound::Shutdown)
            .expect("世界还在");
        scene.server.world.master.host.flush_io();
        // `victim` 一直卡在闸上直到收尾，能返回 `Break` 且不撞 `bounded` 超时即证明不挂死。
        // `victim` stays gated until after shutdown; returning Break inside
        // `bounded` proves shutdown did not hang on it.
        assert!(scene.server.world.tick().is_break(), "关服结束世界循环");
        let world = &scene.server.world;
        let death = world.master.hybrid.death.deaths.last().expect("判死了");
        assert_eq!((death.island, death.cause), (victim, DeathCause::Shutdown));
        assert!(world.islands.all_parked(), "剩下的都停放着");
        for client in clients_of(&scene, 2) {
            assert!(client.is_closed());
            let got = client.take_frames();
            assert_eq!(count_marker(&got, DEAD_TEXT), 0);
            assert_eq!(
                count_marker(&got, super::SERVER_SHUTDOWN),
                1,
                "关服的断开原因"
            );
        }
        scene.server.world.release_stalls_for_test();
    });
}

/// 线程比岛少时，排在卡死的岛后面等线程的岛不算卡死（岛的实施计划 5.6.1）：只判开跑
/// 了超过时限的那一个；它的线程被放弃、补上新线程以后，排着的岛照常跑完。
///
/// With fewer threads than islands, islands queued behind a stuck one are
/// not stuck (island plan 5.6.1): only the one running past the limit dies;
/// once its thread is abandoned and replaced, the queued islands run.
#[test]
fn islands_queued_behind_a_stuck_one_are_not_declared_dead() {
    bounded(|| {
        let mut scene = scene(341, 1);
        for _ in 0..3 {
            scene.server.tick();
        }
        prepare(&mut scene);
        let victim = island_of_group(&mut scene, 1);
        let clock = |scene: &Scene, id: RegionId| {
            scene
                .server
                .world
                .islands
                .get(id)
                .map(|island| island.region.tick.game_time())
        };
        let before = clock(&scene, HOME_REGION).expect("停放着");
        scene.server.world.stall_island(victim, 1, u64::MAX);
        // 家岛先派出（编号小），它要是排在卡死的岛后面就回不来；用截止时间跑。
        // Run with a deadline: anything queued behind the stuck island stays out.
        for _ in 0..3 {
            let _ = tick_within(&mut scene.server, Duration::from_millis(40));
        }
        let by = overdue(&scene);
        assert!(scene.server.world.age_island(victim, by));
        let wait_limit = Instant::now() + Duration::from_secs(60);
        let deaths = loop {
            let _ = tick_within(&mut scene.server, Duration::from_millis(200));
            let deaths = scene.server.world.master.hybrid.death.deaths.len();
            if deaths > 0 && scene.server.world.islands.all_parked() {
                break deaths;
            }
            assert!(
                Instant::now() < wait_limit,
                "60 秒内排着的岛没有跑完回来（deaths={deaths}）"
            );
        };
        assert_eq!(deaths, 1, "只判死了卡住的那一个");
        let world = &scene.server.world;
        assert_eq!(world.master.hybrid.death.deaths[0].island, victim);
        assert!(world.islands.all_parked(), "排着的岛跑完回来了");
        for _ in 0..3 {
            scene.server.tick();
        }
        assert!(
            clock(&scene, HOME_REGION).expect("停放着") > before + 3,
            "家岛照常往前走"
        );
        scene.server.world.assert_island_invariants();
        scene.server.world.release_stalls_for_test();
    });
}

/// 烟雾测试：真的卡死的线程（测试钩子直接卡在闸上，主控不知道它是故意的）、真的截止
/// 时间和很短的判死时限。主控在判死之前照常跑、不等它；到时限判死；排着的控制台命令
/// 做了；之后开闸，死岛回来被丢掉。
///
/// Smoke test: a really stuck thread (the hook waits on a gate the master
/// knows nothing about), a real deadline and a very short timeout. The
/// master keeps going without it until the verdict, the held console
/// command then runs, and once the gate opens the dead island comes back and
/// is discarded.
#[test]
fn a_really_stuck_thread_is_declared_dead() {
    bounded(|| {
        let mut scene = scene(351, 2);
        for _ in 0..3 {
            scene.server.tick();
        }
        prepare(&mut scene);
        let victim = island_of_group(&mut scene, 2);
        let gate = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let world = &mut scene.server.world;
        world.master.island_dead_timeout = Duration::from_millis(300);
        world.islands.get_mut(victim).expect("停放着").test_hook =
            Some(IslandTestHook::Stall(std::sync::Arc::clone(&gate)));
        // 从派出前计时：哪怕第一刻在机器满载时被抢占很久，判死耗时也必然不小于判死时限。
        // Start the clock before dispatch so preemption during the first tick
        // cannot skew the lower bound check.
        let started = Instant::now();
        let _ = tick_within(&mut scene.server, Duration::from_millis(20));
        console(&scene, "say MARK-SMOKE");
        while scene.server.world.master.hybrid.death.deaths.is_empty() {
            assert!(started.elapsed() < Duration::from_secs(60), "一直没判死");
            let flow = tick_within(&mut scene.server, Duration::from_millis(20));
            assert!(flow.is_continue());
        }
        assert!(
            started.elapsed() >= Duration::from_millis(300),
            "没到时限就判死了：{:?}",
            started.elapsed()
        );
        for _ in 0..3 {
            scene.server.tick();
        }
        let mut frames: Vec<Vec<Frame>> = vec![Vec::new(); scene.clients.len()];
        take_all(&scene, &mut frames);
        for (index, (group, client)) in scene.clients.iter().enumerate() {
            if *group == 2 {
                assert!(client.is_closed());
            } else {
                assert_eq!(count_marker(&frames[index], "MARK-SMOKE"), 1);
            }
        }
        gate.store(true, std::sync::atomic::Ordering::Release);
        let waited = Instant::now();
        while scene.server.world.master.hybrid.death.zombies == 0 {
            assert!(waited.elapsed() < Duration::from_secs(60), "死岛没回来");
            std::thread::sleep(Duration::from_millis(5));
            scene.server.tick();
        }
        scene.server.world.assert_island_invariants();
    });
}

/// 主控自己停住的那段时间不算进岛的已跑时长（进程被挂起、机器睡眠、主控和岛卡在同一把
/// 写日志的锁上）：恢复以后岛不会立刻被判死；主控照常跑着、岛还是不回来，才判死。
///
/// Time during which the master itself was stopped (a suspended process, a
/// sleeping machine, master and island blocked on the same log writer) does
/// not count against a running island: it is not declared dead the moment
/// everything resumes, only once the master has been running and the island
/// still has not come back.
#[test]
fn time_the_master_itself_was_stopped_does_not_count_against_an_island() {
    bounded(|| {
        let mut scene = scene(341, 1);
        for _ in 0..3 {
            scene.server.tick();
        }
        prepare(&mut scene);
        let victim = island_of_group(&mut scene, 1);
        scene.server.world.stall_island(victim, 1, u64::MAX);
        for _ in 0..3 {
            let _ = tick_within(&mut scene.server, Duration::from_millis(40));
        }
        let by = overdue(&scene);
        assert!(scene.server.world.age_island(victim, by));
        scene.server.world.pretend_master_stopped(by);
        for _ in 0..3 {
            let _ = tick_within(&mut scene.server, Duration::from_millis(40));
        }
        assert!(
            scene.server.world.master.hybrid.death.deaths.is_empty(),
            "the island was declared dead for time the master was stopped"
        );
        assert!(scene.server.world.age_island(victim, by));
        let wait_limit = Instant::now() + Duration::from_secs(60);
        while scene.server.world.master.hybrid.death.deaths.is_empty() {
            let _ = tick_within(&mut scene.server, Duration::from_millis(40));
            assert!(
                Instant::now() < wait_limit,
                "a really stuck island must die"
            );
        }
        scene.server.world.release_stalls_for_test();
    });
}

/// 扣除不能把真的卡死藏起来：主控只是慢（两次判定总是相隔一秒半）的时候，卡死的岛每次
/// 判定仍然记上一秒，到时限照样判死。整段间隔都扣掉的话它的已跑时长永远涨不上去。
///
/// The deduction cannot hide a real stall: with a master that is merely slow
/// (its checks always a second and a half apart) a stuck island still accrues
/// a second per check and dies at the limit. Deducting whole gaps would keep
/// its running time from ever growing.
#[test]
fn a_slow_master_still_declares_a_stuck_island_dead() {
    bounded(|| {
        let mut scene = scene(341, 1);
        for _ in 0..3 {
            scene.server.tick();
        }
        prepare(&mut scene);
        let victim = island_of_group(&mut scene, 1);
        scene.server.world.master.island_dead_timeout = Duration::from_secs(5);
        scene.server.world.stall_island(victim, 1, u64::MAX);
        for _ in 0..3 {
            let _ = tick_within(&mut scene.server, Duration::from_millis(40));
        }
        let gap = Duration::from_millis(1500);
        let mut checks = 0;
        while scene.server.world.master.hybrid.death.deaths.is_empty() {
            assert!(checks < 12, "a stuck island outlived twelve slow checks");
            // 一秒半过去了：岛多跑了一秒半，主控也隔了一秒半才来判定。
            // A second and a half passes: for the island and between checks.
            assert!(scene.server.world.age_island(victim, gap));
            scene.server.world.pretend_master_stopped(gap);
            let _ = tick_within(&mut scene.server, Duration::from_millis(40));
            checks += 1;
        }
        scene.server.world.release_stalls_for_test();
    });
}

/// 岛卡住期间投给它、没人取的盒子，票撤了以后又被要回（交付信和收回信都在主控的邮筒
/// 里）：判死以后这个区块不能变成没人管的孤儿。照线程复查的复现场景走真的票和 Director。
///
/// A box posted to an island while it was stuck and never taken, then asked
/// back because its ticket went away (both the delivery and the reclaim are
/// still in the master's postbox): after the death this chunk must not become
/// an orphan the Director knows nothing about. This walks the scenario of the
/// threading review with real tickets and the real Director.
#[test]
fn a_box_still_posted_to_a_dead_island_does_not_become_an_orphan_chunk() {
    bounded(|| {
        let mut scene = scene(331, 4);
        for _ in 0..3 {
            scene.server.tick();
        }
        let victim = island_of_group(&mut scene, 1);
        assert_ne!(victim, HOME_REGION, "第 1 组不在家岛上");
        let center = scene.centers[1];
        scene.server.world.master.host.set_reclaim_delay(2);
        scene.server.world.stall_island(victim, 1, u64::MAX);
        scene.server.tick();
        assert!(!scene.server.world.islands.is_parked(victim), "卡住了");

        // 它卡着的时候，它的 section 旁边多了一张强加载票：盒子投进邮筒，没人取。
        // While it is stuck a forced ticket appears next to its sections: the
        // box is posted and nobody takes it.
        // 位置要同时满足两条：离所有的票够远（票撤掉以后等级掉出加载带，逗留到期就收回），
        // 它的 5 × 5 加载范围又挨着这个岛的 section（分区器把它归给这个岛）。
        // The position must be far enough from every ticket (once its own
        // ticket goes, its level leaves the loading band and it is reclaimed
        // after the delay), while its 5 x 5 loaded area still touches this
        // island's sections (so the partitioner gives it to this island).
        let extra = {
            let world = &scene.server.world;
            let partition = world.master.host.islands().expect("多岛开着");
            let size = crate::island_partition::SECTION_SIZE;
            let joins_victim = |at: ChunkPos| {
                (-2..=2).any(|dx| {
                    (-2..=2).any(|dz| {
                        let section = crate::island_partition::SectionPos::of(ChunkPos::new(
                            at.x + dx,
                            at.z + dz,
                        ));
                        (-2..=2).any(|sx| {
                            (-2..=2).any(|sz| {
                                let near =
                                    ChunkPos::new((section.x + sx) * size, (section.z + sz) * size);
                                partition.island_of_chunk(near) == Some(victim)
                            })
                        })
                    })
                })
            };
            (10..=24)
                .flat_map(|distance| {
                    [(1, 0), (-1, 0), (0, 1), (0, -1)].map(|(dx, dz)| {
                        ChunkPos::new(center.x + dx * distance, center.z + dz * distance)
                    })
                })
                .find(|&at| {
                    world.tickets().loading_level(at) > mc_bamboo_world::ticket::MAX_LEVEL
                        && world
                            .master
                            .host
                            .director()
                            .owner_at(at)
                            .is_none_or(|owner| !mc_bamboo_world::director::owner_is_held(owner))
                        && joins_victim(at)
                })
                .expect("有一个离票够远、又挨着这个岛的位置")
        };
        scene.server.apply_ticket_for_test(TicketOp::Forced {
            pos: extra,
            forced: true,
        });
        for _ in 0..60 {
            if scene.server.world.master.host.has_posted_delivery(extra) {
                break;
            }
            scene.server.tick();
        }
        let host = &mut scene.server.world.master.host;
        assert!(host.has_posted_delivery(extra), "盒子投进了邮筒");
        assert_eq!(host.island_of(extra), Some(victim), "投给了卡住的岛");

        // 票撤了：收回信也投进同一个邮筒，交付信还在。
        // The ticket goes away: the reclaim is posted too, the delivery still is.
        scene.server.apply_ticket_for_test(TicketOp::Forced {
            pos: extra,
            forced: false,
        });
        for _ in 0..60 {
            let host = &scene.server.world.master.host;
            if host.posted_reclaims(victim).contains(&extra) {
                break;
            }
            scene.server.tick();
        }
        let host = &scene.server.world.master.host;
        assert!(host.posted_reclaims(victim).contains(&extra), "收回信投了");
        assert!(host.has_posted_delivery(extra), "交付信还没被取走");

        // 判死。
        // The verdict.
        let by = scene.server.world.master.island_dead_timeout + Duration::from_secs(1);
        assert!(scene.server.world.age_island(victim, by), "它在线程上跑着");
        for _ in 0..6 {
            scene.server.tick();
        }
        let world = &mut scene.server.world;
        assert_eq!(world.master.hybrid.death.deaths.len(), 1, "判死了");
        // 这个盒子要么没进任何岛，要么进了岛并且 Director 记着它在那个岛上。
        // The box is either on no island, or on one the Director records it on.
        let holder = world.islands.island_of_chunk(extra);
        let owner = world.master.host.director().owner_at(extra);
        assert!(
            holder.is_none() || matches!(owner, Some(Owner::Region(id)) if Some(id) == holder),
            "区块 {extra:?} 加载在岛 {holder:?} 上，Director 记的归属却是 {owner:?}"
        );
        assert!(
            !world.master.host.has_posted_delivery(extra),
            "the box was handed back, not left in the postbox"
        );
        world.assert_island_invariants();
        scene.server.world.release_stalls_for_test();
    });
}
