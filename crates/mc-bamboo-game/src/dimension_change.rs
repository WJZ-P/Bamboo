//! 玩家换维度在岛这一侧的部分（多维度设计稿 1.5、3.4、第 5、6 节）：岛上记下请求，主控在
//! 刻尾收走（`World::process_transits`）；源岛和目标岛都停放时主控先在源岛上做 [`depart`]，
//! 把这名玩家拆成只装他一个人的小岛、改成目标维度、并进目标岛，再在目标岛上做 [`arrive`]。
//!
//! 照官方 `ServerPlayer.teleport(TeleportTransition)` 的跨维度分支：重生包（`dataToKeep = 3`）、
//! 难度、权限、位置、能力、`PlayerList.sendLevelInfo`、`sendAllPlayerInfo`、生效中的效果，最后把
//! 上次发送的血量 / 饥饿 / 经验置成无效值，下一刻重发。旧维度的视野和配对直接丢：官方在重生包
//! 之后还会发旧维度的 forget 区块和 remove 实体，客户端收到重生包时已经丢了它们，Bamboo 不发。
//!
//! The island side of a player changing dimension (dimension design 1.5,
//! 3.4, sections 5 and 6): the island records the request and the master
//! collects it at the tick tail (`World::process_transits`). With both
//! islands parked the master runs [`depart`] on the source island, splits the
//! player off into a one-player carrier, relabels it to the target dimension,
//! merges it into the target island and runs [`arrive`] there. The packets
//! follow the cross-dimension branch of vanilla
//! `ServerPlayer.teleport(TeleportTransition)`. The old dimension's view and
//! pairings are dropped: vanilla still sends forgets and removes for the old
//! dimension after the respawn packet, which the client has already
//! discarded; Bamboo does not send them.

use mc_bamboo_core::{BlockPos, DimId, Vec3};
use mc_bamboo_protocol::packet::play::{CommonPlayerSpawnInfo, GameMode, Respawn, respawn_keep};

use mc_bamboo_blocks::entity::{EntityPersistentData, EntityRow, EntityUid};
use mc_bamboo_plugin::abi;

use crate::{inbound::PlayerId, region::Region};

/// 一个离开源岛去别的维度的实体：整棵骑乘树的行（根在前）、树里的玩家乘客及其直接载具、
/// 目标维度、目标。
///
/// An entity leaving its island for another dimension: the rows of its whole
/// riding tree (root first), any player passengers paired with their direct
/// vehicle uid, the target dimension and the target.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct EntityDeparture {
    pub(crate) rows: Vec<EntityRow>,
    pub(crate) persistent_data: EntityPersistentData,
    pub(crate) players: Vec<(PlayerId, EntityUid)>,
    pub(crate) to: DimId,
    pub(crate) target: TransitTarget,
}

/// 测试专用：故意弄坏换维度的一处，确认对应的测试抓得到（`world/dimension_change_tests.rs`）。
///
/// Test only: break one part of changing dimension on purpose so the matching
/// test is seen to catch it (`world/dimension_change_tests.rs`).
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TransitBreak {
    /// 离开时不丢旧维度的视野：到达时不重发区块中心，旧维度的区块当成已经发过。
    KeepOldView,
    /// 旧维度的玩家票不撤。
    KeepOldTicket,
    /// `/execute in` 不按坐标缩放换算。
    NoScale,
    /// 不触发换维度的进度、不记进下界的位置。
    NoTriggers,
    /// 跨维度的重生点当成同维度的在原地找（老行为）。
    LocalRespawn,
    /// 实体到达时不改位置。
    EntityKeepsPosition,
    /// 进服不看存档里的维度，一律进主世界（老行为）。
    JoinOverworld,
    /// 珍珠票一律挂在主世界的宿主上（老行为）。
    OverworldPearlTickets,
    /// 过下界传送门不找现成的门，一律建新门。
    PortalSkipsSearch,
    /// 过下界传送门的出口不用相对位置，一律落在门的正中。
    PortalIgnoresRelative,
    /// 找门只看已加载的区块（没有传送门索引）。
    PortalLoadedOnly,
    /// 进末地不补平台。
    EndSkipsPlatform,
    /// 在末地进末地传送门不放片尾（当成看过）。
    EndNoCredits,
    /// 看完片尾按死亡重生，不保留数据。
    CreditsDropData,
    /// 片尾中下线时照他在末地的样子存。
    CreditsSavedInTheEnd,
    /// 不看 `Entity.canTeleport`：载着没看过片尾的玩家的东西也能出末地。
    EndIgnoresCanTeleport,
    /// 进末地的实体也按玩家的落点再往下一格。
    EndLandsEntitiesLow,
    /// 出末地不看玩家自己的重生点，一律去世界出生点。
    EndReturnIgnoresSpawnPoint,
    /// 片尾中的玩家收不到全服广播（老行为）。
    CreditsDropBroadcasts,
}

