//! 跨维度在途表（多维度设计稿 3.4）。
//!
//! 跨维度的东西全部经主控排队：
//!
//! - **玩家**「先订后搬」：岛上记下请求（[`crate::dimension_change::request`]），主控在刻尾收进
//!   在途表；源岛和目标岛都停放时原子地搬：在源岛上离开（丢视野和配对）、拆成只装他一个人的
//!   小岛、改成目标维度、并进目标岛、发重生包那一串。玩家票同时从旧维度的宿主挪到新维度的。
//!   死亡重生的重生点在别的维度时，先等那个区块加载出来，在那边找床 / 重生锚，再搬。
//! - **非玩家实体**（连同骑在它上面的整棵树）：源岛把行取出来放进离境清单，主控给目的地挂票，
//!   目的地区块加载进某个岛以后放进去；网络编号不换（全进程唯一），等太久就放回源岛。
//!
//! 刻尾的处理放在全部岛交回、拆合之前（[`World::process_transits`]）；片尾中的玩家不在任何
//! 岛上，他们的包由主控替他们收（[`super::end_landing`]）。
//!
//! The cross-dimension transit table (dimension design 3.4). Players are
//! "booked first, moved later": the island records a request, the master
//! collects it at the tick tail and, with both islands parked, moves the
//! player atomically (leave the source, split off a one-player carrier,
//! relabel it, merge it into the target island, send the respawn sequence),
//! moving the player ticket between the dimensions' hosts. A respawn whose
//! point lies in another dimension waits for that chunk, looks for the bed or
//! anchor there, then moves. Non-player entities (with their riding tree)
//! leave the source island as rows, the master tickets the destination and
//! puts them in once that chunk is loaded on an island; their network ids
//! stay (unique across the process), and after waiting too long they go back.

use mc_bamboo_blocks::entity::{EntityPersistentData, EntityRow, EntityUid};
use mc_bamboo_core::{ChunkPos, DimId, Vec3};
use mc_bamboo_plugin::{RetireReason, Scheduled, abi};
use mc_bamboo_world::{
    director::{RegionId, TicketOp},
    ticket::TicketType,
};
use tracing::warn;

use super::World;
use crate::{
    dimension_change::{DimensionTransition, TransitTarget},
    inbound::PlayerId,
    island::{dim_of, home_of},
    island_partition::SectionPos,
};

/// 在途超过这么多刻（10 秒）还没落地的：实体放回源岛，玩家的请求作废（设计稿 3.4）。
///
/// After this many ticks (10 s) in transit an entity goes back to its source
/// island and a player's request is void (design 3.4).
pub(crate) const TRANSIT_TIMEOUT: u64 = 200;

/// 实体目的地挂的传送门票的半径（官方 `Entity.placePortalTicket` 是 3）。
///
/// The radius of the portal ticket placed at an entity's destination
/// (vanilla `Entity.placePortalTicket` uses 3).
const ARRIVAL_TICKET_RADIUS: i32 = 3;

/// 一个离开了源维度的非玩家实体，连同骑在它上面的整棵树（根在第一行）和树里的玩家乘客，
/// 等目标维度落地。
///
/// A non-player entity that left its source dimension with its whole riding
/// tree (the root is the first row) and any player passengers, waiting to land
/// in the target.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Departure {
    /// 离开的岛。
    pub(crate) from: RegionId,
    /// 整棵树的行，根在第一行。
    pub(crate) rows: Vec<EntityRow>,
    pub(crate) persistent_data: EntityPersistentData,
    /// 树里的玩家乘客和他们直接骑着的载具 uid。
    ///
    /// Player passengers in the tree paired with their direct vehicle uid.
    pub(crate) players: Vec<(PlayerId, EntityUid)>,
    pub(crate) to: DimId,
    pub(crate) target: TransitTarget,
    /// 登记时的主控刻数（`director_tick`）。
    pub(crate) since: u64,
}

/// 一名等着换维度的玩家：人还在源岛上，照常收发包。
///
/// A player waiting to change dimension: still on the source island,
/// sending and receiving as usual.
#[derive(Debug, Clone)]
pub(crate) struct PlayerTransit {
    pub(crate) player: PlayerId,
    pub(crate) to: DimId,
    pub(crate) target: TransitTarget,
    pub(crate) since: u64,
    /// 这次请求来自旁观者点门。 / The request came from a spectator clicking a portal.
    pub(crate) spectator_use: bool,
    /// 出末地回世界出生点时跨刻保持的落点搜索状态机（[`crate::spawn_landing::SpawnFinder`]）。
    /// Incremental spawn search state kept across ticks for `EndReturn` to world spawn.
    pub(crate) spawn_finder: Option<crate::spawn_landing::SpawnFinder>,
    completion: Option<Scheduled>,
    /// 坐标已写入，等待视野和玩家经正常跨岛流程到达。 / Position committed, waiting for the view and player to migrate.
    awaiting_island: bool,
}

impl PlayerTransit {
    /// 旁观者点门后，先退回自己的镜头，再按实际出口维度检查过门规则。
    /// For a clicked portal, restore the camera and check the resolved dimension's rule.
    pub(super) fn can_enter_portal(&self, region: &mut crate::region::Region, to: DimId) -> bool {
        if self.spectator_use {
            crate::camera::set_camera(region, self.player, None);
            return crate::nether_portal::allowed_to_enter(region, to);
        }
        true
    }

    /// 出口为空时给点门的旁观者回提示。 / Report a missing exit to the spectator who clicked.
    pub(super) fn missing_portal(&self, region: &mut crate::region::Region) -> Landing {
        if self.spectator_use {
            crate::interaction::spectator_portal_failed(region, self.player);
        }
        Landing::Done
    }
}

/// 主控独占的在途表。
///
/// The master's transit table.
#[derive(Debug, Default)]
pub(crate) struct Transits {
    /// 离开了源岛、还没落地的实体。
    ///
    /// Entities that left their island and have not landed yet.
    pub(crate) departures: Vec<Departure>,
    /// 等着换维度的玩家，按登记顺序。
    ///
    /// Players waiting to change dimension, in registration order.
    pub(crate) players: Vec<PlayerTransit>,
    /// 等着整件搬走的 `teleport`。 / `teleport` requests waiting to move as a whole.
    pub(crate) convoys: Vec<super::convoy::Convoy>,
    /// 片尾中的玩家（[`super::end_landing`]）。
    ///
    /// Players watching the credits ([`super::end_landing`]).
    pub(crate) credits: super::end_landing::EndCredits,
}

