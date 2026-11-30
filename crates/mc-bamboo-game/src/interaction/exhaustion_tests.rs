//! 挖方块耗饥饿：官方 `Block.playerDestroy` 的 `causeFoodExhaustion(0.005f)`。
//!
//! 只有掉落那条路径（不是创造 / 旁观、工具对）才调 `playerDestroy`，统计和饥饿一起记。
//!
//! Mining exhaustion: the `causeFoodExhaustion(0.005f)` of vanilla `Block.playerDestroy`,
//! which only runs on the drop path (not creative or spectator, and the right tool).

use mc_bamboo_core::{BlockPos, Direction};
use mc_bamboo_data::blocks;
use mc_bamboo_protocol::packet::play::{GameMode, PlayRequest, PlayerActionKind};

use crate::world::tests::{Client, Harness};

/// 玩家站在 (8.5, -60, 8.5)，这一格在它东边，够得着。
const TARGET: BlockPos = BlockPos::new(10, -60, 8);

fn settled(mode: GameMode) -> (Harness, Client) {
    let mut server = Harness::new(8);
    let client = server.join_and_settle("Kitten");
    server
        .region()
        .players
        .get_mut(&client.id)
        .expect("玩家刚进来")
        .game_mode = mode;
    server.tick();
    client.take_frames();
    (server, client)
}

fn exhaustion(server: &mut Harness, client: &Client) -> f32 {
    server.region().players[&client.id].health.food.exhaustion
}

fn action(server: &mut Harness, client: &Client, action: PlayerActionKind, sequence: i32) {
    server.request(
        client,
        PlayRequest::PlayerAction {
            action,
            pos: TARGET,
            face: Direction::Up,
            sequence,
        },
    );
}

/// 一下就挖掉的方块：开始挖的那一刻就结束。
fn break_at_once(state: u32, mode: GameMode) -> f32 {
    let (mut server, client) = settled(mode);
    server.region().chunks.set_block(TARGET, state);
    let before = exhaustion(&mut server, &client);
    action(&mut server, &client, PlayerActionKind::StartDestroyBlock, 1);
    server.tick();
    assert_eq!(server.region().chunks.block(TARGET), Some(blocks::AIR));
    exhaustion(&mut server, &client) - before
}

#[test]
fn survival_mining_costs_the_official_exhaustion() {
    assert_eq!(
        break_at_once(blocks::SHORT_GRASS, GameMode::Survival),
        crate::player_exhaustion::MINE
    );
}

#[test]
fn creative_mining_costs_nothing() {
    assert_eq!(break_at_once(blocks::SHORT_GRASS, GameMode::Creative), 0.0);
}

#[test]
fn the_wrong_tool_skips_player_destroy_and_its_exhaustion() {
    // 空手挖石头：方块没了，但 `hasCorrectToolForDrops` 为假，不调 `playerDestroy`。
    // Stone by hand: the block goes, but `hasCorrectToolForDrops` is false, so no `playerDestroy`.
    let (mut server, client) = settled(GameMode::Survival);
    // 离地时挖掘速度要除以 5，这里让玩家站在地上。
    // Airborne mining is five times slower; stand the player on the ground.
    server
        .region()
        .players
        .get_mut(&client.id)
        .expect("玩家在世界里")
        .on_ground = true;
    server.region().chunks.set_block(TARGET, blocks::STONE);
    let before = exhaustion(&mut server, &client);
    action(&mut server, &client, PlayerActionKind::StartDestroyBlock, 1);
    // 空手挖石头每刻 1/1.5/100，到 0.7 要一百多刻。
    // Stone by hand gains 1/1.5/100 a tick and needs over a hundred ticks to reach 0.7.
    for _ in 0..160 {
        server.tick();
    }
    action(&mut server, &client, PlayerActionKind::StopDestroyBlock, 2);
    server.tick();
    assert_eq!(server.region().chunks.block(TARGET), Some(blocks::AIR));
    assert_eq!(exhaustion(&mut server, &client), before);
}
