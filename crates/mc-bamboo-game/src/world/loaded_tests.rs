//! 已加载模式下的世界：一部分测试自己扮演 Director（手工 `ChunkStore::load` /
//! `take_columns` + [`Parking`]），验证一局之内不丢内容；另一部分走真正的
//! [`Harness::tick`] 和 Director 信箱，验证交付限速、近的先交付、脚下 3×3 豁免
//! 和「交付了才发」。

use std::collections::BTreeSet;

use mc_bamboo_core::{BlockPos, ChunkPos, LightLayer, Vec3};
use mc_bamboo_data::{blocks, packets::play::clientbound};
use mc_bamboo_world::{column::ChunkColumn, director::ChunkBundle};

use crate::{
    region::{Region, parking::Parking},
    world::tests::{Harness, SPAWN_X, SPAWN_Z},
};

const ORIGIN: ChunkPos = ChunkPos::new(0, 0);
const FAR: ChunkPos = ChunkPos::new(4, 0);
const EDIT: BlockPos = BlockPos::new(2, -60, 2);

/// 把一个区块加载进世界（相当于 Director 的 `Deliver`）。
/// 停放表里没有就现造一个模板盒子；有的话先把世界层装进去，再还原上层盒子。
fn load(region: &mut Region, _parking: &Parking, pos: ChunkPos) {
    region
        .chunks
        .load(pos, Box::new(ChunkColumn::from_template()));
}

/// 把一个区块从世界收回并停放（相当于 Director 的 `Reclaim` + `Park`）。
fn unload(region: &mut Region, parking: &mut Parking, pos: ChunkPos) {
    assert!(region.chunks.is_loaded(pos));
    region.chunks.finish_light_updates();
    let box_ = region
        .take_columns(&[pos].into_iter().collect())
        .expect("前提满足")
        .remove(&pos)
        .expect("区块盒子在");
    let _ = region.chunks.unload(pos).expect("光照已算完");
    if !box_.is_pristine() {
        parking.park(pos, box_);
    }
}

/// 从停放表还原整个上层盒子（相当于 Director 重新交付）。
fn restore(region: &mut Region, parking: &mut Parking, pos: ChunkPos) {
    let box_ = match parking.take(pos) {
        Some(box_) => box_,
        None => return,
    };
    region
        .chunks
        .load(pos, Box::new(ChunkColumn::from_template()));
    region.insert_column(pos, box_).expect("前提满足");
}

#[test]
fn a_loaded_world_starts_empty_and_delivers_chunks() {
    let mut server = Harness::new_loaded(2);
    assert!(server.region().chunks.is_loaded_mode());
    assert_eq!(server.region().chunks.loaded_count(), Some(0));
    assert_eq!(server.region().chunks.block(EDIT), None);

    let parking = Parking::default();
    load(server.region(), &parking, ORIGIN);
    assert_eq!(server.region().chunks.loaded_count(), Some(1));
    assert_eq!(server.region().chunks.block(EDIT), Some(blocks::AIR));
    assert_eq!(
        server.region().chunks.light_value(LightLayer::Sky, EDIT),
        15
    );
}

#[test]
fn walking_away_and_back_keeps_block_and_light_content() {
    let mut server = Harness::new_loaded(2);
    let mut parking = Parking::default();
    load(server.region(), &parking, ORIGIN);
    load(server.region(), &parking, FAR);

    // 玩家在出生点改了一格。
    assert!(server.region().chunks.set_block(EDIT, blocks::STONE));
    server.region().chunks.finish_light_updates();
    assert_eq!(server.region().chunks.block(EDIT), Some(blocks::STONE));

    // 走远：收回出生点区块。
    unload(server.region(), &mut parking, ORIGIN);
    assert_eq!(server.region().chunks.block(EDIT), None);
    assert_eq!(parking.len(), 1, "改过的盒子要停放");

    // 走回来：从停放表装回去。
    load(server.region(), &parking, ORIGIN);
    restore(server.region(), &mut parking, ORIGIN);
    assert_eq!(server.region().chunks.block(EDIT), Some(blocks::STONE));
    assert_eq!(server.region().chunks.loaded_count(), Some(2));
}

#[test]
fn a_pristine_column_is_dropped_not_parked() {
    let mut server = Harness::new_loaded(2);
    let mut parking = Parking::default();
    load(server.region(), &parking, ORIGIN);
    unload(server.region(), &mut parking, ORIGIN);
    assert!(parking.is_empty(), "没改过的盒子不用停放");
    load(server.region(), &parking, ORIGIN);
    assert_eq!(server.region().chunks.block(EDIT), Some(blocks::AIR));
}

#[test]
fn view_distance_change_and_leave_keep_the_loaded_set_bounded() {
    let mut server = Harness::new_loaded(2);
    let mut parking = Parking::default();
    let area: Vec<ChunkPos> = (-2..=2)
        .flat_map(|x| (-2..=2).map(move |z| ChunkPos::new(x, z)))
        .collect();
    for &pos in &area {
        load(server.region(), &parking, pos);
    }
    assert_eq!(server.region().chunks.loaded_count(), Some(area.len()));

    // 模拟视距变小：只保留中心一圈。
    let keep: BTreeSet<ChunkPos> = area
        .iter()
        .copied()
        .filter(|pos| pos.x.abs() <= 1 && pos.z.abs() <= 1)
        .collect();
    for &pos in &area {
        if !keep.contains(&pos) {
            unload(server.region(), &mut parking, pos);
        }
    }
    assert_eq!(server.region().chunks.loaded_count(), Some(keep.len()));

    // 离开/关服：全部收回，停放表里只有改过的盒子（这里一个都没改过）。
    let remaining: Vec<ChunkPos> = area
        .iter()
        .copied()
        .filter(|pos| server.region().chunks.is_loaded(*pos))
        .collect();
    for pos in remaining {
        unload(server.region(), &mut parking, pos);
    }
    assert_eq!(server.region().chunks.loaded_count(), Some(0));
    assert!(parking.is_empty(), "没改过的区块都不该占用停放表");
    assert_eq!(parking.take_all().len(), 0);
}

/// 过渡状态的旧断言「整个视野当刻已交付」不再成立：交付每刻有上限，
/// 站着不动、传送、改视距之后都只保证脚下 3×3 当刻到位；整个视野和
/// 客户端持有的集合要过若干刻才收敛。这两个不变量分别由
/// [`assert_footprints_loaded`] 和 `tracking_set` 的检查覆盖。
#[test]
fn the_loaded_set_eventually_covers_every_players_view() {
    let mut server = Harness::new_loaded(2);
    let client = server.join("Kitten");
    let mut held = BTreeSet::new();
    run_ticks(&mut server, &client, 12, 64, &mut held);
    assert_eq!(held, tracking_set(&server, &client), "进服后收齐视野");
    for pos in tracking_set(&server, &client) {
        assert!(
            server.world_region().chunks.is_loaded(pos),
            "收齐之后视野里的 {pos:?} 已交付"
        );
    }

    // 走动（长距离直接放置，模拟传送）：脚下 3×3 立刻到位，视野再陆续收齐。
    server.move_to_position(&client, Vec3::new(100.5, -60.0, 100.5));
    server.acknowledge_batch(&client, 64.0);
    server.tick();
    assert_footprints_loaded(&server);
    let frames = client.take_frames();
    for frame in &frames {
        track_client_chunks(&mut held, frame);
    }
    for _ in super::tests::frames_with_id(&frames, clientbound::CHUNK_BATCH_FINISHED) {
        server.acknowledge_batch(&client, 64.0);
    }
    run_ticks(&mut server, &client, 20, 64, &mut held);
    assert_eq!(held, tracking_set(&server, &client), "走动后收齐视野");

    // 改视距（走 Director 的票入口），也是若干刻后收齐。
    server.apply_ticket_for_test(mc_bamboo_world::director::TicketOp::ViewDistance(4));
    run_ticks(&mut server, &client, 20, 64, &mut held);
    assert_eq!(held, tracking_set(&server, &client), "改视距后收齐视野");
    assert_footprints_loaded(&server);
}

/// 管理协议改视距（官方 `PlayerList.setViewDistance` → 各维度 `ChunkMap.setServerViewDistance`）：
/// 主控收走票操作时每个岛的服务端视距都换成新值，玩家的视野按新距离重算，若干刻后收齐。
///
/// A management view distance change (vanilla `PlayerList.setViewDistance` → each level's
/// `ChunkMap.setServerViewDistance`): when the master collects the ticket operation every
/// island's server view distance becomes the new value and players' views are re-tracked with
/// it, arriving over several ticks.
#[test]
fn a_runtime_view_distance_change_reaches_every_island_and_view() {
    let mut server = Harness::new_loaded(2);
    let client = server.join_with("Kitten", super::harness::client_requesting(10));
    let mut held = BTreeSet::new();
    run_ticks(&mut server, &client, 12, 64, &mut held);
    let small = tracking_set(&server, &client);
    assert_eq!(held, small, "进服后收齐视野");

    server
        .world
        .master
        .global
        .ticket_requests
        .push(mc_bamboo_world::director::TicketOp::ViewDistance(4));
    run_ticks(&mut server, &client, 40, 64, &mut held);
    assert!(
        server
            .world
            .islands
            .iter()
            .all(|island| island.region.view_distance == 4)
    );
    assert_eq!(server.world.master.host_setup.view_distance, 4);
    let large = tracking_set(&server, &client);
    assert!(large.len() > small.len(), "视野变大了");
    assert_eq!(held, large, "改视距后收齐新视野");
    assert_footprints_loaded(&server);
}

