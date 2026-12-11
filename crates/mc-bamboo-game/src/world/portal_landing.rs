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
    world_border::BlockBox,
};
use mc_bamboo_core::{Axis, BlockPos, ChunkPos, DimId, Vec3};
use mc_bamboo_data::blocks;
use mc_bamboo_world::{
    director::{RegionId, TicketOp},
    light::SectionPos,
    poi::Occupancy,
    ticket::TicketType,
};
use tracing::error;

use super::World;
use crate::{
    island::dim_of,
    portal_index::{CachedLink, CandidatePortal, LinkKey},
};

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

/// 一次过门要解析的东西。
///
/// What one portal trip resolves.
#[derive(Debug, Clone, Copy)]
pub(crate) struct PortalTrip {
    pub(crate) from: DimId,
    pub(crate) to: DimId,
    pub(crate) target: BlockPos,
    pub(crate) entry_axis: Axis,
    pub(crate) relative: Vec3,
    pub(crate) dimensions: (f32, f32),
    pub(crate) spectator: bool,
}

/// 查找阶段的中间结果：找到现成的唯一矩形、只找到了最近格（或未加载格）、或范围内无门。
enum SearchOutcome {
    Unique {
        island: RegionId,
        pos: BlockPos,
        rect: FoundRectangle,
        exit_axis: Axis,
    },
    Closest(Option<CandidatePortal>),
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

fn search_radius(to: DimId) -> i32 {
    if to == DimId::Nether { 16 } else { 128 }
}

fn dist_sqr_i64(a: BlockPos, b: BlockPos) -> i64 {
    let dx = i64::from(a.x - b.x);
    let dy = i64::from(a.y - b.y);
    let dz = i64::from(a.z - b.z);
    dx * dx + dy * dy + dz * dz
}

fn step_pos(pos: BlockPos, axis: Axis, distance: i32) -> BlockPos {
    match axis {
        Axis::X => pos.offset(distance, 0, 0),
        Axis::Y => pos.offset(0, distance, 0),
        Axis::Z => pos.offset(0, 0, distance),
    }
}

/// 从按官方扫描顺序排好的候选列表里挑出 `target` 方圆 `radius` 内最近的门（距离平方再按 y）。
fn pick_closest(
    candidates: &[CandidatePortal],
    target: BlockPos,
    radius: i32,
) -> Option<CandidatePortal> {
    let mut best: Option<(i64, i32, CandidatePortal)> = None;
    for &candidate in candidates {
        let pos = candidate.pos();
        if (pos.x - target.x).abs() > radius || (pos.z - target.z).abs() > radius {
            continue;
        }
        let distance = dist_sqr_i64(pos, target);
        if best
            .as_ref()
            .is_none_or(|&(d, y, _)| distance < d || (distance == d && pos.y < y))
        {
            best = Some((distance, pos.y, candidate));
        }
    }
    best.map(|(.., candidate)| candidate)
}

fn rect_contains(rect: FoundRectangle, axis: Axis, pos: BlockPos) -> bool {
    if pos.y < rect.min_corner.y || pos.y >= rect.min_corner.y + rect.axis2_size {
        return false;
    }
    match axis {
        Axis::X => {
            pos.z == rect.min_corner.z
                && pos.x >= rect.min_corner.x
                && pos.x < rect.min_corner.x + rect.axis1_size
        }
        Axis::Z => {
            pos.x == rect.min_corner.x
                && pos.z >= rect.min_corner.z
                && pos.z < rect.min_corner.z + rect.axis1_size
        }
        Axis::Y => false,
    }
}

fn rect_single_chunk(rect: FoundRectangle, axis: Axis) -> bool {
    let far = step_pos(rect.min_corner, axis, rect.axis1_size - 1);
    rect.min_corner.chunk() == far.chunk()
}

/// 矩形在自身平面四条边外 1 格都没有同状态方块：从矩形内任意一格跑 `largest_rectangle_around`
/// 都会得到完全相同的矩形。
fn rect_is_isolated(
    world: &World,
    island: RegionId,
    rect: FoundRectangle,
    axis: Axis,
    state: BlockState,
) -> bool {
    for up in 0..rect.axis2_size {
        let left = step_pos(rect.min_corner, axis, -1).offset(0, up, 0);
        let right = step_pos(rect.min_corner, axis, rect.axis1_size).offset(0, up, 0);
        if state_in(world, island, left) == state || state_in(world, island, right) == state {
            return false;
        }
    }
    for along in 0..rect.axis1_size {
        let bottom = step_pos(rect.min_corner, axis, along).offset(0, -1, 0);
        let top = step_pos(rect.min_corner, axis, along).offset(0, rect.axis2_size, 0);
        if state_in(world, island, bottom) == state || state_in(world, island, top) == state {
            return false;
        }
    }
    true
}

/// 判断 `pos`（属于 `rect`）是否对整个区块段 `section` 内的每一个目标点都必然在搜索半径内，
/// 且在最坏角点上也严格优于 `rect` 以外的所有候选门。
#[expect(clippy::too_many_arguments)]
fn dominates_section(
    world: &World,
    island: RegionId,
    pos: BlockPos,
    rect: FoundRectangle,
    axis: Axis,
    state: BlockState,
    section: SectionPos,
    radius: i32,
    candidates: &[CandidatePortal],
) -> bool {
    let sx0 = section.x * 16;
    let sx1 = sx0 + 15;
    let sy0 = section.y * 16;
    let sy1 = sy0 + 15;
    let sz0 = section.z * 16;
    let sz1 = sz0 + 15;
    // `pos` 到段内最远水平点的切比雪夫距离不超过 `radius`。
    if pos.x < sx1 - radius || pos.x > sx0 + radius || pos.z < sz1 - radius || pos.z > sz0 + radius
    {
        return false;
    }
    for &candidate in candidates {
        if let CandidatePortal::Loaded(cand_island, q) = candidate
            && cand_island == island
            && rect_contains(rect, axis, q)
            && state_in(world, island, q) == state
        {
            continue;
        }
        let q = candidate.pos();
        // `dist²(pos, t) - dist²(q, t)` 关于 `t` 是纯线性的，最大值一定在段盒子的这个角点上。
        // `dist²(pos, t) - dist²(q, t)` is linear in `t`, so its maximum over
        // the section box is attained at this exact corner.
        let worst = BlockPos::new(
            if q.x > pos.x { sx1 } else { sx0 },
            if q.y > pos.y { sy1 } else { sy0 },
            if q.z > pos.z { sz1 } else { sz0 },
        );
        let d_pos = dist_sqr_i64(pos, worst);
        let d_other = dist_sqr_i64(q, worst);
        if !(d_pos < d_other || (d_pos == d_other && pos.y < q.y)) {
            return false;
        }
    }
    true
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

    /// 目标维度当前的传送门综合版本号（卸载索引版本 + 各岛 POI 传送门变更计数）和世界边界盒。
    ///
    /// Current combined portal version (unloaded index version + islands'
    /// portal POI revisions) and world border box for dimension `to`.
    fn portal_version_and_border(&self, to: DimId) -> (u64, Option<BlockBox>) {
        let mut version = self
            .master
            .host
            .get(to)
            .map_or(0, |host| host.portal_index_version());
        let mut border = None;
        for island in self.islands.parked() {
            if dim_of(island.id) != to {
                continue;
            }
            version = version.wrapping_add(island.region.poi.portal_revision());
            border.get_or_insert_with(|| island.region.global.world_border.block_box());
        }
        (version, border)
    }

    /// `PortalForcer.findClosestPortalPosition`（不走链接缓存）：目标维度的 `nether_portal` POI，
    /// 方圆（下界 16、主世界 128）以内、边界内，按距离平方再按 y 取最小。已加载的区块查岛上的
    /// POI 并核对方块带水平轴；没加载的区块查宿主的传送门索引（POI 和方块一致，不读方块），
    /// 选中了要先加载。
    ///
    /// Uncached `PortalForcer.findClosestPortalPosition` over the target
    /// dimension's `nether_portal` POI.
    fn find_closest_portal_uncached(
        &mut self,
        to: DimId,
        target: BlockPos,
    ) -> Option<CandidatePortal> {
        #[cfg(test)]
        if crate::dimension_change::broken(crate::dimension_change::TransitBreak::PortalSkipsSearch)
        {
            return None;
        }
        let kind = crate::portal_index::portal_kind()?;
        let radius = search_radius(to);
        let mut best: Option<(i64, i32, CandidatePortal)> = None;
        let mut consider = |pos: BlockPos, which: CandidatePortal| {
            let distance = dist_sqr_i64(pos, target);
            if best
                .as_ref()
                .is_none_or(|&(d, y, _)| distance < d || (distance == d && pos.y < y))
            {
                best = Some((distance, pos.y, which));
            }
        };
        let mut border = None;
        for island in self.islands.parked() {
            if dim_of(island.id) != to {
                continue;
            }
            let island_border = &island.region.global.world_border;
            border.get_or_insert_with(|| island_border.block_box());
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
                    consider(pos, CandidatePortal::Loaded(island.id, pos));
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
                        || border.is_some_and(|border| !border.contains(pos))
                    {
                        continue;
                    }
                    consider(pos, CandidatePortal::Unloaded(pos));
                }
            }
        }
        best.map(|(.., which)| which)
    }

    /// 为目标区块段 `section` 扫描扩展搜索范围内的全部合法传送门并构造缓存条目。
    ///
    /// Scan all valid portals reachable from any block in `section` and build
    /// the exact cache entry.
    fn build_section_link(
        &mut self,
        to: DimId,
        section: SectionPos,
        target: BlockPos,
        border: Option<BlockBox>,
    ) -> CachedLink {
        let Some(kind) = crate::portal_index::portal_kind() else {
            return CachedLink::Empty;
        };
        let radius = search_radius(to);
        let sx0 = section.x * 16;
        let sx1 = sx0 + 15;
        let sz0 = section.z * 16;
        let sz1 = sz0 + 15;
        let min_x = sx0 - radius;
        let max_x = sx1 + radius;
        let min_z = sz0 - radius;
        let max_z = sz1 + radius;
        let mut candidates = Vec::new();
        // 段中心 `(sx0 + 8, sy0, sz0 + 8)` 与半径 `radius + 8` 的区块范围和 `target` 完全相同
        //（下界 extent=2，主世界 extent=9），因此遍历顺序与不缓存逐项一致。
        // Using the section centre with `radius + 8` visits the exact same chunk
        // range and order as an uncached query for any `target` in `section`.
        let query_center = BlockPos::new(sx0 + 8, section.y * 16, sz0 + 8);
        let query_radius = radius + 8;
        for island in self.islands.parked() {
            if dim_of(island.id) != to {
                continue;
            }
            let island_border = island.region.global.world_border.block_box();
            for record in island.region.poi.get_in_square(
                |ty| ty == kind,
                query_center,
                query_radius,
                Occupancy::Any,
            ) {
                let pos = record.pos;
                if pos.x < min_x
                    || pos.x > max_x
                    || pos.z < min_z
                    || pos.z > max_z
                    || !island_border.contains(pos)
                {
                    continue;
                }
                let state = BlockState(island.region.chunks.block(pos).unwrap_or(blocks::VOID_AIR));
                if state.has(HORIZONTAL_AXIS) {
                    candidates.push(CandidatePortal::Loaded(island.id, pos));
                }
            }
        }
        let extent = radius / 16 + 1;
        let center_chunk = ChunkPos::new(section.x, section.z);
        let root = self.master.world_dir.clone();
        for dx in -extent..=extent {
            for dz in -extent..=extent {
                let chunk = ChunkPos::new(center_chunk.x + dx, center_chunk.z + dz);
                if self.islands.island_of_chunk_in(to, chunk).is_some() {
                    continue;
                }
                let Some(host) = self.master.host.get_mut(to) else {
                    continue;
                };
                for pos in host.unloaded_portals(root.as_deref(), chunk) {
                    if pos.x < min_x
                        || pos.x > max_x
                        || pos.z < min_z
                        || pos.z > max_z
                        || border.is_some_and(|border| !border.contains(pos))
                    {
                        continue;
                    }
                    candidates.push(CandidatePortal::Unloaded(pos));
                }
            }
        }
        if candidates.is_empty() {
            return CachedLink::Empty;
        }
        if let Some(CandidatePortal::Loaded(island, pos)) =
            pick_closest(&candidates, target, radius)
            && self.islands.is_parked(island)
            && self.islands.acks_handed_back(island)
        {
            let state = state_in(self, island, pos);
            if let Some(axis) = state.try_get(HORIZONTAL_AXIS) {
                let rect =
                    portal_travel::largest_rectangle_around(pos, axis, 21, Axis::Y, 21, |at| {
                        state_in(self, island, at) == state
                    });
                if rect_single_chunk(rect, axis)
                    && rect_is_isolated(self, island, rect, axis, state)
                    && dominates_section(
                        self,
                        island,
                        pos,
                        rect,
                        axis,
                        state,
                        section,
                        radius,
                        &candidates,
                    )
                {
                    let exit_axis = state_in(self, island, rect.min_corner)
                        .try_get(HORIZONTAL_AXIS)
                        .unwrap_or(Axis::X);
                    return CachedLink::Unique {
                        island,
                        pos,
                        rect,
                        exit_axis,
                    };
                }
            }
        }
        CachedLink::Candidates(candidates)
    }

    /// 经由链接缓存查找目标门（或未命中时建条目）。
    fn find_portal_cached(&mut self, trip: PortalTrip) -> SearchOutcome {
        let (version, border) = self.portal_version_and_border(trip.to);
        let key = LinkKey {
            from: trip.from,
            section: SectionPos::of(trip.target),
            version,
        };
        let radius = search_radius(trip.to);
        if let Some(cached) = self.master.portal_links.get(trip.to, key, border) {
            return match cached {
                CachedLink::Empty => SearchOutcome::Closest(None),
                &CachedLink::Unique {
                    island,
                    pos,
                    rect,
                    exit_axis,
                } => SearchOutcome::Unique {
                    island,
                    pos,
                    rect,
                    exit_axis,
                },
                CachedLink::Candidates(candidates) => {
                    SearchOutcome::Closest(pick_closest(candidates, trip.target, radius))
                }
            };
        }
        let link = self.build_section_link(trip.to, key.section, trip.target, border);
        let outcome = match &link {
            CachedLink::Empty => SearchOutcome::Closest(None),
            &CachedLink::Unique {
                island,
                pos,
                rect,
                exit_axis,
            } => SearchOutcome::Unique {
                island,
                pos,
                rect,
                exit_axis,
            },
            CachedLink::Candidates(candidates) => {
                SearchOutcome::Closest(pick_closest(candidates, trip.target, radius))
            }
        };
        self.master.portal_links.insert(trip.to, key, border, link);
        outcome
    }

    /// 解析一次过门（`getExitPortal` 加 `createDimensionTransition`），缺省启用链接缓存。
    ///
    /// Resolve one portal trip (`getExitPortal` plus
    /// `createDimensionTransition`), using the portal link cache by default.
    pub(crate) fn resolve_nether_portal(&mut self, trip: PortalTrip) -> PortalExit {
        self.resolve_nether_portal_with_cache(trip, true)
    }

    /// 解析一次过门，可显式关闭链接缓存（供「缓存 = 不缓存」对照测试与基准使用）。
    ///
    /// Resolve one portal trip with the link cache toggled (for the
    /// cached-vs-uncached equivalence tests and microbenchmarks).
    pub(crate) fn resolve_nether_portal_with_cache(
        &mut self,
        trip: PortalTrip,
        mut use_cache: bool,
    ) -> PortalExit {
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
        #[cfg(test)]
        if crate::dimension_change::broken(crate::dimension_change::TransitBreak::PortalSkipsSearch)
            || crate::dimension_change::broken(
                crate::dimension_change::TransitBreak::PortalLoadedOnly,
            )
        {
            use_cache = false;
        }
        if !self.islands.all_parked_in(trip.to) {
            use_cache = false;
        }
        let outcome = if use_cache {
            self.find_portal_cached(trip)
        } else {
            SearchOutcome::Closest(self.find_closest_portal_uncached(trip.to, trip.target))
        };
        let (island, rect, exit_axis) = match outcome {
            SearchOutcome::Unique {
                island,
                pos,
                rect,
                exit_axis,
            } => {
                if !self.islands.is_parked(island) || !self.islands.acks_handed_back(island) {
                    return PortalExit::Wait;
                }
                if pos.chunk() != chunk {
                    self.portal_ticket(trip.to, pos.chunk());
                }
                (island, rect, exit_axis)
            }
            SearchOutcome::Closest(Some(CandidatePortal::Unloaded(pos))) => {
                // 最近的门在没加载的区块里：挂票等它加载进岛，再按已加载的查一遍。
                // The closest portal is unloaded: ticket it and look again once it
                // is on an island.
                self.portal_ticket(trip.to, pos.chunk());
                return PortalExit::Wait;
            }
            SearchOutcome::Closest(Some(CandidatePortal::Loaded(island, pos))) => {
                if !self.islands.is_parked(island) || !self.islands.acks_handed_back(island) {
                    return PortalExit::Wait;
                }
                // 后处理 `PLACE_PORTAL_TICKET`：找到的门那里挂票。
                // The `PLACE_PORTAL_TICKET` post step at the found portal.
                if pos.chunk() != chunk {
                    self.portal_ticket(trip.to, pos.chunk());
                }
                let state = state_in(self, island, pos);
                let axis = state.get(HORIZONTAL_AXIS);
                let rect =
                    portal_travel::largest_rectangle_around(pos, axis, 21, Axis::Y, 21, |at| {
                        state_in(self, island, at) == state
                    });
                let exit_axis = state_in(self, island, rect.min_corner)
                    .try_get(HORIZONTAL_AXIS)
                    .unwrap_or(Axis::X);
                (island, rect, exit_axis)
            }
            SearchOutcome::Closest(None) => {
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
                let rect = match self.build_portal(home, trip.target, trip.entry_axis) {
                    Ok(rect) => rect,
                    // 世界方块事件拒绝建门：这次不传送，和 Paper 一样。
                    // A vetoed portal cancels this trip, as in Paper.
                    Err(true) => return PortalExit::Fail,
                    Err(false) => {
                        error!("Unable to create a portal, likely target out of worldborder");
                        return PortalExit::Fail;
                    }
                };
                let exit_axis = state_in(self, home, rect.min_corner)
                    .try_get(HORIZONTAL_AXIS)
                    .unwrap_or(Axis::X);
                (home, rect, exit_axis)
            }
        };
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

    /// `PortalForcer.createPortal`，在岛 `island` 上照顺序写方块。建不了时 `Err(false)`，
    /// 世界方块事件拒绝时 `Err(true)`。
    ///
    /// `PortalForcer.createPortal`, writing the cells in order on `island`. `Err(false)` when
    /// no portal fits, `Err(true)` when a world block listener refuses it.
    fn build_portal(
        &mut self,
        island: RegionId,
        target: BlockPos,
        axis: Axis,
    ) -> Result<FoundRectangle, bool> {
        let region = &mut self.islands.get_mut(island).ok_or(false)?.region;
        let (rect, effects) = {
            let (mut level, ticks) = region.block_level();
            let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
            let (writes, rect) = portal_travel::create_portal(&world, target, axis).ok_or(false)?;
            if let Some(first) = writes.first() {
                let (mut min, mut max) = (first.pos, first.pos);
                for write in &writes {
                    min = BlockPos::new(
                        min.x.min(write.pos.x),
                        min.y.min(write.pos.y),
                        min.z.min(write.pos.z),
                    );
                    max = BlockPos::new(
                        max.x.max(write.pos.x),
                        max.y.max(write.pos.y),
                        max.z.max(write.pos.z),
                    );
                }
                let reason = mc_bamboo_blocks::block_hooks::PortalReason::NetherPair;
                if world.vetoes_portal(None, min, max, reason) {
                    return Err(true);
                }
            }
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
        Ok(rect)
    }
}