impl Transits {
    /// 在途表是空的（平时一直是空的，刻尾的钩子据此什么都不做）。
    ///
    /// Whether nothing is in transit (the usual case; the tick-tail hook then
    /// does nothing).
    pub(crate) fn is_empty(&self) -> bool {
        self.departures.is_empty() && self.players.is_empty() && self.convoys.is_empty()
    }
}

/// 落地一条在途的结果。
///
/// The outcome of landing one transit.
pub(super) enum Landing {
    /// 落地了，或者作废了：从表里拿掉。
    Done,
    /// 事件否决 / Refused by a listener.
    Refused,
    /// 还要等（岛不在主控手里、目的地没加载）。
    Wait,
}

impl crate::world::Master {
    /// 玩家换维度的统一入口（设计稿第 6 节）：登记一条在途，玩家留在源岛上；同一名玩家已经
    /// 在途时以新的为准。落地在刻尾（[`World::process_transits`]）。
    ///
    /// The single entry for a player changing dimension (design section 6):
    /// register a transit and keep the player on the source island; a newer
    /// request for the same player replaces the older. Landing happens at the
    /// tick tail ([`World::process_transits`]).
    pub(crate) fn request_player_transit(
        &mut self,
        player: PlayerId,
        to: DimId,
        target: TransitTarget,
        spectator_use: bool,
    ) {
        self.replace_player_transit(player, to, target, spectator_use, None);
    }

    fn replace_player_transit(
        &mut self,
        player: PlayerId,
        to: DimId,
        target: TransitTarget,
        spectator_use: bool,
        completion: Option<Scheduled>,
    ) {
        self.cancel_player_transit(player, RetireReason::Replaced);
        let since = self.director_tick;
        let transits = &mut self.dim_transits.players;

        transits.push(PlayerTransit {
            player,
            to,
            target,
            since,
            spectator_use,
            spawn_finder: None,
            completion,
            awaiting_island: false,
        });
    }

    /// 收下离境实体（岛交回以后由刻尾收走）。
    ///
    /// Take departed entities (collected at the tick tail after hand-back).
    pub(crate) fn accept_departures(&mut self, departures: impl IntoIterator<Item = Departure>) {
        for departure in departures {
            for row in &departure.rows {
                self.pearl_tickets.depart(row.public.uid);
            }
            self.dim_transits.departures.push(departure);
        }
    }

    /// 一名玩家下线、死了或者先去了别处：他的在途作废。
    ///
    /// A player left, died or went elsewhere first: their transit is void.
    pub(crate) fn cancel_player_transit(&mut self, player: PlayerId, reason: RetireReason) {
        if let Some(index) = self
            .dim_transits
            .players
            .iter()
            .position(|t| t.player == player)
        {
            let old = self.dim_transits.players.remove(index);
            self.finish_teleport(old.completion, Some(reason));
        }
    }
    /// `missed` 是没能到达的原因。 / `missed` is why the player never arrived.
    pub(super) fn finish_teleport(
        &mut self,
        completion: Option<Scheduled>,
        missed: Option<RetireReason>,
    ) {
        if let Some(mut task) = completion {
            if let Some(reason) = missed {
                task.target = mc_bamboo_plugin::Target::Retired(reason);
            }
            self.global
                .plugin_timers
                .insert(self.global.time().0.saturating_add(1), task);
        }
    }
}

impl World {
    /// 刻尾处理在途表（设计稿 3.4）：全部岛交回之后、拆合之前。先收走停放着的岛上记下的请求
    /// 和离境实体，再逐条落地；平时什么都没有，只是几次判空。
    ///
    /// The tick-tail step for the transit table (design 3.4): after every
    /// hand-back, before structural changes. Collect the requests and
    /// departures recorded on parked islands, then land each; normally there
    /// is nothing and this is a few emptiness checks.
    pub(super) fn process_transits(&mut self) {
        self.collect_pearl_events();
        self.restore_saved_pearls();
        self.check_pearl_end_returns();
        self.land_entity_pearl_hits();
        self.collect_dimension_requests();
        self.collect_convoys();
        self.release_pending_pois();
        self.land_end_credits();
        if self.master.dim_transits.is_empty() {
            self.land_pearl_hits();
            return;
        }
        let now = self.master.director_tick;
        let players = std::mem::take(&mut self.master.dim_transits.players);
        let mut waiting = Vec::new();
        for mut transit in players {
            match self.land_player(&mut transit) {
                Landing::Done | Landing::Refused => {
                    let online = self.islands.island_of_player(transit.player).is_some();
                    let reason = if online {
                        RetireReason::Refused
                    } else {
                        RetireReason::Offline
                    };
                    self.master
                        .finish_teleport(transit.completion, Some(reason))
                }
                // 世界出生点的落点搜索已经开始、在等 `SPAWN_SEARCH` 票的区块：官方
                // `adjustSpawnLocation` 用 `managedBlock` 一直等到搜索完成，没有超时，这里也不作废。
                // A world-spawn search already waiting on its `SPAWN_SEARCH` chunk:
                // vanilla `adjustSpawnLocation` blocks in `managedBlock` until the
                // search completes, with no timeout, so it is not voided here.
                Landing::Wait
                    if transit.spawn_finder.is_none()
                        && now.saturating_sub(transit.since) > TRANSIT_TIMEOUT =>
                {
                    self.master
                        .finish_teleport(transit.completion, Some(RetireReason::TimedOut));
                    warn!(
                        player = transit.player.0,
                        to = %transit.to,
                        "a dimension change waited too long and is dropped"
                    );
                }
                Landing::Wait => waiting.push(transit),
            }
        }
        // 落地时登记的新请求（重生找不到床、改去世界出生点）排在后面。
        // Requests registered while landing (a respawn falling back to the
        // world spawn) go after.
        waiting.append(&mut self.master.dim_transits.players);
        self.master.dim_transits.players = waiting;
        self.land_convoys();
        // 入站传送命令先于实体刻的命中，珍珠用玩家抵达后的朝向和位置。
        // Inbound teleports precede entity impacts. Use the player's resulting pose.
        self.land_pearl_hits();

        let departures = std::mem::take(&mut self.master.dim_transits.departures);
        let mut waiting = Vec::new();
        for departure in departures {
            if let Some(departure) = self.land_departure(departure, now) {
                waiting.push(departure);
            }
        }
        waiting.append(&mut self.master.dim_transits.departures);
        self.master.dim_transits.departures = waiting;
    }