#[cfg(test)]
thread_local! {
    /// 测试专用：开着的那一处改坏（[`TransitBreak`]）。
    pub(crate) static TRANSIT_BREAK: std::cell::Cell<Option<TransitBreak>> =
        const { std::cell::Cell::new(None) };
}

/// 测试专用：这一处改坏开着没有。
///
/// Test only: whether this break is on.
#[cfg(test)]
pub(crate) fn broken(which: TransitBreak) -> bool {
    TRANSIT_BREAK.with(|cell| cell.get() == Some(which))
}

/// 已解析的跨维度落点。命令发起时读取玩家的传送门冷却，落地成功时才恢复。
/// A resolved dimension transition. A command captures the player's portal cooldown
/// when issued and restores it only on arrival.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct DimensionTransition {
    pub(crate) pos: Vec3,
    pub(crate) yaw: f32,
    pub(crate) pitch: f32,
    kind: TransitionKind,
    pub(crate) checked_teleport: bool,
    /// 问插件时报的 `TELEPORT_BY_*`。 / The `TELEPORT_BY_*` told to plugins.
    pub(crate) cause: u32,
    portal_cooldown: Option<i32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TransitionKind {
    Absolute,
    EndPlatform,
    NetherPortal,
    EnderPearl,
}

impl DimensionTransition {
    /// 珍珠只保留朝向。 / Pearls preserve only rotation.
    pub(crate) fn ender_pearl(pos: Vec3, portal_cooldown: Option<i32>) -> Self {
        Self {
            kind: TransitionKind::EnderPearl,
            cause: abi::TELEPORT_BY_ENDER_PEARL,
            portal_cooldown,
            ..Self::absolute(pos, 0.0, 0.0)
        }
    }
    /// 绝对坐标和朝向。 / Absolute position and rotation.
    pub(crate) fn absolute(pos: Vec3, yaw: f32, pitch: f32) -> Self {
        Self {
            pos,
            yaw,
            pitch,
            kind: TransitionKind::Absolute,
            checked_teleport: false,
            cause: abi::TELEPORT_BY_OTHER,
            portal_cooldown: None,
        }
    }
    /// 换一个报给插件的原因。 / Tell plugins another cause.
    pub(crate) fn caused_by(self, cause: u32) -> Self {
        Self { cause, ..self }
    }
    /// 末地平台的偏航绝对，俯仰和速度相对入口。
    /// The end platform fixes yaw but keeps relative pitch and velocity.
    pub(crate) fn end_platform(pos: Vec3, yaw: f32, pitch: f32) -> Self {
        Self {
            kind: TransitionKind::EndPlatform,
            cause: abi::TELEPORT_BY_PORTAL,
            ..Self::absolute(pos, yaw, pitch)
        }
    }
    /// 下界传送门的朝向和速度相对入口。 / Portal rotation and velocity are relative to entry.
    pub(crate) fn nether_portal(pos: Vec3, turn: f32) -> Self {
        Self {
            kind: TransitionKind::NetherPortal,
            cause: abi::TELEPORT_BY_PORTAL,
            ..Self::absolute(pos, turn, 0.0)
        }
    }
}