/// 已加载模式的公共检查：每名玩家脚下 3×3 每一刻都必须已交付。
/// 这是设计稿第 10 节的下限（玩家不能站在没加载的地方），也是限速之后
/// 唯一还「当刻成立」的加载不变量；整个视野改成「若干刻后收齐」。
/// 分离驱动下交付晚一刻：盒子已经投进邮筒、岛下一刻开头收下的也算到位。
/// Under the detached drive delivery is one tick late, so a box already posted
/// for the island's next tick counts as in place.
fn assert_footprints_loaded(server: &Harness) {
    let region = server.world_region();
    for player in region.players.values() {
        let center = player.chunk_pos();
        for dx in -1..=1 {
            for dz in -1..=1 {
                let pos = ChunkPos::new(center.x + dx, center.z + dz);
                assert!(
                    server.footprint_ready(pos),
                    "玩家脚下 {pos:?} 还没交付（中心 {center:?}）"
                );
            }
        }
    }
}

/// 一名玩家此刻的跟踪范围 `T(vd)`，和 `chunk_tracking` 用的是同一个定义。
fn tracking_set(server: &Harness, client: &super::tests::Client) -> BTreeSet<ChunkPos> {
    let region = server.world_region();
    let player = server.player(client);
    let center = player.chunk_pos();
    let vd = player.view_distance(region.view_distance);
    let radius = vd + 1;
    (center.x - radius..=center.x + radius)
        .flat_map(|x| (center.z - radius..=center.z + radius).map(move |z| ChunkPos::new(x, z)))
        .filter(|&pos| {
            let dx = (i64::from(pos.x - center.x).abs() - 2).max(0);
            let dz = (i64::from(pos.z - center.z).abs() - 2).max(0);
            dx * dx + dz * dz < i64::from(vd) * i64::from(vd)
        })
        .collect()
}

/// 跑若干刻，每刻回确认、维护客户端持有的区块集合、检查不变量。
/// 返回每刻（交付数、收回数、信箱长度）以及最终的持有集合。
fn run_ticks(
    server: &mut Harness,
    client: &super::tests::Client,
    ticks: usize,
    budget: usize,
    held: &mut BTreeSet<ChunkPos>,
) -> Vec<(usize, usize, (usize, usize))> {
    let mut samples = Vec::new();
    for _ in 0..ticks {
        server.acknowledge_batch(client, 64.0);
        server.tick();
        assert_footprints_loaded(server);
        assert_every_loaded_chunk_has_an_owner(server);
        let (delivered, reclaimed, mail) = server.director_mail();
        assert!(
            delivered <= budget + 9 * server.world_region().players.len(),
            "这一刻交付 {delivered} 个，超过上限 + 3×3 豁免"
        );
        assert!(reclaimed <= budget, "这一刻收回 {reclaimed} 个，超过上限");
        samples.push((delivered, reclaimed, mail));
        let frames = client.take_frames();
        for frame in &frames {
            track_client_chunks(held, frame);
        }
        for _ in super::tests::frames_with_id(&frames, clientbound::CHUNK_BATCH_FINISHED) {
            server.acknowledge_batch(client, 64.0);
        }
    }
    samples
}

/// 按客户端收到的区块包/forget 包维护「客户端持有的区块集合」，和官方客户端一样。
fn track_client_chunks(held: &mut BTreeSet<ChunkPos>, frame: &super::tests::Frame) {
    if frame.id == clientbound::LEVEL_CHUNK_WITH_LIGHT {
        held.insert(super::tests::chunk_position(frame));
    } else if frame.id == clientbound::FORGET_LEVEL_CHUNK {
        let mut reader = mc_bamboo_protocol::codec::Reader::new(&frame.body);
        let z = reader.i32().unwrap();
        let x = reader.i32().unwrap();
        held.remove(&ChunkPos::new(x, z));
    }
}

/// 进服后若干刻内客户端收齐整个视野：交付限速之后视野不再是「当刻全到」，
/// 但玩家脚下 3×3 当刻就到，远处的按到玩家的距离依次交付、依次发出。
#[test]
fn the_view_arrives_over_several_ticks_nearest_first() {
    let mut server = Harness::new_loaded(2);
    // 视距 2 的视野只有几十个区块，把交付上限调小，
    // 让玩家进服的尖峰在这一刻也只交一部分、剩下的留到下一刻。
    server.set_mail_budget(crate::director_host::MailBudget {
        deliveries: 8,
        reclaims: 8,
    });
    server.set_demand_caps(4, 4);
    let client = server.join("Kitten");
    let mut held = BTreeSet::new();
    let mut order: Vec<ChunkPos> = Vec::new();
    let mut ticks_to_full = None;
    let mut last_distance = 0i64;
    for tick in 0..40 {
        server.acknowledge_batch(&client, 64.0);
        server.tick();
        let frames = client.take_frames();
        let sent: Vec<ChunkPos> = super::tests::received_chunks(&frames);
        let center = server.player(&client).chunk_pos();
        for pos in &sent {
            let distance = i64::from(pos.x - center.x)
                .abs()
                .max(i64::from(pos.z - center.z).abs());
            assert!(
                distance >= last_distance,
                "第 {tick} 刻先发了远的 {pos:?}（距离 {distance}），之前是 {last_distance}"
            );
            last_distance = distance;
            assert!(server.world_region().chunks.is_loaded(*pos), "交付了才发");
            held.insert(*pos);
        }
        for _ in super::tests::frames_with_id(&frames, clientbound::CHUNK_BATCH_FINISHED) {
            server.acknowledge_batch(&client, 64.0);
        }
        if !super::tests::frames_with_id(&frames, clientbound::FORGET_LEVEL_CHUNK).is_empty() {
            // 本次测试里视图不变，离开的包不该出现。
            unreachable!("视图没变");
        }
        order.extend(sent);
        assert_footprints_loaded(&server);
        if ticks_to_full.is_none() && held == tracking_set(&server, &client) {
            ticks_to_full = Some(tick);
        }
    }
    assert!(!order.is_empty(), "总得发出区块");
    assert_eq!(order[0], ChunkPos::new(0, 0), "第一个发出的是脚下区块");
    assert_eq!(
        held,
        tracking_set(&server, &client),
        "若干刻后客户端收齐整个视野"
    );
    let ticks = ticks_to_full.expect("若干刻内收齐");
    assert!(ticks > 0, "限速之后不该在进服那一刻就收齐");
    assert!(ticks < 10, "视距 2 的视野不该拖上十刻");
}

/// 进服那一刻交付的个数不超过「N + 玩家脚下 3×3 的豁免」，剩下的留到下一刻。
/// 用一个小 N 让「留到下一刻」在几刻内可见。
#[test]
fn deliveries_are_capped_and_the_rest_wait_in_the_mailbox() {
    let mut server = Harness::new_loaded(8);
    server.set_mail_budget(crate::director_host::MailBudget {
        deliveries: 7,
        reclaims: 7,
    });
    let client = server.join("Kitten");
    server.confirm_teleport(&client);
    server.load_player(&client);
    let mut held = BTreeSet::new();
    let samples = run_ticks(&mut server, &client, 6, 7, &mut held);
    let loaded = server
        .world_region()
        .chunks
        .loaded_count()
        .expect("已加载模式");
    assert!(loaded > 9 + 7, "几刻里陆续交付了更多区块：{loaded}");
    assert!(samples[0].2.0 > 0, "第一刻信箱里还欠着盒子，不能一刻全交完");
    assert!(
        samples.iter().all(|&(delivered, _, _)| delivered <= 7 + 9),
        "每刻都在上限 + 3×3 豁免之内：{samples:?}"
    );
    assert_footprints_loaded(&server);
    // 一直跑到收齐：上限小，但信箱不会卡住。
    for _ in 0..80 {
        run_ticks(&mut server, &client, 1, 7, &mut held);
        if server.director_mail().2 == (0, 0) {
            break;
        }
    }
    assert_eq!(server.director_mail().2, (0, 0), "信箱最终清空");
    assert_footprints_loaded(&server);
}

/// 传送到很远的地方：落地那一刻脚下 3×3 已加载，视野之后陆续收齐。
#[test]
fn teleport_lands_on_a_loaded_footprint_and_the_view_follows() {
    // 一个岛（显式 `islands = false`，分离驱动）：断言看的是家岛的信箱计数。多岛时远距离
    // 传送换岛、晚一刻落地，见下面的 `a_far_teleport_lands_on_its_own_island_a_tick_later`。
    // One island (`islands = false` explicitly, detached drive): the
    // assertions read the home island's mailbox counters. With several
    // islands a far teleport changes island and lands a tick later, see
    // `a_far_teleport_lands_on_its_own_island_a_tick_later` below.
    let mut server = Harness::new_loaded_with_drive(2, crate::island::IslandDrive::Detached);
    server.set_mail_budget(crate::director_host::MailBudget {
        deliveries: 8,
        reclaims: 8,
    });
    let client = server.join("Kitten");
    let mut held = BTreeSet::new();
    run_ticks(&mut server, &client, 12, 8, &mut held);
    assert_eq!(held, tracking_set(&server, &client), "传送前已收齐视野");

    // 长距离直接放置玩家：下一刻开头交付用的是这个新位置。
    let far = Vec3::new(4000.5, -60.0, -3000.5);
    server.move_to_position(&client, far);
    let center = server.player(&client).chunk_pos();
    assert_eq!(center, ChunkPos::new(250, -188));
    // 这一刻就让票变成交付动作，脚下 3×3 必须当刻到位。
    server.acknowledge_batch(&client, 64.0);
    server.tick();
    // 分离驱动下交付晚一刻：落地这一刻盒子投进邮筒，岛下一刻开头收下。
    // Detached: the boxes are posted on landing and taken at the next tick start.
    server.deliver_posted();
    assert_footprints_loaded(&server);
    let frames = client.take_frames();
    for frame in &frames {
        track_client_chunks(&mut held, frame);
    }
    for _ in super::tests::frames_with_id(&frames, clientbound::CHUNK_BATCH_FINISHED) {
        server.acknowledge_batch(&client, 64.0);
    }
    let (delivered, _, _) = server.director_mail();
    assert!(delivered >= 9, "落地这一刻脚下 3×3 全部交付：{delivered}");
    assert!(
        !held.is_superset(&tracking_set(&server, &client)),
        "视野不该在落地这一刻就全到"
    );

    run_ticks(&mut server, &client, 30, 8, &mut held);
    assert_eq!(held, tracking_set(&server, &client), "视野陆续收齐");
}