    /// 收走停放着的岛上记下的换维度请求和离境实体。
    ///
    /// Collect the dimension-change requests and departures recorded on parked
    /// islands.
    fn collect_dimension_requests(&mut self) {
        let mut requests = Vec::new();
        let mut departures = Vec::new();
        let since = self.master.director_tick;
        for island in self.islands.parked_mut() {
            let region = &mut island.region;
            self.master
                .pending_poi_releases
                .append(&mut region.remote_poi_releases);
            if !region.dimension_requests.is_empty() {
                requests.append(&mut region.dimension_requests);
            }
            if !region.dimension_departures.is_empty() {
                for entry in region.dimension_departures.drain(..) {
                    departures.push(Departure {
                        from: island.id,
                        rows: entry.rows,
                        persistent_data: entry.persistent_data,
                        players: entry.players,
                        to: entry.to,
                        target: entry.target,
                        since,
                    });
                }
            }
        }
        for request in requests {
            self.master.replace_player_transit(
                request.player,
                request.to,
                request.target,
                request.spectator_use,
                request.completion,
            );
        }
        self.master.accept_departures(departures);
    }

    fn release_pending_pois(&mut self) {
        if self.master.pending_poi_releases.is_empty() {
            return;
        }
        let mut waiting = Vec::new();
        for poi in std::mem::take(&mut self.master.pending_poi_releases) {
            let chunk = poi.pos.chunk();
            if let Some(owner) = self.islands.island_of_chunk_in(poi.dimension, chunk)
                && let Some(island) = self.islands.get_mut(owner)
            {
                let store = &mut island.region.poi;
                if store.exists(poi.pos, |kind| poi.matches(kind)) {
                    store.release(poi.pos);
                }
            } else if self.ensure_host(poi.dimension)
                && self
                    .master
                    .host
                    .get(poi.dimension)
                    .is_some_and(|host| host.has_column_for_poi(chunk))
            {
                // 票只覆盖目标列；交付后重查类型，防止等待期间方块被替换。
                // Load just the target column and recheck its type after delivery.
                self.apply_ticket_ops_in(
                    poi.dimension,
                    [TicketOp::WithRadius {
                        ty: TicketType::Unknown,
                        pos: chunk,
                        radius: 0,
                        add: true,
                    }],
                );
                waiting.push(poi);
            }
        }
        self.master.pending_poi_releases = waiting;
    }

    /// 落地一名玩家的在途。
    ///
    /// Land one player's transit.
    fn land_player(&mut self, transit: &mut PlayerTransit) -> Landing {
        let id = transit.player;
        let Some(from) = self.islands.island_of_player(id) else {
            // 下线了。 / Gone.
            return Landing::Done;
        };
        if !self.islands.is_parked(from) || !self.islands.acks_handed_back(from) {
            return Landing::Wait;
        }
        match transit.target {
            TransitTarget::Exact(transition) => {
                let DimensionTransition {
                    pos, yaw, pitch, ..
                } = transition;
                // 等的时候死了：这条作废（设计稿 3.4）。 / Died while waiting: void.
                let dead = self
                    .islands
                    .get(from)
                    .and_then(|island| island.region.players.get(&id))
                    .is_none_or(|player| player.dead);
                if dead {
                    return Landing::Done;
                }
                if transit.awaiting_island {
                    let chunk = ChunkPos::containing(pos.x, pos.z);
                    let r = &self.islands.get(from).expect("岛已交回").region;
                    if r.dim != transit.to || r.players[&id].chunk_pos() != chunk {
                        return Landing::Refused;
                    }
                    if !r.chunks.is_loaded(chunk)
                        || self
                            .islands
                            .island_of_chunk_in(transit.to, chunk)
                            .is_some_and(|owner| owner != from)
                    {
                        return Landing::Wait;
                    }
                    self.master.finish_teleport(transit.completion.take(), None);
                    return Landing::Done;
                }
                if dim_of(from) == transit.to {
                    // 同一个维度：插件的 `request_teleport`，和 `/tp` 走同一条路。跨维度的请求
                    // 等的时候人自己到了那边，也从这里落地。
                    // The same dimension: a plugin's `request_teleport`, on the road `/tp`
                    // takes. A request across dimensions also lands here when the player got
                    // there on their own while it waited.
                    let region = &mut self.islands.get_mut(from).expect("在表里").region;
                    if !crate::command::teleport_player(
                        region,
                        id,
                        pos,
                        yaw,
                        pitch,
                        transition.cause,
                    ) {
                        return Landing::Refused;
                    }
                    if transit.completion.is_some() {
                        transit.awaiting_island = true;
                        return Landing::Wait;
                    }
                    return Landing::Done;
                }
                let landing = self.move_player_to(from, id, transit.to, transition);
                // 精确落点来自 `ServerPlayer.teleportTo`（`/tp`、旁观换镜头）：传送成功之后
                // `resetFlyingTicks`。传送门、重生那几种走 `teleport`，不清。
                // Exact landings come from `ServerPlayer.teleportTo` (`/tp`, a spectator's
                // camera switch), which calls `resetFlyingTicks` once the teleport succeeds.
                // Portals and respawns go through `teleport` and do not.
                if matches!(landing, Landing::Done)
                    && let Some(island) = self.islands.island_of_player(id)
                    && let Some(player) = self
                        .islands
                        .get_mut(island)
                        .and_then(|island| island.region.players.get_mut(&id))
                {
                    player.motion.reset_flying_ticks();
                    if transit.completion.is_some() && player.dim == transit.to {
                        transit.awaiting_island = true;
                        return Landing::Wait;
                    }
                }
                landing
            }
            TransitTarget::EndGateway { entry } => {
                self.land_player_through_gateway(from, transit, entry, None)
            }
            TransitTarget::RiddenEndGateway { entry, vehicle } => {
                self.land_player_through_gateway(from, transit, entry, Some(vehicle))
            }
            TransitTarget::Respawn { missing } => self.land_respawn(from, id, transit.to, missing),
            TransitTarget::RespawnAt(spot) => self.land_respawn_at(from, id, transit.to, spot),
            TransitTarget::EndPlatform => self.land_player_on_end_platform(from, transit),
            TransitTarget::EndReturn => self.land_player_end_return(from, transit),
            TransitTarget::Credits => self.enter_credits(from, id),
            TransitTarget::NetherPortal {
                pos,
                axis,
                relative,
            } => self.land_player_through_portal(from, transit, pos, axis, relative),
        }
    }

