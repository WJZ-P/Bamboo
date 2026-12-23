//! 末地传送门的目的地和片尾表（多维度设计稿 8.1、8.2）。主控在刻尾、相关的岛停放时做。
//!
//! - 进末地（[`TransitTarget::EndPlatform`]）：给 `END_SPAWN_POINT` 的区块挂传送门票，等平台
//!   覆盖的区块都加载在同一个岛上，照 `EndPlatformFeature.createEndPlatform`（掉落为真）补平台，
//!   再放人：实体落在 `END_SPAWN_POINT` 的底部中心，玩家再往下一格，朝西；速度和俯仰照旧
//!   （`Relative.DELTA | X_ROT`）。玩家到了以后放过门音效。
//! - 出末地（[`TransitTarget::EndReturn`]）：玩家照 `findRespawnPositionAndUseSpawnBlock(false, …)`
//!   去自己的重生点（不扣锚的电），没有或失效时去世界出生点（失效时先发
//!   `NO_RESPAWN_BLOCK_AVAILABLE`），没有过门音效；别的实体照 `Entity.adjustSpawnLocation` 落在
//!   世界出生点那一列 `MOTION_BLOCKING_NO_LEAVES` 的上面，朝向加上世界出生点的朝向。
//! - 片尾（[`TransitTarget::Credits`]）：把玩家从岛上拆成只装他一个人的小岛，放进片尾表；
//!   主控替他收包，只认 `PERFORM_RESPAWN`，收到以后照 `PlayerList.respawn(…, true,
//!   CHANGED_DIMENSION)` 找落点、并进那个岛、发重生那一串，再记 `CHANGED_DIMENSION(末地 → 主世界)`。
//!   片尾中下线、自动保存、关服时按「人在世界出生点」存。片尾中的玩家仍在 `PlayerList`
//!   里，照官方照常收全服广播（聊天、Tab 名单变化、天气、时间、延迟等）。
//!
//! End portal destinations and the credits table (dimension design 8.1,
//! 8.2), handled by the master at the tick tail with the islands involved
//! parked. Into the end the platform is rebuilt below `END_SPAWN_POINT`
//! (dropping what was in the way) once its chunks sit on one island, then the
//! traveller lands facing west, keeping motion and pitch; a player lands one
//! block lower and hears the portal sound. Out of the end a player goes to
//! their respawn point (no anchor charge spent) or the world spawn (after
//! `NO_RESPAWN_BLOCK_AVAILABLE` when the point broke), silently; another
//! entity lands on top of the world spawn column's
//! `MOTION_BLOCKING_NO_LEAVES`, turned by the world spawn's angles. A player
//! who has not seen the credits is split off into a one-player carrier kept
//! in the credits table; the master takes their packets and only acts on
//! `PERFORM_RESPAWN`, which respawns them as `PlayerList.respawn(…, true,
//! CHANGED_DIMENSION)` does and records `CHANGED_DIMENSION(end → overworld)`.
//! Leaving, autosaves and shutdown save them as standing at the world spawn.
//! They stay on the server's player list and keep receiving server-wide
//! broadcasts (chat, tab list updates, weather, time, latency, etc.), matching
//! vanilla `PlayerList`.

use std::collections::{BTreeMap, BTreeSet};

use mc_bamboo_blocks::{
    end_platform::{
        END_SPAWN_POINT, create_end_platform, end_landing, end_platform_arrival, end_return_arrival,
    },
    entity::{EntityPersistentData, EntityRow},
    respawn::RespawnSpot,
};
use mc_bamboo_core::{ChunkPos, DimId, Vec3};
use mc_bamboo_protocol::{
    packet::play::{ClientCommandKind, GameEvent, PlayRequest},
    text::Component,
};
use mc_bamboo_world::{
    chunk::HeightmapKind,
    director::{HOME_REGION, RegionId, TicketOp},
    ticket::TicketType,
};

use super::{
    World,
    transits::{Departure, Landing},
};
use crate::{
    global::Global,
    global_port::GlobalEffect,
    inbound::PlayerId,
    island::{Borrow, Island, dim_of},
    island_partition::SectionPos,
    links::FanOut,
    region::Region,
    world_state::RespawnData,
};

/// 传送门票的半径（`TicketType.PORTAL`，`placePortalTicket` 用 3）。
const PORTAL_TICKET_RADIUS: i32 = 3;

/// 片尾中的一名玩家。
///
/// A player watching the credits.
struct InCredits {
    /// 只装这名玩家的小岛（没有区块、没有实体），连接、菜单表都在上面。
    ///
    /// The one-player carrier (no chunks, no entities) holding their link
    /// and menus.
    carrier: Box<Island>,
    /// 客户端发了 `PERFORM_RESPAWN`。
    respawn: bool,
}

/// 主控的片尾表（`ServerPlayer.wonGame` 的玩家）。
///
/// The master's credits table (players with `ServerPlayer.wonGame`).
#[derive(Default)]
pub(crate) struct EndCredits {
    players: BTreeMap<PlayerId, InCredits>,
}