/// 玩家每刻跨一个区块，脚下 3×3 始终已加载；身后的区块最终被收回；
/// 信箱长度有界，不会随走过的距离无限增长。
#[test]
fn fast_movement_keeps_the_footprint_loaded_and_the_mailbox_bounded() {
    let mut server = Harness::new_loaded(2);
    server.set_reclaim_delay(1);
    server.set_mail_budget(crate::director_host::MailBudget {
        deliveries: 12,
        reclaims: 12,
    });
    let client = server.join("Kitten");
    let mut held = BTreeSet::new();
    run_ticks(&mut server, &client, 12, 12, &mut held);
    let spawn = server.player(&client).chunk_pos();
    // 每刻往东跨一整个区块（16 格），比正常走路快得多，靠直接放置模拟高速移动。
    for step in 1..=15 {
        let x = f64::from(spawn.x * 16 + step * 16) + 8.5;
        server.move_to_position(&client, Vec3::new(x, -60.0, 8.5));
        run_ticks(&mut server, &client, 1, 12, &mut held);
        let center = server.player(&client).chunk_pos();
        assert_eq!(center.x, spawn.x + step, "每刻确实跨了一个区块");
        assert_footprints_loaded(&server);
        let (_, _, mail) = server.director_mail();
        // 上界：票表每刻只报「这一次移动前后等级变了的位置」，视距 2 的
        // 玩家方形半径 2、传播 11 圈，最多 (2*13+1)^2 = 729 个位置受影响；
        // 每个位置在信箱里至多一条 Deliver / 一条 Reclaim。信箱长度因此
        // 由「单刻能变化的票数」决定，和玩家已经走过的总距离无关。
        const MAX_BACKLOG: usize = 2 * (2 * 13 + 1) * (2 * 13 + 1);
        assert!(mail.0 < MAX_BACKLOG, "交付信箱有界：{mail:?}");
        assert!(mail.1 < MAX_BACKLOG, "收回收信箱有界：{mail:?}");
    }

    // 身后的区块在移动途中就按「远的先收」陆续收回了（票的等级要传播
    // 出 11 圈才彻底没票，移动 15 刻足够）；静置阶段只确认信箱排空。
    let behind = ChunkPos::new(spawn.x - 2, spawn.z);
    // 身后的区块在移动途中就已经按「远的先收」陆续收回，后面只剩
    // 当前视野附近的这一批；停下来之后信箱排空，不会再有多余的收回。
    let mut reclaimed_total = 0;
    for _ in 0..20 {
        server.acknowledge_batch(&client, 64.0);
        server.tick();
        assert_footprints_loaded(&server);
        let (_, reclaimed, _) = server.director_mail();
        reclaimed_total += reclaimed;
        client.take_frames();
    }
    assert!(
        !server.world_region().chunks.is_loaded(behind),
        "身后的区块已经收回（静置阶段又收回 {reclaimed_total} 个）"
    );
    let (_, _, mail) = server.director_mail();
    assert_eq!(mail, (0, 0), "停下来之后信箱清空");
}

/// 很多名玩家同时高速移动时，收回的积压不能把已加载的区块数顶得没有上界：
/// 固定的每刻收回上限会被持续产生的新收回请求压垮，自适应上限按积压放宽。
/// 放宽之后它仍然是整刻的上限：一刻里不管信箱被处理几次，都不能把积压一次收光。
#[test]
fn many_fast_players_keep_the_loaded_count_and_reclaim_backlog_bounded() {
    const PLAYERS: usize = 8;
    const STEPS: usize = 60;
    const RECLAIM_BUDGET: usize = 8;
    // 8 名玩家、视距 2：票表在半径 13 的方形里传播，单刻变化的常数上界乘人数。
    let bound = PLAYERS * (2 * 13 + 1) * (2 * 13 + 1);
    let mut server = Harness::new_loaded(2);
    server.set_reclaim_delay(1);
    server.set_mail_budget(crate::director_host::MailBudget {
        deliveries: 256,
        reclaims: RECLAIM_BUDGET,
    });
    let mut clients = Vec::new();
    for index in 0..PLAYERS {
        let client = server.join_with(
            &format!("Runner{index}"),
            super::tests::client_requesting(2),
        );
        server.confirm_teleport(&client);
        server.load_player(&client);
        clients.push(client);
    }
    let mut peak_backlog = 0;
    for step in 1..=STEPS {
        for (index, client) in clients.iter().enumerate() {
            // 每人一个不同的方向，每刻跨一整个区块，比 33 格/秒飞行还快。
            let (dx, dz) = match index % 4 {
                0 => (1, 0),
                1 => (-1, 0),
                2 => (0, 1),
                _ => (0, -1),
            };
            let circle = i32::try_from(step).expect("步数很小") * if index < 4 { 1 } else { -1 };
            let x = f64::from(circle * dx * 16 + (index as i32 % 4) * 64) + 8.5;
            let z = f64::from(circle * dz * 16 + (index as i32 % 4) * 64) + 8.5;
            server.move_to_position(client, Vec3::new(x, -60.0, z));
            server.acknowledge_batch(client, 64.0);
        }
        server.tick();
        assert_footprints_loaded(&server);
        assert_every_loaded_chunk_has_an_owner(&server);
        let (_, _, mail) = server.director_mail();
        assert!(mail.0 < bound, "第 {step} 刻交付信箱有界：{mail:?}");
        assert!(mail.1 < bound, "第 {step} 刻收回收信箱有界：{mail:?}");
        // 这一刻要收回的总数是「收了的 + 还欠着的」，上限按它算。
        let spent = server.region_reclaims_this_tick();
        let cap = RECLAIM_BUDGET.max((spent + mail.1).div_ceil(crate::island::RECLAIM_DRAIN_TICKS));
        assert!(
            spent <= cap,
            "第 {step} 刻从 region 收回 {spent} 个，超过这一刻的上限 {cap}（还欠 {}）",
            mail.1
        );
        peak_backlog = peak_backlog.max(mail.1);
        let loaded = server
            .world_region()
            .chunks
            .loaded_count()
            .expect("已加载模式");
        assert!(
            loaded < bound,
            "第 {step} 刻已加载 {loaded} 个区块，超过单刻票变化的上界 {bound}"
        );
        for client in &clients {
            client.take_frames();
            server.acknowledge_batch(client, 64.0);
        }
    }
    assert!(
        peak_backlog > RECLAIM_BUDGET,
        "这个场景每刻新排进来的收回请求比配置的上限多，信箱里应该有过积压：{peak_backlog}"
    );
    // 停下来之后积压要能排空：先按比例收，剩得少了按配置的上限收。
    let mut drained_after = None;
    for tick in 1..=DRAIN_TICKS {
        for client in &clients {
            server.acknowledge_batch(client, 64.0);
        }
        server.tick();
        for client in &clients {
            client.take_frames();
        }
        if server.director_mail().2.1 == 0 {
            drained_after = Some(tick);
            break;
        }
    }
    let (_, _, mail) = server.director_mail();
    assert!(
        drained_after.is_some(),
        "静置 {DRAIN_TICKS} 刻之后收回收信箱还没排空：{mail:?}"
    );
}

/// 停下来之后最多等这么多刻让积压排空。
const DRAIN_TICKS: usize = 400;

