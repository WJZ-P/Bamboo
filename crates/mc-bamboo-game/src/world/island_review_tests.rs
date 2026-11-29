//! 线程和生命周期复查的回归测试。断言按「BUG 不存在」写。
//!
//! Regression tests from the threading and lifecycle review. Assertions state
//! that the bugs are absent, so a regression fails the build.

use std::{collections::BTreeSet, time::Duration};

use mc_bamboo_core::{BlockPos, ChunkPos};
use mc_bamboo_world::director::{HOME_REGION, Owner, TicketOp, owner_is_held};

use super::{
    island_hybrid_tests::{block_on_disk, bounded, island_of_group, scene},
    island_split_tests::with_stack,
    tests::Harness,
};
use crate::island_partition::{SectionPos, TopologyOp};

/// 世界线程复查名单时拒绝的进服：断开原因发完以后，家岛的出站链路表里不留这名玩家的
/// 链路。以前这条关掉的链路一直留在表里（他不是岛上的玩家，`Leave` 到了也没人删），每被
/// 拒一次多一条，之后家岛每次广播都要扫过它们。
///
/// A join refused by the world thread's own list check leaves no link in the
/// home island's link table once the reason is sent. The closed link used to
/// stay forever (the player is on no island, so even the `Leave` removed
/// nothing): one more per refusal, walked by every later broadcast.
#[test]
fn a_refused_join_leaves_no_link_behind() {
    let mut server = Harness::new(2);
    server.world.master.authoritative_admin = true;
    server.world.master.global.admin.using_whitelist = true;
    let mut refused = Vec::new();
    for index in 0..3 {
        let client = server.join(&format!("stranger{index}"));
        server.tick();
        assert!(client.is_closed(), "不在白名单上，被拒了");
        refused.push(client);
    }
    let links = server.world.islands.region.links.players();
    for client in &refused {
        assert!(
            !links.contains(&client.id),
            "被拒的进服在家岛的链路表里留下了一条链路"
        );
    }
    for client in &refused {
        server.leave(client);
    }
    server.tick();
    assert!(
        server.world.islands.region.links.players().is_empty(),
        "离开以后链路表是空的"
    );
    assert!(server.world.master.refused_inboxes.is_empty());
}

/// 没有常驻实体工作池可用的线程（分离驱动下岛的 tick 线程：岛的一刻拿不到主控那份池）
/// 自己的工作池只建一次，之后每一刻复用。以前每一刻都新起、再收掉 `entity_threads - 1`
/// 条线程，起不来时这一刻直接 panic。
///
/// A thread with no shared entity worker pool at hand (an island tick thread
/// under the detached drive, whose tick cannot reach the master's pool)
/// builds its own pool once and reuses it every tick. It used to start and
/// join `entity_threads - 1` threads on every tick, panicking the tick when
/// a thread could not start.
#[test]
fn a_thread_without_the_shared_pool_builds_its_entity_workers_once() {
    with_stack(|| {
        let mut server = Harness::new(2);
        let _client = server.join_and_settle("Alice");
        let before = crate::interaction::local_entity_pools_built();
        for _ in 0..3 {
            crate::interaction::parallel_entity_ticks(3, server.region(), None);
        }
        assert_eq!(
            crate::interaction::local_entity_pools_built() - before,
            1,
            "三刻只建一次工作池"
        );
        // 换了线程数才重建。
        // A different thread count rebuilds it.
        crate::interaction::parallel_entity_ticks(2, server.region(), None);
        crate::interaction::parallel_entity_ticks(2, server.region(), None);
        assert_eq!(crate::interaction::local_entity_pools_built() - before, 2);
        // 线程结束之前收掉自己的工作池（岛的 tick 线程退出时这么做）；之后再用就重新建。
        // A thread tears its pool down before it ends (as an island tick
        // thread does on exit); using it again builds a new one.
        crate::interaction::release_local_entity_pool();
        crate::interaction::parallel_entity_ticks(2, server.region(), None);
        assert_eq!(crate::interaction::local_entity_pools_built() - before, 3);
        crate::interaction::release_local_entity_pool();
    });
}

