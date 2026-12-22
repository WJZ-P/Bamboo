//! 票的发出：进服、离开、跨区块、视距和模拟距离变化、超时递减。
//!
//! 提交 4 只把票接进世界线程，还不派区块任务；提交 5 接 Director 时
//! 这些票会变成加载/卸载动作。

use mc_bamboo_core::ChunkPos;
use mc_bamboo_world::{
    director::TicketOp,
    ticket::{TicketType, UNLOADED_LEVEL},
};

use crate::world::tests::{Harness, SPAWN_X, SPAWN_Z};

const SPAWN_CHUNK: ChunkPos = ChunkPos::new(0, 0);

/// 进服挂出生点的玩家票，离开撤掉。
#[test]
fn joining_and_leaving_add_and_remove_player_tickets() {
    let mut server = Harness::new(2);
    assert_eq!(
        server.tickets().loading_level(SPAWN_CHUNK),
        UNLOADED_LEVEL,
        "没有玩家时没有票"
    );
    let client = server.join_and_settle("Kitten");
    assert_eq!(
        server.tickets().loading_level(SPAWN_CHUNK),
        31,
        "玩家所在区块有 player_loading 票"
    );
    assert_eq!(server.tickets().simulation_level(SPAWN_CHUNK), 21);

    server.leave(&client);
    server.tick();
    assert_eq!(
        server.tickets().loading_level(SPAWN_CHUNK),
        UNLOADED_LEVEL,
        "离开后票撤掉"
    );
}

/// 走路记下朝向，前方的区块先读；传送以后来的方向不算数，四周一样急。
///
/// Walking records the heading so chunks ahead are read first; after a teleport the way the
/// player came from no longer counts.
#[test]
fn a_teleport_forgets_the_walking_direction() {
    let mut server = Harness::new(2);
    let client = server.join_and_settle("Kitten");
    server.move_to(&client, SPAWN_X + 20.0, SPAWN_Z);
    server.tick();
    assert_eq!(
        server.world.master.player_directions.get(&client.id),
        Some(&(1, 0))
    );

    server.move_to(&client, SPAWN_X + 2000.0, SPAWN_Z);
    server.tick();
    assert_eq!(server.world.master.player_directions.get(&client.id), None);
}

/// 跨区块只改两圈：原来中心的等级降一层，新中心升一层。
#[test]
fn crossing_a_chunk_boundary_moves_the_player_ticket() {
    let mut server = Harness::new(2);
    let client = server.join_and_settle("Kitten");
    assert_eq!(server.tickets().loading_level(SPAWN_CHUNK), 31);

    // 往东走到 (1, 0)。测试 harness 对长距离直接放置玩家，这里跨一格用移动包。
    // 视距 2：玩家票方形半径 2。(3, 0) 在旧视野之外（靠传播），
    // 到新中心 (1, 0) 后落进方形里。
    let outside = ChunkPos::new(3, 0);
    let before = server.tickets().loading_level(outside);
    server.move_to(&client, SPAWN_X + 20.0, SPAWN_Z);
    server.tick();
    assert_eq!(server.tickets().loading_level(ChunkPos::new(1, 0)), 31);
    assert!(
        server.tickets().loading_level(outside) < before,
        "新视野里这一格更强了"
    );
}

/// 全服视距变化改的是票的覆盖半径，不是客户端自己的 `T(vd)`。
#[test]
fn view_distance_change_resizes_the_ticket_square() {
    let mut server = Harness::new(2);
    let _client = server.join_and_settle("Kitten");
    // 视距 2 时 (3, 0) 在票的覆盖范围里（玩家票方形半径 2，再外传播到 44）。
    let far = ChunkPos::new(6, 0);
    let before = server.tickets().loading_level(far);
    server.apply_ticket_for_test(TicketOp::ViewDistance(8));
    assert!(
        server.tickets().loading_level(far) < before,
        "视距变大后远处的等级应该变小（更强）"
    );
}

/// 模拟距离变化改模拟等级，不改加载等级。
#[test]
fn simulation_distance_change_only_moves_simulation_levels() {
    let mut server = Harness::new(2);
    let _client = server.join_and_settle("Kitten");
    let pos = ChunkPos::new(2, 0);
    let loading = server.tickets().loading_level(pos);
    let simulation = server.tickets().simulation_level(pos);
    server.apply_ticket_for_test(TicketOp::SimulationDistance(3));
    assert_eq!(server.tickets().loading_level(pos), loading);
    assert_ne!(server.tickets().simulation_level(pos), simulation);
}