/// 在途的人或物要去哪（设计稿 3.4 的 `target`）。
///
/// Where a traveller is going (design 3.4's `target`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum TransitTarget {
    /// 精确的位置和朝向：`/tp`、`/execute in … tp`、珍珠。
    ///
    /// An exact position and facing: `/tp`, `/execute in … tp`, pearls.
    Exact(DimensionTransition),
    /// 死亡重生：重生点在别的维度（`PlayerList.respawn` 按 `RespawnConfig` 的维度找床 /
    /// 重生锚，找不到用世界出生点）。主控在目标维度上解析位置。
    ///
    /// Respawning after death with the respawn point in another dimension
    /// (`PlayerList.respawn` looks for the bed / anchor in the
    /// `RespawnConfig`'s dimension and falls back to the world spawn). The
    /// master resolves the position in the target dimension. `missing`: the
    /// player's own point already broke (falling back to the world spawn in
    /// another dimension) and `NO_RESPAWN_BLOCK_AVAILABLE` is due.
    Respawn { missing: bool },
    /// 死着的人在插件指定的地方重生。 / Respawning at a place a plugin chose.
    RespawnAt(DimensionTransition),
    /// 下界传送门（[`crate::nether_portal`]）：缩放并夹进目标边界的点 `pos`，入口传送门的轴
    /// `axis`（入口那格已经不是传送门时是 X）和实体在入口矩形里的相对位置 `relative`
    /// （`PortalShape.getRelativePosition`）。找门 / 建门在目标维度上解析。
    ///
    /// A nether portal: the scaled and clamped target point `pos`, the entry
    /// portal's `axis` (X when the entry cell is no longer a portal) and the
    /// entity's position `relative` to the entry rectangle
    /// (`PortalShape.getRelativePosition`). Finding or building the exit is
    /// resolved in the target dimension.
    NetherPortal {
        pos: BlockPos,
        axis: mc_bamboo_core::Axis,
        relative: Vec3,
    },
    /// 同维度的末地折跃门，由主控解析入口的出口。
    ///
    /// An end gateway within the same dimension. The master resolves its exit.
    EndGateway { entry: BlockPos },
    /// 有玩家乘客的载具整棵树等在源岛，区块交付后一起通过折跃门。
    ///
    /// A vehicle with player riders waits on the source island until the tree can travel together.
    RiddenEndGateway { entry: BlockPos, vehicle: EntityUid },
    /// 进末地：`END_SPAWN_POINT` 处建平台（[`crate::end_portal`]）。
    ///
    /// Entering the end: build the platform at `END_SPAWN_POINT`
    /// ([`crate::end_portal`]).
    EndPlatform,
    /// 出末地：玩家的重生点 / 世界出生点（[`crate::end_portal`]）。
    ///
    /// Leaving the end: the player's respawn point / the world spawn
    /// ([`crate::end_portal`]).
    EndReturn,
    /// 在末地进末地传送门、没看过片尾（`ServerPlayer.showEndCredits`）：主控把玩家从岛上取出来
    /// 放进片尾表，等客户端发 `PERFORM_RESPAWN` 再按 `PlayerList.respawn(…, true, …)` 放回去。
    /// 只有玩家用。
    ///
    /// Through the end portal in the end without having seen the credits
    /// (`ServerPlayer.showEndCredits`): the master takes the player off the
    /// island into the credits table until the client sends
    /// `PERFORM_RESPAWN`, then puts them back as `PlayerList.respawn(…,
    /// true, …)` does. Players only.
    Credits,
}

/// 岛上记下的一次换维度请求，主控在刻尾收走。
///
/// A dimension-change request recorded on an island, collected by the master
/// at the tick tail.
#[derive(Debug, Clone)]
pub(crate) struct DimensionRequest {
    pub(crate) player: PlayerId,
    pub(crate) to: DimId,
    pub(crate) target: TransitTarget,
    /// 这次请求来自旁观者点门。 / The request came from a spectator clicking a portal.
    pub(crate) spectator_use: bool,
    pub(crate) completion: Option<mc_bamboo_plugin::Scheduled>,
}

/// 岛上记下一次换维度请求（命令、重生）。玩家照常留在这个岛上，直到主控在刻尾搬他。
///
/// Record a dimension-change request on the island (commands, respawn). The
/// player stays on this island until the master moves them at the tick tail.
pub(crate) fn request(region: &mut Region, player: PlayerId, to: DimId, target: TransitTarget) {
    request_with_completion(region, player, to, target, None);
}

/// 为传送保留原连接的异步回执。 / Keep the completion bound to the connection that requested a teleport.
pub(crate) fn request_with_completion(
    region: &mut Region,
    player: PlayerId,
    to: DimId,
    mut target: TransitTarget,
    completion: Option<mc_bamboo_plugin::Scheduled>,
) {
    if let TransitTarget::Exact(transition) = &mut target {
        transition.portal_cooldown = region.players.get(&player).map(|p| p.portal.cooldown);
    }
    region.dimension_requests.push(DimensionRequest {
        player,
        to,
        target,
        spectator_use: false,
        completion,
    });
}