/// 关服时还有一条照做不了的拆分排着（玩家的视野跨着切口，拆分一直推迟）：卷进去的岛
/// 仍然要收回、存下全部区块。以前宿主一直扣着这些岛的信，关服的收回信没人收，它们上面
/// 上次匀速存盘以后的改动丢了。
///
/// 现在关服时不再扣信，收回信改投给真拿着盒子的岛
/// （`DirectorHost::repost_shutdown_reclaims`）。
///
/// Shutdown with a split still queued that cannot be applied (a player's view
/// straddles the cut, so it keeps being postponed): the islands it names must
/// still be reclaimed and saved in full. The host used to keep holding their
/// mail, nobody took the shutdown reclaims, and their changes since the last
/// paced save were lost. Now no mail is held at shutdown and the reclaims are
/// reposted to the islands that really hold the boxes
/// (`DirectorHost::repost_shutdown_reclaims`).
#[test]
fn shutdown_with_a_deferred_split_still_saves_every_chunk() {
    fn run(deferred_split: bool) -> Option<u32> {
        let root = std::env::temp_dir().join(format!(
            "bamboo-review-shutdown-split-{}-{deferred_split}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let spot = BlockPos::new(4, -60, 4);
        {
            let mut server = Harness::new_islands_with_save(2, &root, 0);
            let _client = server.join_and_settle("Alice");
            for _ in 0..3 {
                server.tick();
            }
            let world = &mut server.world;
            if deferred_split {
                // 玩家站在区块 (0, 0)、视距 2：只拆 section (0, 0) 的话他跟踪的区块跨着
                // 切口，拆分一直推迟。
                // The player stands on chunk (0, 0) with view distance 2:
                // splitting off section (0, 0) alone cuts through the chunks
                // they track, so the split keeps being postponed.
                world
                    .master
                    .host
                    .queue_topology_for_test(vec![TopologyOp::Split {
                        from: HOME_REGION,
                        to: 91,
                        sections: BTreeSet::from([SectionPos::of(ChunkPos::new(0, 0))]),
                    }]);
                world.settle_islands();
                assert!(world.master.host.has_topology(), "拆分推迟了，还排着");
            }
            let region = &mut world.islands.region;
            region
                .chunks
                .set_block(spot, mc_bamboo_data::blocks::GOLD_BLOCK);
            region.touch(spot);
            region.chunks.finish_light_updates();
            server.shut_down();
        }
        let block = block_on_disk(&root, spot);
        let _ = std::fs::remove_dir_all(&root);
        block
    }
    bounded(|| {
        let gold = Some(mc_bamboo_data::blocks::GOLD_BLOCK);
        assert_eq!(run(false), gold, "对照：没有排着的拆分时关服存下了改动");
        assert_eq!(run(true), gold, "有推迟的拆分排着时关服也要存下改动");
    });
}

/// 岛卡死期间投给它、它没取走的盒子，又因为票撤了被要求收回（交付信和收回信都还在主控
/// 的邮筒里）：判死以后这个区块不能变成没人管的孤儿。以前判死把它当成「在死岛手里」，
/// 删掉 Director 的记录和收回信，却留下交付信；同编号的新岛建出来以后把这个盒子收进
/// `Region`，Director 里没有它的记录，从此不收回、不存盘，一直按当时的档位 tick。
///
/// 现在邮筒里交付信还没取走的位置不算死岛拿着的（盒子在主控手里，
/// `DirectorHost::reclaims_held_by`）：交付信和收回信都留着，同编号的新岛收信时把盒子
/// 原样退回（`return_pending_deliveries`），和平常「盒子还没交付就要收回」一样。
///
/// A box posted to an island while it was stuck and never taken, then asked
/// back because its ticket went away (both the delivery and the reclaim are
/// still in the master's postbox): after the death this chunk must not become
/// an orphan. The verdict used to treat it as held by the dead island, remove
/// the Director's record and the reclaim, but keep the delivery; the new
/// island with the same id then took the box into its `Region` with no
/// record in the Director, so it was never reclaimed or saved and kept
/// ticking at its old level. Now a position whose delivery is still posted is
/// not in the dead island's hands (`DirectorHost::reclaims_held_by`): both
/// letters stay and the new island hands the box back
/// (`return_pending_deliveries`) like any box reclaimed before delivery.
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
                        let section = SectionPos::of(ChunkPos::new(at.x + dx, at.z + dz));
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
                            .is_none_or(|owner| !owner_is_held(owner))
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
        let world = &scene.server.world;
        assert_eq!(world.master.hybrid.death.deaths.len(), 1, "判死了");
        // 这个盒子要么没进任何岛，要么进了岛并且 Director 记着它在那个岛上。
        // The box is either on no island, or on one the Director records it on.
        let holder = world.islands.island_of_chunk(extra);
        let owner = world.master.host.director().owner_at(extra);
        assert!(
            holder.is_none() || matches!(owner, Some(Owner::Region(id)) if Some(id) == holder),
            "区块 {extra:?} 加载在岛 {holder:?} 上，Director 记的归属却是 {owner:?}"
        );
        scene.server.world.release_stalls_for_test();
    });
}

