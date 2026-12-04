//! 刷怪候选收集改成按列区间合并之前的写法，原样留作测试参照（只在 `cfg(test)` 下编译）：
//! 每名非旁观玩家逐格扫自己 17×17 的方形，收进一串再排序去重。等价测试和微基准拿它和
//! 现在的写法比较完整的有序向量。
//!
//! The spawning-candidate collection as it was before the per-column runs, kept
//! verbatim as a test reference (`cfg(test)` only): each non-spectator scans their
//! own 17×17 square cell by cell, then the list is sorted and deduplicated. The
//! equivalence tests and the micro benchmark compare whole ordered vectors with it.

use mc_bamboo_blocks::entity::mob::natural;
use mc_bamboo_core::{ChunkPos, Vec3};
use mc_bamboo_protocol::packet::play::GameMode;

use super::{SPAWN_CHUNK_RADIUS, in_chunk_square};
use crate::region::Region;

/// 以 `center` 为中心、切比雪夫半径 `radius` 的区块，含对角。
///
/// The chunks within Chebyshev `radius` of `center`, diagonals included.
pub(super) fn chunk_square(center: ChunkPos, radius: i32) -> impl Iterator<Item = ChunkPos> {
    (-radius..=radius).flat_map(move |dx| {
        (-radius..=radius).map(move |dz| ChunkPos::new(center.x + dx, center.z + dz))
    })
}

/// 老的 [`super::spawning_chunk_candidates`]。
pub(super) fn spawning_chunk_candidates(
    players: impl IntoIterator<Item = (Vec3, bool)>,
    ticks_blocks: impl Fn(ChunkPos) -> bool,
) -> Vec<ChunkPos> {
    let mut found = Vec::new();
    for (position, spectator) in players {
        if spectator {
            continue;
        }
        for chunk in chunk_square(
            ChunkPos::containing(position.x, position.z),
            SPAWN_CHUNK_RADIUS,
        ) {
            if natural::is_close_to_spawn_chunk(position, chunk) && ticks_blocks(chunk) {
                found.push(chunk);
            }
        }
    }
    found.sort_unstable();
    found.dedup();
    found
}

/// 老的 [`super::inhabited_time_chunks`]。
pub(super) fn inhabited_time_chunks(region: &Region) -> Vec<ChunkPos> {
    let radius = region.simulation_radius();
    let players = region
        .players
        .values()
        .map(|player| (player.position(), player.game_mode == GameMode::Spectator));
    spawning_chunk_candidates(players, |chunk| {
        if !region.chunks.is_loaded(chunk) || !region.tick_levels.chunk_ticks_blocks(chunk) {
            return false;
        }
        region.tick_levels.enabled()
            || region.players.values().any(|player| {
                player.game_mode != GameMode::Spectator
                    && in_chunk_square(player.chunk_pos(), chunk, radius)
            })
    })
}

/// 老的 `spawning_chunks`。
pub(super) fn spawning_chunks(region: &Region) -> Vec<ChunkPos> {
    let radius = region.simulation_radius();
    let levels = region.tick_levels.enabled();
    let mut found = Vec::new();
    for player in region.players.values() {
        if player.game_mode == GameMode::Spectator {
            continue;
        }
        let center = player.chunk_pos();
        let position = player.position();
        for chunk in chunk_square(center, SPAWN_CHUNK_RADIUS) {
            if natural::is_close_to_spawn_chunk(position, chunk)
                && (levels || in_chunk_square(center, chunk, radius))
                && region.chunks.is_loaded(chunk)
                && region.tick_levels.chunk_ticks_blocks(chunk)
            {
                found.push(chunk);
            }
        }
    }
    found.sort_unstable();
    found.dedup();
    found
}