    fn land_player_through_gateway(
        &mut self,
        from: RegionId,
        transit: &PlayerTransit,
        entry: mc_bamboo_core::BlockPos,
        vehicle: Option<mc_bamboo_blocks::entity::EntityUid>,
    ) -> Landing {
        use super::portal_landing::PortalExit;
        let id = transit.player;
        let dim = transit.to;

        if self
            .islands
            .get(from)
            .and_then(|island| island.region.players.get(&id))
            .is_none_or(|player| player.dead)
        {
            return Landing::Done;
        }
        match self.resolve_end_gateway(dim, entry) {
            PortalExit::Wait => Landing::Wait,
            PortalExit::Fail => {
                let region = &mut self.islands.get_mut(from).expect("源岛已停放").region;
                transit.missing_portal(region)
            }
            PortalExit::Ready { pos, .. } => {
                let Some(from) = self.islands.island_of_player(id) else {
                    return Landing::Done;
                };
                if !self.islands.is_parked(from) || !self.islands.acks_handed_back(from) {
                    return Landing::Wait;
                }
                let region = &mut self.islands.get_mut(from).expect("玩家岛已停放").region;
                if region.dim != dim || !transit.can_enter_portal(region, dim) {
                    return Landing::Done;
                }
                if let Some(vehicle) = vehicle {
                    let root = region
                        .players
                        .get(&id)
                        .and_then(|player| player.riding.vehicle)
                        .map(|mount| crate::riding::root_vehicle(region, mount));
                    if root == Some(vehicle) {
                        crate::end_gateway::teleport_riding_tree(region, vehicle, pos);
                    }
                    return Landing::Done;
                }
                if crate::plugin::refuses_teleport(region, id, dim, pos, abi::TELEPORT_BY_PORTAL) {
                    return Landing::Refused;
                }
                crate::riding::remove_vehicle(region, id);
                if let Some(player) = region.players.get_mut(&id) {
                    crate::movement::teleport_through_gateway(
                        player,
                        &mut region.links,
                        &mut region.player_grid,
                        region.tick,
                        pos,
                    );
                }
                Landing::Done
            }
        }
    }

    /// 落地一名过下界传送门的玩家：解析出口（找门 / 建门），搬过去，朝向加上出口的转角，
    /// 再放过门音效（`PLAY_PORTAL_SOUND`：只发给他本人的 `LevelEvent 1032`）。
    ///
    /// Land a player through a nether portal: resolve the exit, move them,
    /// add the exit turn to their yaw and play the portal sound (a
    /// `LevelEvent 1032` to that player only).
    fn land_player_through_portal(
        &mut self,
        from: RegionId,
        transit: &PlayerTransit,
        target: mc_bamboo_core::BlockPos,
        entry_axis: mc_bamboo_core::Axis,
        relative: Vec3,
    ) -> Landing {
        let spectator_use = transit.spectator_use;
        let id = transit.player;
        let to = transit.to;
        let Some(player) = self
            .islands
            .get(from)
            .and_then(|island| island.region.players.get(&id))
        else {
            return Landing::Done;
        };
        if player.dead {
            return Landing::Done;
        }
        let bounds = player.bounding_box();
        let trip = super::portal_landing::PortalTrip {
            from: dim_of(from),
            to,
            target,
            entry_axis,
            relative,
            dimensions: (
                (bounds.max_x - bounds.min_x) as f32,
                (bounds.max_y - bounds.min_y) as f32,
            ),
            spectator: spectator_use
                || player.game_mode == mc_bamboo_protocol::packet::play::GameMode::Spectator,
        };
        match self.resolve_nether_portal(trip) {
            super::portal_landing::PortalExit::Wait => Landing::Wait,
            super::portal_landing::PortalExit::Fail => {
                let region = &mut self.islands.get_mut(from).expect("源岛已停放").region;
                transit.missing_portal(region)
            }
            super::portal_landing::PortalExit::Ready { pos, yaw: turn, .. } => {
                let region = &mut self.islands.get_mut(from).expect("源岛已停放").region;
                if !transit.can_enter_portal(region, to) {
                    return Landing::Done;
                }
                let landing = self.move_player_to(
                    from,
                    id,
                    to,
                    DimensionTransition::nether_portal(pos, turn),
                );
                if matches!(landing, Landing::Done)
                    && let Some(island) = self.islands.island_of_player(id)
                {
                    let region = &mut self.islands.get_mut(island).expect("在表里").region;
                    region.links.send(
                        id,
                        &mc_bamboo_protocol::packet::play::LevelEvent {
                            event: 1032,
                            pos: mc_bamboo_core::BlockPos::new(0, 0, 0),
                            data: 0,
                            global: false,
                        },
                    );
                }
                landing
            }
        }
    }

    /// 把玩家 `id` 从岛 `from` 搬进维度 `to` 的 `pos`（离开、拆小岛、改维度、并进、到达）。
    /// 目标岛不在主控手里时等。
    ///
    /// Move player `id` from island `from` to `pos` in dimension `to` (leave,
    /// split a carrier, relabel, merge, arrive). Waits while the target island
    /// is away.
    pub(super) fn move_player_to(
        &mut self,
        from: RegionId,
        id: PlayerId,
        to: DimId,
        transition: DimensionTransition,
    ) -> Landing {
        let pos = transition.pos;
        let chunk = ChunkPos::containing(pos.x, pos.z);
        if !self.ensure_host(to) {
            warn!(player = id.0, %to, "the target dimension could not be built; the dimension change is dropped");
            return Landing::Done;
        }
        let Some(target) = self.usable_island_for(to, chunk) else {
            return Landing::Wait;
        };
        let from_dim = dim_of(from);
        if !transition.checked_teleport
            && let Some(island) = self.islands.get_mut(from)
            && crate::plugin::refuses_teleport(&mut island.region, id, to, pos, transition.cause)
        {
            return Landing::Refused;
        }
        if !self.reserve_transit_uuid(from, id, to) {
            return Landing::Wait;
        }
        // 先在新维度挂票（内联执行器时区块当场交付，分区器可能因此给出别的岛），再撤旧维度的。
        // Ticket the new dimension first (an inline executor delivers at once
        // and the partitioner may name another island), then drop the old one.
        self.retarget_player_ticket(id, from_dim, to, chunk);
        let target = self.usable_island_for(to, chunk).unwrap_or(target);
        // 挂票会照做拆合：玩家可能被拆到了别的岛上。
        // Ticketing settles structural changes: the player may be on another
        // island now.
        let Some(from) = self.islands.island_of_player(id) else {
            return Landing::Done;
        };
        self.carry_player(from, target, id, chunk);
        let region = &mut self.islands.get_mut(target).expect("刚并进去").region;
        crate::dimension_change::arrive(region, id, from_dim, transition);
        Landing::Done
    }