/// 确定性随机走动：多名玩家随机走动、传送、进出、改视距，每刻断言脚下 3×3
/// 和每刻的上限，最后停下来若干刻，每名玩家都收齐了自己的视野。
#[test]
fn random_players_keep_the_footprint_loaded_and_converge() {
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
        }
        fn below(&mut self, limit: u64) -> u64 {
            (self.next() >> 11) % limit
        }
    }
    let mut rng = Rng(0x51ce_9a37_1234_5678);
    let mut server = Harness::new_loaded(4);
    server.set_reclaim_delay(2);
    server.set_mail_budget(crate::director_host::MailBudget {
        deliveries: 16,
        reclaims: 16,
    });
    let mut clients: Vec<(super::tests::Client, BTreeSet<ChunkPos>)> = Vec::new();
    let mut previous_mail = (0usize, 0usize);
    for step in 0..90 {
        // 进出。
        if clients.len() < 3 && rng.below(8) == 0 {
            let name = format!("Player{step}");
            let client = server.join_with(&name, super::tests::client_requesting(2));
            server.confirm_teleport(&client);
            server.load_player(&client);
            clients.push((client, BTreeSet::new()));
        }
        if clients.len() > 1 && rng.below(40) == 0 {
            let (client, _) = clients.pop().expect("至少还有一个");
            server.leave(&client);
        }
        // 走动/传送/改视距。
        for (client, _) in &clients {
            match rng.below(6) {
                0 => {
                    let (x, z) = (rng.below(41) as i32 - 20, rng.below(41) as i32 - 20);
                    server.move_to_position(
                        client,
                        Vec3::new(f64::from(x * 16) + 8.5, -60.0, f64::from(z * 16) + 8.5),
                    );
                }
                1 => {
                    let vd = [2i8, 3, 4][rng.below(3) as usize];
                    server.request(
                        client,
                        mc_bamboo_protocol::packet::play::PlayRequest::ClientInformation(
                            super::tests::client_requesting(vd),
                        ),
                    );
                }
                _ => {}
            }
            server.acknowledge_batch(client, 64.0);
        }
        server.tick();
        assert_footprints_loaded(&server);
        assert_every_loaded_chunk_has_an_owner(&server);
        let (delivered, reclaimed, mail) = server.director_mail();
        assert!(
            delivered <= 16 + 9 * server.world_region().players.len(),
            "第 {step} 刻交付 {delivered} 个超上限"
        );
        // 16 是从 region 取回的上限；信箱里排队、还没进过 region 的盒子
        // 直接还给 Director，不碰 region 也不占这个额度。命中数不超过
        // 本刻或上一刻交付信箱的长度之和（这一刻腾空的也可能来自上一刻）。
        assert!(
            reclaimed <= 16 + mail.0 + previous_mail.0,
            "第 {step} 刻收回 {reclaimed} 个超上限 + 信箱命中：{mail:?} / {previous_mail:?}"
        );
        previous_mail = mail;
        // 最多 3 名玩家、视距 4，单刻票变化的常数上界乘玩家数；和走过的
        // 总距离无关（见 fast_movement 测试里的推导）。
        let players = server.world_region().players.len().max(1);
        const MAX_BACKLOG_PER_PLAYER: usize = (2 * 17 + 1) * (2 * 17 + 1);
        let bound = players * MAX_BACKLOG_PER_PLAYER;
        assert!(
            mail.0 < bound && mail.1 < bound,
            "信箱有界：{mail:?}，上界 {bound}"
        );
        for (client, held) in &mut clients {
            let frames = client.take_frames();
            for frame in &frames {
                track_client_chunks(held, frame);
            }
            for _ in super::tests::frames_with_id(&frames, clientbound::CHUNK_BATCH_FINISHED) {
                server.acknowledge_batch(client, 64.0);
            }
        }
    }
    // 停下来，把配额和信箱都跑空；之后每名玩家都应收齐自己的视野。
    for _ in 0..120 {
        for (client, _) in &clients {
            server.acknowledge_batch(client, 64.0);
        }
        server.tick();
        assert_footprints_loaded(&server);
        assert_every_loaded_chunk_has_an_owner(&server);
        for (client, held) in &mut clients {
            let frames = client.take_frames();
            for frame in &frames {
                track_client_chunks(held, frame);
            }
            for _ in super::tests::frames_with_id(&frames, clientbound::CHUNK_BATCH_FINISHED) {
                server.acknowledge_batch(client, 64.0);
            }
        }
    }
    for (client, held) in &clients {
        assert_eq!(
            *held,
            tracking_set(&server, client),
            "{} 收齐了自己的视野",
            server.player(client).name
        );
    }
    assert!(!clients.is_empty(), "停下来时还有人在");
}

/// 测量用（不是正确性测试）：进服那一刻的总耗时、交付阶段的耗时、交付个数，
/// 以及玩家从进服到收齐整个视野用了多少刻。`--ignored` 是避免它拖慢常规测试。
///
/// 同一轮里把四个预算按正序、逆序交替各跑一次、取中位数：这台机器
/// 不同时间段的 tick 耗时能差出几倍，交错跑才不会把负载漂移算进差异。
/// 每次清零剖析器样本，让 `delivery` 阶段只包含进服这一刻。
#[test]
#[ignore = "手动测量：--ignored --nocapture"]
fn measure_join_tick_and_view_latency() {
    const BUDGETS: [usize; 4] = [0, 16, 64, 256];
    /// 一次测量：(总耗时 us, 交付阶段 us, 发区块阶段 us, 交付个数, 收齐刻数)。
    type Sample = (u64, f64, f64, usize, usize);
    let mut results: Vec<Vec<Sample>> = BUDGETS.iter().map(|_| Vec::new()).collect();
    // 前两轮预热，后五轮取中位数；每轮按正序/逆序交替，抵消一次性开销的方向。
    for round in 0..7 {
        let order: Vec<usize> = if round % 2 == 0 {
            (0..BUDGETS.len()).collect()
        } else {
            (0..BUDGETS.len()).rev().collect()
        };
        for index in order {
            let budget = BUDGETS[index];
            let mut server = Harness::new_loaded(8);
            server.set_mail_budget(crate::director_host::MailBudget {
                deliveries: budget,
                reclaims: budget,
            });
            // 视距 8（压测工具也请求 8）：整个视野是 T(8) = 329 个区块。
            let client = server.join_with("Kitten", super::tests::client_requesting(8));
            client.take_frames();
            server.clear_profile_samples();
            server.tick();
            let samples = server.profile_samples();
            let (_, total_ns, _, _, _) = samples["tick_total"];
            let (_, phase_ns, _, _, _) = samples["delivery"];
            let (_, send_ns, _, _, _) = samples["chunk_sending"];
            let (delivered_count, _, _) = server.director_mail();
            let mut held = BTreeSet::new();
            let frames = client.take_frames();
            for frame in &frames {
                track_client_chunks(&mut held, frame);
            }
            for _ in super::tests::frames_with_id(&frames, clientbound::CHUNK_BATCH_FINISHED) {
                server.acknowledge_batch(&client, 64.0);
            }
            let mut ticks = 1;
            while held != tracking_set(&server, &client) && ticks < 200 {
                server.acknowledge_batch(&client, 64.0);
                server.tick();
                let later = client.take_frames();
                for frame in &later {
                    track_client_chunks(&mut held, frame);
                }
                for _ in super::tests::frames_with_id(&later, clientbound::CHUNK_BATCH_FINISHED) {
                    server.acknowledge_batch(&client, 64.0);
                }
                ticks += 1;
            }
            if round >= 2 {
                results[index].push((
                    (total_ns / 1000) as u64,
                    phase_ns as f64 / 1000.0,
                    send_ns as f64 / 1000.0,
                    delivered_count,
                    ticks,
                ));
            }
        }
    }
    for (&budget, samples) in BUDGETS.iter().zip(&mut results) {
        samples.sort_by_key(|sample| sample.0);
        let (join_us, _, _, delivered, _) = samples[2];
        let mut delivery: Vec<f64> = samples.iter().map(|&(_, d, _, _, _)| d).collect();
        delivery.sort_by(|a, b| a.total_cmp(b));
        let mut sending: Vec<f64> = samples.iter().map(|&(_, _, s, _, _)| s).collect();
        sending.sort_by(|a, b| a.total_cmp(b));
        let mut ticks: Vec<usize> = samples.iter().map(|&(_, _, _, _, t)| t).collect();
        ticks.sort_unstable();
        println!(
            "MEASURE budget={budget} join_tick_us={join_us} delivery_us={:.1} chunk_sending_us={:.1} delivered={delivered} ticks_to_full_view={}",
            delivery[2], sending[2], ticks[2]
        );
    }
}

/// 量「信箱里有东西时 `finish_light_updates()` 强行算完」的独占耗时：
/// 在已交付的世界里改不同数量的方块，再直接调这个函数。
#[test]
#[ignore = "手动测量：--ignored --nocapture"]
fn measure_light_finish_cost() {
    use std::time::Instant;
    for pending_blocks in [0usize, 1, 32, 256] {
        let mut costs = Vec::new();
        for _ in 0..7 {
            let mut server = Harness::new_loaded(8);
            let client = server.join("Kitten");
            for _ in 0..12 {
                server.acknowledge_batch(&client, 64.0);
                server.tick();
                client.take_frames();
            }
            let center = server.player(&client).chunk_pos();
            for i in 0..pending_blocks {
                let x = center.x * 16 + (i % 16) as i32;
                let z = center.z * 16 + (i / 16) as i32;
                server.set_block(
                    BlockPos::new(x, -60, z),
                    if i % 2 == 0 {
                        blocks::STONE
                    } else {
                        blocks::AIR
                    },
                );
            }
            let start = Instant::now();
            server.region().chunks.finish_light_updates();
            costs.push(start.elapsed().as_micros());
        }
        costs.sort_unstable();
        println!(
            "MEASURE light_finish_us={} pending_blocks={pending_blocks}",
            costs[3]
        );
    }
}

/// 玩家进服后马上离开、且每刻只交付 1 个：留在信箱里的盒子必须在
/// 收回请求到来时原样还给 Director，不能晚几刻被插进 region 变成孤儿。
/// 中途每刻都检查「region 里已加载的区块，Director 都有记录且归它管」。
#[test]
fn a_reclaim_takes_a_queued_box_out_of_the_mailbox() {
    let mut server = Harness::new_loaded(2);
    server.set_mail_budget(crate::director_host::MailBudget {
        deliveries: 1,
        reclaims: 1,
    });
    server.set_reclaim_delay(0);
    let client = server.join("Kitten");
    server.tick();
    client.take_frames();
    assert!(
        server.director_mail().2.0 > 0,
        "上限 1 时确实有盒子在信箱里排队"
    );

    server.leave(&client);
    for _ in 0..40 {
        server.tick();
        client.take_frames();
        assert_every_loaded_chunk_has_an_owner(&server);
    }
    assert_eq!(
        server.world_region().chunks.loaded_count(),
        Some(0),
        "region 里没有留下没人管的孤儿"
    );
    assert_eq!(
        server.director_loaded_count(),
        0,
        "Director 的已加载计数回 0"
    );
    assert_eq!(server.director_mail().2, (0, 0), "信箱清空");
    assert_eq!(server.parked_count(), 0, "原样盒子不停放");
}