/// 右键过门时要在查到出口后切回镜头，失败时回提示。
/// A spectator click resets the camera on success and reports a missing destination.
pub(crate) fn request_portal(
    region: &mut Region,
    player: PlayerId,
    to: DimId,
    target: TransitTarget,
    spectator_use: bool,
) {
    region.dimension_requests.push(DimensionRequest {
        player,
        to,
        target,
        spectator_use,
        completion: None,
    });
}

/// 离开源维度（还在源岛上）：官方 `removeVehicle` 和 `removePlayerImmediately(CHANGED_DIMENSION)`
/// 的那部分。看得见他的人收到 `remove_entities`；他的视野、配对、菜单、讲台、鱼钩、正在用的
/// 物品都清掉，不给他本人发包。
///
/// Leave the source dimension (still on the source island): vanilla
/// `removeVehicle` and `removePlayerImmediately(CHANGED_DIMENSION)`. Viewers
/// get `remove_entities`; the player's view, pairings, menu, lectern, fishing
/// hook and item in use are cleared without packets to the player.
pub(crate) fn depart(region: &mut Region, id: PlayerId) {
    crate::sleep::force_wake(region, id);
    crate::riding::remove_vehicle_with_reason(
        region,
        id,
        mc_bamboo_blocks::entity::hooks::RideReason::Dimension,
    );
    crate::entity_sync::on_change_dimension(region, id);
    crate::entity_tracking::on_leave(region, id);
    crate::menu::on_leave(region, id);
    crate::lectern::on_leave(region, id);
    crate::player_fishing::remove_on_leave(region, id);
    #[cfg(test)]
    let keep_view = broken(TransitBreak::KeepOldView);
    #[cfg(not(test))]
    let keep_view = false;
    let mut old_view = None;
    if let Some(player) = region.players.get_mut(&id) {
        if !keep_view {
            old_view = player.chunks.forget_level();
            player.debug_values = None;
        }
        player.ghosts = None;
        // `stopSleepInBed(true, ..)`：被迫醒来，计数清零。
        // `stopSleepInBed(true, ..)`: a forced wake clears the counter.
        player.awake_sleep_counter = 0;
    }
    if let Some(view) = old_view {
        region
            .chunk_observers
            .remove_view(id, view, &mut region.chunk_cache);
    }
}

/// 在线玩家重生或抵达另一维度时的出生信息。
/// Spawn information when a player respawns or enters another dimension.
pub(crate) fn spawn_info(region: &Region, id: PlayerId) -> Option<CommonPlayerSpawnInfo<'static>> {
    let player = region.players.get(&id)?;
    Some(common_spawn_info(
        region,
        player.game_mode,
        player.previous_game_mode,
        player.last_death_location,
        player.portal.cooldown,
    ))
}

/// 官方 `ServerPlayer.createCommonSpawnInfo(level)`：维度类型、维度键、种子、游戏模式、
/// `isFlat`（世界的超平坦标志，三个维度一样）、上次死亡地点、传送门冷却、这个维度的海平面。
///
/// Vanilla `ServerPlayer.createCommonSpawnInfo(level)`: dimension type and
/// key, seed, game mode, `isFlat` (the world's flag, the same in every
/// dimension), last death location, portal cooldown and this dimension's sea
/// level.
pub(crate) fn common_spawn_info(
    region: &Region,
    game_mode: GameMode,
    previous_game_mode: Option<GameMode>,
    last_death: Option<(DimId, BlockPos)>,
    portal_cooldown: i32,
) -> CommonPlayerSpawnInfo<'static> {
    let (is_flat, overworld_sea_level) = crate::spawn_landing::search_from(region).level_flags();
    // 下界和末地在超平坦世界里也用噪声生成器（`WorldPresets.FLAT` 只换主世界）：海平面取维度表的。
    // The nether and the end keep their noise generators in a flat world
    // (`WorldPresets.FLAT` only replaces the overworld): their sea level comes
    // from the dimension table.
    let sea_level = if region.dim == DimId::Overworld {
        overworld_sea_level
    } else {
        region.facts.sea_level
    };
    CommonPlayerSpawnInfo {
        dimension_type: mc_bamboo_data::keyed::from_core(
            "minecraft:dimension_type",
            region.facts.type_id,
        )
        .unwrap_or(region.facts.type_id),
        dimension: region.facts.key,
        hashed_seed: region.global.hashed_seed(),
        game_mode,
        previous_game_mode,
        is_debug: false,
        is_flat,
        last_death: last_death.map(|(dim, pos)| (dim.key(), pos)),
        // `getPortalCooldown()`：过传送门时 `handlePortal` 刚设上的 10，`/tp` 换维度时是当时剩下的；
        // 重生前新对象的冷却已经归零（[`crate::player_respawn::reset_after_respawn`]）。
        // `getPortalCooldown()`: the 10 `handlePortal` has just set for a portal trip, whatever
        // is left for a cross-dimension `/tp`; a respawn has already zeroed the fresh object's
        // cooldown ([`crate::player_respawn::reset_after_respawn`]).
        portal_cooldown,
        sea_level,
    }
}