/// 一条拆分一直推迟（切口切过一名玩家的跟踪范围），后面排着的、和它无关的拆合不能跟着
/// 一直不做：它们卷进去的岛被扣信，交付不了区块，那里的玩家走到新地方也收不到区块。
/// 以前 `settle_islands` 碰到推迟的拆分就 `break`，后面的拆合全停；现在只挡这条拆分
/// 卷进去的两个岛，和「岛不在主控手里」时一样。
///
/// A split that keeps being postponed (its cut runs through a player's
/// tracked range) must not hold up unrelated changes queued behind it: the
/// islands those name have their mail held, so no chunk reaches them and
/// their players walking somewhere new get nothing. `settle_islands` used to
/// `break` at the postponed split and stop every later change; now it only
/// blocks the two islands the split names, as when an island is away.
#[test]
fn a_postponed_split_does_not_hold_up_unrelated_islands() {
    with_stack(|| {
        use super::island_crossing_tests::first_of;
        let mut scene = super::island_split_tests::set_up(33, Harness::new_islands(2, 0));
        let (a, b, c) = (
            first_of(&scene, 0),
            first_of(&scene, 1),
            first_of(&scene, 2),
        );
        let island = |scene: &super::island_split_tests::Scene, id| {
            scene
                .server
                .world
                .islands
                .island_of_player(id)
                .expect("在岛上")
        };
        let (ia, ib, ic) = (
            island(&scene, a.id),
            island(&scene, b.id),
            island(&scene, c.id),
        );
        assert!(ia != ib && ib != ic && ia != ic, "三人在三个岛上");
        let world = &mut scene.server.world;
        // 只拆 a 所在的那个 section：视距 2 的跟踪范围横跨五个区块，一定跨着切口，
        // 每次照做都推迟。
        // Split off only a's section: the five-chunk tracked range of view
        // distance 2 always crosses the cut, so every replay postpones it.
        world
            .master
            .host
            .queue_topology_for_test(vec![TopologyOp::Split {
                from: ia,
                to: 91,
                sections: BTreeSet::from([SectionPos::of(scene.centers[0])]),
            }]);
        // 排在它后面：分区器把 b、c 的岛并起来。
        // Behind it: the partitioner merges b's and c's islands.
        let (into, from) = (ib.min(ic), ib.max(ic));
        let partition = world.master.host.partition_mut().expect("多岛开着");
        assert!(partition.force_merge(into, from));
        world.master.host.take_partition_ops();
        // b 往东走三个区块：视野边上要新交付一列区块。
        // b walks three chunks east: a new column of chunks must be delivered
        // at the edge of the view.
        let region = &mut world.islands.get_mut(ib).expect("在表里").region;
        let start = region.players[&b.id].position();
        let target = start.add(mc_bamboo_core::Vec3::new(48.0, 0.0, 0.0));
        crate::player_move::place_player(region, b.id, target);
        let fresh = ChunkPos::new((target.x as i32 >> 4) + 2, target.z as i32 >> 4);
        for _ in 0..20 {
            scene.server.tick();
            for (_, client) in &scene.clients {
                for _ in 0..super::tests::frames_with_id(
                    &client.take_frames(),
                    mc_bamboo_data::packets::play::clientbound::CHUNK_BATCH_FINISHED,
                )
                .len()
                {
                    scene.server.acknowledge_batch(client, 64.0);
                }
            }
        }
        assert!(
            scene.server.world.master.host.has_topology(),
            "a 的拆分还推迟着"
        );
        let ib = island(&scene, b.id);
        let delivered = scene
            .server
            .world
            .islands
            .get(ib)
            .expect("在表里")
            .region
            .chunks
            .is_loaded(fresh);
        assert!(delivered, "b 走到的新地方交付了区块 {fresh:?}");
        assert_eq!(ib, island(&scene, c.id), "b、c 的岛并起来了");
        scene.server.world.assert_island_invariants();
    });
}