/// region 里每个已加载的区块，Director 那边都要有一条归它管的记录。
/// 归属可以是「已交付」「交付中」或「收回中」：收回请求先到、盒子还在
/// 信箱里时，Director 已经是 Reclaiming，而 region 里这片还要按上限
/// 逐刻收回，两种状态在这一刻同时存在是正常的。
fn assert_every_loaded_chunk_has_an_owner(server: &Harness) {
    let records = server.director_records();
    for pos in server.loaded_positions() {
        let (owner, _) = records
            .get(&pos)
            .unwrap_or_else(|| panic!("region 里的 {pos:?} 在 Director 那边没有记录"));
        assert!(
            owner.starts_with("Region(") || owner == "Delivering" || owner == "Reclaiming",
            "region 里的 {pos:?} 归属是 {owner}，没人管"
        );
    }
}

/// 改过的盒子在信箱里排队时被收回：它必须原样回到停放表，
/// 再回来时玩家改的方块还在，不能被新生成的模板盒子盖掉。
#[test]
fn a_reclaim_of_a_queued_edited_box_parks_it_and_keeps_its_content() {
    let mut server = Harness::new_loaded(2);
    server.set_mail_budget(crate::director_host::MailBudget {
        deliveries: 1,
        reclaims: 1,
    });
    server.set_reclaim_delay(0);
    let client = server.join("Kitten");
    let mut held = BTreeSet::new();
    run_ticks(&mut server, &client, 80, 1, &mut held);
    assert!(server.world_region().chunks.is_loaded(ORIGIN));
    server.set_block(EDIT, blocks::STONE);
    assert_eq!(
        server.world_region().chunks.block(EDIT),
        Some(blocks::STONE)
    );

    // 走远：出生点的票撤了，盒子被收回、非原样所以进停放表。
    server.move_to_position(&client, Vec3::new(400.5, -60.0, 8.5));
    let mut away = 0;
    while server.parked_count() == 0 && away < 200 {
        server.acknowledge_batch(&client, 64.0);
        server.tick();
        client.take_frames();
        away += 1;
    }
    assert!(server.parked_count() > 0, "改过的盒子被停放了");
    assert!(!server.world_region().chunks.is_loaded(ORIGIN));
    assert_eq!(server.world_region().chunks.block(EDIT), None);

    // 回到离出生点 2 个区块的位置：出生点在视野里（票回来 → 从停放表
    // 重新交付），但不在脚下 3×3 里，所以上限 1 时它还留在信箱里。
    server.move_to_position(&client, Vec3::new(SPAWN_X + 32.0, -60.0, SPAWN_Z));
    server.acknowledge_batch(&client, 64.0);
    server.tick();
    client.take_frames();
    assert!(server.director_mail().2.0 > 0, "还有盒子在交付信箱里排队");

    // 这时离开：收回请求要瞄准信箱里那个非原样的盒子，把它还回去。
    server.leave(&client);
    for _ in 0..200 {
        server.tick();
        client.take_frames();
        assert_every_loaded_chunk_has_an_owner(&server);
    }
    assert_eq!(server.world_region().chunks.loaded_count(), Some(0));
    assert_eq!(server.director_loaded_count(), 0);
    assert_eq!(server.director_mail().2, (0, 0), "信箱清空");
    assert!(server.parked_count() > 0, "改过的盒子最后在停放表里");

    // 再回来：内容还在，不是新生成的模板。
    let back = server.join("Mochi");
    let mut held_back = BTreeSet::new();
    run_ticks(&mut server, &back, 60, 1, &mut held_back);
    assert!(server.world_region().chunks.is_loaded(ORIGIN));
    assert_eq!(
        server.world_region().chunks.block(EDIT),
        Some(blocks::STONE),
        "玩家改的方块跟着盒子回来"
    );
}

// ---- 按等级决定谁 tick ----

/// 随机种子驱动的 xorshift64*，不用外部随机依赖。
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    fn below(&mut self, limit: u64) -> u64 {
        (self.next() >> 11) % limit
    }
}

/// 从票表和已加载集合从头按定义算两个集合；测试拿它和 region 的增量集合比。
fn expected_sets(server: &Harness) -> (BTreeSet<ChunkPos>, BTreeSet<ChunkPos>, BTreeSet<ChunkPos>) {
    expected_sets_on(server, server.world_region())
}

/// 同 [`expected_sets`]，按 `region`（一个岛）已加载的区块算。候选位置取全部岛上的玩家
/// 周围：多岛时不同岛的已加载区块不相邻，一圈都已加载的区块只能在一个岛上。
///
/// Like [`expected_sets`], against the chunks `region` (one island) has
/// loaded. Candidates surround the players of every island: islands never
/// touch, so a chunk with its whole ring loaded lies on one island.
fn expected_sets_on(
    server: &Harness,
    region: &Region,
) -> (BTreeSet<ChunkPos>, BTreeSet<ChunkPos>, BTreeSet<ChunkPos>) {
    let tickets = server.tickets();
    let mut blocks = BTreeSet::new();
    let mut entities = BTreeSet::new();
    let mut random = BTreeSet::new();
    let centers: Vec<ChunkPos> = server
        .world
        .islands
        .iter()
        .flat_map(|island| {
            island
                .region
                .players
                .values()
                .map(|player| player.chunk_pos())
        })
        .collect();
    // 视野级别的范围足够覆盖所有可能进集合的位置；票表之外的等级都是「没票」。
    for center in centers {
        for dx in -40..=40 {
            for dz in -40..=40 {
                let pos = ChunkPos::new(center.x.saturating_add(dx), center.z.saturating_add(dz));
                if tickets.loading_level(pos) > 32 || tickets.simulation_level(pos) > 32 {
                    continue;
                }
                let ring = |radius: i32| {
                    (-radius..=radius).all(|ox| {
                        (-radius..=radius).all(|oz| {
                            region.chunks.is_loaded(ChunkPos::new(
                                pos.x.saturating_add(ox),
                                pos.z.saturating_add(oz),
                            ))
                        })
                    })
                };
                if !ring(1) {
                    continue;
                }
                blocks.insert(pos);
                if tickets.simulation_level(pos) <= 31 {
                    random.insert(pos);
                }
                if tickets.loading_level(pos) <= 31
                    && tickets.simulation_level(pos) <= 31
                    && ring(2)
                {
                    entities.insert(pos);
                }
            }
        }
    }
    (blocks, entities, random)
}

/// 每刻断言：集合里的区块周围一圈/两圈都已交付，且两个集合和从头算的一致。
fn assert_tick_sets(server: &Harness) {
    // 多岛时每个岛各有自己的档位集合，按岛查（只有一个岛时就是家岛）。
    // With several islands each has its own tier sets; check island by island.
    for island in server.world.islands.iter() {
        assert_tick_sets_on(server, &island.region);
    }
}

fn assert_tick_sets_on(server: &Harness, region: &Region) {
    let levels = &region.tick_levels;
    levels.assert_invariants();
    let neighborhood = |pos: ChunkPos, radius: i32| {
        (-radius..=radius).flat_map(move |dx| {
            (-radius..=radius)
                .map(move |dz| ChunkPos::new(pos.x.saturating_add(dx), pos.z.saturating_add(dz)))
        })
    };
    for pos in levels.block_chunks() {
        for neighbor in neighborhood(pos, 1) {
            assert!(
                region.chunks.is_loaded(neighbor),
                "能跑方块逻辑的 {pos:?} 少了邻居 {neighbor:?}"
            );
        }
    }
    for pos in levels.entity_chunks() {
        for neighbor in neighborhood(pos, 2) {
            assert!(
                region.chunks.is_loaded(neighbor),
                "能跑实体的 {pos:?} 少了邻居 {neighbor:?}"
            );
        }
    }
    // 分离驱动下岛的档位落后于票表、直到它收下邮筒里的换档：只在邮筒空的时候和定义比。
    // 齐步下每刻结束时邮筒总是空的。
    // Under the detached drive the island's tiers lag the ticket table until it
    // takes the posted level changes, so compare with the definition only when
    // the postbox is empty (always the case in lockstep).
    if server.world.master.host.posted_len() > 0 {
        return;
    }
    let (blocks, entities, random) = expected_sets_on(server, region);
    assert_eq!(levels.block_chunks(), blocks, "方块集合与定义不一致");
    assert_eq!(levels.entity_chunks(), entities, "实体集合与定义不一致");
    assert_eq!(
        levels.random_chunks(),
        &random,
        "逐区块 tick 集合与定义不一致"
    );
}