impl std::fmt::Debug for EndCredits {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.players.keys()).finish()
    }
}

impl EndCredits {
    /// 片尾期间仍需更新玩家珍珠。 / Maintain owned pearls while the player is in the credits.
    pub(super) fn region_mut(&mut self, id: PlayerId) -> Option<&mut Region> {
        Some(&mut self.players.get_mut(&id)?.carrier.region)
    }

    /// 取片尾中的玩家的入站队列（他们不在任何岛上，收包阶段由主控取）。
    ///
    /// Drain the inbound queues of players in the credits (on no island, so
    /// the master takes them in the receive phase).
    pub(crate) fn drain_inboxes(&self, out: &mut Vec<crate::inbound::Sequenced>) {
        for (id, entry) in &self.players {
            if let Some(player) = entry.carrier.region.players.get(id) {
                player.inbox.drain_into(out);
            }
        }
    }

    /// 没有玩家在看片尾。
    ///
    /// Whether no player is watching the credits.
    pub(crate) fn is_empty(&self) -> bool {
        self.players.is_empty()
    }

    /// 片尾中玩家的编号集合（主控收集 `FanOut` 时标为不在当前岛上）。
    ///
    /// Player ids currently in the credits (marked absent when the master
    /// collects `FanOut` deliveries).
    pub(crate) fn player_ids(&self) -> BTreeSet<PlayerId> {
        self.players.keys().copied().collect()
    }

    /// 给所有片尾中的玩家广播主控帧（天气、时间、延迟、标签重载等）。
    ///
    /// Broadcast a master frame to every player in the credits (weather, time,
    /// latency, tag reload, etc.).
    pub(crate) fn broadcast(&mut self, frames: &[u8]) {
        if self.players.is_empty() || frames.is_empty() {
            return;
        }
        #[cfg(test)]
        if crate::dimension_change::broken(
            crate::dimension_change::TransitBreak::CreditsDropBroadcasts,
        ) {
            return;
        }
        for entry in self.players.values_mut() {
            entry.carrier.region.links.broadcast(frames);
        }
    }

    /// 把主控收集到的 `FanOut` 投递给每个片尾中的玩家（聊天、系统消息、Tab 名单更新、
    /// OP 反馈、计分板等）。
    ///
    /// Deliver master `FanOut` items to every player in the credits (chat,
    /// system messages, tab list updates, op feedback, scoreboard, etc.).
    pub(crate) fn apply_fan_out(&mut self, items: &[FanOut]) {
        if self.players.is_empty() || items.is_empty() {
            return;
        }
        #[cfg(test)]
        if crate::dimension_change::broken(
            crate::dimension_change::TransitBreak::CreditsDropBroadcasts,
        ) {
            return;
        }
        for entry in self.players.values_mut() {
            crate::links::deliver(&mut entry.carrier.region, items);
        }
    }

    /// 把最新的全局快照同步到片尾载体，使 `FanOut::Run` 读到最新的规则和计分板。
    ///
    /// Publish the latest global snapshot to credits carriers so `FanOut::Run`
    /// sees current game rules and scoreboard teams.
    pub(crate) fn publish_global(&mut self, global: &Global) {
        for entry in self.players.values_mut() {
            global.publish(&mut entry.carrier.region);
        }
    }

    /// 刻尾刷出片尾中玩家的出站缓冲，返回交出去的未压缩字节数。
    ///
    /// Flush outbound buffers of players in the credits at the tick tail,
    /// returning uncompressed bytes sent.
    pub(crate) fn flush(&mut self) -> u64 {
        self.players
            .values_mut()
            .map(|entry| entry.carrier.region.links.flush())
            .sum()
    }

    /// 关服时踢掉所有片尾中的玩家。
    ///
    /// Disconnect every player in the credits on server shutdown.
    pub(crate) fn kick_all(&mut self, reason: &Component) {
        for entry in self.players.values_mut() {
            entry.carrier.region.links.kick_all(reason);
        }
    }

    /// 开发重启时把看片尾的人也转走。 / Transfer players in the credits on a dev restart.
    pub(crate) fn transfer_all(&mut self, host: &str, port: u16) {
        for entry in self.players.values_mut() {
            entry.carrier.region.links.transfer_all(host, port);
        }
    }

    /// 这名玩家在看片尾。
    ///
    /// Whether this player is watching the credits.
    #[cfg(test)]
    pub(crate) fn contains(&self, id: PlayerId) -> bool {
        self.players.contains_key(&id)
    }
}

/// 进末地的落点（[`end_landing`]）。
///
/// The landing in the end ([`end_landing`]).
fn platform_landing(player: bool) -> Vec3 {
    #[cfg(test)]
    let player = player
        || crate::dimension_change::broken(
            crate::dimension_change::TransitBreak::EndLandsEntitiesLow,
        );
    end_landing(player)
}