/// 带超时的票（用 `unknown` 的 1 刻）每刻递减并到期移除。
#[test]
fn timed_tickets_expire_on_tick() {
    let mut server = Harness::new(2);
    let _client = server.join_and_settle("Kitten");
    let pos = ChunkPos::new(5, 0);
    server.tickets_mut().add(TicketType::Unknown, pos, 40);
    assert!(server.tickets().loading_level(pos) <= 40);
    for _ in 0..4 {
        server.tick();
    }
    assert!(
        !server.tickets().ticket_positions().contains(&pos),
        "unknown 票 1 刻后到期"
    );
}

/// `/forceload` 类型的票走 `Forced` 入口，且写进可存盘列表。
#[test]
fn forced_tickets_are_persistent() {
    let mut server = Harness::new(2);
    let _client = server.join_and_settle("Kitten");
    let pos = ChunkPos::new(7, 0);
    server.apply_ticket_for_test(TicketOp::Forced { pos, forced: true });
    assert!(server.tickets().forced_chunks().contains(&pos));
    assert!(
        server
            .tickets()
            .persistent_tickets()
            .iter()
            .any(|ticket| ticket.pos == pos && ticket.ty == TicketType::Forced)
    );
    server.apply_ticket_for_test(TicketOp::Forced { pos, forced: false });
    assert!(!server.tickets().forced_chunks().contains(&pos));
}

/// `/forceload add` 经世界线程变成 Director 票表里的 `forced` 票，`remove` 撤掉；存档写进
/// `chunk_tickets.dat`，重开以后票和查询结果都还在。
///
/// `/forceload add` becomes a `forced` ticket in the Director's table through the world
/// thread and `remove` takes it away; the save goes to `chunk_tickets.dat`, and after a
/// restart both the ticket and the query result are back.
#[test]
fn forceload_reaches_the_ticket_table_and_survives_a_restart() {
    let root = std::env::temp_dir().join(format!("bamboo-forceload-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let console = |server: &mut Harness, line: &str| {
        server
            .inbox_sender()
            .send(crate::inbound::Inbound::ConsoleCommand(line.to_owned()))
            .expect("世界还在收消息");
        server.tick();
        server.tick();
    };
    let pos = ChunkPos::new(9, -3);
    let mut server = Harness::new_loaded_with_save(2, &root);
    console(&mut server, "forceload add 150 -40");
    assert!(server.tickets().forced_chunks().contains(&pos));
    assert_eq!(server.tickets().loading_level(pos), 31);
    console(&mut server, "forceload add 0 0");
    console(&mut server, "forceload remove 0 0");
    assert_eq!(server.tickets().forced_chunks(), [pos]);
    console(&mut server, "save-all");
    server.shut_down();
    drop(server);
    let saved = mc_bamboo_storage::world_dir::read_saved_data_at(
        &mc_bamboo_storage::world_dir::WorldDir::new(&root)
            .chunk_tickets(mc_bamboo_core::DimId::Overworld),
    )
    .expect("chunk_tickets.dat 写了");
    assert_eq!(crate::save_data::parse_forced_chunks(&saved), [pos]);

    let mut server = Harness::new_loaded_with_save(2, &root);
    server.tick();
    assert_eq!(server.tickets().forced_chunks(), [pos]);
    assert!(server.global().forced_chunks.contains(&pos));
    server.shut_down();
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn chunk_tickets_keep_portal_level_and_remaining_time_across_restart() {
    use mc_bamboo_world::ticket::SavedTicket;
    let root = std::env::temp_dir().join(format!("bamboo-portal-ticket-{}", std::process::id()));
    let pos = ChunkPos::new(-2, 4);
    let ticket = SavedTicket {
        pos,
        ty: TicketType::Portal,
        level: 30,
        ticks_left: 17,
    };
    let mut server = Harness::new_loaded_with_save(2, &root);
    server.apply_ticket_for_test(TicketOp::Restore(ticket));
    server.shut_down();
    drop(server);
    let path = mc_bamboo_storage::world_dir::WorldDir::new(&root)
        .chunk_tickets(mc_bamboo_core::DimId::Overworld);
    let data = mc_bamboo_storage::world_dir::read_saved_data_at(&path).unwrap();
    assert_eq!(crate::save_data::parse_chunk_tickets(&data), [ticket]);
    let mut server = Harness::new_loaded_with_save(2, &root);
    server.tick();
    assert!(!server.global().forced_chunks.contains(&pos));
    let active = server.tickets().persistent_tickets();
    assert_eq!(active.len(), 1);
    assert_eq!(active[0].ty, TicketType::Portal);
    assert_eq!(active[0].level, 30);
    let left = active[0].ticks_left;
    assert!((16..=17).contains(&left));
    for _ in 0..left {
        server.tickets_mut().tick_idle();
    }
    assert_eq!(server.tickets().persistent_tickets()[0].ticks_left, 0);
    server.tickets_mut().tick_idle();
    assert!(server.tickets().persistent_tickets().is_empty());
    server.shut_down();
    drop(server);
    std::fs::remove_dir_all(root).unwrap();
}