/// 玩家随机走动、传送、改视距/模拟距离、进出，每刻检查两个集合的不变量。
#[test]
fn tick_sets_follow_ticket_levels_through_random_player_actions() {
    let mut server = Harness::new_loaded(4);
    let mut rng = Rng(0x5eed_1234_5678_9abc);
    let mut clients = Vec::new();
    for step in 0..120 {
        match rng.below(10) {
            0 if clients.len() < 3 => clients.push(server.join_and_settle("Wanderer")),
            1 if !clients.is_empty() => {
                let index = rng.below(clients.len() as u64) as usize;
                let client = clients.swap_remove(index);
                server.leave(&client);
            }
            // 短距离走动：一格一格挪。
            2..=4 if !clients.is_empty() => {
                let index = rng.below(clients.len() as u64) as usize;
                let here = server.player(&clients[index]).position();
                let dx = (rng.below(33) as f64) - 16.0;
                let dz = (rng.below(33) as f64) - 16.0;
                server.move_to_position(
                    &clients[index],
                    mc_bamboo_core::Vec3::new(here.x + dx, here.y, here.z + dz),
                );
            }
            // 传送到远处。
            5 if !clients.is_empty() => {
                let index = rng.below(clients.len() as u64) as usize;
                let x = (rng.below(16) as f64) * 160.0 - 1200.0;
                let z = (rng.below(16) as f64) * 160.0 - 1200.0;
                server.move_to_position(&clients[index], mc_bamboo_core::Vec3::new(x, -60.0, z));
            }
            6 => server.apply_ticket_for_test(mc_bamboo_world::director::TicketOp::ViewDistance(
                2 + rng.below(5) as i32,
            )),
            7 => server.apply_ticket_for_test(
                mc_bamboo_world::director::TicketOp::SimulationDistance(rng.below(9) as i32),
            ),
            _ => {}
        }
        server.tick();
        assert_tick_sets(&server);
        // 让收区块的确认也有机会跑，别让出站缓冲一直堆着。
        if step % 4 == 0 {
            for client in &clients {
                server.acknowledge_batch(client, 64.0);
            }
        }
    }
}

/// 只是加载着的最外圈里排一条计划刻：到期不跑；玩家走近、区块进入方块 tick
/// 范围的那一刻按原排序键补跑。用会亮灭的红石灯看效果。
#[test]
fn a_scheduled_tick_waits_in_a_loaded_only_chunk_until_it_can_tick() {
    use mc_bamboo_blocks::{BlockState, TickPriority, state::LIT};

    let mut server = Harness::new_loaded(2);
    let client = server.join_and_settle("Kitten");
    // 视距 2：(4, 0) 只是加载着（等级 33），玩家走到 (2, 0) 后它进方块 tick 范围。
    let pos = BlockPos::new(4 * 16 + 8, -60, 8);
    let chunk = pos.chunk();
    assert!(
        server.world_region().chunks.is_loaded(chunk),
        "边界区块已交付"
    );
    assert!(!server.world_region().tick_levels.chunk_ticks_blocks(chunk));

    let lit = BlockState(blocks::REDSTONE_LAMP).with(LIT, true);
    assert!(server.region().chunks.set_block(pos, lit.0));
    server.region().chunks.finish_light_updates();
    server
        .region()
        .block_ticks
        .schedule(pos, lit.block_id(), 1, TickPriority::Normal);

    for _ in 0..6 {
        server.tick();
        assert_eq!(
            server.world_region().chunks.block(pos),
            Some(lit.0),
            "冻结期间不执行"
        );
    }

    // 走近：这个区块进入方块 tick 范围，搁置的刻在那一刻补跑，灯灭。
    server.move_to_position(
        &client,
        mc_bamboo_core::Vec3::new(2.0 * 16.0 + 8.5, -60.0, 8.5),
    );
    let mut ran_at = None;
    for step in 0..6 {
        server.tick();
        if server.world_region().chunks.block(pos) != Some(lit.0) {
            ran_at = Some(step);
            break;
        }
    }
    let ran_at = ran_at.expect("恢复之后到期的计划刻要执行");
    assert!(server.world_region().tick_levels.chunk_ticks_blocks(chunk));
    assert_eq!(
        server.world_region().chunks.block(pos),
        Some(BlockState(blocks::REDSTONE_LAMP).with(LIT, false).0),
        "计划刻补跑把灯灭了（第 {ran_at} 刻）"
    );
}

/// 边界上的水：在方块 tick 范围最外一格放水源。水会往旁边一圈（只是加载着、
/// 流体刻被搁置）写一格流水的方块状态，但不会从那里继续往外流，也不会把刻丢掉。
#[test]
fn boundary_water_does_not_keep_flowing_through_a_frozen_ring() {
    use mc_bamboo_blocks::TickPriority;
    use mc_bamboo_data::registries::fluid;

    let mut server = Harness::new_loaded(2);
    let _client = server.join_and_settle("Kitten");
    let region = server.region();
    // (3, 0) 能跑方块逻辑，(4, 0) 只是加载着：水从 3 号区块的东边缘流过去。
    let source = BlockPos::new(3 * 16 + 15, -60, 8);
    let first = source.east();
    let second = first.east();
    assert!(region.tick_levels.chunk_ticks_blocks(source.chunk()));
    assert!(!region.tick_levels.chunk_ticks_blocks(first.chunk()));
    assert!(region.chunks.set_block(source, blocks::WATER));
    region.chunks.finish_light_updates();
    region
        .block_ticks
        .schedule_fluid(source, fluid::WATER, 1, TickPriority::Normal);

    for _ in 0..12 {
        server.tick();
    }
    let region = server.world_region();
    assert_eq!(region.chunks.block(source), Some(blocks::WATER), "源头还在");
    assert_ne!(
        region.chunks.block(first),
        Some(blocks::AIR),
        "水进了旁边一圈"
    );
    assert_eq!(
        region.chunks.block(second),
        Some(blocks::AIR),
        "没继续往没加载的区块流"
    );
    let deferred = region
        .block_ticks
        .pending_fluids()
        .any(|tick| tick.pos.chunk() == first.chunk());
    assert!(deferred, "被冻结那圈里的流体刻还排队等着，没有丢");
}

/// 掉落物所在区块退出实体 tick 范围后不再移动、年龄不增长；回来后继续。
#[test]
fn an_item_freezes_outside_the_entity_ticking_range_and_resumes() {
    use mc_bamboo_blocks::entity::Entity;
    use mc_bamboo_core::Vec3;
    use mc_bamboo_protocol::item::ItemStack;

    let mut server = Harness::new_loaded(2);
    let client = server.join_and_settle("Kitten");
    // (3, 0) 能跑实体，(4, 0) 不能。物品放在 (4, 0) 里，往天上抛一点好观察。
    let start = Vec3::new(4.0 * 16.0 + 8.5, -50.0, 8.5);
    let chunk = ChunkPos::containing(start.x, start.z);
    let uid = server.spawn_entity(Entity::ground_item_with_delta(
        start,
        ItemStack::new(1, 1),
        Vec3::new(0.0, -0.04, 0.0),
    ));
    let state = |server: &Harness| {
        let region = server.world_region();
        let entity = region.entities.get(uid).expect("物品还在");
        let age = entity.ground().map(|item| item.age).unwrap_or(-1);
        (entity.position, age, entity.tick_count)
    };
    for _ in 0..8 {
        server.tick();
    }
    let frozen = state(&server);
    assert_eq!(frozen.0, start, "不能 tick 实体时不移动");
    assert_eq!(frozen.1, 0, "年龄不增长");
    assert_eq!(frozen.2, 0, "tickCount 也不增长");
    assert!(
        !server
            .world_region()
            .tick_levels
            .chunk_ticks_entities(chunk)
    );

    // 玩家走近，这个区块进入实体 tick 范围：物品开始下落、年龄增长。
    server.move_to_position(&client, Vec3::new(2.0 * 16.0 + 8.5, -60.0, 8.5));
    for _ in 0..4 {
        server.tick();
    }
    let resumed = state(&server);
    assert!(
        server
            .world_region()
            .tick_levels
            .chunk_ticks_entities(chunk)
    );
    assert_ne!(resumed.0, frozen.0, "恢复之后继续移动");
    assert!(resumed.1 > frozen.1, "恢复之后年龄继续增长");
    assert!(resumed.2 > frozen.2);
}

/// 视距 8、模拟距离 2：(8, 0) 区块在官方 `EntityTickList` 里（加载等级 ≤ 31）却不在
/// 实体 tick 范围里。官方 `ServerLevel.tick` 在范围判断之前对名单里的实体跑
/// `checkDespawn`，离玩家 128 格外的僵尸当刻消失；同一区块的牛和 80 格外的僵尸留着，
/// 位置和年龄都不动。改坏确认：精确驱动不补这次检查时，远处的僵尸还在，这条失败。
///
/// View distance 8, simulation distance 2: chunk (8, 0) is in vanilla's
/// `EntityTickList` (loading level ≤ 31) but outside the entity-ticking range.
/// `ServerLevel.tick` runs `checkDespawn` on listed entities before the range
/// check, so a zombie beyond 128 blocks goes at once; a cow in the same chunk
/// and a zombie 80 blocks away stay, without moving or ageing.
#[test]
fn far_monsters_despawn_beyond_the_simulation_distance_inside_the_view() {
    use mc_bamboo_blocks::entity::Entity;

    let mut server = Harness::new_loaded(8);
    let client = server.join_with("Kitten", crate::world::tests::client_requesting(8));
    server.confirm_teleport(&client);
    server.load_player(&client);
    server.apply_ticket_for_test(mc_bamboo_world::director::TicketOp::SimulationDistance(2));
    server.receive_all_chunks(&client);

    let far = ChunkPos::new(8, 0);
    let near = ChunkPos::new(5, 0);
    {
        let levels = &server.world_region().tick_levels;
        for chunk in [far, near] {
            assert!(
                levels.has_entity_ticking_status(chunk),
                "{chunk:?} 在名单里"
            );
            assert!(
                !levels.chunk_ticks_entities(chunk),
                "{chunk:?} 不 tick 实体"
            );
        }
    }
    // 玩家站在 (8.5, -60, 8.5)：(142.5, …) 离他 134 格，(88.5, …) 离他 80 格。
    let y = super::tests::SPAWN_Y;
    let far_zombie = server.spawn_entity(Entity::zombie(Vec3::new(142.5, y, 8.5)));
    let far_cow = server.spawn_entity(Entity::cow(Vec3::new(141.5, y, 10.5)));
    let near_zombie = server.spawn_entity(Entity::zombie(Vec3::new(88.5, y, 8.5)));
    for _ in 0..3 {
        server.tick();
    }
    let entities = &server.world_region().entities;
    assert!(entities.get(far_zombie).is_none(), "128 格外的僵尸被移除");
    for (uid, at) in [
        (far_cow, Vec3::new(141.5, y, 10.5)),
        (near_zombie, Vec3::new(88.5, y, 8.5)),
    ] {
        let entity = entities.get(uid).expect("留着");
        assert_eq!(entity.position, at, "不 tick，不动");
        assert_eq!(entity.tick_count, 0, "不 tick，不长年龄");
    }
}