    /// 维度 `dim` 里拿得到、能放人的岛：区块 `chunk` 已经加载在哪个岛上就是那个，否则按分区器，
    /// 再否则是这个维度的家岛。不在主控手里、回执没交回、建不出来时是 `None`。
    ///
    /// The island of `dim` that can take a player now: the one holding
    /// `chunk` if loaded, else the partitioner's, else the dimension's home.
    /// `None` while it is away, has acks out or cannot be created.
    pub(super) fn usable_island_for(&mut self, dim: DimId, chunk: ChunkPos) -> Option<RegionId> {
        let target = self
            .islands
            .island_of_chunk_in(dim, chunk)
            .or_else(|| {
                self.master
                    .host
                    .get_mut(dim)
                    .and_then(|host| host.island_of(chunk))
            })
            .unwrap_or(home_of(dim));
        let usable = self.islands.can_ensure(target)
            && (!self.islands.contains(target) || self.islands.acks_handed_back(target));
        usable.then_some(target)
    }

    pub(super) fn reserve_transit_uuid(&mut self, from: RegionId, id: PlayerId, to: DimId) -> bool {
        if dim_of(from) == to {
            return true;
        }
        let Some(uuid) = self
            .islands
            .get(from)
            .and_then(|island| island.region.players.get(&id))
            .map(|player| player.uuid)
        else {
            return false;
        };
        self.reserve_player_uuid(to, id, uuid)
    }

    /// 把玩家从岛 `from` 原子地搬进（可能是别的维度的）岛 `to`：在源岛上离开，拆出只装他一个人
    /// 的小岛（不带区块），改成目标维度，并进目标岛。不发到达的包。
    ///
    /// Atomically move a player from island `from` into island `to`, possibly
    /// of another dimension: leave on the source, split off a one-player
    /// carrier (no chunks), relabel it and merge it into the target. No
    /// arrival packets.
    pub(super) fn carry_player(
        &mut self,
        from: RegionId,
        to: RegionId,
        id: PlayerId,
        chunk: ChunkPos,
    ) {
        let to_dim = dim_of(to);
        let origin = self.master.host.get(to_dim).map_or_else(
            || SectionPos::of(chunk),
            |host| host.island_origin(to, chunk),
        );
        let source = self.islands.get_mut(from).expect("在表里");
        crate::dimension_change::depart(&mut source.region, id);
        let random = source.region.derive_island_random(0, SectionPos::of(chunk));
        let mut carrier = source
            .split_off_island_boxed(
                to,
                &std::collections::BTreeSet::new(),
                &std::collections::BTreeSet::from([id]),
                random,
            )
            .unwrap_or_else(|_| panic!("tick 边界上搬不走玩家 {id:?}"));
        // 小岛里只有这名玩家（没有区块、没有实体）：改成目标维度，区块表和 POI 表按目标维度的
        // 高度和天空光重建，才能并进目标维度的岛。
        // The carrier holds only this player (no chunks, no entities):
        // relabel it to the target dimension, rebuilding its chunk and POI
        // tables at that dimension's height and sky light so it can merge.
        crate::island::relabel_dimension(&mut carrier.region, to_dim);
        let target = self.islands.ensure(to, origin);
        let delta = target.region.tick.game_time() - carrier.region.tick.game_time();
        target.absorb_island_boxed(carrier, delta);
    }

    /// 落地一次跨维度的死亡重生（`PlayerList.respawn`）：玩家自己的重生点在维度 `to` 时先给那个
    /// 区块挂票、等它加载进某个岛，在那个岛上找床 / 重生锚（锚扣充能），找到就把玩家搬过去
    /// 重生；找不到（或者本来就没有）用世界出生点，世界出生点在玩家现在的维度时就地重生，否则
    /// 搬到世界出生点所在的维度再重生。玩家等的时候一直是死的，客户端停在死亡界面。
    ///
    /// Land a respawn across dimensions (`PlayerList.respawn`). With the
    /// player's own point in `to`, ticket that chunk and wait until it is
    /// loaded on an island, look for the bed / anchor there (spending a
    /// charge) and move the player there to respawn. Otherwise (or when there
    /// is none) use the world spawn: respawn in place when it is in the
    /// player's dimension, else move to its dimension first. The player stays
    /// dead meanwhile and the client stays on the death screen.
    fn land_respawn(&mut self, from: RegionId, id: PlayerId, to: DimId, missing: bool) -> Landing {
        let Some(player) = self
            .islands
            .get(from)
            .and_then(|island| island.region.players.get(&id))
        else {
            return Landing::Done;
        };
        if !player.dead {
            return Landing::Done;
        }
        let personal = player.respawn.filter(|spawn| spawn.dim == to && !missing);
        let forced = player.respawn_forced;
        let mut missing = missing;
        if let Some(spawn) = personal {
            if !self.ensure_host(to) {
                return Landing::Done;
            }
            let chunk = spawn.pos.chunk();
            // `PlayerSpawn` 票（20 刻超时）把重生点的区块拉起来，等的每一刻续一次。
            // A `PlayerSpawn` ticket (20-tick timeout) loads the respawn
            // point's chunk, renewed every tick while waiting.
            self.apply_ticket_ops_in(
                to,
                [TicketOp::WithRadius {
                    ty: TicketType::PlayerSpawn,
                    pos: chunk,
                    radius: 1,
                    add: true,
                }],
            );
            let Some(target) = self.islands.island_of_chunk_in(to, chunk) else {
                return Landing::Wait;
            };
            if !self.islands.acks_handed_back(target) {
                return Landing::Wait;
            }
            let Some(from) = self.islands.island_of_player(id) else {
                return Landing::Done;
            };
            if !self.islands.is_parked(from) || !self.islands.acks_handed_back(from) {
                return Landing::Wait;
            }
            let region = &mut self.islands.get_mut(target).expect("在表里").region;
            if super::end_landing::find_respawn_keeping_charge(region, spawn, forced).is_some() {
                if !self.reserve_transit_uuid(from, id, to) {
                    return Landing::Wait;
                }
                let region = &mut self.islands.get_mut(target).expect("在表里").region;
                let spot = crate::player_respawn::resolve_personal(region, spawn, forced)
                    .expect("同一落点已核对");
                let chunk = ChunkPos::containing(spot.position.x, spot.position.z);
                let from_dim = dim_of(from);
                self.drop_carried_items(from, id);
                self.carry_player(from, target, id, chunk);
                let region = &mut self.islands.get_mut(target).expect("刚并进去").region;
                crate::player_respawn::respawn_resolved(region, id, Some(spot), false);
                self.retarget_player_ticket(id, from_dim, to, chunk);
                return Landing::Done;
            }
            missing = true;
            let region = &mut self.islands.get_mut(from).expect("在表里").region;
            if let Some(player) = region.players.get_mut(&id) {
                player.respawn = None;
            }
        }
        let Some(from) = self.islands.island_of_player(id) else {
            return Landing::Done;
        };
        let world_spawn = self.master.global.state().spawn;
        if world_spawn.dim == dim_of(from) {
            // 世界出生点在玩家现在的维度：就地重生（落点在别的岛时照旧由 `relocate_players` 搬）。
            // The world spawn is in the player's dimension: respawn in place
            // (a landing on another island is moved by `relocate_players` as before).
            let region = &mut self.islands.get_mut(from).expect("在表里").region;
            crate::player_respawn::respawn_resolved(region, id, None, missing);
            return Landing::Done;
        }
        if world_spawn.dim != to {
            // 重生点失效、世界出生点在第三个维度：改去那里。
            // The point broke and the world spawn is in a third dimension: go there.
            self.master.request_player_transit(
                id,
                world_spawn.dim,
                TransitTarget::Respawn { missing },
                false,
            );
            return Landing::Done;
        }
        let chunk = world_spawn.pos.chunk();
        if !self.ensure_host(to) {
            return Landing::Done;
        }
        let Some(target) = self.usable_island_for(to, chunk) else {
            return Landing::Wait;
        };
        let from_dim = dim_of(from);
        self.retarget_player_ticket(id, from_dim, to, chunk);
        let target = self.usable_island_for(to, chunk).unwrap_or(target);
        let Some(from) = self.islands.island_of_player(id) else {
            return Landing::Done;
        };
        if !self.reserve_transit_uuid(from, id, to) {
            return Landing::Wait;
        }
        self.drop_carried_items(from, id);
        self.carry_player(from, target, id, chunk);
        let region = &mut self.islands.get_mut(target).expect("刚并进去").region;
        crate::player_respawn::respawn_resolved(region, id, None, missing);
        self.publish_player_demand();
        Landing::Done
    }