/// 两组玩家并成一个岛以后，分区器又把它拆开，可是照做要推迟：一组的玩家骑上了停在另一组
/// 区块上的船，骑乘树跨着切口（`split_ready`）。拆分已经排进队列、还没照做。`watched`
/// 时另一组的玩家身边站一头牛：他们看着实体，不能单独跨岛。返回场景和骑手那一组的岛编号。
///
/// Two groups merged into one island, then split again by the partitioner,
/// with the replay postponed: a player of one group boarded a boat on the
/// other group's chunk, so the riding tree straddles the cut (`split_ready`).
/// The split is queued, not applied. With `watched`, a cow stands next to
/// the other group's players so they watch an entity and are not clear to
/// cross on their own. Returns the scene and the id of the rider's island.
fn queue_a_postponed_partitioner_split(
    server: Harness,
    watched: bool,
) -> (super::island_split_tests::Scene, u32) {
    use super::{
        island_crossing_tests::first_of,
        island_split_tests::{at, region_of_player, set_up},
    };
    let mut scene = set_up(6, server);
    let world = &mut scene.server.world;
    let partition = world.master.host.partition_mut().expect("多岛");
    let ids = partition.island_ids();
    let group_of = |island| {
        scene
            .centers
            .iter()
            .position(|&center| partition.island_of_chunk(center) == Some(island))
            .expect("每个岛有一组")
    };
    let (rider_group, vehicle_group) = (group_of(ids[0]), group_of(ids[1]));
    if watched {
        let spot = at(scene.centers[vehicle_group], 10, -60, 10);
        let region = super::island_split_tests::region_at(world, scene.centers[vehicle_group]);
        region.entities.spawn(mc_bamboo_blocks::entity::Entity::cow(
            mc_bamboo_core::Vec3::new(
                f64::from(spot.x) + 0.5,
                f64::from(spot.y),
                f64::from(spot.z) + 0.5,
            ),
        ));
        for _ in 0..2 {
            scene.server.tick();
        }
    }
    let world = &mut scene.server.world;
    let partition = world.master.host.partition_mut().expect("多岛");
    assert!(partition.force_merge(ids[0], ids[1]));
    world.master.host.take_partition_ops();
    world.settle_islands();
    assert!(!world.master.host.has_topology(), "合并照做了");
    let rider = first_of(&scene, rider_group);
    let spot = at(scene.centers[vehicle_group], 8, -60, 8);
    let world = &mut scene.server.world;
    let region = region_of_player(world, rider.id);
    let boat = region
        .entities
        .spawn(mc_bamboo_blocks::entity::Entity::boat(
            mc_bamboo_data::registries::entity_type::OAK_BOAT,
            mc_bamboo_core::Vec3::new(
                f64::from(spot.x) + 0.5,
                f64::from(spot.y),
                f64::from(spot.z) + 0.5,
            ),
        ));
    crate::riding::mount(region, rider.id, boat);
    assert_eq!(
        region.players[&rider.id].riding.vehicle,
        Some(boat),
        "上了船"
    );
    let partition = world.master.host.partition_mut().expect("多岛");
    assert!(!partition.force_split(ids[0]).is_empty(), "分区器拆开了");
    world.master.host.take_partition_ops();
    (scene, ids[0])
}