#[test]
fn startup_simulation_distance_controls_the_entity_ticking_ring() {
    for distance in [2, 4] {
        let mut server = Harness::from_config(
            super::WorldConfig {
                view_distance: 5,
                properties: crate::server_properties::ServerProperties {
                    simulation_distance: distance,
                    ..Default::default()
                },
                ..Default::default()
            },
            true,
        );
        let client = server.join_with("Kitten", crate::world::tests::client_requesting(5));
        server.confirm_teleport(&client);
        server.load_player(&client);
        let sent = server.receive_all_chunks(&client);
        let chunk = ChunkPos::new(3, 0);
        assert!(sent.contains(&chunk));
        assert_eq!(
            server
                .world_region()
                .tick_levels
                .chunk_ticks_entities(chunk),
            distance == 4
        );
    }
}

/// 模拟距离小于视距：视野里、模拟距离外的区块确实发给了客户端，但不 tick。
#[test]
fn chunks_beyond_the_simulation_distance_are_sent_but_do_not_tick() {
    use crate::world::tests::{frames_with_id, received_chunks};
    use mc_bamboo_data::packets::play::clientbound;

    let mut server = Harness::new_loaded(5);
    let client = server.join_with("Kitten", crate::world::tests::client_requesting(5));
    server.confirm_teleport(&client);
    server.load_player(&client);
    // 先把模拟距离改小，再收完视野里的区块。
    server.apply_ticket_for_test(mc_bamboo_world::director::TicketOp::SimulationDistance(2));
    let mut sent = Vec::new();
    for _ in 0..30 {
        server.tick();
        let frames = client.take_frames();
        let finished = frames_with_id(&frames, clientbound::CHUNK_BATCH_FINISHED).len();
        sent.extend(received_chunks(&frames));
        for _ in 0..finished {
            server.acknowledge_batch(&client, 64.0);
        }
        if finished == 0 && !sent.is_empty() {
            break;
        }
    }
    let region = server.world_region();
    // 模拟距离 2：方块逻辑只到半径 3、实体只到半径 2；视野半径 5 里
    // 更外面的那些区块全都发给了客户端，但一套 tick 都不跑。
    let outside: Vec<ChunkPos> = sent
        .iter()
        .copied()
        .filter(|&pos| pos.x.abs() > 3 || pos.z.abs() > 3)
        .collect();
    assert!(!outside.is_empty(), "视野里应该有模拟距离外的区块包");
    for &pos in &outside {
        assert!(region.chunks.is_loaded(pos), "{pos:?} 已交付");
        assert!(
            !region.tick_levels.chunk_ticks_blocks(pos),
            "{pos:?} 不该跑方块逻辑"
        );
        assert!(
            !region.tick_levels.chunk_ticks_entities(pos),
            "{pos:?} 不该 tick 实体"
        );
    }
    // 模拟距离外、但仍在方块 tick 半径上的那一圈：计划刻照跑，实体不跑。
    let ring = ChunkPos::new(3, 0);
    assert!(sent.contains(&ring), "这一圈发给了客户端");
    assert!(region.tick_levels.chunk_ticks_blocks(ring));
    assert!(!region.tick_levels.chunk_ticks_entities(ring));
    assert!(region.tick_levels.chunk_ticks_entities(ChunkPos::new(0, 0)));
}

/// 精确驱动和并行驱动跳过同一批实体：被冻结的区块里的物品两种驱动都不动，
/// 能 tick 的区块里的物品两种驱动都动。
#[test]
fn precise_and_parallel_drivers_skip_the_same_entities() {
    use mc_bamboo_blocks::entity::Entity;
    use mc_bamboo_core::Vec3;
    use mc_bamboo_protocol::item::ItemStack;

    fn snapshot(threads: usize) -> Vec<(Vec3, i32)> {
        let mut server = Harness::new_loaded(2);
        let _client = server.join_and_settle("Kitten");
        server.set_entity_threads(threads);
        for chunk_x in [0, 4] {
            let position = Vec3::new(f64::from(chunk_x) * 16.0 + 8.5, -50.0, 8.5);
            server.spawn_entity(Entity::ground_item_with_delta(
                position,
                ItemStack::new(1, 1),
                Vec3::new(0.0, -0.04, 0.0),
            ));
        }
        for _ in 0..6 {
            server.tick();
        }
        let region = server.world_region();
        assert!(
            region.tick_levels.chunk_ticks_entities(ChunkPos::new(0, 0)),
            "中心区块该 tick 实体"
        );
        assert!(
            !region.tick_levels.chunk_ticks_entities(ChunkPos::new(4, 0)),
            "最外圈不该 tick 实体"
        );
        region
            .entities
            .ids()
            .into_iter()
            .map(|uid| {
                let entity = region.entities.get(uid).expect("物品还在");
                (entity.position, entity.ground().map_or(-1, |item| item.age))
            })
            .collect()
    }

    let precise = snapshot(0);
    let parallel = snapshot(2);
    assert_eq!(precise.len(), 2);
    assert_eq!(precise[0], parallel[0], "能 tick 的物品两种驱动结果一样");
    assert_eq!(precise[1], parallel[1], "被跳过的物品两种驱动结果一样");
    assert_ne!(precise[0].0.y, precise[1].0.y, "一个动了、一个没动");
    assert_ne!(precise[0].1, precise[1].1, "一个年龄增长、一个没增长");
}

/// 撤票之后、100 刻收回延迟之内，区块还在 region 里但等级已经跌到 34 以上：
/// 它必须立刻停止 tick（Director 的 `LevelChanged` 要覆盖 Unload/Demote 这类跨档）。
#[test]
fn a_chunk_waiting_for_reclaim_stops_ticking_as_soon_as_its_ticket_goes() {
    let mut server = Harness::new_loaded(2);
    let client = server.join_and_settle("Kitten");
    let center = ChunkPos::new(0, 0);
    assert!(
        server
            .world_region()
            .tick_levels
            .chunk_ticks_entities(center)
    );

    server.leave(&client);
    server.tick();
    // 分离驱动下换档也晚一刻到岛（岛的实施计划第 6 节第 6 步）。
    // Under the detached drive the level change also reaches the island one tick late.
    server.deliver_posted();
    let region = server.world_region();
    assert!(
        region.chunks.is_loaded(center),
        "收回延迟内区块还在 region 里"
    );
    assert!(
        !region.tick_levels.chunk_ticks_blocks(center),
        "没票的逗留区块不该跑方块逻辑"
    );
    assert!(
        !region.tick_levels.chunk_ticks_entities(center),
        "没票的逗留区块不该 tick 实体"
    );
    assert!(
        region.tick_levels.random_chunks().is_empty(),
        "没票之后没有逐区块 tick"
    );
    assert_tick_sets(&server);
}

/// 交付被限速时，档位表要跟着「逐刻真正进 region 的盒子」走：
/// 邻居还在信箱里时中心不能跑方块逻辑，最后三个集合和不限速时一致。
#[test]
fn slow_delivery_keeps_tick_sets_consistent_with_the_region() {
    const BUDGET: usize = 1;
    let mut limited = Harness::new_loaded(2);
    limited.set_mail_budget(crate::director_host::MailBudget {
        deliveries: BUDGET,
        reclaims: BUDGET,
    });
    let limited_client = limited.join("Kitten");
    let mut unlimited = Harness::new_loaded(2);
    let unlimited_client = unlimited.join("Mochi");

    let mut saw_partial = false;
    for _ in 0..120 {
        limited.acknowledge_batch(&limited_client, 64.0);
        limited.tick();
        limited_client.take_frames();
        // 每刻：能跑方块逻辑的区块，它和周围 8 个区块都已在 region 里。
        let region = limited.world_region();
        region.tick_levels.assert_invariants();
        for pos in region.tick_levels.block_chunks() {
            for dx in -1..=1 {
                for dz in -1..=1 {
                    let neighbor = ChunkPos::new(pos.x + dx, pos.z + dz);
                    assert!(
                        region.chunks.is_loaded(neighbor),
                        "能跑方块逻辑的 {pos:?} 少了邻居 {neighbor:?}"
                    );
                }
            }
        }
        // 同一刻的档位集合必须和「从票表 + 已加载集合」从头算出来的一致。
        let (blocks, entities, random) = expected_sets(&limited);
        assert_eq!(region.tick_levels.block_chunks(), blocks);
        assert_eq!(region.tick_levels.entity_chunks(), entities);
        assert_eq!(region.tick_levels.random_chunks(), &random);
        saw_partial |= !region.chunks.is_loaded(ChunkPos::new(0, 3))
            && region.chunks.loaded_count() != Some(0);
    }

    unlimited.acknowledge_batch(&unlimited_client, 64.0);
    for _ in 0..120 {
        unlimited.acknowledge_batch(&unlimited_client, 64.0);
        unlimited.tick();
        unlimited_client.take_frames();
    }
    assert!(saw_partial, "限速时确实有几刻邻居还没到齐");
    let settled = limited.world_region();
    let reference = unlimited.world_region();
    assert_eq!(
        settled.chunks.loaded_count(),
        reference.chunks.loaded_count(),
        "最后两边交付了同样多的区块"
    );
    assert_eq!(
        (
            settled.tick_levels.block_chunks(),
            settled.tick_levels.entity_chunks(),
            settled.tick_levels.random_chunks().clone()
        ),
        (
            reference.tick_levels.block_chunks(),
            reference.tick_levels.entity_chunks(),
            reference.tick_levels.random_chunks().clone()
        ),
        "全部到齐时三个集合和上限不设时相同"
    );
}

