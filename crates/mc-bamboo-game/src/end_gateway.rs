//! 末地折跃门的入口与出口搜索。
//!
//! End gateway entry and exit search.

use mc_bamboo_blocks::{
    BlockState, LegacyRandom,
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
pub(crate) fn touch_portal(player: &mut crate::player::Player, entry: BlockPos, kind: PortalKind) {
    player
        .portal
        .set_inside_portal(kind, entry, DelayKind::Player);
}

/// 已配置出口，或能在末地生成出口。 / A configured exit or one that can be generated in the End.
pub(crate) fn can_resolve(region: &Region, entry: BlockPos) -> bool {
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
        && !dimension_change::vetoes_portal(
            region,
            uid,
            region.dim,
            mc_bamboo_plugin::abi::PORTAL_END_GATEWAY,
        )
    {
        if let Some(player) = first_player_rider(region, uid) {
            dimension_change::request(
                region,
                player,
                region.dim,
                TransitTarget::RiddenEndGateway {
                    entry,
                    vehicle: uid,
                },
            );
        } else {
            dimension_change::send_entity(
                region,
                uid,
                region.dim,
                TransitTarget::EndGateway { entry },
            );
        }
    }
}

fn first_player_rider(region: &Region, root: EntityUid) -> Option<PlayerId> {
    use mc_bamboo_blocks::entity::FIRST_ENTITY_ID;

    let mut tree = vec![root];
    let mut index = 0;
    while index < tree.len() {
        for rider in crate::riding::passengers(region, tree[index]) {
            if rider < FIRST_ENTITY_ID {
                if region.players.contains_key(&PlayerId(rider)) {
                    return Some(PlayerId(rider));
                }
            } else if !tree.contains(&rider) {
                tree.push(rider);
            }
        }
        index += 1;
    }
    None
}

/// 同维度传送保留乘客相对位置、骑乘关系、速度和朝向。根实体放好以后照官方
/// `teleportSameDimension` 发 `teleport_entity`：折跃门给非珍珠实体的 `TeleportTransition`
/// 是绝对位置、速度和朝向都相对（`Relative.DELTA ∪ ROTATION`，增量为零）。
///
/// Same-dimension teleport preserves passenger offsets, riding links, motion and rotation.
/// Once the root is placed, `teleport_entity` goes out as vanilla `teleportSameDimension`
/// sends it: the gateway's `TeleportTransition` for anything but a pearl is an absolute
/// position with relative motion and rotation (`Relative.DELTA ∪ ROTATION`, zero deltas).
pub(crate) fn teleport_riding_tree(region: &mut Region, root: EntityUid, destination: Vec3) {
    use mc_bamboo_protocol::packet::play::relative;
    if let Some(public) = region.entities.public_at(root) {
        let shift = destination.subtract(public.position);
        let on_ground = public.on_ground;
        if region.hook_mask & (1 << mc_bamboo_plugin::abi::PLAYER_TELEPORT) != 0
            && crate::plugin::refuses_passenger_teleport(
                region,
                root,
                shift,
                mc_bamboo_plugin::abi::TELEPORT_BY_PORTAL,
                0,
            )
        {
            return;
        }
        teleport_passengers(region, root, shift, 0);
        crate::command::send_teleport_entity(
            region,
            root,
            on_ground,
            crate::command::PlacedTransition {
                position: destination,
                delta: Vec3::default(),
                y_rot: 0.0,
                x_rot: 0.0,
                relatives: relative::DELTA_X
                    | relative::DELTA_Y
                    | relative::DELTA_Z
                    | relative::Y_ROT
                    | relative::X_ROT,
            },
        );
    }
}

fn teleport_passengers(region: &mut Region, vehicle: EntityUid, shift: Vec3, depth: usize) {
    use mc_bamboo_blocks::entity::FIRST_ENTITY_ID;

    if depth > 64 {
        return;
    }
    for passenger in crate::riding::passengers(region, vehicle) {
        if passenger >= FIRST_ENTITY_ID {
            teleport_passengers(region, passenger, shift, depth + 1);
        } else if let Some(player) = region.players.get_mut(&PlayerId(passenger)) {
            let at = player.position().add(shift);
            crate::movement::teleport_through_gateway(
                player,
                &mut region.links,
                &mut region.player_grid,
                region.tick,
                at,
            );
        }
    }
    region.entities.with_mut(vehicle, |entity| {
        entity.teleport_preserving_motion(entity.position.add(shift));
    });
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
    mut full: impl FnMut(BlockPos, BlockState) -> bool,
) -> Option<BlockPos> {
    let mut best = None;
    let mut distance = i64::MAX;
    for z in chunk.z * 16..chunk.z * 16 + 16 {
        for y in 30.min(section_top)..=30.max(section_top) {
            for x in chunk.x * 16..chunk.x * 16 + 16 {
                let pos = BlockPos::new(x, y, z);
                if block(pos).0 != blocks::END_STONE {
                    continue;
                }
                let above = pos.above();
                let head = above.above();
                if !full(above, block(above)) && !full(head, block(head)) {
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
    mut full: impl FnMut(BlockPos, BlockState) -> bool,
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
                if (force || state.0 != blocks::BEDROCK) && full(pos, state) {
                    best = Some(pos);
                    break;
                }
            }
        }
    }
    best.unwrap_or(origin)
}

#[cfg(feature = "oracle-samples")]
pub(crate) mod sample;
