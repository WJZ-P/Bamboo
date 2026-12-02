//! 下界传送门的目的地解析（多维度设计稿 7.2 第 2–4 步）：在目标维度上找门、找不到就建门，
//! 算出出口位置。主控在刻尾、目标岛停放时做。
//!
//! Resolving a nether portal destination (dimension design 7.2 steps 2–4):
//! find a portal in the target dimension or build one, then compute the
//! exit. The master does this at the tick tail with the target island parked.

use mc_bamboo_blocks::{
    CollisionContext, EntityContext,
    portal_travel::{self, FoundRectangle},
    state::{BlockState, HORIZONTAL_AXIS},
};
use mc_bamboo_core::{Axis, BlockPos, ChunkPos, DimId, Vec3};
use mc_bamboo_data::blocks;
use mc_bamboo_world::{
    director::{RegionId, TicketOp},
    poi::Occupancy,
    ticket::TicketType,
};
use tracing::error;

use super::World;
use crate::island::dim_of;

/// 传送门票的半径（`TicketType.PORTAL`，`placePortalTicket` 用 3）。
const PORTAL_TICKET_RADIUS: i32 = 3;

/// 解析的结果。
///
/// The outcome of resolving.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum PortalExit {
    /// 区块还没交付、岛不在主控手里：下一刻再试。
    Wait,
    /// 解析不出来（旁观者找不到门、建不了门）：官方 `getPortalDestination` 返回 null，不传送。
    ///
    /// No destination (a spectator finds no portal, the portal cannot be
    /// built): vanilla returns null and nothing teleports.
    Fail,
    /// 出口在岛 `island` 的 `pos`，朝向加 `yaw`。
    Ready {
        island: RegionId,
        pos: Vec3,
        yaw: f32,
    },
}

/// 找门的结果：门在哪个岛上，或者在没加载的区块里。
///
/// A found portal: on an island, or in an unloaded chunk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Closest {
    Loaded(RegionId, BlockPos),
    Unloaded(BlockPos),
}

/// 一次过门要解析的东西。
///
/// What one portal trip resolves.
#[derive(Debug, Clone, Copy)]
pub(crate) struct PortalTrip {
    pub(crate) to: DimId,
    pub(crate) target: BlockPos,
    pub(crate) entry_axis: Axis,
    pub(crate) relative: Vec3,
    pub(crate) dimensions: (f32, f32),
    pub(crate) spectator: bool,
}

fn state_in(world: &World, island: RegionId, pos: BlockPos) -> BlockState {
    BlockState(
        world
            .islands
            .get(island)
            .and_then(|island| island.region.chunks.block(pos))
            .unwrap_or(blocks::VOID_AIR),
    )
}

impl World {
    /// 给维度 `dim` 的区块 `chunk` 挂（续）传送门票。
    pub(super) fn portal_ticket(&mut self, dim: DimId, chunk: ChunkPos) {
        self.apply_ticket_ops_in(
            dim,
            [TicketOp::WithRadius {
                ty: TicketType::Portal,
                pos: chunk,
                radius: PORTAL_TICKET_RADIUS,
                add: true,
            }],
        );
    }

    /// `PortalForcer.findClosestPortalPosition`：目标维度的 `nether_portal` POI，方圆（下界 16、
    /// 主世界 128）以内、边界内，按距离平方再按 y 取最小。已加载的区块查岛上的 POI 并核对方块带
    /// 水平轴；没加载的区块查宿主的传送门索引（POI 和方块一致，不读方块），选中了要先加载。
    ///
    /// `PortalForcer.findClosestPortalPosition` over the target dimension's
    /// `nether_portal` POI: loaded chunks through the islands' POI with the
    /// block checked, unloaded ones through the host's portal index (POI and
    /// blocks agree, so no block read); an unloaded pick must load first.
    fn find_closest_portal(&mut self, to: DimId, target: BlockPos) -> Option<Closest> {
        #[cfg(test)]
        if crate::dimension_change::broken(crate::dimension_change::TransitBreak::PortalSkipsSearch)
        {
            return None;
        }
        let kind = crate::portal_index::portal_kind()?;
        let radius = if to == DimId::Nether { 16 } else { 128 };
        let mut best: Option<(i64, i32, Closest)> = None;
        let mut consider = |pos: BlockPos, which: Closest| {
            let (dx, dy, dz) = (
                i64::from(pos.x - target.x),
                i64::from(pos.y - target.y),
                i64::from(pos.z - target.z),
            );
            let distance = dx * dx + dy * dy + dz * dz;
            if best
                .as_ref()
                .is_none_or(|&(d, y, _)| distance < d || (distance == d && pos.y < y))
            {
                best = Some((distance, pos.y, which));
            }
        };
        let mut border = None;
        for island in self.islands.iter() {
            if dim_of(island.id) != to {
                continue;
            }
            let island_border = &island.region.global.world_border;
            border.get_or_insert_with(|| island_border.clone());
            for record in
                island
                    .region
                    .poi
                    .get_in_square(|ty| ty == kind, target, radius, Occupancy::Any)
            {
                let pos = record.pos;
                if !island_border.is_within_bounds_pos(pos) {
                    continue;
                }
                let state = BlockState(island.region.chunks.block(pos).unwrap_or(blocks::VOID_AIR));
                if state.has(HORIZONTAL_AXIS) {
                    consider(pos, Closest::Loaded(island.id, pos));
                }
            }
        }
        #[cfg(test)]
        let skip_unloaded = crate::dimension_change::broken(
            crate::dimension_change::TransitBreak::PortalLoadedOnly,
        );
        #[cfg(not(test))]
        let skip_unloaded = false;
        // `ChunkPos.rangeClosed(中心, radius / 16 + 1)`：没加载的区块。
        // `ChunkPos.rangeClosed(centre, radius / 16 + 1)`: the unloaded chunks.
        let extent = radius / 16 + 1;
        let center = target.chunk();
        let root = self.master.world_dir.clone();
        for dx in -extent..=extent {
            for dz in -extent..=extent {
                if skip_unloaded {
                    continue;
                }
                let chunk = ChunkPos::new(center.x + dx, center.z + dz);
                if self.islands.island_of_chunk_in(to, chunk).is_some() {
                    continue;
                }
                let Some(host) = self.master.host.get_mut(to) else {
                    continue;
                };
                for pos in host.unloaded_portals(root.as_deref(), chunk) {
                    if (pos.x - target.x).abs() > radius
                        || (pos.z - target.z).abs() > radius
                        || border
                            .as_ref()
                            .is_some_and(|border| !border.is_within_bounds_pos(pos))
                    {
                        continue;
                    }
                    consider(pos, Closest::Unloaded(pos));
                }
            }
        }
        best.map(|(.., which)| which)
    }