/// 官方 `LevelChunk.isTicking(pos)` 按方块坐标看世界边界，只拦方块实体；计划刻、
/// 实体都不看边界（`LevelTicks`、`entityTickList` 的判断里没有边界）。
/// 同一个区块里，界内的熔炉照烧、界外的熔炉停住；边界渐变扩大到它时从原进度接着烧。
#[test]
fn block_entities_outside_the_world_border_pause_and_resume() {
    use mc_bamboo_blocks::{
        BlockState, TickPriority, World as BlockWorld, behaviour::machines::FurnaceEntity,
        entity::Entity, state::LIT, world::UPDATE_ALL,
    };
    use mc_bamboo_data::items;
    use mc_bamboo_protocol::item::ItemStack;

    let mut server = Harness::new_loaded(2);
    let _client = server.join_and_settle("Kitten");
    let inside = BlockPos::new(4, -60, 8);
    let outside = BlockPos::new(12, -60, 8);
    let lamp = BlockPos::new(13, -60, 2);
    assert_eq!(inside.chunk(), outside.chunk(), "两台熔炉在同一个区块");
    assert!(
        server
            .world_region()
            .tick_levels
            .chunk_ticks_blocks(inside.chunk())
    );
    {
        let (mut level, ticks) = server.region().block_level();
        let mut world = BlockWorld::new(&mut level, ticks);
        for pos in [inside, outside] {
            world.set_block(pos, BlockState(blocks::FURNACE), UPDATE_ALL);
            world.with_block_entity::<FurnaceEntity, _>(pos, |entity, _| {
                entity.write_item(0, ItemStack::new(items::RAW_IRON, 8));
                entity.write_item(1, ItemStack::new(items::COAL, 8));
            });
        }
    }
    let lit = BlockState(blocks::REDSTONE_LAMP).with(LIT, true);
    server.set_block(lamp, lit.0);
    server
        .region()
        .block_ticks
        .schedule(lamp, lit.block_id(), 3, TickPriority::Normal);
    let item_start = Vec3::new(12.5, -50.0, 8.5);
    let uid = server.spawn_entity(Entity::ground_item_with_delta(
        item_start,
        ItemStack::new(1, 1),
        Vec3::new(0.0, 0.0, 0.0),
    ));

    let progress = |server: &Harness, pos| {
        // `get` 把读路径的时钟拨到表自己的这一刻，睡着的熔炉按公式现算。
        server
            .world_region()
            .block_entities
            .get::<FurnaceEntity>(pos)
            .map(|entity| entity.data_values())
            .expect("熔炉还在")
    };
    // 先在默认边界里烧 10 刻，两台熔炉都点着、进入休眠。
    for _ in 0..10 {
        server.tick();
    }
    let warm_inside = progress(&server, inside);
    let warm_outside = progress(&server, outside);
    assert_eq!(warm_inside, warm_outside, "两台熔炉同步烧");
    assert!(warm_outside[2] > 0, "已经在烧：{warm_outside:?}");

    // 边界缩到 x ∈ [1.5, 11.5)：x = 4 在界内，x = 12 和 13 在界外。
    {
        let border = server.world.master.global.world_border_mut();
        border.set_center(6.5, 8.0);
        border.set_size(10.0);
    }
    server.tick();
    let first_inside = progress(&server, inside);
    let first_outside = progress(&server, outside);
    assert_eq!(
        first_outside, warm_outside,
        "缩小那一刻起界外的熔炉就不跑：{warm_outside:?} → {first_outside:?}"
    );
    for _ in 0..30 {
        server.tick();
        assert_eq!(
            progress(&server, outside),
            first_outside,
            "界外的熔炉每一刻都不动"
        );
    }
    let later_inside = progress(&server, inside);
    assert_eq!(
        later_inside[2] - first_inside[2],
        30,
        "界内的熔炉每刻 +1：{first_inside:?} → {later_inside:?}"
    );
    // 计划刻和实体不看边界：界外的灯照样灭，界外的物品照样下落。
    assert_eq!(
        server.world_region().chunks.block(lamp),
        Some(BlockState(blocks::REDSTONE_LAMP).with(LIT, false).0),
        "界外的计划刻照常执行"
    );
    let item = server.world_region().entities.get(uid).expect("物品还在");
    assert!(item.position.y < item_start.y, "界外的实体照常 tick");

    // 渐变扩大，第 k 刻把 x = 12 盖进来：之后从原进度接着烧，每刻 +1。
    {
        let global = &mut server.world.master.global;
        let game_time = server.world.islands.region.tick.game_time();
        let _ = global
            .world_border_mut()
            .lerp_size_between(10.0, 30.0, 20, game_time);
    }
    let mut resumed_at = None;
    for step in 0..20 {
        server.tick();
        let now = progress(&server, outside);
        if now != first_outside {
            assert_eq!(
                now[2],
                first_outside[2] + 1,
                "恢复的第一刻只走一步 {first_outside:?} → {now:?}"
            );
            resumed_at = Some(step);
            break;
        }
    }
    let resumed_at = resumed_at.expect("边界扩大到熔炉后它恢复");
    let border = server.world_region().global.world_border.clone();
    assert!(border.is_within_bounds_pos(outside));
    // 大小 10 → 30 用 20 刻，每刻 +1，中心 6.5。渐变中的 `getMaxX()` 是
    // `getMaxX(0f)`，按 `lerp(0, previousSize, size)` 取上一刻的大小：第 0、1、2 刻的
    // 右边界是 11.5、12、12.5。`isWithinBounds` 右边不含，x = 12 第 2 刻才回到界内。
    assert_eq!(resumed_at, 2, "右边界 12.5 那一刻熔炉回到界内");
}

/// 多岛时远距离传送：玩家换到新落脚处自己的岛上，下一刻脚下 3×3 交付（跨岛晚一刻，
/// 总设计稿第 13 节），之后视野陆续收齐，旧视野全部忘掉。
///
/// A far teleport with several islands: the player moves to the island of
/// the new spot, the 3×3 footprint arrives the next tick (crossing islands
/// is a tick late, design section 13), then the view fills in and the old
/// view is all forgotten.
#[test]
fn a_far_teleport_lands_on_its_own_island_a_tick_later() {
    let mut server = Harness::new_islands(2, 4);
    server.set_mail_budget(crate::director_host::MailBudget {
        deliveries: 8,
        reclaims: 8,
    });
    let client = server.join("Kitten");
    let mut held = BTreeSet::new();
    run_ticks(&mut server, &client, 12, 8, &mut held);
    assert_eq!(held, tracking_set(&server, &client), "传送前已收齐视野");
    let far = Vec3::new(4000.5, -60.0, -3000.5);
    server.move_to_position(&client, far);
    let center = ChunkPos::new(250, -188);
    let footprint = || {
        (-1..=1)
            .flat_map(move |dx| (-1..=1).map(move |dz| ChunkPos::new(center.x + dx, center.z + dz)))
    };
    let mut landed = None;
    for tick in 1..=30 {
        server.acknowledge_batch(&client, 64.0);
        server.tick();
        let frames = client.take_frames();
        for frame in &frames {
            track_client_chunks(&mut held, frame);
        }
        for _ in super::tests::frames_with_id(&frames, clientbound::CHUNK_BATCH_FINISHED) {
            server.acknowledge_batch(&client, 64.0);
        }
        let island = server
            .world
            .islands
            .island_of_player(client.id)
            .expect("在一个岛上");
        if landed.is_none()
            && footprint().all(|pos| server.world.islands.island_of_chunk(pos) == Some(island))
        {
            landed = Some(tick);
        }
    }
    assert!(
        landed.is_some_and(|tick| tick <= 2),
        "脚下 3×3 最多晚一刻到：{landed:?}"
    );
    let island = server
        .world
        .islands
        .island_of_player(client.id)
        .expect("在一个岛上");
    assert_ne!(
        server.world.islands.island_of_chunk(ChunkPos::new(0, 0)),
        Some(island),
        "新落脚处不和出生点在一个岛上"
    );
    assert_tick_sets(&server);
    assert_eq!(
        held,
        tracking_set(&server, &client),
        "视野收齐，旧视野全部忘掉"
    );
}