/// 分区器定下的拆分推迟着的时候，要拆走那一组里的玩家不能先被单独搬到新编号的岛上：
/// 那一组的区块还在原来的岛上，他跟踪着的区块就成了别的岛的区块，那里的方块更新只发给
/// 原来那个岛的玩家，他永久漏包（`split_ready` 推迟拆分要防的正是这个）。现在
/// `relocate_players` 只看分区器说他脚下归哪个岛，新编号的岛不在就建一个空岛把他搬过去。
///
/// 修法要队长定（见复查报告）：让 `relocate_players` 在脚下的区块还在别的岛上时等着，
/// 这条测试就过，可是 `a_straddling_view_postpones_a_split_only_until_it_follows` 的正常路径
/// 正是靠这次提前搬人才解开推迟（被搬走的人不再挡 `split_ready`），另外两条改坏确认也靠它
/// 报出不变量失败。
///
/// While a split the partitioner decided is postponed, a player of the group
/// to be moved must not be carried to the new id's island on their own: that
/// group's chunks are still on the old island, so the chunks they track
/// belong to another island, block updates there reach only the old island's
/// players, and they miss them for good (exactly what `split_ready`'s
/// postponement guards against). Today `relocate_players` looks only at the
/// partitioner's island under their feet and builds an empty island for the
/// new id to move them into.
///
/// The fix is for the lead to decide (see the review report): making
/// `relocate_players` wait while the chunk underfoot is still on another
/// island passes this test, but the normal path of
/// `a_straddling_view_postpones_a_split_only_until_it_follows` relies on this
/// early move to resolve the postponement (the moved player no longer blocks
/// `split_ready`), and two break-it checks rely on it to report the invariant
/// failure.
#[test]
#[ignore = "known bug, see the review report: players are moved ahead of a postponed split"]
fn a_postponed_split_does_not_move_its_players_ahead_of_their_chunks() {
    with_stack(|| {
        let (mut scene, home) =
            queue_a_postponed_partitioner_split(Harness::new_islands(2, 1), false);
        let world = &mut scene.server.world;
        world.settle_islands();
        assert!(world.master.host.has_topology(), "拆分推迟了，还排着");
        world.assert_island_invariants();
        for (_, client) in &scene.clients {
            let island = scene
                .server
                .world
                .islands
                .island_of_player(client.id)
                .expect("在岛上");
            let region = &scene
                .server
                .world
                .islands
                .get(island)
                .expect("在表里")
                .region;
            let at = region.players[&client.id].chunk_pos();
            assert!(
                region.chunks.is_loaded(at) || island != home,
                "玩家 {:?} 在岛 {island} 上，脚下的区块 {at:?} 却不在这个岛上",
                client.id
            );
        }
    });
}

/// 分区器自己定下、照做时推迟的拆分还排着的时候关服：分区器已经把要拆走那一组的区块算到
/// 新编号名下，关服的收回信按它投到新编号，盒子却还在原来的岛上。收回信要改投给真拿着
/// 盒子的岛（`repost_shutdown_reclaims`），那一组上次存盘以后的改动才存得下来；只是不再扣信
/// 的话，新编号建出一个空岛收信，盒子一直没人收回。
///
/// Shutdown while a split the partitioner decided itself is still queued
/// because applying it is postponed: the partitioner already counts the group
/// to be moved under the new id, so the shutdown reclaims are posted to that
/// id while the boxes are still on the old island. They must be reposted to
/// the island that really holds the boxes (`repost_shutdown_reclaims`) for
/// that group's changes since the last save to be written; merely not holding
/// mail creates an empty island for the new id, and the boxes are never
/// reclaimed.
#[test]
fn shutdown_with_a_postponed_partitioner_split_saves_the_side_to_be_moved() {
    with_stack(|| {
        use super::island_split_tests::{at, region_at};
        let root = std::env::temp_dir().join(format!(
            "bamboo-review-postponed-split-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let centers;
        {
            let (mut scene, _) = queue_a_postponed_partitioner_split(
                Harness::new_islands_with_save(2, &root, 1),
                true,
            );
            centers = scene.centers.clone();
            let world = &mut scene.server.world;
            world.settle_islands();
            assert!(world.master.host.has_topology(), "拆分推迟了，还排着");
            for &center in &centers {
                let pos = at(center, 4, -60, 4);
                let region = region_at(world, center);
                region
                    .chunks
                    .set_block(pos, mc_bamboo_data::blocks::GOLD_BLOCK);
                region.touch(pos);
                region.chunks.finish_light_updates();
            }
            scene.server.shut_down();
        }
        for &center in &centers {
            assert_eq!(
                block_on_disk(&root, at(center, 4, -60, 4)),
                Some(mc_bamboo_data::blocks::GOLD_BLOCK),
                "{center:?} 的改动存下来了"
            );
        }
        let _ = std::fs::remove_dir_all(&root);
    });
}
