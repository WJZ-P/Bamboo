//! 末地折跃门的入口与出口搜索。
//!
//! End gateway entry and exit search.

use mc_bamboo_blocks::{
    BlockState, LegacyRandom, World,
    behaviour::misc::end_gateway::EndGatewayBlockEntity,
    entity::EntityUid,
    portal_travel::{DelayKind, PortalKind},
};
use mc_bamboo_core::{BlockPos, ChunkPos, DimId, Vec3};
use mc_bamboo_data::blocks;
use mc_bamboo_worldgen::{
    feature::end_island,
    random::{Random, WorldgenRandom},
};

use crate::{
    dimension_change::{self, TransitTarget},
    inbound::PlayerId,
    region::Region,
};

/// 已通过玩家资格检查，按该门的条件开始计时。
///
/// Start the timer after the player's eligibility was checked.
pub(crate) fn touch_portal(region: &mut Region, id: PlayerId, entry: BlockPos, kind: PortalKind) {
    if kind == PortalKind::EndGateway {
        let (mut level, ticks) = region.block_level();
        let mut world = World::new(&mut level, ticks);
        if !EndGatewayBlockEntity::enter(&mut world, entry) {
            return;
        }
    }
    if let Some(player) = region.players.get_mut(&id) {
        player.portal.set_inside(entry, kind, DelayKind::Player);
    }
}

fn can_resolve(region: &Region, entry: BlockPos) -> bool {
    region
        .block_entities
        .get::<EndGatewayBlockEntity>(entry)
        .is_some_and(|gateway| gateway.exit().0.is_some() || region.dim == DimId::End)
}

/// 折跃门计时完成，登记玩家的同维度传送。
///
/// Book the player's trip in the same dimension after the gateway timer fires.
pub(crate) fn send_player_through(region: &mut Region, id: PlayerId, entry: BlockPos) {
    if can_resolve(region, entry) {
        dimension_change::request(region, id, region.dim, TransitTarget::EndGateway { entry });
    }
}

/// 折跃门计时完成，收走非玩家实体等候出口交付。
///
/// Depart a non-player entity while the exit is being prepared.
pub(crate) fn send_entity_through(region: &mut Region, uid: EntityUid, entry: BlockPos) {
    if can_resolve(region, entry)
        && region
            .entities
            .public_at(uid)
            .is_some_and(|entity| !entity.removed)
    {
        dimension_change::send_entity(region, uid, region.dim, TransitTarget::EndGateway { entry });
    }
}

/// 沿入口向量定位目标区块。读不到任意探查区块时，等交付后重试。
///
/// Find the target along the entry direction. Retry once any missing chunk is delivered.
pub(crate) fn tentative_exit(
    entry: BlockPos,
    mut is_empty: impl FnMut(ChunkPos) -> Option<bool>,
) -> Option<Vec3> {
    let direction = Vec3::new(f64::from(entry.x), 0.0, f64::from(entry.z)).normalize();
    let mut point = direction.scale(1024.0);
    for (step, skip_empty) in [(-16.0, false), (16.0, true)] {
        let delta = direction.scale(step);
        for _ in 0..16 {
            if is_empty(ChunkPos::containing(point.x, point.z))? != skip_empty {
                break;
            }
            point = point.add(delta);
        }
    }
    Some(point)
}

/// 目标区块内，两格净空的末地石中离世界原点最近的格子。
///
/// Pick the end stone with two non-full blocks above it closest to the origin.
pub(crate) fn valid_spawn(
    chunk: ChunkPos,
    section_top: i32,
    mut block: impl FnMut(BlockPos) -> BlockState,
) -> Option<BlockPos> {
    let mut best = None;
    let mut distance = i64::MAX;
    for z in chunk.z * 16..chunk.z * 16 + 16 {
        for y in 30.min(section_top)..=30.max(section_top) {
            for x in chunk.x * 16..chunk.x * 16 + 16 {
                let pos = BlockPos::new(x, y, z);
                if block(pos).0 == blocks::END_STONE
                    && !block(pos.above()).is_collision_shape_full_block()
                    && !block(pos.offset(0, 2, 0)).is_collision_shape_full_block()
                {
                    let half_steps = [x, y, z].map(|coord| i64::from(coord) * 2 + 1);
                    let squared = half_steps.into_iter().map(|coord| coord * coord).sum();
                    if squared < distance {
                        best = Some(pos);
                        distance = squared;
                    }
                }
            }
        }
    }
    best
}

/// 填补空区块的小岛中心。 / Centre of the island that fills an empty chunk.
pub(crate) fn fallback_island(point: Vec3) -> BlockPos {
    BlockPos::containing(point.add(Vec3::new(0.5, 75.0, 0.5)))
}

/// 以坐标包值为种子，使用地物的小岛布局。
///
/// Use the packed block position to seed the island feature placement.
pub(crate) fn island_blocks(origin: BlockPos, write: impl FnMut((i32, i32, i32), u32)) {
    let random = WorldgenRandom::new(Random::Legacy(LegacyRandom::new(origin.pack())));
    end_island::for_each_block(&random, (origin.x, origin.y, origin.z), write);
}

/// 搜索框里最高的完整碰撞方块。同高时保留最先访问到的一格。
///
/// Find the highest full collision block. Preserve the first cell at a given height.
pub(crate) fn tallest_block(
    origin: BlockPos,
    radius: i32,
    force: bool,
    min_y: i32,
    mut surface: impl FnMut(i32, i32) -> i32,
    mut block: impl FnMut(BlockPos) -> BlockState,
) -> BlockPos {
    let mut best = None;
    for dx in -radius..=radius {
        for dz in -radius..=radius {
            if dx == 0 && dz == 0 && !force {
                continue;
            }
            let x = origin.x + dx;
            let z = origin.z + dz;
            let bottom = best.map_or(min_y, |pos: BlockPos| pos.y);
            for y in (bottom + 1..surface(x, z)).rev() {
                let pos = BlockPos::new(x, y, z);
                let state = block(pos);
                if state.is_collision_shape_full_block() && (force || state.0 != blocks::BEDROCK) {
                    best = Some(pos);
                    break;
                }
            }
        }
    }
    best.unwrap_or(origin)
}
