//! 冷启动噪声世界里新玩家的出生落点，照官方 `PlayerSpawnFinder.scheduleCandidate`：
//! 候选区块没交付时由主控挂 `SPAWN_SEARCH`（半径 0）票等它，不超时，也不照没加载的列
//! 算出 `y = -63` 落进石头；候选区块一到就落在它的地表上。
//!
//! A new player in a cold noise world, following vanilla
//! `PlayerSpawnFinder.scheduleCandidate`: while the candidate chunk is
//! undelivered the master tickets it with `SPAWN_SEARCH` (radius 0) and waits,
//! with no timeout and no `y = -63` landing computed from unloaded columns; as
//! soon as the candidate chunk arrives the player lands on its surface.

use std::time::Duration;

use mc_bamboo_core::{BlockPos, ChunkPos, DimId, Vec3};
use mc_bamboo_data::blocks;
use mc_bamboo_world::{
    MIN_Y,
    column::ChunkColumn,
    ticket::{FULL_CHUNK_LEVEL, TicketType},
};

use crate::{
    world::{WorldConfig, tests::Harness},
    world_options::{LevelType, WorldGenConfig},
    world_state::RespawnData,
};

/// 出生点那一列所在的区块；`Harness` 按官方规则把 `respawn_radius` 设成 0，
/// 候选只有这一列。
///
/// The spawn column's chunk; `Harness` sets the official `respawn_radius` rule
/// to 0, so this column is the only candidate.
const CANDIDATE: ChunkPos = ChunkPos::new(0, 0);

/// 一个全新的噪声世界：开服时一个区块都没有，区块全靠 Director 的流水线生成。
///
/// A fresh noise world: no chunk exists at start, every chunk comes from the
/// Director's pipeline.
fn cold_noise_world() -> Harness {
    let config = WorldConfig {
        view_distance: 2,
        max_players: 20,
        online_mode: false,
        enforce_secure_profile: false,
        admin: Default::default(),
        world_gen: WorldGenConfig {
            seed: 0x5ea2_c0de,
            level_type: LevelType::Normal,
            ..WorldGenConfig::default()
        },
        chunk_worker_threads: 1,
        island_dead_timeout: Duration::from_secs(300),
        ..WorldConfig::default()
    };
    let mut server = Harness::from_config(config, true);
    server.set_spawn(RespawnData::of(
        DimId::Overworld,
        BlockPos::new(8, 64, 8),
        0.0,
        0.0,
    ));
    server
}

/// 只把候选区块交给岛：石头上铺一层草，草面在 `y = 70`。
///
/// Hand only the candidate chunk to the island: grass over stone, the grass
/// top at `y = 70`.
fn deliver_candidate(server: &mut Harness) {
    let chunks = &mut server.world.islands.region.chunks;
    chunks.finish_light_updates();
    chunks.load(CANDIDATE, Box::new(ChunkColumn::from_template()));
    for x in 0..16 {
        for z in 0..16 {
            chunks.set_block(BlockPos::new(x, 69, z), blocks::STONE);
            chunks.set_block(BlockPos::new(x, 70, z), blocks::GRASS_BLOCK);
        }
    }
    chunks.finish_light_updates();
}

#[test]
fn cold_join_tickets_the_candidate_chunk_and_lands_on_its_surface() {
    let mut server = cold_noise_world();
    let client = server.join("Cold");
    server.tick();

    // 进服那一刻候选区块还没生成出来：玩家挂着搜索等，不落在没加载的列算出的 y = -63。
    // At join the candidate chunk is not generated yet: the player waits on the
    // search instead of landing at the y = -63 computed from unloaded columns.
    assert!(
        !server.world.islands.region.chunks.is_loaded(CANDIDATE),
        "一刻之内不可能生成完候选区块"
    );
    let player = server.player(&client);
    assert!(player.spawn_pending.is_some(), "候选区块没到，玩家要等");
    assert!(
        player.position().y > f64::from(MIN_Y + 1),
        "等的时候不能放在世界底部：{:?}",
        player.position()
    );
    // 主控照 `scheduleCandidate` 给候选区块挂了 `SPAWN_SEARCH`（半径 0 = 等级 33）。
    // The master ticketed the candidate chunk with `SPAWN_SEARCH` (radius 0 =
    // level 33) like `scheduleCandidate`.
    assert!(
        server
            .tickets()
            .tickets_at(CANDIDATE)
            .iter()
            .any(|ticket| ticket.ty == TicketType::SpawnSearch && ticket.level == FULL_CHUNK_LEVEL),
        "候选区块上要有 SPAWN_SEARCH 票：{:?}",
        server.tickets().tickets_at(CANDIDATE)
    );

    // 再推一遍搜索：区块还没到，照样挂着、票还在（没有超时，不换成兜底落点）。
    // Step the search again: still no chunk, so the player keeps waiting and
    // the ticket stays (no timeout, no fallback landing).
    server.world.finish_pending_landings();
    let player = server.player(&client);
    assert!(player.spawn_pending.is_some());
    assert!(player.position().y > f64::from(MIN_Y + 1));

    // 候选区块一到，就落在它的草面上：方块中心，草面上一格。
    // Once the candidate chunk arrives the player lands on its grass: block
    // centre, one above the grass top.
    deliver_candidate(&mut server);
    server.world.finish_pending_landings();
    let player = server.player(&client);
    assert!(player.spawn_pending.is_none(), "区块到了就该落位");
    assert_eq!(player.position(), Vec3::new(8.5, 71.0, 8.5));
}