/// 到达目标维度（已经并进目标岛，`from` 是原来的维度）：照 `ServerPlayer.teleport` 的跨维度
/// 分支发包、记进下界的位置、触发换维度的进度。
///
/// Arrive in the target dimension (already merged into the target island;
/// `from` is the old dimension): the packets of the cross-dimension branch of
/// `ServerPlayer.teleport`, the entered-nether position and the dimension
/// change advancements.
pub(crate) fn arrive(
    region: &mut Region,
    id: PlayerId,
    from: DimId,
    transition: DimensionTransition,
) {
    let DimensionTransition {
        pos: position,
        yaw,
        pitch,
        kind,
        portal_cooldown,
        ..
    } = transition;
    let to = region.dim;
    let Some(player) = region.players.get_mut(&id) else {
        return;
    };
    if let Some(cooldown) = portal_cooldown {
        player.portal.cooldown = cooldown;
    }
    // `ServerPlayer.teleport`：主世界 → 下界时，换位置之前记下 `enteredNetherPosition`。
    // `ServerPlayer.teleport`: overworld → nether records
    // `enteredNetherPosition` before the position changes.
    #[cfg(test)]
    let record_nether = !broken(TransitBreak::NoTriggers);
    #[cfg(not(test))]
    let record_nether = true;
    if record_nether && from == DimId::Overworld && to == DimId::Nether {
        player.entered_nether_position = Some(player.position());
    }
    if from != to {
        player
            .presence
            .expect(mc_bamboo_plugin::abi::CROSS_DIMENSION);
    }
    player.dim = to;
    // `isChangingDimension = true`（在重生包之前），等新维度的传送确认才清掉。
    // `isChangingDimension = true` (before the respawn packet), cleared by the confirmation of
    // the teleport in the new dimension.
    player.teleport.changing_dimension = true;
    let permission_level = player.permission_level;
    let Some(info) = spawn_info(region, id) else {
        return;
    };
    region.links.send(
        id,
        &Respawn {
            info,
            data_to_keep: respawn_keep::ALL_DATA,
        },
    );
    let difficulty = region.global.difficulty_frames();
    region.links.send_frames(id, &difficulty);
    crate::command::send_session(region, id, permission_level, id.0);
    // `connection.teleport(PositionMoveRotation.of(transition), relatives)` 和 `resetPosition`，
    // 然后 `addDuringTeleport`（`ChunkMap.addEntity` 发区块中心、排新视野）。
    // `connection.teleport(...)` and `resetPosition`, then `addDuringTeleport`
    // (`ChunkMap.addEntity` sends the chunk centre and queues the new view).
    let tick = region.tick;
    let now = region.profiler.now();
    let view_distance = region.view_distance;
    let entered_nether;
    {
        let Region {
            players,
            links,
            player_grid,
            chunk_observers,
            chunk_cache,
            ..
        } = region;
        let Some(player) = players.get_mut(&id) else {
            return;
        };
        let (landing_yaw, landing_pitch, delta) = if kind == TransitionKind::NetherPortal {
            mc_bamboo_blocks::portal_travel::nether_portal_arrival(
                player.yaw,
                player.pitch,
                player.motion.delta,
                yaw,
            )
        } else if kind == TransitionKind::EndPlatform {
            // PositionMoveRotation.of 对玩家取最近上报的位移。
            // PositionMoveRotation.of uses the player's most recent reported movement.
            mc_bamboo_blocks::end_platform::end_platform_arrival(
                player.yaw,
                player.pitch,
                player.motion.known_movement,
            )
        } else if kind == TransitionKind::EnderPearl {
            (player.yaw, player.pitch, Vec3::default())
        } else {
            (
                mc_bamboo_command::wrap_degrees(yaw),
                pitch.clamp(-90.0, 90.0),
                Vec3::default(),
            )
        };
        player.yaw = landing_yaw;
        player.head_yaw = landing_yaw;
        player.pitch = landing_pitch;
        if kind == TransitionKind::NetherPortal {
            crate::movement::teleport_with_relative_turn(
                player,
                links,
                player_grid,
                tick,
                position,
                yaw,
            );
        } else if kind == TransitionKind::EndPlatform {
            crate::movement::teleport_to_end_platform(player, links, player_grid, tick, position);
            player.motion.travel_active = delta != Vec3::default();
        } else if kind == TransitionKind::EnderPearl {
            crate::movement::teleport_with_relative_rotation(
                player,
                links,
                player_grid,
                tick,
                position,
            );
        } else {
            crate::movement::teleport(player, links, player_grid, tick, position);
        }
        player.motion.arrive_in_dimension(position, delta);
        player.chunks.sender.set_now(now);
        crate::chunk_tracking::update_player_view(
            player,
            links,
            chunk_observers,
            chunk_cache,
            view_distance,
        );
        entered_nether = player.entered_nether_position;
        // `triggerDimensionChangeTriggers`：到达的不是下界就清掉进下界的位置。
        // `triggerDimensionChangeTriggers`: arriving anywhere but the nether
        // clears the entered-nether position.
        if to != DimId::Nether {
            player.entered_nether_position = None;
        }
    }
    #[cfg(test)]
    let skip_triggers = broken(TransitBreak::NoTriggers);
    #[cfg(not(test))]
    let skip_triggers = false;
    if !skip_triggers {
        crate::advancement_triggers::record_dimension_change(
            region,
            id,
            from,
            to,
            entered_nether,
            position,
        );
    }
    // `ServerPlayer.teleport`：触发维度进度后在新维度调 `stopUsingItem()`。
    // `ServerPlayer.teleport`: calls `stopUsingItem()` in the destination level after triggers.
    crate::player_consume::stop_using_item(region, id);
    // 官方 `ServerPlayer.teleport` 发 `this.getAbilities()`，跨维度保留创造模式飞行状态。
    // Vanilla `ServerPlayer.teleport` sends `this.getAbilities()`, keeping creative flight across dimensions.
    if let Some(player) = region.players.get(&id) {
        region.links.send(id, &player.abilities());
    }
    region.send_level_info(id);
    crate::player_respawn::send_all_player_info(region, id);
    crate::player_effects::send_active(region, id);
    crate::player_effects::send_post_effects(region, id);
    if kind == TransitionKind::EndPlatform {
        // 跨岛交付在源岛连接刻之后。平台上这一刻的速度要在客户端确认前结算。
        // Island delivery follows the source connection tick. Integrate platform motion before the ack.
        let _ = crate::player_move::travel_step(region, id);
    }
    // `resetSentInfo` 和 `lastSentExp / lastSentHealth / lastSentFood = -1`：下一刻重发。
    // `resetSentInfo` and the `-1` sentinels: resent next tick.
    if let Some(player) = region.players.get_mut(&id) {
        player.health_sync = crate::player_hurt::HealthSync::INITIAL;
        player.last_sent_exp = -1;
    }
}