/// `Entity.adjustSpawnLocation`：世界出生点那一列 `MOTION_BLOCKING_NO_LEAVES` 最高的方块上面
/// 一格，取底部中心。区块没加载时是 `None`。
///
/// `Entity.adjustSpawnLocation`: one above the top
/// `MOTION_BLOCKING_NO_LEAVES` block of the world spawn column, at the
/// bottom centre. `None` while the chunk is not loaded.
pub(crate) fn adjusted_spawn(region: &Region, spawn: RespawnData) -> Option<Vec3> {
    let y = region.chunks.column_height(
        HeightmapKind::MotionBlockingNoLeaves,
        spawn.pos.x,
        spawn.pos.z,
    )?;
    Some(Vec3::new(
        f64::from(spawn.pos.x) + 0.5,
        f64::from(y),
        f64::from(spawn.pos.z) + 0.5,
    ))
}

/// 非生物和生物过末地传送门到达（`Entity.teleportSetPosition`，`Relative.DELTA` 在内：速度
/// 保留并跟着朝向转）：整棵树放进这个岛，根落在 `position`，朝向和速度由
/// `rotate(旧 yaw, 旧 pitch, 旧速度)` 给出（`setYRot` / `setYHeadRot` / `setXRot`），乘客先放在
/// 同一点。
///
/// Entities arriving through an end portal (`Entity.teleportSetPosition`
/// with `Relative.DELTA`, so motion is kept and turned with the facing): the
/// tree goes into this island, the root at `position` with its facing and
/// motion from `rotate(old yaw, old pitch, old motion)` (`setYRot` /
/// `setYHeadRot` / `setXRot`), the passengers at the same point first.
pub(crate) fn arrive_entities_keeping_motion(
    region: &mut Region,
    rows: Vec<EntityRow>,
    persistent_data: EntityPersistentData,
    position: Vec3,
    rotate: impl Fn(f32, f32, Vec3) -> (f32, f32, Vec3),
) {
    let uids =
        crate::dimension_change::admit_travelers(region, rows, persistent_data, position, true);
    for (index, uid) in uids {
        region.entities.with_mut(uid, |entity| {
            entity.position = position;
            entity.old_position = position;
            entity.on_ground = false;
            if index != 0 {
                return;
            }
            let pitch = entity.kind.mob().map_or(0.0, |mob| mob.x_rot);
            let (yaw, pitch, delta) = rotate(entity.y_rot, pitch, entity.delta);
            entity.y_rot = yaw;
            entity.delta = delta;
            if let Some(mob) = entity.kind.mob_mut() {
                mob.y_head_rot = yaw;
                mob.x_rot = pitch;
                mob.y_rot_o = yaw;
                mob.x_rot_o = pitch;
            }
        });
    }
}

/// `ServerPlayer.findRespawnAndUseSpawnBlock(level, config, false)`：在这个岛上找玩家自己的
/// 重生点，不扣锚的电。区块没加载时按找不到。
///
/// `ServerPlayer.findRespawnAndUseSpawnBlock(level, config, false)` on this
/// island, spending no anchor charge. An unloaded chunk counts as not found.
pub(super) fn find_respawn_keeping_charge(
    region: &mut Region,
    spawn: RespawnData,
    forced: bool,
) -> Option<RespawnSpot> {
    if !region.chunks.is_loaded(spawn.pos.chunk()) {
        return None;
    }
    let (mut level, ticks) = region.block_level();
    let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
    mc_bamboo_blocks::respawn::find_respawn(
        &mut world,
        spawn.pos,
        spawn.yaw,
        spawn.pitch,
        forced,
        false,
    )
}

/// 平台解析的结果。
///
/// The outcome of resolving the platform.
enum PlatformExit {
    Wait,
    Fail,
    Ready(RegionId),
}

/// `findRespawnPositionAndUseSpawnBlock(false, …)` 解析的结果：在维度 `dim` 的岛 `island` 上，
/// 玩家自己的重生点 `spot`，或者世界出生点（`spot` 是 `None`；`missing` 时自己的点失效了）。
///
/// The outcome of `findRespawnPositionAndUseSpawnBlock(false, …)`: on island
/// `island` of `dim`, the player's own point `spot`, or the world spawn
/// (`spot` is `None`; `missing` when their own point broke).
enum ReturnPoint {
    Wait,
    Ready {
        dim: DimId,
        island: RegionId,
        spot: Option<RespawnSpot>,
        missing: bool,
    },
}

impl World {
    /// 给维度 `dim` 的区块 `chunk` 挂（续）一张票。
    fn end_ticket(&mut self, dim: DimId, ty: TicketType, chunk: ChunkPos, radius: i32) {
        self.apply_ticket_ops_in(
            dim,
            [TicketOp::WithRadius {
                ty,
                pos: chunk,
                radius,
                add: true,
            }],
        );
    }