    /// 等插件指定的那个区块加载进某个岛，把死着的人搬过去重生。
    /// Wait until the chunk a plugin chose is loaded on an island, then move the dead player there
    /// and respawn them.
    fn land_respawn_at(
        &mut self,
        from: RegionId,
        id: PlayerId,
        to: DimId,
        spot: DimensionTransition,
    ) -> Landing {
        let dead = self
            .islands
            .get(from)
            .and_then(|island| island.region.players.get(&id))
            .is_some_and(|player| player.dead);
        if !dead || !self.ensure_host(to) {
            return Landing::Done;
        }
        let chunk = ChunkPos::containing(spot.pos.x, spot.pos.z);
        self.apply_ticket_ops_in(
            to,
            [TicketOp::WithRadius {
                ty: TicketType::PlayerSpawn,
                pos: chunk,
                radius: 1,
                add: true,
            }],
        );
        let Some(target) = self.islands.island_of_chunk_in(to, chunk) else {
            return Landing::Wait;
        };
        // 挂票可能把岛并了，人在哪儿要重新问。
        // The ticket may have merged islands, so look the player up again.
        let Some(from) = self.islands.island_of_player(id) else {
            return Landing::Done;
        };
        if !self.islands.acks_handed_back(target)
            || !self.islands.is_parked(from)
            || !self.islands.acks_handed_back(from)
            || !self.reserve_transit_uuid(from, id, to)
        {
            return Landing::Wait;
        }
        self.drop_carried_items(from, id);
        self.carry_player(from, target, id, chunk);
        let region = &mut self.islands.get_mut(target).expect("刚并进去").region;
        crate::player_respawn::respawn_chosen(region, id, spot);
        self.retarget_player_ticket(id, dim_of(from), to, chunk);
        Landing::Done
    }

    /// 重生前旧玩家被移除（`Player.remove`）：光标、合成格和开着的菜单里的东西掉在死亡地点，
    /// 要在搬走之前、在死时所在的岛上做。
    ///
    /// The old player is removed before respawning (`Player.remove`): the
    /// cursor, crafting grid and open menu drop at the death spot, on the
    /// island where the player died, before the move.
    fn drop_carried_items(&mut self, from: RegionId, id: PlayerId) {
        if let Some(island) = self.islands.get_mut(from) {
            crate::menu::on_removed(&mut island.region, id);
        }
    }

    /// 玩家票从维度 `from` 的宿主挪到维度 `to` 的宿主（`chunk` 处）：先挂新的，再撤旧的。
    ///
    /// Move the player ticket from `from`'s host to `to`'s host at `chunk`:
    /// the new one first, then drop the old.
    pub(super) fn retarget_player_ticket(
        &mut self,
        id: PlayerId,
        from: DimId,
        to: DimId,
        chunk: ChunkPos,
    ) {
        self.apply_player_ticket_ops_in(
            to,
            vec![TicketOp::PlayerMoved {
                id: u64::from(id.0 as u32),
                to: Some(chunk),
            }],
        );
        #[cfg(test)]
        let keep_old =
            crate::dimension_change::broken(crate::dimension_change::TransitBreak::KeepOldTicket);
        #[cfg(not(test))]
        let keep_old = false;
        if from != to && !keep_old {
            self.master.player_directions.remove(&id);
            self.apply_player_ticket_ops_in(
                from,
                vec![TicketOp::PlayerMoved {
                    id: u64::from(id.0 as u32),
                    to: None,
                }],
            );
        }
        self.master.transit.remove(&id);
        self.publish_player_demand();
    }

    /// 玩家票的操作交给维度 `dim` 的宿主，同时记票中心。
    ///
    /// Hand player ticket operations to `dim`'s host, recording the centres.
    pub(super) fn apply_player_ticket_ops_in(&mut self, dim: DimId, ops: Vec<TicketOp>) {
        self.note_ticket_centers(dim, &ops);
        self.apply_player_ticket_ops(dim, ops);
    }