/// 世界方块事件（Paper 的 `EntityPortalEvent`）：非玩家实体穿传送门离开之前问监听方，
/// 返回真表示拒绝，实体留在原地。没人听时只测一位。
///
/// The world block event: ask before a non-player entity leaves through a portal; true
/// refuses and the entity stays. Unheard it costs one bit test.
pub(crate) fn vetoes_portal(region: &mut Region, uid: EntityUid, to: DimId, portal: u8) -> bool {
    if !region
        .entities
        .hooks
        .watches_block(mc_bamboo_blocks::block_hooks::ENTITY_PORTAL)
    {
        return false;
    }
    let Some(public) = region.entities.public_at(uid).cloned() else {
        return false;
    };
    let (mut level, ticks) = region.block_level();
    let world = mc_bamboo_blocks::World::new(&mut level, ticks);
    world.vetoes_entity_portal(&public, to.index() as u32, portal)
}

/// 非玩家实体换维度的离开那一半（官方 `Entity.teleportCrossDimension` 的
/// `ejectPassengers` + `removeAfterChangingDimensions`）：先下自己的载具，把整棵树里的
/// 非玩家实体取出来、并记下树里的玩家乘客及其直接载具（玩家留在源岛上，先摘掉挂钩保证
/// 源岛骑乘一致性，等目标维度落地时再一起走玩家换维度路径并重新挂回载具）。它当场从这个
/// 维度消失，跨维时原观察者随即收到 `remove_entities`。实体不在这个岛上时返回假。
///
/// The leaving half of a non-player entity changing dimension (vanilla
/// `Entity.teleportCrossDimension`): dismount any vehicle of its own, take all
/// non-player rows in its riding tree, and record any player passengers with
/// their direct vehicle uid (unlinking them on the source island while they
/// wait so riding invariants stay intact; they cross via the player transit
/// path and re-mount on arrival). False when the entity is not on this island.
pub(crate) fn send_entity(
    region: &mut Region,
    uid: EntityUid,
    to: DimId,
    target: TransitTarget,
) -> bool {
    if region.entities.public_at(uid).is_none() {
        return false;
    }
    let reason = crate::riding::transit_reason(region.dim, to);
    crate::riding::entity_remove_vehicle(region, uid, reason);
    let mut tree = vec![uid];
    let mut players = Vec::new();
    let mut at = 0;
    while at < tree.len() && tree.len() <= 64 {
        let parent = tree[at];
        for passenger in crate::riding::passengers(region, parent) {
            if passenger >= mc_bamboo_blocks::entity::FIRST_ENTITY_ID {
                if !tree.contains(&passenger) {
                    tree.push(passenger);
                }
            } else {
                let id = PlayerId(passenger);
                if !players.iter().any(|&(other, _)| other == id) {
                    players.push((id, parent));
                }
                crate::riding::remove_vehicle_with_reason(region, id, reason);
            }
        }
        at += 1;
    }
    let rows: Vec<EntityRow> = tree
        .into_iter()
        .filter_map(|uid| region.entities.take_row_leaving_dimension(uid))
        .collect();
    if rows.is_empty() {
        return false;
    }
    if to != region.dim {
        untrack_departure(region, &rows);
    }
    let persistent_data = region
        .entities
        .take_persistent_data(rows.iter().map(|row| row.public.uid));
    region.dimension_departures.push(EntityDeparture {
        persistent_data,
        rows,
        players,
        to,
        target,
    });
    true
}