    /// `EndPortalBlock.getPortalDestination` 进末地的那一半：给 `END_SPAWN_POINT` 的区块挂传送门票，
    /// 平台覆盖的区块都在同一个停放着的岛上以后照 `createEndPlatform(…, true)` 补平台。
    ///
    /// The into-the-end half of `EndPortalBlock.getPortalDestination`: ticket
    /// `END_SPAWN_POINT`'s chunk and, once the platform's chunks sit on one
    /// parked island, rebuild the platform as `createEndPlatform(…, true)`.
    fn resolve_end_platform(&mut self) -> PlatformExit {
        if !self.ensure_host(DimId::End) {
            return PlatformExit::Fail;
        }
        let chunk = END_SPAWN_POINT.chunk();
        self.end_ticket(DimId::End, TicketType::Portal, chunk, PORTAL_TICKET_RADIUS);
        let origin = END_SPAWN_POINT.below();
        let Some(island) = self.islands.island_of_chunk_in(DimId::End, chunk) else {
            return PlatformExit::Wait;
        };
        for (dx, dz) in [(-2, -2), (2, -2), (-2, 2), (2, 2)] {
            let corner = origin.offset(dx, 0, dz).chunk();
            if self.islands.island_of_chunk_in(DimId::End, corner) != Some(island) {
                return PlatformExit::Wait;
            }
        }
        if !self.islands.acks_handed_back(island) {
            return PlatformExit::Wait;
        }
        let region = &mut self.islands.get_mut(island).expect("在表里").region;
        let effects = {
            let (mut level, ticks) = region.block_level();
            let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
            // 世界方块事件拒绝时不补平台，玩家照样传过去（Paper 同样）。
            // A vetoed platform is skipped; the player still travels, as in Paper.
            let refused = world.vetoes_portal(
                None,
                origin.offset(-2, -1, -2),
                origin.offset(2, 2, 2),
                mc_bamboo_blocks::block_hooks::PortalReason::EndPlatform,
            );
            #[cfg(test)]
            if !refused
                && !crate::dimension_change::broken(
                    crate::dimension_change::TransitBreak::EndSkipsPlatform,
                )
            {
                create_end_platform(&mut world, origin, true);
            }
            #[cfg(not(test))]
            if !refused {
                create_end_platform(&mut world, origin, true);
            }
            world.into_effects()
        };
        crate::interaction::send_effects(region, None, &effects);
        PlatformExit::Ready(island)
    }

    /// 落地一名进末地的玩家：补平台，搬到平台上朝西（俯仰照旧），放过门音效。
    ///
    /// Land a player entering the end: rebuild the platform, move them onto
    /// it facing west (pitch kept) and play the portal sound.
    pub(super) fn land_player_on_end_platform(
        &mut self,
        from: RegionId,
        transit: &super::transits::PlayerTransit,
    ) -> Landing {
        let id = transit.player;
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
        let (yaw, pitch, _) = end_platform_arrival(player.yaw, player.pitch, Vec3::default());
        match self.resolve_end_platform() {
            PlatformExit::Wait => Landing::Wait,
            PlatformExit::Fail => {
                let region = &mut self.islands.get_mut(from).expect("源岛已停放").region;
                transit.missing_portal(region)
            }
            PlatformExit::Ready(_) => {
                let region = &mut self.islands.get_mut(from).expect("源岛已停放").region;
                if !transit.can_enter_portal(region, DimId::End) {
                    return Landing::Done;
                }
                let landing = self.move_player_to(
                    from,
                    id,
                    DimId::End,
                    crate::dimension_change::DimensionTransition::end_platform(
                        platform_landing(true),
                        yaw,
                        pitch,
                    ),
                );
                if matches!(landing, Landing::Done) {
                    self.play_portal_sound(id);
                }
                landing
            }
        }
    }