    /// 离境载具带着的玩家乘客里，所有还在线的人所在的岛是否都已停放并交回回执。
    ///
    /// Whether every still-online player passenger's current island is parked
    /// with acks handed back.
    fn ready_to_move_passengers(&self, players: &[(PlayerId, EntityUid)]) -> bool {
        players.iter().all(|&(id, _)| {
            let Some(from) = self.islands.island_of_player(id) else {
                return true;
            };
            self.islands.is_parked(from) && self.islands.acks_handed_back(from)
        })
    }

    /// 把跟着载具一起换维度的玩家乘客搬到目标维度的 `pos`（`turn_yaw` 为相对转角，
    /// 否则按 `exact_rot`），返回成功到位的 `(玩家, 直接载具)` 列表。
    ///
    /// Move player passengers travelling with a vehicle into `to` at `pos`
    /// (relative yaw turn when `turn_yaw` is set, otherwise `exact_rot`),
    /// returning the `(player, direct_vehicle)` pairs that landed.
    fn move_departure_players(
        &mut self,
        players: &[(PlayerId, EntityUid)],
        to: DimId,
        pos: Vec3,
        turn_yaw: Option<f32>,
        exact_rot: Option<(f32, f32)>,
        cause: u32,
    ) -> Vec<(PlayerId, EntityUid)> {
        let mut moved = Vec::new();
        for &(id, vehicle) in players {
            let Some(from) = self.islands.island_of_player(id) else {
                continue;
            };
            let Some((dead, old_yaw, old_pitch)) = self
                .islands
                .get(from)
                .and_then(|island| island.region.players.get(&id))
                .map(|player| (player.dead, player.yaw, player.pitch))
            else {
                continue;
            };
            if dead {
                continue;
            }
            let (yaw, pitch) = if let Some(turn) = turn_yaw {
                (old_yaw + turn, old_pitch)
            } else if let Some(rot) = exact_rot {
                rot
            } else {
                (old_yaw, old_pitch)
            };
            if dim_of(from) == to {
                let region = &mut self.islands.get_mut(from).expect("在表里").region;
                if crate::command::snap_player(region, id, pos, yaw, pitch, cause) {
                    moved.push((id, vehicle));
                }
                continue;
            }
            let transition = match turn_yaw {
                Some(turn) => DimensionTransition::nether_portal(pos, turn),
                None => DimensionTransition::absolute(pos, yaw, pitch).caused_by(cause),
            };
            if matches!(self.move_player_to(from, id, to, transition), Landing::Done) {
                self.master
                    .cancel_player_transit(id, RetireReason::Replaced);
                if turn_yaw.is_some()
                    && let Some(island) = self.islands.island_of_player(id)
                {
                    let region = &mut self.islands.get_mut(island).expect("在表里").region;
                    region.links.send(
                        id,
                        &mc_bamboo_protocol::packet::play::LevelEvent {
                            event: 1032,
                            pos: mc_bamboo_core::BlockPos::new(0, 0, 0),
                            data: 0,
                            global: false,
                        },
                    );
                }
                moved.push((id, vehicle));
            }
        }
        moved
    }

    /// 落地一个离境实体；还要等时原样还回来。
    ///
    /// Land one departed entity; hands it back while it must wait.
    fn land_departure(&mut self, departure: Departure, now: u64) -> Option<Departure> {
        if let TransitTarget::NetherPortal {
            pos,
            axis,
            relative,
        } = departure.target
        {
            let dimensions = departure
                .rows
                .first()
                .map_or((0.0, 0.0), |row| row.public.kind.dimensions());
            let trip = super::portal_landing::PortalTrip {
                from: dim_of(departure.from),
                to: departure.to,
                target: pos,
                entry_axis: axis,
                relative,
                dimensions,
                spectator: false,
            };
            return match self.resolve_nether_portal(trip) {
                super::portal_landing::PortalExit::Wait => self.wait_or_return(departure, now),
                // 建不了门：放回源维度（冷却已经设好）。 / Back to the source.
                super::portal_landing::PortalExit::Fail => self.return_departure(departure),
                super::portal_landing::PortalExit::Ready { island, pos, yaw } => {
                    let chunk = ChunkPos::containing(pos.x, pos.z);
                    if !departure.players.is_empty()
                        && (!self.ready_to_move_passengers(&departure.players)
                            || self.usable_island_for(departure.to, chunk).is_none())
                    {
                        return self.wait_or_return(departure, now);
                    }
                    let moved = self.move_departure_players(
                        &departure.players,
                        departure.to,
                        pos,
                        Some(yaw),
                        None,
                        abi::TELEPORT_BY_PORTAL,
                    );
                    let target = self
                        .islands
                        .island_of_chunk_in(departure.to, chunk)
                        .unwrap_or(island);
                    let region = &mut self.islands.get_mut(target).expect("在表里").region;
                    crate::dimension_change::arrive_entities_through_portal(
                        region,
                        departure.rows,
                        departure.persistent_data,
                        pos,
                        yaw,
                    );
                    for (id, vehicle) in moved {
                        crate::riding::reattach_after_transit(
                            region,
                            id,
                            vehicle,
                            Some(crate::riding::transit_reason(
                                dim_of(departure.from),
                                departure.to,
                            )),
                        );
                    }
                    None
                }
            };
        }
        if let TransitTarget::EndGateway { entry } = departure.target {
            return self.land_entity_through_gateway(departure, now, entry);
        }
        if matches!(
            departure.target,
            TransitTarget::EndPlatform | TransitTarget::EndReturn
        ) {
            return self.land_departure_through_end_portal(departure, now);
        }
        let TransitTarget::Exact(DimensionTransition {
            pos,
            yaw,
            pitch,
            cause,
            ..
        }) = departure.target
        else {
            // 传送门和末地的目标由那两个任务解析。 / Resolved by the portal and end tasks.
            return self.wait_or_return(departure, now);
        };
        let chunk = ChunkPos::containing(pos.x, pos.z);
        if !self.ensure_host(departure.to) {
            return self.wait_or_return(departure, now);
        }
        // 目的地挂传送门票（官方 `PLACE_PORTAL_TICKET`，半径 3）：区块加载出来、实体到了以后还要
        // 再跑一阵。每刻等的时候续一次。
        // A portal ticket at the destination (vanilla `PLACE_PORTAL_TICKET`,
        // radius 3): the chunk loads and keeps running a while after the
        // arrival. Renewed every tick while waiting.
        self.apply_ticket_ops_in(
            departure.to,
            [TicketOp::WithRadius {
                ty: TicketType::Portal,
                pos: chunk,
                radius: ARRIVAL_TICKET_RADIUS,
                add: true,
            }],
        );
        let Some(target) = self.islands.island_of_chunk_in(departure.to, chunk) else {
            return self.wait_or_return(departure, now);
        };
        if !self.islands.acks_handed_back(target) {
            return self.wait_or_return(departure, now);
        }
        if !departure.players.is_empty()
            && (!self.ready_to_move_passengers(&departure.players)
                || self.usable_island_for(departure.to, chunk).is_none())
        {
            return self.wait_or_return(departure, now);
        }
        let moved = self.move_departure_players(
            &departure.players,
            departure.to,
            pos,
            None,
            Some((yaw, pitch)),
            cause,
        );
        let target = self
            .islands
            .island_of_chunk_in(departure.to, chunk)
            .unwrap_or(target);
        let region = &mut self.islands.get_mut(target).expect("在表里").region;
        crate::dimension_change::arrive_entities(
            region,
            departure.rows,
            departure.persistent_data,
            pos,
            yaw,
            pitch,
            dim_of(departure.from) != departure.to,
        );
        for (id, vehicle) in moved {
            crate::riding::reattach_after_transit(
                region,
                id,
                vehicle,
                Some(crate::riding::transit_reason(
                    dim_of(departure.from),
                    departure.to,
                )),
            );
        }
        None
    }