// 交接行的父节点总在子节点前。原观察者按 teleportCrossDimension 的递归顺序
// 先移除各乘客的子树，再移除载具，不能等同步阶段按编号扫掉。
// Transfer rows put parents first. Follow teleportCrossDimension on the source:
// remove passenger subtrees in boarding order before their vehicle, regardless of id.
fn untrack_departure(region: &mut Region, rows: &[EntityRow]) {
    let Some((root, rest)) = rows.split_first() else {
        return;
    };
    for &rider in root.public.passengers.iter() {
        if let Some(index) = rest.iter().position(|row| row.public.uid == rider) {
            untrack_departure(region, &rest[index..]);
        }
    }
    crate::entity_tracking::remove_tracked(region, root.public.uid);
}

/// 到达时保留实体身份；跨维珍珠拥有新的计时器，并在落点报告登记与传送门票。
/// Admit arriving identities. A replacement pearl starts a fresh timer and reports its landing.
pub(crate) fn admit_travelers(
    region: &mut Region,
    rows: Vec<EntityRow>,
    mut persistent_data: EntityPersistentData,
    position: Vec3,
    cross_dimension: bool,
) -> Vec<(usize, EntityUid)> {
    use mc_bamboo_blocks::entity::{
        KindState,
        thrown_egg::{PearlEvent, ThrowableKind},
    };
    let chunk = mc_bamboo_core::ChunkPos::containing(position.x, position.z);
    let mut admitted = Vec::with_capacity(rows.len());
    for (index, mut row) in rows.into_iter().enumerate() {
        if cross_dimension {
            mc_bamboo_blocks::entity::mob::leash::defer_after_transfer(&mut row);
        }
        let uid = row.public.uid;
        let pearl = match &mut row.state.kind {
            KindState::Tnt { used_portal, .. } => {
                *used_portal = true;
                None
            }
            KindState::Egg(egg) if egg.kind == ThrowableKind::EnderPearl => {
                if cross_dimension {
                    egg.reset_pearl_timer();
                }
                Some(egg.owner_uuid)
            }
            _ => None,
        };
        if region.entities.admit_row(row) {
            admitted.push((index, uid));
            if let Some(owner) = pearl {
                if let Some(owner) = owner {
                    region
                        .entities
                        .pearl_events
                        .push(PearlEvent::Register { uid, owner, chunk });
                }
                region
                    .entities
                    .pearl_events
                    .push(PearlEvent::PortalTicket(chunk));
            }
        } else if pearl.is_some() {
            region.entities.pearl_events.push(PearlEvent::Remove(uid));
        }
    }
    if !persistent_data.is_empty() {
        for &(_, uid) in &admitted {
            if let Some(data) = persistent_data.remove(&uid) {
                region.entities.persistent_data_mut().insert(uid, data);
            }
        }
    }
    admitted
}