    /// `TeleportTransition.PLAY_PORTAL_SOUND`：只发给这名玩家的 `LevelEvent 1032`。
    fn play_portal_sound(&mut self, id: PlayerId) {
        let Some(island) = self.islands.island_of_player(id) else {
            return;
        };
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

    /// 照 `findRespawnPositionAndUseSpawnBlock(false, …)` 找回程的落点：玩家自己的重生点（给那个
    /// 区块挂 `PLAYER_SPAWN` 票、等它加载进某个岛，不扣锚的电）；没有、维度建不出来或者找不到
    /// （`missing`）时用世界出生点，岛按分区器给。
    ///
    /// The return point as `findRespawnPositionAndUseSpawnBlock(false, …)`:
    /// the player's own point (ticketing its chunk with `PLAYER_SPAWN` and
    /// waiting for it, no anchor charge spent); without one, with its
    /// dimension unbuildable or when it is not found (`missing`), the world
    /// spawn on the partitioner's island.
    fn resolve_return_point(&mut self, personal: Option<RespawnData>, forced: bool) -> ReturnPoint {
        #[cfg(test)]
        let personal = personal.filter(|_| {
            !crate::dimension_change::broken(
                crate::dimension_change::TransitBreak::EndReturnIgnoresSpawnPoint,
            )
        });
        let mut missing = false;
        if let Some(spawn) = personal
            && self.ensure_host(spawn.dim)
        {
            let chunk = spawn.pos.chunk();
            self.end_ticket(spawn.dim, TicketType::PlayerSpawn, chunk, 1);
            let Some(island) = self.islands.island_of_chunk_in(spawn.dim, chunk) else {
                return ReturnPoint::Wait;
            };
            if !self.islands.acks_handed_back(island) {
                return ReturnPoint::Wait;
            }
            let region = &mut self.islands.get_mut(island).expect("在表里").region;
            if let Some(spot) = find_respawn_keeping_charge(region, spawn, forced) {
                return ReturnPoint::Ready {
                    dim: spawn.dim,
                    island,
                    spot: Some(spot),
                    missing: false,
                };
            }
            missing = true;
        }
        // `MinecraftServer.findRespawnDimension`：世界出生点的维度，建不出来时主世界。
        // `MinecraftServer.findRespawnDimension`: the world spawn's dimension,
        // the overworld when it cannot be built.
        let world_spawn = self.master.global.state().spawn;
        let dim = if self.ensure_host(world_spawn.dim) {
            world_spawn.dim
        } else {
            DimId::Overworld
        };
        let Some(island) = self.usable_island_for(dim, world_spawn.pos.chunk()) else {
            return ReturnPoint::Wait;
        };
        ReturnPoint::Ready {
            dim,
            island,
            spot: None,
            missing,
        }
    }

    /// 落地一名出末地的玩家（`EndPortalBlock.getPortalDestination` 的玩家分支加
    /// `ServerPlayer.teleport`）：去自己的重生点或世界出生点；世界出生点的落点照
    /// `PlayerSpawnFinder.findSpawn` 逐候选推进，未加载的候选区块挂 `SPAWN_SEARCH`（半径 0）
    /// 票异步等待，不照未加载区块兜底。重生点失效时先发 `NO_RESPAWN_BLOCK_AVAILABLE`。
    ///
    /// Land a player leaving the end (the player branch of
    /// `EndPortalBlock.getPortalDestination` plus `ServerPlayer.teleport`):
    /// to their respawn point or the world spawn, whose landing steps
    /// `PlayerSpawnFinder.findSpawn` candidate by candidate, ticketing unloaded
    /// chunks with `SPAWN_SEARCH` (radius 0) and never falling back on unloaded
    /// columns. A broken point sends `NO_RESPAWN_BLOCK_AVAILABLE` first.
    pub(super) fn land_player_end_return(
        &mut self,
        from: RegionId,
        transit: &mut super::transits::PlayerTransit,
    ) -> Landing {
        let id = transit.player;
        if transit.spectator_use && !self.ensure_host(transit.to) {
            let region = &mut self.islands.get_mut(from).expect("源岛已停放").region;
            return transit.missing_portal(region);
        }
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
        let (personal, forced) = (player.respawn, player.respawn_forced);
        let ReturnPoint::Ready {
            dim,
            island: _,
            spot,
            missing,
        } = self.resolve_return_point(personal, forced)
        else {
            return Landing::Wait;
        };
        let (position, yaw, pitch) = match spot {
            Some(spot) => (spot.position, spot.yaw, spot.pitch),
            None => {
                let spawn_chunk = self.master.global.state().spawn.pos.chunk();
                self.end_ticket(dim, TicketType::PlayerSpawn, spawn_chunk, 1);
                let Some(holder) = self.islands.island_of_chunk_in(dim, spawn_chunk) else {
                    return Landing::Wait;
                };
                let finder = transit.spawn_finder.get_or_insert_with(|| {
                    let region = &self.islands.get(holder).expect("在表里").region;
                    let search = crate::spawn_landing::search_for(region, false);
                    crate::spawn_landing::SpawnFinder::new(&search, None)
                });
                match self.step_spawn_finder(dim, Some(holder), finder) {
                    crate::spawn_landing::Step::Found(landing) => {
                        (landing.position, landing.yaw, landing.pitch)
                    }
                    crate::spawn_landing::Step::NeedChunk(chunk) => {
                        self.end_ticket(dim, TicketType::SpawnSearch, chunk, 0);
                        return Landing::Wait;
                    }
                }
            }
        };
        let region = &mut self.islands.get_mut(from).expect("源岛已停放").region;
        if !transit.can_enter_portal(region, dim) {
            return Landing::Done;
        }
        if missing {
            let region = &mut self.islands.get_mut(from).expect("在表里").region;
            region.links.send(
                id,
                &GameEvent {
                    event: GameEvent::NO_RESPAWN_BLOCK_AVAILABLE,
                    param: 0.0,
                },
            );
        }
        if dim == dim_of(from) {
            // 同一个维度（世界出生点设在末地）：普通传送，落在别的岛上时照旧由
            // `relocate_players` 搬。
            // The same dimension (the world spawn is in the end): a plain
            // teleport; a landing on another island moves through
            // `relocate_players` as before.
            let region = &mut self.islands.get_mut(from).expect("在表里").region;
            return if crate::command::snap_player(
                region,
                id,
                position,
                yaw,
                pitch,
                mc_bamboo_plugin::abi::TELEPORT_BY_PORTAL,
            ) {
                Landing::Done
            } else {
                Landing::Refused
            };
        }
        self.move_player_to(
            from,
            id,
            dim,
            crate::dimension_change::DimensionTransition::absolute(position, yaw, pitch)
                .caused_by(mc_bamboo_plugin::abi::TELEPORT_BY_PORTAL),
        )
    }

    /// 落地一个过末地传送门的实体（进末地或者出末地）；还要等时原样还回来。
    ///
    /// Land an entity through an end portal (into or out of the end); hands
    /// it back while it must wait.
    pub(super) fn land_departure_through_end_portal(
        &mut self,
        departure: Departure,
        now: u64,
    ) -> Option<Departure> {
        if matches!(
            departure.target,
            crate::dimension_change::TransitTarget::EndPlatform
        ) {
            return match self.resolve_end_platform() {
                PlatformExit::Wait => self.wait_or_return(departure, now),
                PlatformExit::Fail => self.return_departure(departure),
                PlatformExit::Ready(island) => {
                    let region = &mut self.islands.get_mut(island).expect("在表里").region;
                    // `Relative.DELTA | X_ROT`：朝西、俯仰照旧。 / West, pitch kept.
                    arrive_entities_keeping_motion(
                        region,
                        departure.rows,
                        departure.persistent_data,
                        platform_landing(false),
                        end_platform_arrival,
                    );
                    None
                }
            };
        }
        // 出末地：世界出生点那一列的地面上。 / Out of the end: onto the world spawn column.
        let to = departure.to;
        if !self.ensure_host(to) {
            return self.return_departure(departure);
        }
        let chunk = self.master.global.state().spawn.pos.chunk();
        self.end_ticket(to, TicketType::Portal, chunk, PORTAL_TICKET_RADIUS);
        let Some(island) = self.islands.island_of_chunk_in(to, chunk) else {
            return self.wait_or_return(departure, now);
        };
        if !self.islands.acks_handed_back(island) {
            return self.wait_or_return(departure, now);
        }
        let region = &mut self.islands.get_mut(island).expect("在表里").region;
        let spawn = region.effective_spawn();
        let Some(position) = adjusted_spawn(region, spawn) else {
            return self.wait_or_return(departure, now);
        };
        // `Relative.DELTA | ROTATION`：朝向加上世界出生点的朝向。
        // `Relative.DELTA | ROTATION`: the world spawn's angles are added.
        arrive_entities_keeping_motion(
            region,
            departure.rows,
            departure.persistent_data,
            position,
            |yaw, pitch, delta| end_return_arrival(yaw, pitch, delta, spawn.yaw, spawn.pitch),
        );
        None
    }

    /// `ServerPlayer.showEndCredits` 在主控这边的一半：`unRide`、`removePlayerImmediately`
    /// （[`crate::dimension_change::depart`]），把玩家拆成只装他一个人的小岛放进片尾表，撤掉
    /// 他的玩家票。`WIN_GAME` 已经在岛上发了，这里刷出去。
    ///
    /// The master's half of `ServerPlayer.showEndCredits`: `unRide` and
    /// `removePlayerImmediately` ([`crate::dimension_change::depart`]), split
    /// the player into a one-player carrier kept in the credits table and drop
    /// their player ticket. `WIN_GAME` was sent on the island; flush it here.
    pub(super) fn enter_credits(&mut self, from: RegionId, id: PlayerId) -> Landing {
        let Some(player) = self
            .islands
            .get(from)
            .and_then(|island| island.region.players.get(&id))
        else {
            return Landing::Done;
        };
        let position = player.position();
        let chunk = ChunkPos::containing(position.x, position.z);
        let source = self.islands.get_mut(from).expect("在表里");
        crate::dimension_change::depart(&mut source.region, id);
        let random = source.region.derive_island_random(0, SectionPos::of(chunk));
        let mut carrier = source
            .split_off_island_boxed(from, &BTreeSet::new(), &BTreeSet::from([id]), random)
            .unwrap_or_else(|_| panic!("tick 边界上拆不出玩家 {id:?}"));
        // 官方 `removePlayerImmediately` → `onTrackingEnd` → `removePlayer`：他自己定位栏上的
        // 点全部断开，别的玩家下一刻也断开和他的连接。
        // Vanilla `removePlayerImmediately` → `onTrackingEnd` → `removePlayer`: his own
        // locator bar empties and everyone else drops him next tick.
        {
            let crate::region::Region { players, links, .. } = &mut carrier.region;
            if let Some(player) = players.get_mut(&id) {
                player.waypoints.leave(links, id);
            }
        }
        self.master.global.remove_waypoint(id);
        carrier.region.links.flush();
        self.master.player_directions.remove(&id);
        self.apply_player_ticket_ops_in(
            dim_of(from),
            vec![TicketOp::PlayerMoved {
                id: u64::from(id.0 as u32),
                to: None,
            }],
        );
        self.master.transit.remove(&id);
        self.publish_player_demand();
        self.master.dim_transits.credits.players.insert(
            id,
            InCredits {
                carrier,
                respawn: false,
            },
        );
        Landing::Done
    }

    /// 主控替片尾中的玩家收一个包：只认 `PERFORM_RESPAWN`（刻尾重生），别的丢掉；心跳由连接层
    /// 自己处理。不在片尾表里的玩家原样交回。
    ///
    /// The master takes a packet for a player in the credits: only
    /// `PERFORM_RESPAWN` counts (respawn at the tick tail), the rest is
    /// dropped; keep-alives are the connection layer's. A player not in the
    /// table is handed back.
    pub(super) fn credits_request(
        &mut self,
        player: PlayerId,
        request: PlayRequest,
    ) -> Option<PlayRequest> {
        let Some(entry) = self.master.dim_transits.credits.players.get_mut(&player) else {
            return Some(request);
        };
        if let PlayRequest::ClientCommand {
            action: ClientCommandKind::PerformRespawn,
        } = request
        {
            entry.respawn = true;
        }
        None
    }

    /// 刻尾：发了 `PERFORM_RESPAWN` 的片尾中玩家照 `PlayerList.respawn(player, true,
    /// CHANGED_DIMENSION)` 回来。落点要等的下一刻再试。
    ///
    /// Tick tail: players in the credits who sent `PERFORM_RESPAWN` come back
    /// as `PlayerList.respawn(player, true, CHANGED_DIMENSION)`. A landing
    /// that must wait is retried next tick.
    pub(super) fn land_end_credits(&mut self) {
        if self.master.dim_transits.credits.players.is_empty() {
            return;
        }
        let ready: Vec<PlayerId> = self
            .master
            .dim_transits
            .credits
            .players
            .iter()
            .filter(|(_, entry)| entry.respawn)
            .map(|(&id, _)| id)
            .collect();
        for id in ready {
            self.respawn_from_credits(id);
        }
    }

    /// 一名看完片尾的玩家重生（见 [`Self::land_end_credits`]）。
    fn respawn_from_credits(&mut self, id: PlayerId) {
        let point = self
            .master
            .dim_transits
            .credits
            .players
            .get(&id)
            .and_then(|entry| entry.carrier.region.players.get(&id))
            .map(|player| (player.respawn, player.respawn_forced, player.uuid));
        let Some((personal, forced, uuid)) = point else {
            self.master.dim_transits.credits.players.remove(&id);
            return;
        };
        let ReturnPoint::Ready {
            dim,
            island,
            spot,
            missing,
        } = self.resolve_return_point(personal, forced)
        else {
            return;
        };
        if !self.reserve_player_uuid(dim, id, uuid) {
            return;
        }
        let chunk = spot.map_or_else(
            || self.master.global.state().spawn.pos.chunk(),
            |spot| ChunkPos::containing(spot.position.x, spot.position.z),
        );
        // 先挂新票（内联执行器时区块当场交付，分区器可能因此给出别的岛）。
        // Ticket first (an inline executor delivers at once and the
        // partitioner may name another island).
        self.retarget_player_ticket(id, dim, dim, chunk);
        let target = if spot.is_some() {
            island
        } else {
            self.usable_island_for(dim, chunk).unwrap_or(island)
        };
        let entry = self
            .master
            .dim_transits
            .credits
            .players
            .remove(&id)
            .expect("刚看过");
        self.merge_carrier(entry.carrier, target, chunk);
        let island = &mut self.islands.get_mut(target).expect("刚并进去").region;
        crate::player_respawn::respawn_after_credits(island, id, spot, missing);
        // `handleClientCommand` 末尾：`CHANGED_DIMENSION(末地 → 主世界)`，不管落在哪个维度。
        // The end of `handleClientCommand`: `CHANGED_DIMENSION(end →
        // overworld)` wherever the landing is.
        let position = island
            .players
            .get(&id)
            .map_or(Vec3::default(), |player| player.position());
        crate::advancement_triggers::record_dimension_change(
            island,
            id,
            DimId::End,
            DimId::Overworld,
            None,
            position,
        );
    }

    /// 把片尾表里的小岛改成岛 `target` 的维度、并进去（[`Self::carry_player`] 的后一半）。
    ///
    /// Relabel a credits carrier to island `target`'s dimension and merge it
    /// in (the second half of [`Self::carry_player`]).
    fn merge_carrier(&mut self, mut carrier: Box<Island>, target: RegionId, chunk: ChunkPos) {
        let to_dim = dim_of(target);
        let origin = self.master.host.get(to_dim).map_or_else(
            || SectionPos::of(chunk),
            |host| host.island_origin(target, chunk),
        );
        crate::island::relabel_dimension(&mut carrier.region, to_dim);
        carrier.id = target;
        let island = self.islands.ensure(target, origin);
        let delta = island.region.tick.game_time() - carrier.region.tick.game_time();
        island.absorb_island_boxed(carrier, delta);
    }

    /// 片尾中的玩家离开：照 `PlayerList.remove` 记离开的统计、按「人在世界出生点」存盘、
    /// 广播「离开了游戏」和 Tab 名单。不在片尾表里时什么都不做。
    ///
    /// A player in the credits leaves: the leave statistic as in
    /// `PlayerList.remove`, a save as standing at the world spawn, then the
    /// "left the game" message and the tab list update. Nothing when the
    /// player is not in the table.
    pub(super) fn leave_credits(&mut self, id: PlayerId) {
        let Some(mut entry) = self.master.dim_transits.credits.players.remove(&id) else {
            return;
        };
        let region = &mut entry.carrier.region;
        if region.hook_mask & (1 << mc_bamboo_plugin::abi::PLAYER_QUIT) != 0
            || region
                .extended_hooks
                .contains(mc_bamboo_plugin::abi::PLAYER_KICK)
        {
            crate::plugin::quit(region, id);
            if let Some(local) = &mut region.plugins {
                self.apply_plugin_effects(local.bridge.take());
            }
        }
        region.links.remove(id);
        let tracked = region.global.scoreboard.tracks_awards();
        let Some(player) = region.players.get_mut(&id) else {
            return;
        };
        player
            .item_use_stats
            .award_custom(mc_bamboo_data::registries::custom_stat::LEAVE_GAME, 1);
        let changes = player.item_use_stats.take_scores();
        let name = player.name.clone();
        let spawn = self.master.global.state().spawn;
        region.entities.release_uuid(*player.uuid.as_bytes(), id.0);
        self.save_credits_player(player, spawn, true);
        let island = self.islands.template().unwrap_or(HOME_REGION);
        self.with_players(island, Borrow::All, |port, region| {
            if tracked {
                port.submit(region, GlobalEffect::ScoreAwards { name, changes });
            }
            port.submit(region, GlobalEffect::LeaveMessage { player: id });
        });
        self.with_players(island, Borrow::All, |port, region| {
            port.submit(region, GlobalEffect::Left { player: id });
        });
    }

    /// 关服前，片尾中的玩家也各报一次离服。 / Before shutdown, players in the credits are reported too.
    pub(super) fn report_credits_leaving(&mut self) {
        let mut players: Vec<_> = (self.master.dim_transits.credits.players)
            .iter()
            .filter(|(_, entry)| {
                entry.carrier.region.hook_mask & (1 << mc_bamboo_plugin::abi::PLAYER_QUIT) != 0
            })
            .map(|(&id, _)| id)
            .collect();
        players.sort_unstable();
        for id in players {
            let entry = self.master.dim_transits.credits.players.get_mut(&id);
            let region = &mut entry.expect("上面刚列出来").carrier.region;
            crate::plugin::quit(region, id);
            let effects = region.plugins.as_mut().map(|local| local.bridge.take());
            if let Some(effects) = effects {
                self.apply_plugin_effects(effects);
            }
        }
    }

    /// 自动保存、关服：片尾中的玩家按「人在世界出生点」存。
    ///
    /// Autosave and shutdown: players in the credits are saved as standing
    /// at the world spawn.
    pub(super) fn save_credits_players(&mut self) {
        if self.master.dim_transits.credits.players.is_empty() {
            return;
        }
        let spawn = self.master.global.state().spawn;
        let ids: Vec<PlayerId> = self
            .master
            .dim_transits
            .credits
            .players
            .keys()
            .copied()
            .collect();
        for id in ids {
            let Some(entry) = self.master.dim_transits.credits.players.remove(&id) else {
                continue;
            };
            if let Some(player) = entry.carrier.region.players.get(&id) {
                self.save_credits_player(player, spawn, false);
            }
            self.master.dim_transits.credits.players.insert(id, entry);
        }
    }

    /// 存一名片尾中的玩家：位置换成世界出生点那一格的底部中心、维度换成世界出生点的维度，
    /// 不骑东西、不动。进度和统计照常存。
    ///
    /// Save a player in the credits with the position at the bottom centre of
    /// the world spawn block and the world spawn's dimension, riding nothing
    /// and still. Advancements and statistics save as usual.
    fn save_credits_player(
        &mut self,
        player: &crate::player::Player,
        spawn: RespawnData,
        leaving: bool,
    ) {
        let mut data = crate::player_save::snapshot_without_recipes(player);
        #[cfg(test)]
        if crate::dimension_change::broken(
            crate::dimension_change::TransitBreak::CreditsSavedInTheEnd,
        ) {
            let _ = spawn;
            return self.write_credits_save(player, data, leaving);
        }
        data.position = [
            f64::from(spawn.pos.x) + 0.5,
            f64::from(spawn.pos.y),
            f64::from(spawn.pos.z) + 0.5,
        ];
        data.rotation = [spawn.yaw, spawn.pitch];
        data.motion = [0.0; 3];
        data.dimension = spawn.dim.key().to_owned();
        data.root_vehicle = None;
        self.write_credits_save(player, data, leaving);
    }

    /// 把一名片尾中的玩家的存档、统计和进度交出去。
    ///
    /// Hand over a credits player's save, statistics and advancements.
    fn write_credits_save(
        &mut self,
        player: &crate::player::Player,
        data: mc_bamboo_storage::player_data::PlayerData,
        leaving: bool,
    ) {
        let files = super::encode_files_later(player, data);
        self.submit_player_files(*player.uuid.as_bytes(), files, leaving);
    }
}