    fn land_entity_through_gateway(
        &mut self,
        departure: Departure,
        now: u64,
        entry: mc_bamboo_core::BlockPos,
    ) -> Option<Departure> {
        use super::portal_landing::PortalExit;
        use mc_bamboo_blocks::entity::EntityKind;

        match self.resolve_end_gateway(departure.to, entry) {
            PortalExit::Wait => self.wait_or_return(departure, now),
            PortalExit::Fail => self.return_departure(departure),
            PortalExit::Ready { island, pos, .. } => {
                let region = &mut self.islands.get_mut(island).expect("目的区块已交付").region;
                let pearl = departure.rows.first().filter(|row| {
                    row.public.kind.entity_type()
                        == mc_bamboo_data::registries::entity_type::ENDER_PEARL
                });
                if let Some(pearl) = pearl {
                    let uid = pearl.public.uid;
                    let on_ground = pearl.public.on_ground;
                    crate::dimension_change::arrive_entities(
                        region,
                        departure.rows,
                        departure.persistent_data,
                        pos,
                        0.0,
                        0.0,
                        false,
                    );
                    region.entities.with_mut(uid, |entity| {
                        if let EntityKind::Egg(pearl) = &mut entity.kind {
                            pearl.x_rot = 0.0;
                        }
                    });
                    // 官方给珍珠的 `TeleportTransition` 全是绝对的：位置、零速度、零朝向。
                    // Vanilla's `TeleportTransition` for a pearl is all absolute: position,
                    // zero motion, zero rotation.
                    crate::command::send_teleport_entity(
                        region,
                        uid,
                        on_ground,
                        crate::command::PlacedTransition {
                            position: pos,
                            delta: Vec3::default(),
                            y_rot: 0.0,
                            x_rot: 0.0,
                            relatives: 0,
                        },
                    );
                } else {
                    let root = departure.rows.first().map(|row| row.public.uid);
                    let mut data = departure.persistent_data;
                    for row in departure.rows {
                        let uid = row.public.uid;
                        if !region.entities.admit_row(row) {
                            data.remove(&uid);
                        }
                    }
                    region.entities.persistent_data_mut().append(&mut data);
                    if let Some(root) = root {
                        crate::end_gateway::teleport_riding_tree(region, root, pos);
                    }
                }
                None
            }
        }
    }

    /// 实体还要等：没超时就还回来，超时了放回源岛原来的位置。
    ///
    /// The entity must wait: hand it back unless timed out, in which case it
    /// returns to its source island where it was.
    pub(super) fn wait_or_return(&mut self, departure: Departure, now: u64) -> Option<Departure> {
        if now.saturating_sub(departure.since) <= TRANSIT_TIMEOUT {
            return Some(departure);
        }
        self.return_departure(departure)
    }

    /// 实体放回源岛原来的位置（源岛不在主控手里时还回来下一刻再放）。
    ///
    /// Put the entity back where it was on its source island (handed back to
    /// retry next tick while that island is away).
    pub(super) fn return_departure(&mut self, departure: Departure) -> Option<Departure> {
        use mc_bamboo_blocks::entity::{
            KindState,
            thrown_egg::{PearlEvent, ThrowableKind},
        };
        let from = departure
            .rows
            .first()
            .and_then(|root| {
                self.islands
                    .island_of_chunk_in(dim_of(departure.from), root.public.chunk_position())
            })
            .unwrap_or(departure.from);
        if self.islands.contains(from) && !self.islands.acks_handed_back(from) {
            return Some(departure);
        }
        let Some(island) = self.islands.get_mut(from) else {
            warn!(
                island = from,
                "a departed entity's source island is gone; the entity is dropped"
            );
            for row in &departure.rows {
                self.forget_pearl(row.public.uid);
            }
            return None;
        };
        warn!(
            island = from,
            to = %departure.to,
            "a departed entity waited too long and goes back"
        );
        let mut data = departure.persistent_data;
        for mut row in departure.rows {
            let uid = row.public.uid;
            let event = match &mut row.state.kind {
                KindState::Egg(egg) if egg.kind == ThrowableKind::EnderPearl => {
                    egg.reset_pearl_timer();
                    egg.owner_uuid.map(|owner| PearlEvent::Register {
                        uid,
                        owner,
                        chunk: row.public.chunk_position(),
                    })
                }
                _ => None,
            };
            let admitted = island.region.entities.admit_row(row);
            if !admitted {
                data.remove(&uid);
            }
            if let Some(event) = event {
                island.region.entities.pearl_events.push(if admitted {
                    event
                } else {
                    PearlEvent::Remove(uid)
                });
            }
        }
        island
            .region
            .entities
            .persistent_data_mut()
            .append(&mut data);
        for (id, vehicle) in departure.players {
            crate::riding::reattach_after_transit(
                &mut island.region,
                id,
                vehicle,
                Some(crate::riding::transit_reason(
                    dim_of(departure.from),
                    departure.to,
                )),
            );
        }
        None
    }
}