    /// 解析一次过门（`getExitPortal` 加 `createDimensionTransition`）。
    ///
    /// Resolve one portal trip (`getExitPortal` plus
    /// `createDimensionTransition`).
    pub(crate) fn resolve_nether_portal(&mut self, trip: PortalTrip) -> PortalExit {
        if !self.ensure_host(trip.to) {
            return PortalExit::Fail;
        }
        let chunk = trip.target.chunk();
        self.portal_ticket(trip.to, chunk);
        let Some(home) = self.islands.island_of_chunk_in(trip.to, chunk) else {
            return PortalExit::Wait;
        };
        if !self.islands.is_parked(home) || !self.islands.acks_handed_back(home) {
            return PortalExit::Wait;
        }
        let found = self.find_closest_portal(trip.to, trip.target);
        if let Some(Closest::Unloaded(pos)) = found {
            // 最近的门在没加载的区块里：挂票等它加载进岛，再按已加载的查一遍。
            // The closest portal is unloaded: ticket it and look again once it
            // is on an island.
            self.portal_ticket(trip.to, pos.chunk());
            return PortalExit::Wait;
        }
        let (island, rect) = if let Some(Closest::Loaded(island, pos)) = found {
            if !self.islands.is_parked(island) || !self.islands.acks_handed_back(island) {
                return PortalExit::Wait;
            }
            // 后处理 `PLACE_PORTAL_TICKET`：找到的门那里挂票。
            // The `PLACE_PORTAL_TICKET` post step at the found portal.
            self.portal_ticket(trip.to, pos.chunk());
            let state = state_in(self, island, pos);
            let axis = state.get(HORIZONTAL_AXIS);
            let rect = portal_travel::largest_rectangle_around(pos, axis, 21, Axis::Y, 21, |at| {
                state_in(self, island, at) == state
            });
            (island, rect)
        } else {
            if trip.spectator {
                return PortalExit::Fail;
            }
            // 建门要看周围 16 格：等 5 × 5 区块都在同一个岛上。
            // Building looks 16 blocks around: wait for the 5 × 5 chunks on
            // one island.
            for dx in -2..=2 {
                for dz in -2..=2 {
                    let near = ChunkPos::new(chunk.x + dx, chunk.z + dz);
                    if self.islands.island_of_chunk_in(trip.to, near) != Some(home) {
                        return PortalExit::Wait;
                    }
                }
            }
            let Some(rect) = self.build_portal(home, trip.target, trip.entry_axis) else {
                error!("Unable to create a portal, likely target out of worldborder");
                return PortalExit::Fail;
            };
            (home, rect)
        };
        let exit_state = state_in(self, island, rect.min_corner);
        let exit_axis = exit_state.try_get(HORIZONTAL_AXIS).unwrap_or(Axis::X);
        #[cfg(test)]
        let relative = if crate::dimension_change::broken(
            crate::dimension_change::TransitBreak::PortalIgnoresRelative,
        ) {
            Vec3::new(0.5, 0.0, 0.0)
        } else {
            trip.relative
        };
        #[cfg(not(test))]
        let relative = trip.relative;
        let (point, yaw) = portal_travel::exit_position(
            rect,
            exit_axis,
            trip.entry_axis,
            relative,
            trip.dimensions.0,
            trip.dimensions.1,
        );
        let region = &mut self.islands.get_mut(island).expect("在表里").region;
        let (mut level, ticks) = region.block_level();
        let world = mc_bamboo_blocks::World::new(&mut level, ticks);
        let context = CollisionContext::Entity(EntityContext {
            fall_distance: 0.0,
            bottom: point.y,
            falling_block: false,
            descending: false,
            placement: false,
            powder_snow_walkable: false,
            stands_on_lava: false,
        });
        let pos =
            portal_travel::find_collision_free_position(&world, point, trip.dimensions, context);
        PortalExit::Ready { island, pos, yaw }
    }

    /// `PortalForcer.createPortal`，在岛 `island` 上照顺序写方块。
    ///
    /// `PortalForcer.createPortal`, writing the cells in order on `island`.
    fn build_portal(
        &mut self,
        island: RegionId,
        target: BlockPos,
        axis: Axis,
    ) -> Option<FoundRectangle> {
        let region = &mut self.islands.get_mut(island)?.region;
        let (rect, effects) = {
            let (mut level, ticks) = region.block_level();
            let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
            let (writes, rect) = portal_travel::create_portal(&world, target, axis)?;
            for write in writes {
                if write.update {
                    world.set_block_and_update(write.pos, write.state);
                } else {
                    world.set_block(write.pos, write.state, 18);
                }
            }
            (rect, world.into_effects())
        };
        crate::interaction::send_effects(region, None, &effects);
        Some(rect)
    }
}