/// 非玩家实体到达目标维度：整棵树放进这个岛，根落在 `position`、朝向 `yaw` / `pitch`，乘客先
/// 放在同一点（下一刻按骑乘关系摆好），速度清零。网络编号不换（全进程唯一；官方是新建一个
/// 对象、换新编号，客户端看不出区别）。
///
/// A non-player entity arriving in the target dimension: the whole tree goes
/// into this island, the root at `position` facing `yaw` / `pitch`, the
/// passengers at the same point first (placed by riding next tick), motion
/// cleared. Network ids stay (unique across the process; vanilla creates a
/// new object with a new id, which clients cannot tell apart).
pub(crate) fn arrive_entities(
    region: &mut Region,
    rows: Vec<EntityRow>,
    persistent_data: EntityPersistentData,
    position: Vec3,
    yaw: f32,
    pitch: f32,
    cross_dimension: bool,
) {
    let uids = admit_travelers(region, rows, persistent_data, position, cross_dimension);
    #[cfg(test)]
    if broken(TransitBreak::EntityKeepsPosition) {
        return;
    }
    for (index, uid) in uids {
        region.entities.with_mut(uid, |entity| {
            entity.position = position;
            entity.old_position = position;
            entity.delta = Vec3::default();
            entity.on_ground = false;
            if index == 0 {
                entity.y_rot = yaw;
                if let Some(mob) = entity.kind.mob_mut() {
                    mob.x_rot = pitch;
                    mob.y_head_rot = yaw;
                }
            }
        });
    }
}

/// 过下界传送门的实体到达：整棵树放进这个岛，根落在 `position`，朝向加 `yaw`（官方
/// `TeleportTransition` 的 `Relative.DELTA | ROTATION`：速度保留并跟着朝向转，朝向相对），
/// 乘客先放在同一点。
///
/// Entities arriving through a nether portal: the tree goes into this
/// island with the root at `position` and `yaw` added (vanilla relatives
/// `DELTA | ROTATION`: motion kept and rotated with the facing, rotation
/// relative); passengers start at the same point.
pub(crate) fn arrive_entities_through_portal(
    region: &mut Region,
    rows: Vec<EntityRow>,
    persistent_data: EntityPersistentData,
    position: Vec3,
    turn_yaw: f32,
) {
    let uids = admit_travelers(region, rows, persistent_data, position, true);
    for (index, uid) in uids {
        region.entities.with_mut(uid, |entity| {
            entity.position = position;
            entity.old_position = position;
            if index != 0 {
                return;
            }
            let pitch = entity.kind.mob().map_or(0.0, |mob| mob.x_rot);
            let (yaw, pitch, delta) = mc_bamboo_blocks::portal_travel::nether_portal_arrival(
                entity.y_rot,
                pitch,
                entity.delta,
                turn_yaw,
            );
            entity.y_rot = yaw;
            entity.delta = delta;
            if let Some(mob) = entity.kind.mob_mut() {
                mob.y_head_rot = yaw;
                mob.x_rot = pitch;
                mob.y_rot_o = yaw;
                mob.x_rot_o = pitch;
                if turn_yaw != 0.0 {
                    mob.y_head_rot_o = yaw;
                    mob.y_body_rot += turn_yaw;
                    mob.y_body_rot_o = mob.y_body_rot;
                }
            }
        });
    }
}
