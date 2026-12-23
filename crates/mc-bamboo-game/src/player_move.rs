//! 玩家移动校验，对应官方 `ServerGamePacketListenerImpl.handleMovePlayer`。
//!
//! 位移先用玩家自己的碰撞盒走一遍 `Entity.move`，再和客户端报的位置比。
//! 差得太多就拉回，不断开。悬空太久才按飞行踢掉。
//!
//! Player movement checks, matching `ServerGamePacketListenerImpl.handleMovePlayer`.
//!
//! The displacement is run through `Entity.move` with the player's own box, then compared
//! with the position the client reported. A large disagreement rubber-bands without a disconnect.
//! Only staying airborne too long disconnects for flying.

#[cfg(test)]
mod cramming_tests;
mod emission;
#[cfg(test)]
mod plaza_bench;

use mc_bamboo_blocks::entity::hooks::{self, EntityEvent};
use mc_bamboo_blocks::entity::{
    self, TravelSegment, enclosed_in_air,
    mob::{DamageKind, DamageSource, living::PushCrowd},
    no_block_collision, overlaps_new_blocks, sweep_movement,
};
use mc_bamboo_blocks::portal_travel::PortalKind;
use mc_bamboo_blocks::world::block_push::{PlayerContact, PushSource};
use mc_bamboo_blocks::{
    Aabb, BlockEntities, BlockState, CollisionContext, EntityContext, PistonMoving,
    ShulkerBoxEntity, world::CollisionBlocks,
};
use mc_bamboo_core::{BlockPos, ChunkPos, Vec3, mth};
use mc_bamboo_data::{
    FluidTag, blocks, gamerules, items,
    registries::{attribute, mob_effect},
    tags::fluid_tags,
};
use mc_bamboo_protocol::{
    codec::Reader,
    frame::{MAX_FRAME_LEN, find_frame},
    item::ItemStack,
    packet::{
        ClientboundPacket,
        play::{
            ClientInformation, ENTITY_FLAG_SPRINTING, EquipmentSlot, GameMode, PlayerPosition, Pose,
        },
    },
};
use mc_bamboo_world::store::{ChunkStore, ChunkStoreRef};
use tracing::{debug, warn};
use uuid::Uuid;

use crate::{
    inbound::{PlayerId, PlayerSink},
    movement::{self, set_rotation},
    outgoing::Outgoing,
    player::Player,
    player_environment::{self, Landing},
    region::Region,
};

const MAX_HORIZONTAL: f64 = 3.0e7;
const MAX_VERTICAL: f64 = 2.0e7;
/// `Avatar.POSES` 里站立、蹲下、游泳（和爬行）的高度。宽度都是 0.6。
///
/// Standing, crouching and swimming (also crawling) heights from `Avatar.POSES`. The width is
/// 0.6 for all three.
const STANDING_BODY: f64 = 1.8;
const CROUCHING_BODY: f64 = 1.5;
const SWIMMING_BODY: f64 = 0.6;
/// 滑翔和激流自旋姿势的碰撞盒高度，对应 `Avatar.POSES`。
/// The glide and riptide-spin bounding-box height from `Avatar.POSES`.
pub(crate) const FALL_FLYING_BODY: f64 = 0.6_f32 as f64;
const HALF_WIDTH: f64 = 0.3;
/// 客户端还没发 `player_loaded` 时，最多再等这么多 tick。
///
/// How many ticks to keep ignoring movement before `player_loaded` arrives.
const CLIENT_LOAD_TIMEOUT: i32 = 60;
const MOVED_WRONGLY: f64 = 0.0625;
const PACKETS_BEFORE_PENALTY: i32 = 5;
const METRES_PER_TICK: f32 = 100.0;

/// `ServerGamePacketListenerImpl` 里和这一名玩家的移动有关的字段。
///
/// The movement fields `ServerGamePacketListenerImpl` keeps for one player.
#[derive(Debug, Clone)]
pub(crate) struct Motion {
    steps: emission::Steps,
    pub(crate) was_touching_water: bool,
    /// 只在起跳或受力后积分速度，落稳后回到静止快路径。
    /// Integrate a jump or impulse until it settles, then resume the idle path.
    pub(crate) travel_active: bool,
    /// 是否已经跑过至少一次流体状态更新（对应官方 `!this.firstTick`，防止进服直接在水里溅水）。
    ///
    /// Whether the fluid check has run at least once (vanilla `!this.firstTick`, so spawning in
    /// water does not splash).
    water_checked: bool,
    pub(crate) supporting_block: Option<BlockPos>,
    on_ground_no_blocks: bool,
    first_good: Vec3,
    last_good: Vec3,
    /// `Entity.deltaMovement`。速度检查用它的长度平方。
    ///
    /// `Entity.deltaMovement`. The speed check uses its squared length.
    pub(crate) delta: Vec3,
    /// `Entity.fallDistance`，落地结算后清零。
    /// `Entity.fallDistance`, cleared after settling a landing.
    pub(crate) fall_distance: f64,
    tick_count: i32,
    last_supported_blocks_send: i32,
    received_move_packets: i32,
    known_move_packets: i32,
    received_position_this_tick: bool,
    /// 位移箭用的是最近一次被接受的客户端位移，不是物理速度。
    ///
    /// The last accepted client displacement, not the physics velocity.
    pub(crate) known_movement: Vec3,
    received_movement_this_tick: bool,
    /// 上一个被接受的移动把这一位置成了真。
    ///
    /// Set by the last accepted move.
    pub(crate) client_is_floating: bool,
    /// 连续悬空的 tick 数。
    ///
    /// How many ticks the floating flag has stayed set.
    pub(crate) above_ground_ticks: i32,
    client_loaded_timeout: i32,
    /// 上一次 `Entity.move` 留下的 `verticalCollisionBelow`。
    ///
    /// `verticalCollisionBelow` left by the previous `Entity.move`.
    vertical_collision_below: bool,
    piston_deltas: Option<Box<entity::piston::PistonDeltas>>,
    stuck_speed: Vec3,
    /// `noPhysics`。旁观模式在 tick 里设上，和官方 `Player.tick` 一样。
    ///
    /// `noPhysics`. Spectator mode sets it during the tick, as `Player.tick` does.
    pub(crate) no_physics: bool,
    /// `updatePlayerPose` 在 tick 末尾定下的姿势，睡觉另看 `Player.sleep`。默认站立。
    /// 碰撞盒高度和眼高都跟着它（[`Player::pose`]）。
    ///
    /// The pose `updatePlayerPose` settled on at the end of the tick; sleeping is `Player.sleep`.
    /// Standing by default. The box and eye heights follow it ([`Player::pose`]).
    pose: Pose,
    /// 客户端移动包里的水平碰撞位。`setOnGroundWithMovement` 会记下它。
    ///
    /// The horizontal-collision bit from the move packet. `setOnGroundWithMovement` stores it.
    pub(crate) client_horizontal_collision: bool,
    /// `Entity.isSwimming()`（共享标志位 4）。海豚跟着游泳的玩家游时读它。
    ///
    /// `Entity.isSwimming()` (shared flag 4); dolphins read it to swim with players.
    pub(crate) swimming: bool,
    pending_inside: Vec<TravelSegment>,
}

impl Motion {
    pub(crate) fn new(position: Vec3) -> Self {
        Self {
            steps: emission::Steps::default(),
            was_touching_water: false,
            travel_active: false,
            water_checked: false,
            supporting_block: None,
            on_ground_no_blocks: false,
            first_good: position,
            last_good: position,
            delta: Vec3::default(),
            fall_distance: 0.0,
            tick_count: 0,
            last_supported_blocks_send: 0,
            received_move_packets: 0,
            known_move_packets: 0,
            received_position_this_tick: false,
            known_movement: Vec3::default(),
            received_movement_this_tick: false,
            client_is_floating: false,
            above_ground_ticks: 0,
            client_loaded_timeout: CLIENT_LOAD_TIMEOUT,
            vertical_collision_below: false,
            piston_deltas: None,
            stuck_speed: Vec3::default(),
            no_physics: false,
            pose: Pose::Standing,
            client_horizontal_collision: false,
            swimming: false,
            pending_inside: Vec::new(),
        }
    }

    /// 玩家或受控载具成功移动时记入本客户端刻。 / Record an accepted player or vehicle move this client tick.
    pub(crate) fn record_known_movement(&mut self, movement: Vec3) {
        self.known_movement = movement;
        self.received_movement_this_tick = true;
    }

    /// 重生只重建实体的移动状态；连接沿用，再等客户端加载。
    /// Respawn recreates entity movement state and rearms the listener's load timer.
    pub(crate) fn respawn(&mut self) {
        *self = Self {
            last_good: self.last_good,
            tick_count: self.tick_count,
            last_supported_blocks_send: self.last_supported_blocks_send,
            received_move_packets: self.received_move_packets,
            known_move_packets: self.known_move_packets,
            received_position_this_tick: self.received_position_this_tick,
            received_movement_this_tick: self.received_movement_this_tick,
            client_is_floating: self.client_is_floating,
            above_ground_ticks: self.above_ground_ticks,
            ..Self::new(self.first_good)
        };
    }

    /// 客户端发了 `player_loaded`，或者加载超时已经走完。
    ///
    /// The client sent `player_loaded`, or the load timeout has elapsed.
    pub(crate) fn client_loaded(&self) -> bool {
        self.client_loaded_timeout <= 0
    }

    /// `updatePlayerPose` 定下的姿势。 / The pose `updatePlayerPose` settled on.
    pub(crate) fn pose(&self) -> Pose {
        self.pose
    }

    /// 这个姿势的碰撞盒高度。 / The collision-box height of this pose.
    fn body_height(&self) -> f64 {
        match self.pose {
            Pose::FallFlying | Pose::SpinAttack => FALL_FLYING_BODY,
            Pose::Swimming => SWIMMING_BODY,
            Pose::Crouching => CROUCHING_BODY,
            _ => STANDING_BODY,
        }
    }

    pub(crate) fn rebase_piston(&mut self, delta: i64) {
        if let Some(used) = &mut self.piston_deltas {
            used.rebase(delta);
        }
    }

    pub(crate) fn mark_loaded(&mut self) {
        self.client_loaded_timeout = 0;
    }

    /// 跨维度到达（`ServerPlayer.teleport` 的换维度一支）：玩家和连接都还是原来那一个，移动
    /// 状态只有三处变：`connection.teleport` 的 `teleportSetPosition` 把速度换成传送给的
    /// 并 `clearMovementThisTick`，`connection.resetPosition` 把两个 good 点设到
    /// 落点。连接的刻数和收包计数、悬空计数（飞行踢人）、客户端加载计时（官方只在进服和重生
    /// 时设成 60）、步数、在不在水里、摔落距离这些都照旧。
    ///
    /// A cross-dimension arrival (the dimension-changing branch of `ServerPlayer.teleport`):
    /// the player and the connection stay the same objects, so only three things change:
    /// `connection.teleport`'s `teleportSetPosition` sets the velocity the transition gives
    /// and calls `clearMovementThisTick`, and `connection.resetPosition` moves both
    /// good points to the landing spot. The connection's tick and move packet counts, the
    /// floating count (the flight kick), the client-load timer (vanilla sets it to 60 only on
    /// joining and respawning), the steps, the water state and the fall distance all stay.
    pub(crate) fn arrive_in_dimension(&mut self, position: Vec3, delta: Vec3) {
        self.sync_goods(position);
        self.delta = delta;
        self.pending_inside.clear();
    }

    /// `ServerGamePacketListenerImpl.resetFlyingTicks`：`ServerPlayer.teleportTo`（`/tp`、
    /// 旁观换镜头）传送成功之后清掉悬空计数。
    ///
    /// `ServerGamePacketListenerImpl.resetFlyingTicks`: `ServerPlayer.teleportTo` (`/tp`, a
    /// spectator's camera switch) clears the floating count after a successful teleport.
    pub(crate) fn reset_flying_ticks(&mut self) {
        self.above_ground_ticks = 0;
    }

    /// 把本 tick 的起点和上一个接受的位置都设成 `position`。
    ///
    /// Sets both the start-of-tick position and the last accepted position to `position`.
    pub(crate) fn sync_goods(&mut self, position: Vec3) {
        self.first_good = position;
        self.last_good = position;
    }
}

/// 处理四种移动包。
///
/// Handles the four player move packets.
pub(crate) fn on_move_player(
    region: &mut Region,
    id: PlayerId,
    position: Option<Vec3>,
    rotation: Option<(f32, f32)>,
    on_ground: bool,
    horizontal_collision: bool,
) {
    let Region {
        players,
        player_grid,
        links,
        tick,
        ..
    } = region;
    let Some(player) = players.get_mut(&id) else {
        return;
    };
    // 等出生点区块就绪时不处理移动包：官方 `PrepareSpawnTask` 在进服前
    // 把区块准备好，玩家这时还没进场。
    // Ignore movement while the spawn chunks are pending: vanilla
    // `PrepareSpawnTask` prepares them before the player enters.
    if player.spawn_pending.is_some() {
        return;
    }
    let reported = position.unwrap_or(player.position());
    let (yaw, pitch) = rotation.unwrap_or((player.yaw, player.pitch));
    // 官方 `handleMovePlayer` 最先查 `containsInvalidValues`，乘客也不例外。排在乘客分支
    // 后面的话，乘客发来的 NaN 朝向会直接写进玩家。
    //
    // Vanilla `handleMovePlayer` checks `containsInvalidValues` before anything else,
    // passengers included. Behind the passenger branch a NaN rotation from a passenger
    // would be stored on the player.
    if movement::invalid_position(reported, (yaw, pitch)) {
        links.kick(id, &movement::invalid_movement());
        return;
    }
    // 官方在分出乘客之前就数「这一个客户端刻里带位置的包」，第二个就断开。
    // Vanilla counts position packets per client tick before it singles out
    // passengers, and disconnects on the second.
    if position.is_some() {
        if player.motion.received_position_this_tick {
            links.kick(id, &movement::invalid_movement());
            return;
        }
        player.motion.received_position_this_tick = true;
    }
    if player.motion.tick_count == 0 {
        let here = player.position();
        player.motion.sync_goods(here);
    }
    if !player.motion.client_loaded() {
        return;
    }
    // 官方先 `updateAwaitingTeleport`，再到 `handlePlayerPositionChange` 里分出乘客：
    // 上下载具的位置同步没确认时，乘客的包也会触发 20 刻后的重发。
    //
    // Vanilla runs `updateAwaitingTeleport` before `handlePlayerPositionChange` singles out
    // passengers, so an unconfirmed mount or dismount sync is re-sent after 20 ticks for a
    // passenger's packets too.
    if let Some(awaiting) = player.teleport.awaiting_position {
        if tick.since(player.teleport.sent_at) > movement::TELEPORT_RESEND_TICKS {
            movement::teleport(player, links, player_grid, *tick, awaiting);
        }
        if rotation.is_some() {
            set_rotation(player, yaw, pitch);
        }
        return;
    }
    // 骑在载具上时位置由 `positionRider` 决定，移动包只用来更新朝向：官方的客户端
    // 这时发的是 `move_vehicle`，这里不接受 `move_player` 带来的位置。
    //
    // While riding, `positionRider` owns the position: a move packet only updates
    // the rotation. Vanilla clients send `move_vehicle` then, so the position a
    // `move_player` carries is ignored.
    if player.riding.is_passenger() {
        if rotation.is_some() {
            set_rotation(player, yaw, pitch);
        }
        return;
    }

    let attempt = Attempt {
        target: reported,
        yaw,
        pitch,
        on_ground,
        horizontal_collision,
        allow_flight: region.global.properties.allow_flight,
    };
    let landing = apply_change::<false>(region, id, attempt);
    if let Some(landing) = landing {
        crate::player_environment::on_land(region, id, landing);
    }
}

/// 处理 `accept_teleportation`。
///
/// Handles `accept_teleportation`.
pub(crate) fn on_accept_teleportation(
    region: &mut Region,
    id: PlayerId,
    teleport_id: i32,
    position: Vec3,
    (yaw, pitch): (f32, f32),
) {
    let Region {
        players,
        player_grid,
        links,
        ..
    } = region;
    let Some(player) = players.get_mut(&id) else {
        return;
    };
    if teleport_id != player.teleport.latest_id {
        return;
    }
    if player.teleport.awaiting_position.is_none()
        || movement::invalid_position(position, (yaw, pitch))
    {
        links.kick(id, &movement::invalid_movement());
        return;
    }
    let awaiting = player
        .teleport
        .awaiting_position
        .take()
        .expect("上面已经确认过");
    player.set_position(player_grid, awaiting);
    player.motion.last_good = awaiting;
    // `hasChangedDimension()`：确认了最新的传送，换维度结束。
    // `hasChangedDimension()`: the latest teleport is confirmed and the dimension change is over.
    player.teleport.changing_dimension = false;
    // `handlePlayerPositionChange` 对乘客只 `absSnapTo(当前坐标, 包里的朝向)`：上车的位置同步
    // 确认之后，位置仍由 `positionRider` 决定。
    //
    // `handlePlayerPositionChange` only snaps a passenger's rotation to the packet's: after
    // the mount sync is confirmed, `positionRider` still owns the position.
    if player.riding.is_passenger() {
        set_rotation(player, yaw, pitch);
        return;
    }
    let attempt = Attempt {
        target: position,
        yaw,
        pitch,
        on_ground: false,
        horizontal_collision: false,
        allow_flight: region.global.properties.allow_flight,
    };
    apply_change::<true>(region, id, attempt);
}

/// 刻间一轮之后：`players` 里有被服务端挪走、还没确认传送的，把速度检查的起点挪到现在的位置。
/// 官方处理完一个包、再收到客户端的回应之间一定隔着一次连接刻，那里先 `resetPosition`；刻间就回
/// 的话，确认会赶在下一刻之前到，拿旧起点一比就成了动得太快，又传送一次。
/// 移动被拒、拉回原处的不算（`last_good` 就是现在的位置）：不然每拉回一次就多一份能走的距离。
///
/// After a round between ticks: for those of `players` the server moved and who
/// have yet to confirm the teleport, move the origin of the speed check to where
/// they are now. Vanilla always has a connection tick, which starts with
/// `resetPosition`, between handling a packet and the client's reply to it.
/// Answered between ticks, the confirmation may arrive before the next tick, and
/// against the old origin it would count as moving too quickly and teleport
/// again. A rejected move that pulls the player back does not count (`last_good`
/// is where they are): each pull-back would otherwise grant more distance.
pub(crate) fn reset_origin_of_relocated(region: &mut Region, players: &[PlayerId]) {
    for id in players {
        if let Some(player) = region.players.get_mut(id)
            && player.teleport.awaiting_position.is_some()
        {
            let here = player.position();
            if player.motion.last_good != here {
                player.motion.sync_goods(here);
            }
        }
    }
}

/// `handleClientTickEnd`：清掉“这一客户端 tick 已经收过位置”的标记。
///
/// `handleClientTickEnd`: clears the flag that a position already arrived this client tick.
pub(crate) fn on_client_tick_end(region: &mut Region, id: PlayerId) {
    if let Some(player) = region.players.get_mut(&id) {
        player.motion.received_position_this_tick = false;
        if !std::mem::take(&mut player.motion.received_movement_this_tick) {
            player.motion.known_movement = Vec3::default();
        }
    }
}

/// `handleAcceptPlayerLoad`。
///
/// `handleAcceptPlayerLoad`.
pub(crate) fn on_player_loaded(region: &mut Region, id: PlayerId) {
    if let Some(player) = region.players.get_mut(&id) {
        player.motion.mark_loaded();
    }
}

/// 这一服务端 tick 的收尾：加载超时、方块内效果、飞行，以及下一 tick 的起点。
///
/// End of one server tick: the load timeout, inside-block effects, flying, and the next tick's origin.
pub(crate) fn finish_tick(region: &mut Region) {
    finish_tick_with::<true>(region, true);
}

/// 同 [`finish_tick`]；`inside` 为假时不分发方块内效果。对拍样本开场那一刻用它：
/// 官方夹具直接从第一刻之后开始，那一刻的 `applyEffectsFromBlocks` 没跑。
fn finish_tick_with<const FULL_TICK: bool>(region: &mut Region, inside: bool) {
    let ids: Vec<PlayerId> = region
        .players
        .iter()
        .filter(|(_, player)| player.spawn_pending.is_none())
        .map(|(&id, _)| id)
        .collect();
    for id in ids {
        finish_player::<FULL_TICK>(region, id, inside);
    }
}

/// 测试里把玩家直接放到 `position`，当作人已经在那儿了。
///
/// Test helper: puts the player at `position`, as if they were already there.
#[cfg(test)]
pub(crate) fn place_player(region: &mut Region, id: PlayerId, position: Vec3) {
    let Region {
        players,
        player_grid,
        ..
    } = region;
    let Some(player) = players.get_mut(&id) else {
        return;
    };
    let position = clamp_position(position);
    player.set_position(player_grid, position);
    player.motion.sync_goods(position);
    player.motion.mark_loaded();
    player.motion.received_position_this_tick = false;
}

/// 计算一次连接刻的临时移动和脚步，保持玩家坐标。
/// Integrate one connection travel step and its emissions without changing the stored position.
pub(crate) fn travel_step(region: &mut Region, id: PlayerId) -> Option<TravelSegment> {
    let (step, segment, bounced) = travel_velocity(
        region.players.get_mut(&id)?,
        &PlayerBlocks::new(&region.chunks, &region.block_entities),
        &region.global.world_border,
    )?;
    let end = segment.to;
    if bounced {
        emission::Emission::bounce().send(region, id, end);
    }
    if let Some(step) = step {
        step.send(region, id, end);
    }
    if let Some(player) = region.players.get_mut(&id)
        && player.on_ground
        && !player.sync.shift_key_down
        && player.motion.delta.y.abs() < 0.1
    {
        // SlimeBlock.stepOn 在 travel 施加重力与阻力之后才读纵向速度。
        // SlimeBlock.stepOn reads the vertical speed after travel applies gravity and drag.
        let blocks = PlayerBlocks::new(&region.chunks, &region.block_entities);
        let on = entity::on_pos(end, player.motion.supporting_block, 0.2, |pos| {
            blocks.state(pos)
        });
        if blocks.state(on).is(blocks::SLIME_BLOCK) {
            let factor = 0.4 + player.motion.delta.y.abs() * 0.2;
            player.motion.delta = player.motion.delta.multiply(factor, 1.0, factor);
        }
    }
    Some(segment)
}

fn airborne_near_boat(player: &Player, chunks: &ChunkStore, entities: &entity::Entities) -> bool {
    if player.motion.no_physics || !entities.has_hard_colliders() || supported(chunks, player) {
        return false;
    }
    let mut near = false;
    entities.for_each_in(movement_box(player).inflated(0.2), &mut |other| {
        near |= !other.removed && matches!(other.kind, entity::KindPublic::Boat(_));
    });
    near
}

fn finish_player<const FULL_TICK: bool>(region: &mut Region, id: PlayerId, inside: bool) {
    let splashed = {
        let Region {
            players,
            chunks,
            block_entities,
            entities,
            ..
        } = region;
        if let Some(player) = players.get_mut(&id) {
            let sample = PlayerBlocks::new(chunks, block_entities);
            update_body(player, &sample);
            // 悬空进场时还没收到移动包，重力仍会让临时落点进入推挤范围。
            // Gravity can bring an airborne arrival into contact before the first movement packet.
            if player.motion.tick_count == 0
                && (crate::player_glide::on_climbable(player, &sample)
                    || airborne_near_boat(player, chunks, entities))
            {
                player.motion.travel_active = true;
            }
            let in_boat = player
                .riding
                .vehicle
                .and_then(|uid| entities.public_at(uid))
                .is_some_and(|public| {
                    matches!(public.kind, mc_bamboo_blocks::entity::KindPublic::Boat(_))
                });
            let was_swimming = player.motion.swimming;
            let splashed = update_swimming(player, &sample, in_boat, &entities.hooks);
            // 官方在同一刻里先 `updateSwimming`（`baseTick`）再 `updatePlayerPose`。
            // Vanilla runs `updateSwimming` (`baseTick`) before `updatePlayerPose` in one tick.
            if player.motion.swimming != was_swimming {
                update_body(player, &sample);
            }
            splashed
        } else {
            false
        }
    };
    if splashed && water_splash(region, id) {
        crate::player_fishing::player_game_event(
            region,
            id,
            mc_bamboo_blocks::game_event::GameEvent::Splash,
        );
    }
    let Some(player) = region.players.get_mut(&id) else {
        return;
    };
    // 骑着的玩家：`rideTick` 在实体阶段把速度清了零（上面自己的溅水按零算），这里是
    // `ServerPlayer.doTick` 里那次 `travel` 留下的速度，下一刻载具入水时读它。
    // A riding player: `rideTick` zeroed the velocity in the entity phase (the player's own
    // splash above counts it as zero); this is what the `travel` in `ServerPlayer.doTick`
    // leaves, which the vehicle reads if it splashes next tick.
    let mut end = player.position();
    let mut travel = None;
    let check_push = player.motion.travel_active
        || player.motion.tick_count == 0
        || player.motion.known_move_packets != player.motion.received_move_packets;
    if player.riding.is_passenger() {
        player.motion.delta = riding_travel_delta(player);
        player.motion.travel_active = false;
    } else if FULL_TICK && player.motion.travel_active {
        travel = travel_step(region, id);
        if let Some(segment) = travel {
            end = segment.to;
        }
    }
    if let Some(player) = region.players.get_mut(&id) {
        // 连接恢复坐标前还要检查受力走过的那一段。只有这一段时直接借栈上的记录。
        // Check the impulse segment before the connection restores position. Borrow a lone step in place.
        if inside
            && !player.motion.pending_inside.is_empty()
            && let Some(TravelSegment {
                from,
                to,
                original: Some(attempted),
            }) = travel
        {
            remember_inside(player, from, to, attempted, to);
        }
        let pending = if player.motion.pending_inside.is_empty() {
            travel.as_slice()
        } else {
            &player.motion.pending_inside
        };
        let visits = inside.then(|| {
            inside_visits(
                &region.chunks,
                player,
                pending,
                region.game_event_listeners.debug.as_deref_mut(),
            )
        });
        player.motion.pending_inside.clear();
        if let Some(visits) = visits {
            apply_inside_cells(region, id, visits);
            player_environment::settle_freeze(region, id);
        }
    }
    if FULL_TICK {
        push_entities(region, id, end, check_push);
    }
    let Some(player) = region.players.get_mut(&id) else {
        return;
    };
    if player.motion.client_loaded_timeout > 0 {
        player.motion.client_loaded_timeout -= 1;
    }
    player.motion.no_physics = player.game_mode == GameMode::Spectator;
    // `LivingEntity.aiStep`：缓降 / 漂浮时每刻把 `fallDistance` 清零。
    // 官方的服务端 tick 收尾在 `Entity.move` 之后做这件事，所以放在这里。
    // `LivingEntity.aiStep` resets fall distance while slow falling or
    // levitating; vanilla does this at the end of the server tick.
    // `Player.aiStep`：飞着的也清，不然收回飞行时会按飞过的整段高度摔死。
    // `Player.aiStep` does the same while flying; otherwise losing flight would count the whole
    // height descended on the wing as a fall.
    if player.effects.has(mob_effect::SLOW_FALLING)
        || player.effects.has(mob_effect::LEVITATION)
        || (player.sync.flying && player.riding.vehicle.is_none())
    {
        player.motion.fall_distance = 0.0;
    }
    let here = player.position();
    player.motion.sync_goods(here);
    if !region.global.ticking.runs_normally {
        // 位置重发按连接刻计时；冻结期间岛时钟不走。
        // Both position retries count connection ticks while the island clock stands still.
        player.riding.last_reset_at = player.riding.last_reset_at.saturating_sub(1);
        if player.teleport.awaiting_position.is_some() {
            player.teleport.sent_at = player.teleport.sent_at.rebased(-1);
        }
    }
    player.motion.tick_count = player.motion.tick_count.wrapping_add(1);
    player.motion.known_move_packets = player.motion.received_move_packets;
    let kick = flying_tick(player);
    let name = player.name.clone();
    if kick {
        warn!(player = id.0, pos = ?here, "{name} was kicked for floating too long!");
        region
            .links
            .kick(id, &movement::translated("multiplayer.disconnect.flying"));
    }
}

/// `LivingEntity.pushEntities`：推开碰到的实体和玩家，再判挤压伤害。没移动过的玩家不推别的
/// 玩家（`check_push` 为假），但照样会被挤伤。
///
/// `LivingEntity.pushEntities`: push the entities and players touched, then roll the cramming
/// damage. A player who has not moved pushes no other player (`check_push` false) but can still
/// be crushed.
pub(crate) fn push_entities(region: &mut Region, id: PlayerId, end: Vec3, check_push: bool) {
    let crowd = push_nearby_mobs(region, id, end);
    let near = (check_push && region.players.len() > 1).then(|| push_players(region, id, end));
    cramming_damage(region, id, end, crowd, near);
}

/// `pushEntities` 里的 `max_entity_cramming`：碰到的可推实体不少于上限时抽 `nextInt(4)`，
/// 抽中 0、其中不是乘客的也不少于上限，就受 6 点 `cramming` 伤害。
///
/// `crowd` 是碰到的实体，`near` 是 1 格内别的玩家数（推过人的话）。两个上界加起来不够就返回，
/// 平时每人每刻只比一次大小。上界够了先抽签再细数，拥挤的地方四次里只细数一次；官方先数清
/// 再抽，名单不够长时不取数，挨不挨打的概率一样。官方在推之前判伤害，这里在推之后：挤压伤害
/// 没有击退，先后看不出来。
///
/// `max_entity_cramming` in `pushEntities`: with at least that many pushable entities touched
/// it draws `nextInt(4)`, and on 0, with at least that many of them not riding, deals 6
/// `cramming` damage.
///
/// `crowd` is the entities touched and `near` the other players within a block (if players
/// were pushed). When the two upper bounds fall short this returns, one comparison per player
/// per tick in ordinary play. Past them it draws before counting exactly, so a crowd is counted
/// one time in four; vanilla counts first and draws nothing for a short list, which leaves the
/// chance of damage the same. Vanilla rolls before pushing and this does after: cramming has no
/// knockback, so the order cannot be seen.
fn cramming_damage(
    region: &mut Region,
    id: PlayerId,
    end: Vec3,
    crowd: PushCrowd,
    near: Option<usize>,
) {
    // 两人的半宽加起来是 0.6。 / The two half widths add up to 0.6.
    const REACH: f64 = 0.61;
    let Ok(limit) = usize::try_from(region.global.block_rules.max_entity_cramming) else {
        return;
    };
    if limit == 0
        || (!crowd.capped && crowd.listed + region.players.len() <= limit)
        || !region.global.ticking.runs_normally
    {
        return;
    }
    let near = near.unwrap_or_else(|| region.player_grid.at_most(end.x, end.z, REACH));
    if !crowd.capped && crowd.listed + near < limit {
        return;
    }
    let Some(player) = region.players.get_mut(&id) else {
        return;
    };
    if player.dead
        || matches!(player.game_mode, GameMode::Creative | GameMode::Spectator)
        || player.random.next_int_bounded(4) != 0
    {
        return;
    }
    if !crowd.capped
        && crowd.listed + region.player_grid.count_touching(end.x, end.z, REACH) < limit
    {
        return;
    }
    let player = &region.players[&id];
    let bounds = box_at(player, end);
    let mut on_foot = 0;
    for other in region.player_grid.touching(end.x, end.z, REACH) {
        let Some(target) = region.players.get(&other) else {
            continue;
        };
        if other != id
            && !target.dead
            && target.game_mode != GameMode::Spectator
            && !target.riding.is_passenger()
            && bounds.intersects(movement_box(target))
            && region
                .global
                .scoreboard
                .holders_can_push(&player.name, &target.name)
            && !crate::player_glide::on_climbable_for_push(
                target,
                &PlayerBlocks::new(&region.chunks, &region.block_entities),
            )
        {
            on_foot += 1;
        }
    }
    let crowd = if crowd.capped && on_foot < limit {
        let team = region.global.scoreboard.team_index_of(&player.name);
        let (mut level, ticks) = region.entity_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        PushCrowd::count(&mut world, id.0, bounds, team)
    } else {
        crowd
    };
    if on_foot + crowd.listed - crowd.riding >= limit {
        crate::player_hurt::hurt_player(
            region,
            id,
            DamageSource::environment(DamageKind::Cramming),
            6.0,
            &mut None,
        );
    }
}

fn push_nearby_mobs(region: &mut Region, id: PlayerId, end: Vec3) -> PushCrowd {
    if !region.global.ticking.runs_normally || region.entities.is_empty() {
        return PushCrowd::default();
    }
    let Some(player) = region.players.get(&id) else {
        return PushCrowd::default();
    };
    if player.dead || player.game_mode == GameMode::Spectator || player.motion.no_physics {
        return PushCrowd::default();
    }
    let bounds = box_at(player, end);
    let vehicle = player.riding.vehicle;
    let team = region.global.scoreboard.team_index_of(&player.name);
    let pushable = !crate::player_glide::on_climbable_for_push(
        player,
        &PlayerBlocks::new(&region.chunks, &region.block_entities),
    );
    let (mut level, ticks) = region.entity_level();
    let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
    entity::mob::living::push_mobs_from_player(
        &mut world, id.0, end, bounds, vehicle, team, pushable,
    )
}

// 每个连接在 travel 后从临时坐标推开相交玩家，后一个连接会读到前一个施加的速度。返回水平
// 1 格内有几个别的玩家。
// Each connection pushes from its temporary travel position. Later connections see the earlier
// impulses. Returns how many other players are within a block horizontally.
fn push_players(region: &mut Region, id: PlayerId, end: Vec3) -> usize {
    let mut near = 0;
    let Some(player) = region.players.get(&id) else {
        return near;
    };
    if player.dead || player.game_mode == GameMode::Spectator || player.motion.no_physics {
        return near;
    }
    let bounds = box_at(player, end);
    // 两人的半宽加起来是 0.6，取 1 格一个不漏。
    // The two half widths add up to 0.6, so 1 block misses nobody.
    for other in region.player_grid.touching(end.x, end.z, 1.0) {
        if id == other {
            continue;
        }
        near += 1;
        let Some(target) = region.players.get(&other) else {
            continue;
        };
        let player = &region.players[&id];
        if target.dead
            || target.game_mode == GameMode::Spectator
            || target.motion.no_physics
            || (player.riding.vehicle.is_some() && player.riding.vehicle == target.riding.vehicle)
            || !bounds.intersects(movement_box(target))
            || !region
                .global
                .scoreboard
                .holders_can_push(&player.name, &target.name)
        {
            continue;
        }
        let Some((dx, dz)) = entity::mob::living::push_amount(target.position(), end) else {
            continue;
        };
        // `LivingEntity.isPushable`：抓着梯子的人推不动，也不会因为别人被推开而挪动自己。
        // `LivingEntity.isPushable`: a player on a ladder cannot be pushed, not even by the
        // player they push away.
        let blocks = PlayerBlocks::new(&region.chunks, &region.block_entities);
        if crate::player_glide::on_climbable_for_push(target, &blocks) {
            continue;
        }
        let climbing = crate::player_glide::on_climbable_for_push(player, &blocks);
        for (who, sign) in [(id, 1.0), (other, -1.0)] {
            if who == id && climbing {
                continue;
            }
            if let Some(player) = region.players.get_mut(&who) {
                let (v, grounded) = melee_motion(&region.chunks, player);
                player.on_ground = grounded;
                player.motion.delta = v.add(Vec3::new(dx * sign, 0.0, dz * sign));
                player.motion.travel_active = true;
                player.sync.needs_sync = true;
            }
        }
    }
    near
}

// 碰顶只看实体弹性。落地时才检查下落速度、脚下方块与禁止反弹标签。
// Only the entity contributes on ceiling impacts. Floor impacts also test speed and the supporting block.
fn vertical_bounce(
    player: &Player,
    blocks: &PlayerBlocks<'_>,
    end: Vec3,
    movement: f64,
    velocity: f64,
) -> Option<f64> {
    if player.sync.shift_key_down || velocity == 0.0 {
        return None;
    }
    let mut gravity = player.attributes.value(attribute::GRAVITY);
    if velocity < 0.0 && player.effects.has(mob_effect::SLOW_FALLING) {
        gravity = gravity.min(0.01);
    }
    let mut restitution = player.attributes.value(attribute::BOUNCINESS);
    if velocity < 0.0 {
        if -velocity <= gravity {
            return None;
        }
        let on = entity::on_pos(end, player.motion.supporting_block, 0.2, |pos| {
            blocks.state(pos)
        });
        let state = blocks.state(on);
        if state.is_tagged(mc_bamboo_data::tags::block_tags::SUPPRESSES_BOUNCE) {
            return None;
        }
        restitution = restitution.max(f64::from(state.block().bounce_restitution));
    }
    if restitution <= 0.0 {
        return None;
    }
    let portion = movement / velocity;
    let modifier = player.attributes.value(attribute::AIR_DRAG_MODIFIER) as f32;
    let drag = (1.0 - (1.0 - 0.98) * modifier).clamp(0.0, 1.0);
    Some((portion * gravity - velocity) * mth::lerp(portion, 1.0, f64::from(drag)) * restitution)
}

// 连接在 doTick 之后复原坐标，保留 travel 碰撞、重力和阻力更新过的速度。
// The connection restores position after doTick but retains travel velocity after collisions, gravity and drag.
fn travel_velocity(
    player: &mut Player,
    blocks: &PlayerBlocks<'_>,
    border: &mc_bamboo_blocks::WorldBorder,
) -> Option<(Option<emission::Emission>, TravelSegment, bool)> {
    if player.sync.flying || player.sync.is_fall_flying() || player.motion.no_physics {
        player.motion.travel_active = false;
        return None;
    }
    let mut v = player.motion.delta;
    if v.x * v.x + v.z * v.z < 9.0e-6 {
        v.x = 0.0;
        v.z = 0.0;
    }
    if v.y.abs() < 0.003 {
        v.y = 0.0;
    }
    let in_water = player.motion.was_touching_water;
    if !in_water && crate::player_glide::on_climbable(player, blocks) {
        player.motion.fall_distance = 0.0;
        let limit = f64::from(0.15_f32);
        v.x = v.x.clamp(-limit, limit);
        v.z = v.z.clamp(-limit, limit);
        v.y = v.y.max(-limit);
        if v.y < 0.0
            && player.sync.shift_key_down
            && !blocks
                .state(BlockPos::containing(player.position()))
                .is(blocks::SCAFFOLDING)
        {
            v.y = 0.0;
        }
    }
    let falling = v.y <= 0.0;
    let grounded = player.on_ground;
    let modified = |factor: f32, modifier: f32| (1.0 - (1.0 - factor) * modifier).clamp(0.0, 1.0);
    let friction = if player.on_ground {
        let pos = player.position();
        let below = BlockPos::containing(Vec3::new(pos.x, pos.y - 0.5, pos.z));
        modified(
            entity::item::friction(blocks.state(below)),
            player.attributes.value(attribute::FRICTION_MODIFIER) as f32,
        )
    } else {
        1.0
    };
    player.motion.delta = v;
    // 受击后的 travel 和方块推挤都按 EntityDimensions 的 float 尺寸做碰撞。
    // Knockback travel and block pushes use the float dimensions from EntityDimensions.
    let mut step = simulate_movement::<false>(player, v, blocks, border, None, true);
    let end = player.position().add(step.movement);
    apply_simulated_state(player, &step);
    if step.sets_on_ground {
        emission::check_support(player, blocks, end, step.movement);
    }
    if step.attempted.y != step.movement.y
        && let Some(rebound) = vertical_bounce(player, blocks, end, step.movement.y, v.y)
    {
        step.velocity.y = rebound;
        step.emission_velocity.y = rebound;
        step.bounced = true;
    }
    let emission = emission::step(player, blocks, end, step.movement, step.emission_velocity);
    v = step.velocity;
    let segment = TravelSegment {
        from: player.position(),
        to: end,
        original: Some(step.attempted),
    };
    let bounced = step.bounced;
    if bounced {
        player.sync.sync_position();
    }
    let mut gravity = player.attributes.value(attribute::GRAVITY);
    if (if in_water { falling } else { v.y <= 0.0 }) && player.effects.has(mob_effect::SLOW_FALLING)
    {
        gravity = gravity.min(0.01);
    }
    if !bounced && step.vertical_collision_below == Some(true) && v.x == 0.0 && v.z == 0.0 {
        player.motion.travel_active = false;
    }
    if in_water {
        let sprint = player.sync.is_sprinting();
        let mut drag = if sprint { 0.9_f32 } else { 0.8_f32 };
        let mut efficiency = player
            .attributes
            .value(attribute::WATER_MOVEMENT_EFFICIENCY) as f32;
        if !grounded {
            efficiency *= 0.5;
        }
        if efficiency > 0.0 {
            drag += (0.546_000_06 - drag) * efficiency;
        }
        if player.effects.has(mob_effect::DOLPHINS_GRACE) {
            drag = 0.96;
        }
        v = v.multiply(f64::from(drag), f64::from(0.8_f32), f64::from(drag));
        if gravity != 0.0 && !sprint {
            let sink = v.y - gravity / 16.0;
            v.y = if falling && (v.y - 0.005).abs() >= 0.003 && sink.abs() < 0.003 {
                -0.003
            } else {
                sink
            };
        }
        player.motion.delta = v;
        return Some((emission, segment, bounced));
    }
    if let Some(level) = player.effects.amplifier(mob_effect::LEVITATION) {
        v.y += (0.05 * (f64::from(level) + 1.0) - v.y) * 0.2;
    } else {
        v.y -= gravity;
    }
    let modifier = player.attributes.value(attribute::AIR_DRAG_MODIFIER) as f32;
    let drag = f64::from(friction * modified(0.91, modifier));
    player.motion.delta = v.multiply(drag, f64::from(modified(0.98, modifier)), drag);
    Some((emission, segment, bounced))
}

/// 静止玩家碰地后从零应用重力和阻力，按需补算。第一刻还没向下碰撞。
/// Compute idle velocity from rest after a collision. The first tick has not collided yet.
pub(crate) fn melee_motion(chunks: &ChunkStore, player: &Player) -> (Vec3, bool) {
    let motion = &player.motion;
    let raw = (motion.delta, player.on_ground);
    if motion.tick_count == 0
        || motion.delta != Vec3::default()
        || player.riding.is_passenger()
        || player.sync.flying
        || player.sync.is_fall_flying()
        || motion.no_physics
        || player.effects.has(mob_effect::LEVITATION)
    {
        return raw;
    }
    if !supported(chunks, player) {
        return raw;
    }
    // 地面标志只受本刻的移动包约束。静止的后续刻会重新向下碰撞。
    // Only a move in this tick overrides grounding. Later idle ticks collide with the floor again.
    let grounded = player.on_ground
        || (motion.received_move_packets == motion.known_move_packets && motion.tick_count >= 2);
    (riding_travel_delta(player), grounded)
}

fn supported(chunks: &ChunkStore, player: &Player) -> bool {
    let chunks = &ChunkStoreRef::new(chunks);
    let at = player.position();
    if at.y.fract() == 0.0
        && block_state(chunks, BlockPos::containing(at).below()).is_collision_shape_full_block()
    {
        return true;
    }
    let mut slab = movement_box(player);
    slab.max_y = slab.min_y;
    slab.min_y -= 1.0e-6;
    !no_block_collision(
        slab,
        move_context(player),
        CollisionBlocks {
            block_at: |pos| block_state(chunks, pos),
            piston_at: |_| None,
            shulker_at: |_| None,
        },
    )
}

/// 骑着的玩家在 `ServerPlayer.doTick` 之后的服务端速度。`Entity.rideTick` 先把速度清零，
/// 连接那边的 `doTick → Player.tick → LivingEntity.aiStep` 照样跑 `travel`（`Player.travel`
/// 对乘客直接交给 `LivingEntity.travel`），从零起步走一次：
/// - 脚在水里（`isInWater()`，船上没沉的不算）走 `travelInWater`：零速度乘 0.8 还是零，
///   `getFluidFallingAdjustedMovement` 减 `重力 / 16`（靠近 0.005 时取 -0.003）；
/// - 否则走 `travelInAir`：漂浮时 `0.05 × (等级 + 1) × 0.2`，不然减 `getEffectiveGravity()`
///   （速度不朝上，缓降时 `min(重力, 0.01)`），再乘 `computeModifiedFriction(0.98F, AIR_DRAG_MODIFIER)`。
///
/// 水平方向是 `moveRelative` 的输入，这里不算：骑着时只有载具入水溅水声的音量读这份速度，输入最多
/// 让音量差一成左右，听不出来。脚在岩浆里（`travelInLava`）也按空中算，那时载具不会进水。
///
/// A riding player's server velocity after `ServerPlayer.doTick`. `Entity.rideTick` zeroes the
/// velocity first, and the connection's `doTick → Player.tick → LivingEntity.aiStep` still runs
/// `travel` (`Player.travel` hands a passenger straight to `LivingEntity.travel`), one step from
/// zero:
/// - feet in water (`isInWater()`, not in a boat above water) go through `travelInWater`: zero
///   times 0.8 stays zero and `getFluidFallingAdjustedMovement` subtracts `gravity / 16`
///   (taking -0.003 near 0.005);
/// - otherwise `travelInAir`: `0.05 × (amplifier + 1) × 0.2` while levitating, else minus
///   `getEffectiveGravity()` (not moving up, so slow falling caps it at 0.01), times
///   `computeModifiedFriction(0.98F, AIR_DRAG_MODIFIER)`.
///
/// The horizontal part, the `moveRelative` input, is left out: while riding only a vehicle's
/// water splash volume reads this velocity, and the input moves it by about a tenth at most,
/// which cannot be heard. Feet in lava (`travelInLava`) count as air too; the vehicle cannot
/// enter water then.
pub(crate) fn riding_travel_delta(player: &Player) -> Vec3 {
    let gravity = player.attributes.value(attribute::GRAVITY);
    let gravity = if player.effects.has(mob_effect::SLOW_FALLING) {
        gravity.min(0.01)
    } else {
        gravity
    };
    let sprinting = player.sync.shared_flags & ENTITY_FLAG_SPRINTING != 0;
    if player.motion.was_touching_water {
        // 起步速度是零：`isFalling` 为真，`|0 - 0.005| >= 0.003` 恒真，只剩 `|0 - 重力 / 16| < 0.003`。
        // Starting from zero, `isFalling` holds and `|0 - 0.005| >= 0.003` always does, leaving
        // `|0 - gravity / 16| < 0.003`.
        let y = if gravity != 0.0 && !sprinting {
            let sink = gravity / 16.0;
            if sink.abs() < 0.003 { -0.003 } else { -sink }
        } else {
            0.0
        };
        return Vec3::new(0.0, y, 0.0);
    }
    let y = match player.effects.amplifier(mob_effect::LEVITATION) {
        Some(amplifier) => 0.05 * f64::from(amplifier + 1) * 0.2,
        None => -gravity,
    };
    let modifier = player.attributes.value(attribute::AIR_DRAG_MODIFIER) as f32;
    let drag = (1.0 - (1.0 - 0.98_f32) * modifier).clamp(0.0, 1.0);
    Vec3::new(0.0, y * f64::from(drag), 0.0)
}

/// `Player.doWaterSplashEffect` 到 `SPLASH` 之前的那一段：旁观者什么都不做（返回假）；否则按
/// 速度放 `entity.player.splash`（快的是 `splash.high_speed`），`Player.playSound` 不发给自己，
/// 音高用玩家随机源的两个 `nextFloat`；气泡和水花粒子在服务端的 `addParticle` 里什么都不做，
/// 但位置照样从玩家随机源取：13 个气泡各 3 个 `nextDouble`，13 个水花各 2 个。
///
/// `Player.doWaterSplashEffect` up to `SPLASH`: nothing for spectators (returns false);
/// otherwise the speed picks `entity.player.splash` or `splash.high_speed`, sent by
/// `Player.playSound` to everyone but the player, with the pitch from two `nextFloat` of the
/// player's random. The bubble and splash particles do nothing in the server's `addParticle`,
/// but their positions still draw from the player's random: 3 `nextDouble` for each of 13
/// bubbles, 2 for each of 13 splashes.
fn water_splash(region: &mut Region, id: PlayerId) -> bool {
    let Some(player) = region.players.get_mut(&id) else {
        return false;
    };
    if player.game_mode == GameMode::Spectator {
        return false;
    }
    let delta = player.motion.delta;
    let weight = f64::from(0.2_f32);
    let speed = ((delta.x * delta.x * weight + delta.y * delta.y + delta.z * delta.z * weight)
        .sqrt() as f32
        * 0.2)
        .min(1.0);
    let sound = if speed < 0.25 {
        "minecraft:entity.player.splash"
    } else {
        "minecraft:entity.player.splash.high_speed"
    };
    let pitch = 1.0 + (player.random.next_float() - player.random.next_float()) * 0.4;
    // `1.0F + width * 20.0F`：玩家宽 0.6，13 个。 / A 0.6-wide player makes 13 of each.
    for _ in 0..13 * 3 + 13 * 2 {
        player.random.next_double();
    }
    let position = player.position();
    let effects = {
        let (mut level, ticks) = region.block_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        world.play_sound(
            position,
            mc_bamboo_data::sounds::sound_event(sound),
            mc_bamboo_data::sounds::PLAYERS,
            speed,
            pitch,
            true,
        );
        world.drain_effects()
    };
    crate::interaction::send_effects(region, Some(id), &effects);
    true
}

/// 推进服务端的滑翔运动，并在速度因撞墙损失时结算伤害。
/// Advance server-side gliding and apply damage for speed lost to a wall collision.
pub(crate) fn travel_fall_flying(region: &mut Region, id: PlayerId) {
    let Some(player) = region.players.get_mut(&id) else {
        return;
    };
    let prior = player.motion.delta;
    let position = player.position();
    player.motion.delta = glide_velocity(player, prior);
    let blocks = PlayerBlocks::new(&region.chunks, &region.block_entities);
    let simulated = simulate_move(
        player,
        player.motion.delta,
        &blocks,
        &region.global.world_border,
    );
    let end = position.add(simulated.movement);
    player.set_position(&mut region.player_grid, end);
    apply_simulated_state(player, &simulated);
    if player.motion.no_physics {
        player.on_ground = false;
    }
    if simulated.sets_on_ground {
        emission::check_support(player, &blocks, end, simulated.movement);
    }
    let step = emission::step(
        player,
        &blocks,
        end,
        simulated.movement,
        simulated.emission_velocity,
    );
    remember_inside(player, position, end, simulated.attempted, end);
    if let Some(step) = step {
        step.send(region, id, end);
    }
    let horizontal_collision = (simulated.attempted.x - simulated.movement.x).abs() >= 1.0e-5
        || (simulated.attempted.z - simulated.movement.z).abs() >= 1.0e-5;
    if horizontal_collision {
        let loss = horizontal_speed(prior) - horizontal_speed(simulated.velocity);
        let damage = (loss * 10.0 - 3.0) as f32;
        if damage > 0.0 {
            crate::player_hurt::play_fall_sound(region, id, damage as i32, end);
            crate::player_hurt::hurt_player(
                region,
                id,
                DamageSource::environment(DamageKind::FlyIntoWall),
                damage,
                &mut None,
            );
        }
    }
}

fn horizontal_speed(velocity: Vec3) -> f64 {
    (velocity.x * velocity.x + velocity.z * velocity.z).sqrt()
}

fn glide_velocity(player: &Player, prior: Vec3) -> Vec3 {
    let look = Vec3::view_vector(player.yaw, player.pitch);
    let pitch = f64::from(player.pitch * 0.017453292_f32);
    let look_speed = horizontal_speed(look);
    let prior_speed = horizontal_speed(prior);
    let mut gravity = player.attributes.value(attribute::GRAVITY);
    if prior.y <= 0.0 && player.effects.has(mob_effect::SLOW_FALLING) {
        gravity = gravity.min(0.01);
    }
    let cos_pitch = pitch.cos();
    let lift = cos_pitch * cos_pitch;
    let mut velocity = prior.add(Vec3::new(0.0, gravity * (-1.0 + lift * 0.75), 0.0));
    if look_speed > 0.0 {
        if velocity.y < 0.0 {
            let lift = velocity.y * -0.1 * lift;
            velocity = velocity.add(Vec3::new(
                look.x * lift / look_speed,
                lift,
                look.z * lift / look_speed,
            ));
        }
        if pitch < 0.0 {
            let climb = prior_speed * f64::from(-mth::sin(pitch)) * 0.04;
            velocity = velocity.add(Vec3::new(
                -look.x * climb / look_speed,
                climb * 3.2,
                -look.z * climb / look_speed,
            ));
        }
        velocity = velocity.add(Vec3::new(
            (look.x / look_speed * prior_speed - velocity.x) * 0.1,
            0.0,
            (look.z / look_speed * prior_speed - velocity.z) * 0.1,
        ));
    }
    velocity.multiply(
        f64::from(0.99_f32),
        f64::from(0.98_f32),
        f64::from(0.99_f32),
    )
}

/// 本刻还能增加的冻结刻数上界，每个方块访问步最多一次 `FREEZE`。
///
/// Upper bound on freeze gained this tick, with at most one `FREEZE` per block visit step.
pub(crate) fn max_freeze_gain(player: &Player) -> usize {
    let segments = player.motion.pending_inside.len()
        + usize::from(player.sync.is_fall_flying() || player.motion.travel_active);
    if segments == 0 {
        1
    } else {
        segments.saturating_mul(entity::INSIDE_VISIT_STEPS_PER_MOVE + 1)
    }
}

/// 这一刻记下的移动段里，`checkInsideBlocks` 访问到、玩家确实在里面的格子。
///
/// 这一刻没有移动时官方补一段 `oldPosition() → position()`；玩家的 `xOld` 在实体 tick 时
/// 已经记成当前位置，所以就是原地那一段，站着不动也照样检查脚下。
///
/// Without movement this tick vanilla adds `oldPosition() → position()`, which for a player is
/// the current position on both ends, so a standing player still checks its cells.
fn inside_visits(
    chunks: &ChunkStore,
    player: &Player,
    pending: &[TravelSegment],
    debug: Option<&mut mc_bamboo_blocks::game_event::registry::DebugEvents>,
) -> Vec<entity::InsideVisit> {
    let chunks = &ChunkStoreRef::new(chunks);
    let template = movement_box(player);
    let origin = player.position();
    let standing = [TravelSegment {
        from: origin,
        to: origin,
        original: None,
    }];
    let pending = if pending.is_empty() {
        &standing[..]
    } else {
        pending
    };
    let context = EntityContext {
        fall_distance: player.motion.fall_distance,
        bottom: origin.y,
        falling_block: false,
        descending: player.sync.shift_key_down,
        placement: false,
        powder_snow_walkable: wears_leather_boots(player),
        stands_on_lava: false,
    };
    if let Some(debug) = debug.filter(|d| d.intersections) {
        return entity::inside_visits_observed(
            pending,
            |feet| {
                let delta = feet.subtract(origin);
                template.moved(delta.x, delta.y, delta.z)
            },
            context,
            |pos| block_state(chunks, pos),
            |pos, block, fluid| {
                debug.pending.push(
                    mc_bamboo_blocks::game_event::registry::DebugEvent::intersection(
                        pos, block, fluid,
                    ),
                );
            },
        );
    }
    entity::inside_visits(
        pending,
        |feet| {
            let delta = feet.subtract(origin);
            template.moved(delta.x, delta.y, delta.z)
        },
        context,
        &mut |pos| block_state(chunks, pos),
    )
}

/// `Player.makeStuckInBlock`：飞着的玩家不被卡住；否则清摔落距离、换乘数。
fn make_stuck_in_block(player: &mut Player, multiplier: Vec3) {
    if !player.sync.flying {
        player.motion.fall_distance = 0.0;
        player.motion.stuck_speed = multiplier;
    }
}

/// `SweetBerryBushBlock.entityInside` 的伤害条件：长过第 0 级，`getKnownMovement()`
/// 水平上动了，并且有一个轴的位移不小于 `0.003F`。玩家的 `isClientAuthoritative()` 恒真，
/// 读的是客户端报的位移。
fn berry_bush_pricks(state: BlockState, known_movement: Vec3) -> bool {
    let threshold = f64::from(0.003_f32);
    state.try_get(mc_bamboo_blocks::state::AGE_3).unwrap_or(0) != 0
        && known_movement.x * known_movement.x + known_movement.z * known_movement.z > 0.0
        && (known_movement.x.abs() >= threshold || known_movement.z.abs() >= threshold)
}

/// 玩家的 `applyEffectsFromBlocks`：按 `checkInsideBlocks` 的访问顺序逐格分发方块和流体的
/// `entityInside`，火、岩浆、水、细雪和炼药锅的效果排进收集器，扫完一起跑，再看雨、熄火声和
/// `-getFireImmuneTicks()`（[`player_environment::finish_block_effects`]）。
///
/// 旁观者 `noPhysics`，整段跳过；玩家死了就不再进格子（官方的 `isAlive()` 检查）。蜘蛛网、
/// 细雪、甜浆果丛的减速和甜浆果丛的伤害在这里，压力板和绊线交给方块层。
///
/// The player's `applyEffectsFromBlocks`: dispatch the block and fluid `entityInside` per visit;
/// fire, lava, water, powder snow and cauldron effects queue in the collector and run after the
/// scan, followed by rain, the extinguish sound and `-getFireImmuneTicks()`.
fn apply_inside_cells(region: &mut Region, id: PlayerId, visits: Vec<entity::InsideVisit>) {
    let Some(player) = region.players.get(&id) else {
        return;
    };
    if player.game_mode == GameMode::Spectator {
        return;
    }
    let start = player_environment::BlockEffectsStart::of(player);
    let mut collector = player_environment::InsideCollector::new();
    let mut honey_slid = false;
    for visit in visits {
        let (pos, state) = (visit.pos, visit.state);
        if visit.block {
            let Some(player) = region.players.get_mut(&id) else {
                return;
            };
            collector.advance_step(visit.step);
            let contact = player_cell::<false>(
                player,
                &mut region.links,
                &mut region.dimension_requests,
                region.dim,
                pos,
                state,
                &mut collector,
            );
            match contact {
                Cell::Stop => break,
                Cell::Hurt(kind, amount) => {
                    crate::player_hurt::hurt_player(
                        region,
                        id,
                        DamageSource::environment(kind),
                        amount,
                        &mut None,
                    );
                }
                Cell::Block(entity) => {
                    let (mut level, ticks) = region.block_level();
                    let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
                    mc_bamboo_blocks::behaviour::entity_inside::entity_inside(
                        &mut world, pos, state, &entity,
                    );
                    let effects = world.into_effects();
                    crate::interaction::send_effects(region, Some(id), &effects);
                }
                Cell::Gateway => {
                    let (mut level, ticks) = region.block_level();
                    let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
                    if mc_bamboo_blocks::behaviour::misc::end_gateway::EndGatewayBlockEntity::enter(
                        &mut world, pos,
                    ) && let Some(player) = region.players.get_mut(&id)
                    {
                        crate::end_gateway::touch_portal(player, pos, PortalKind::EndGateway);
                    }
                }
                Cell::Bubble(down) => {
                    let above = entity::bubble_column::open_above_state(
                        block_state(&ChunkStoreRef::new(&region.chunks), pos.above()),
                        pos,
                    );
                    if let Some(player) = region.players.get_mut(&id)
                        && bubble_column(player, down, above)
                    {
                        let effects = entity::bubble_column::particles(region.random.source(), pos);
                        crate::interaction::send_effects(region, Some(id), &effects);
                    }
                }
                Cell::Wither => wither_rose(&mut region.hurt_parts(), id),
                Cell::HoneySlide => {
                    if !honey_slid {
                        honey_slid = true;
                        let now = region.tick.game_time();
                        if let Some(player) = region.players.get_mut(&id) {
                            honey_slide(player, now, &mut region.pending_triggers);
                        }
                        honey_slide_effects(region, id);
                    }
                }
                Cell::PowderSnow => {
                    let flake = region.players.get_mut(&id).and_then(|player| {
                        powder_snow(player, &region.chunks, &region.random, pos)
                    });
                    if let Some(flake) = flake {
                        crate::entity_tracking::send_snowflake(region, &flake);
                    }
                    player_environment::powder_snow_inside(&mut collector, pos);
                }
                Cell::Done => {}
            }
            crate::advancement_triggers::record_entered_block(region, id, state);
        }
        if visit.fluid {
            if !region
                .players
                .get(&id)
                .is_some_and(|player| is_alive(player))
            {
                break;
            }
            collector.advance_step(visit.step);
            player_environment::fluid_inside(&mut collector, state);
        }
    }
    player_environment::finish_block_effects(region, id, start, collector);
}

/// 原地一段的 `applyEffectsFromBlocks`：环境对拍在 `baseTick` 之后调官方的
/// `applyEffectsFromBlocks(position(), position())`，这里是同一段。
///
/// The `applyEffectsFromBlocks` of a standing segment: the environment oracle calls the
/// official `applyEffectsFromBlocks(position(), position())` after `baseTick`.
#[cfg(feature = "oracle-samples")]
pub(crate) fn apply_standing_block_effects(region: &mut Region, id: PlayerId) {
    let Some(player) = region.players.get(&id) else {
        return;
    };
    let visits = inside_visits(&region.chunks, player, &[], None);
    apply_inside_cells(region, id, visits);
    player_environment::settle_freeze(region, id);
}

fn is_alive(player: &Player) -> bool {
    !player.dead && player.health.health > 0.0
}

/// `PowderSnowBlock.entityInside` 给玩家的那一半：脚下那一格（`getInBlockState()`）也是细雪
/// 才 `makeStuckInBlock`；这时客户端报的位移水平上动了，就用世界随机源 `nextBoolean()`，
/// 为真再取两个 `randomBetween`，返回要发的雪花粒子。
///
/// The player half of `PowderSnowBlock.entityInside`: `makeStuckInBlock` only when the feet
/// cell (`getInBlockState()`) is powder snow too; then, with horizontal known movement, the
/// level random's `nextBoolean()`, and when true two `randomBetween`, returning the snowflake
/// to send.
fn powder_snow(
    player: &mut Player,
    chunks: &ChunkStore,
    random: &mc_bamboo_blocks::LevelRandom,
    pos: BlockPos,
) -> Option<entity::powder_snow::Snowflake> {
    let feet = BlockPos::containing(player.position());
    if !block_state(&ChunkStoreRef::new(chunks), feet)
        .is_a(mc_bamboo_data::BlockAncestor::PowderSnowBlock)
    {
        return None;
    }
    make_stuck_in_block(
        player,
        Vec3::new(f64::from(0.9_f32), 1.5, f64::from(0.9_f32)),
    );
    let at = player.position();
    entity::powder_snow::snowflake(
        player.motion.known_movement,
        (at.x, at.z),
        pos,
        || random.source().next_boolean(),
        || random.source().next_float(),
    )
}

/// `WitherRoseBlock.getBeeInteractionEffect`：凋零 40 刻，等级 0。
const WITHER_ROSE_TICKS: i32 = 40;

/// `WitherRoseBlock.entityInside` 给玩家：不是和平难度、对 `wither` 伤害不免疫时挂上
/// [`WITHER_ROSE_TICKS`] 刻凋零。创造模式的无敌在 `hurtServer` 里，不挡效果。
/// `ServerPlayer.isInvulnerableTo` 能对上的部分：临时无敌（`invulnerableTime`）、
/// `!hasClientLoaded()`、附魔的伤害免疫；死亡和旁观者在 [`player_cell`] 开头已经拦下。
/// 移动收尾和活塞推动两条路径共用。
///
/// `WitherRoseBlock.entityInside` for a player: outside peaceful and unless invulnerable to
/// `wither` damage, add [`WITHER_ROSE_TICKS`] ticks of wither. Creative invulnerability lives
/// in `hurtServer` and does not block the effect. The modelled part of
/// `ServerPlayer.isInvulnerableTo`: temporary invulnerability, `!hasClientLoaded()` and
/// enchantment immunity; death and spectators stop earlier in [`player_cell`]. Shared by the
/// end of a move and piston pushes.
pub(super) fn wither_rose(parts: &mut crate::player_hurt::HurtParts<'_>, id: PlayerId) {
    if parts.difficulty == 0 {
        return;
    }
    let Some(player) = parts.players.get(&id) else {
        return;
    };
    if player.health.invulnerable_time > 0 || !player.motion.client_loaded() {
        return;
    }
    let source = DamageSource::environment(DamageKind::Wither);
    if crate::player_hurt::invulnerable_to(parts, id, &source) {
        return;
    }
    // `addEffect` 没有来源；改了就照 `onEffectAdded/Updated` 触发 `EffectsChangedTrigger`。
    // `addEffect` has no source; a change fires `EffectsChangedTrigger` as in
    // `onEffectAdded/Updated`.
    if crate::player_effects::give_in(
        &parts.entities.hooks,
        parts.players,
        parts.links,
        id,
        entity::mob::effects::EffectInstance::new(mob_effect::WITHER, WITHER_ROSE_TICKS),
    ) && let Some(events) = parts.pending_triggers.as_deref_mut()
        && let Some(payload) = parts
            .players
            .get(&id)
            .map(|player| crate::player_effects::effects_payload(player))
    {
        events.push(crate::advancement_triggers::PendingEvent {
            player: id,
            trigger: "minecraft:effects_changed",
            payload,
        });
    }
}

enum Cell {
    Done,
    Stop,
    /// 方块当场造成的伤害和伤害量。 / Damage a block deals right away, and its amount.
    Hurt(DamageKind, f32),
    /// 碰到凋灵玫瑰。 / Inside a wither rose.
    Wither,
    /// 在细雪里：卡住要看脚下那一格，效果已经排进收集器之外的部分由调用方做。
    /// Inside powder snow: the slowdown depends on the feet cell; the caller does it.
    PowderSnow,
    Block(mc_bamboo_blocks::behaviour::entity_inside::InsideEntity),
    Gateway,
    /// 不在飞的玩家碰到气泡柱，带 `DRAG_DOWN`。
    /// A player not flying in a bubble column, with its `DRAG_DOWN`.
    Bubble(bool),
    /// 贴着蜂蜜块侧面往下滑（`isSlidingDown`）：一次扫描里第一回由调用方跑 [`honey_slide`] 和
    /// `maybeDoSlideEffects`。
    /// Sliding down the side of a honey block (`isSlidingDown`): the first time in a scan the
    /// caller runs [`honey_slide`] and `maybeDoSlideEffects`.
    HoneySlide,
}

/// 玩家走 `Entity.handleOnAbove/InsideBubbleColumn`：玩家的 `canSimulateMovement()` 在服务端
/// 恒真，速度照改。返回要不要 `sendBubbleColumnParticles`。
///
/// A player through `Entity.handleOnAbove/InsideBubbleColumn`; its `canSimulateMovement()` is
/// always true on the server. Returns whether to send the particles.
pub(super) fn bubble_column(player: &mut Player, down: bool, above: bool) -> bool {
    player.motion.delta = entity::bubble_column::entity_speed(player.motion.delta, down, above);
    if !above {
        player.motion.fall_distance = 0.0;
    }
    above
}

fn player_cell<const PISTON: bool>(
    player: &mut Player,
    links: &mut crate::links::Links,
    requests: &mut Vec<crate::dimension_change::DimensionRequest>,
    dim: mc_bamboo_core::DimId,
    pos: BlockPos,
    state: BlockState,
    collector: &mut player_environment::InsideCollector,
) -> Cell {
    if player.game_mode == GameMode::Spectator || player.dead || player.health.health <= 0.0 {
        return Cell::Stop;
    }
    if state.is_a(mc_bamboo_data::BlockAncestor::PowderSnowBlock) {
        return Cell::PowderSnow;
    }
    if let Some(multiplier) = entity::stuck_multiplier(state) {
        make_stuck_in_block(player, multiplier);
    } else if state.is(blocks::SWEET_BERRY_BUSH) {
        make_stuck_in_block(
            player,
            Vec3::new(f64::from(0.8_f32), 0.75, f64::from(0.8_f32)),
        );
        if berry_bush_pricks(state, player.motion.known_movement) {
            return Cell::Hurt(DamageKind::SweetBerryBush, 1.0);
        }
    } else if PISTON && state.is(blocks::CACTUS) {
        return Cell::Hurt(DamageKind::Cactus, 1.0);
    } else if state.is_a(mc_bamboo_data::BlockAncestor::CampfireBlock) {
        // `CampfireBlock.entityInside`：点着时当场受伤，玩家也是活体。
        // `CampfireBlock.entityInside`: when lit it hurts right away; players are living too.
        if state.try_get(mc_bamboo_blocks::state::LIT).unwrap_or(false) {
            return Cell::Hurt(
                DamageKind::Campfire,
                mc_bamboo_blocks::entity::mob::motion::campfire_damage(state),
            );
        }
    } else if state.is(blocks::BUBBLE_COLUMN) {
        // `Player.onAbove/InsideBubbleColumn`：飞着时什么都不做。`isPrecise` 由扫描判过。
        // `Player.onAbove/InsideBubbleColumn`: nothing while flying; the scan checked `isPrecise`.
        if !player.sync.flying {
            return Cell::Bubble(state.get(mc_bamboo_blocks::state::DRAG));
        }
    } else if state.is(blocks::HONEY_BLOCK) {
        if honey_sliding(player, pos) {
            return Cell::HoneySlide;
        }
    } else if state.is(blocks::END_PORTAL) {
        crate::end_portal::player_inside(player, links, requests, dim, pos);
    } else if let Some(kind) = PortalKind::of(state) {
        if player.riding.vehicle.is_none() && player.sleep.is_none() {
            if kind == PortalKind::EndGateway {
                return Cell::Gateway;
            }
            crate::end_gateway::touch_portal(player, pos, kind);
        }
    } else if mc_bamboo_blocks::behaviour::entity_inside::writes_world(state) {
        return Cell::Block(inside_entity(player, player.id));
    } else if state.is_a(mc_bamboo_data::BlockAncestor::WitherRoseBlock) {
        return Cell::Wither;
    } else if state.is_a(mc_bamboo_data::BlockAncestor::BaseFireBlock) {
        player_environment::fire_inside(collector, state);
    } else if state.is_a(mc_bamboo_data::BlockAncestor::LavaCauldronBlock) {
        player_environment::lava_inside(collector);
    } else if state.is_a(mc_bamboo_data::BlockAncestor::LayeredCauldronBlock) {
        player_environment::cauldron_inside(collector, pos, state);
    }
    Cell::Done
}

/// `HoneyBlock.isSlidingDown` 给玩家：不着地、贴着蜂蜜块侧面、往下掉得够快。
///
/// Bamboo 不在服务端跑玩家的 `travel`（`deltaMovement` 没有重力），`getOldDeltaY(dy) <
/// -0.08` 改用客户端报的竖直位移：滑落时两者都是上一段真正用来移动的竖直速度。
///
/// `HoneyBlock.isSlidingDown` for a player: off the ground, against the side of a honey block
/// and falling fast enough. Bamboo does not run the player's `travel` on the server (no gravity
/// on `deltaMovement`), so `getOldDeltaY(dy) < -0.08` reads the client's vertical displacement
/// instead: while sliding both are the vertical speed the last move used.
fn honey_sliding(player: &Player, pos: BlockPos) -> bool {
    const SLIDE_SPEED: f64 = -0.08;
    // `getBbWidth()`：玩家各姿势的宽都是 0.6F。
    // `getBbWidth()`: every player pose is 0.6F wide.
    !player.on_ground
        && player.motion.known_movement.y < SLIDE_SPEED
        && entity::honey_slide::against_side(pos, player.position(), 0.6)
}

/// 玩家贴着蜂蜜块侧面滑下来：游戏时间是 20 的倍数就触发 `HONEY_BLOCK_SLIDE`
/// （`maybeDoSlideAchievement`），再照 `doSlideMovement` 清摔落距离——不清的话滑到底会按整段高度
/// 摔伤。滑落的速度由客户端自己算，服务端不改。官方滑过一格以后速度就慢了，同一次
/// `applyEffectsFromBlocks` 里别的蜂蜜块不再算滑；Bamboo 不改速度，由调用方保证一次扫描只来一次。
///
/// A player sliding down the side of a honey block: fires `HONEY_BLOCK_SLIDE` when the game time
/// is a multiple of 20 (`maybeDoSlideAchievement`), then resets the fall distance as
/// `doSlideMovement` does; without that, reaching the bottom would hurt as a fall from the whole
/// height. The client computes the slide speed itself and the server leaves it alone. In vanilla
/// one slide slows the player so other honey cells of the same `applyEffectsFromBlocks` do not
/// count; Bamboo keeps the speed, so the callers make sure this runs once per scan.
fn honey_slide(
    player: &mut Player,
    now: i64,
    triggers: &mut Vec<crate::advancement_triggers::PendingEvent>,
) {
    if now % 20 == 0 {
        triggers.push(crate::advancement_triggers::PendingEvent {
            player: player.id,
            trigger: "minecraft:slide_down_block",
            payload: serde_json::json!({"block": "minecraft:honey_block"}),
        });
    }
    player.motion.fall_distance = 0.0;
}

/// `HoneyBlock.maybeDoSlideEffects` 给玩家（玩家都是活体）：两次 `level.random.nextInt(5)`，
/// 第一次中了走 `Player.playSound` 放滑落声（`PLAYERS`，不发给自己，也不看 `Silent`），第二次中了
/// 广播实体事件 53（跟踪他的人和他自己）。
///
/// `HoneyBlock.maybeDoSlideEffects` for a player (always living): two `level.random.nextInt(5)`
/// rolls; the first plays the slide sound through `Player.playSound` (`PLAYERS`, not sent to the
/// player and regardless of `Silent`), the second broadcasts entity event 53 (to the trackers and
/// the player).
fn honey_slide_effects(region: &mut Region, id: PlayerId) {
    let sound = region.random.source().next_int(5) == 0;
    let event = region.random.source().next_int(5) == 0;
    let Some(player) = region.players.get(&id) else {
        return;
    };
    let at = player.position();
    let mut effects = Vec::new();
    if sound {
        effects.push(mc_bamboo_blocks::Effect::Sound {
            sound: i32::from(mc_bamboo_data::sounds::sound_event(
                "minecraft:block.honey_block.slide",
            )),
            source: mc_bamboo_data::sounds::PLAYERS,
            x: at.x,
            y: at.y,
            z: at.z,
            volume: 1.0,
            pitch: 1.0,
            except_initiator: true,
            seed: None,
        });
    }
    if event {
        effects.push(mc_bamboo_blocks::Effect::EntityEvent {
            entity: id.0,
            event: 53,
        });
    }
    crate::interaction::send_effects(region, Some(id), &effects);
}

/// 压力板、绊线、大型垂滴叶眼里的这名玩家：活的、不忽略方块触发，碰撞盒、位置和着地都是
/// 移动之后的。
fn inside_entity(
    player: &Player,
    id: PlayerId,
) -> mc_bamboo_blocks::behaviour::entity_inside::InsideEntity {
    mc_bamboo_blocks::behaviour::entity_inside::InsideEntity {
        uid: id.0,
        bounds: movement_box(player),
        y: player.position().y,
        on_ground: player.on_ground,
        living: true,
        ignores_triggers: false,
        arrow: false,
        falling_block: false,
        boat: false,
        context: mc_bamboo_blocks::game_event::dispatch::EventContext {
            sneaking: player.sync.shift_key_down,
            source_player: Some(id.0),
            source_entity: Some(id.0),
            ..Default::default()
        },
    }
}

fn flying_tick(player: &mut Player) -> bool {
    if player.motion.client_is_floating
        && player.sleep.is_none()
        && !player.riding.is_passenger()
        && !player.dead
        && player.health.health > 0.0
    {
        player.motion.above_ground_ticks = player.motion.above_ground_ticks.wrapping_add(1);
        player.motion.above_ground_ticks > maximum_flying_ticks(player)
    } else {
        player.motion.client_is_floating = false;
        player.motion.above_ground_ticks = 0;
        false
    }
}

/// `getMaximumFlyingTicks`：从玩家属性表读 `Attributes.GRAVITY`。
///
/// `getMaximumFlyingTicks`: reads `Attributes.GRAVITY` from the player's
/// attribute map.
pub(crate) fn maximum_flying_ticks(player: &Player) -> i32 {
    flying_tick_limit(player.attributes.value(attribute::GRAVITY))
}

pub(crate) fn flying_tick_limit(gravity: f64) -> i32 {
    if gravity < f64::from(1.0e-5_f32) {
        return i32::MAX;
    }
    let modifier = 0.08 / gravity;
    mth::ceil(80.0 * modifier.max(1.0))
}

struct Attempt {
    target: Vec3,
    yaw: f32,
    pitch: f32,
    on_ground: bool,
    horizontal_collision: bool,
    /// 官方 `server.allowFlight()`，来自 `server.properties` 的 `allow-flight`。
    ///
    /// Official `server.allowFlight()`, from `allow-flight` in `server.properties`.
    allow_flight: bool,
}

fn apply_change<const CONFIRM: bool>(
    region: &mut Region,
    id: PlayerId,
    mut change: Attempt,
) -> Option<Landing> {
    let player = region.players.get_mut(&id)?;
    change.target = clamp_position(change.target);
    // 睡眠时只核对本刻起点。一格以内连朝向也不更新，不占用本刻移动包计数。
    // Sleeping checks only the tick origin. Within one block ignore even rotation and do not count a move.
    if player.sleep.is_some() {
        if change
            .target
            .subtract(player.motion.first_good)
            .length_sqr()
            > 1.0
        {
            set_rotation(player, change.yaw, change.pitch);
            movement::teleport(
                player,
                &mut region.links,
                &mut region.player_grid,
                region.tick,
                player.position(),
            );
        }
        return None;
    }
    if region.global.ticking.runs_normally && reject_speed(player, &change, &region.global.rules) {
        movement::teleport(
            player,
            &mut region.links,
            &mut region.player_grid,
            region.tick,
            player.position(),
        );
        return None;
    }
    let blocks = &PlayerBlocks::new(&region.chunks, &region.block_entities);
    let start = player.position();
    let was_supported = player.motion.supporting_block.is_some();
    let from_last = change.target.subtract(player.motion.last_good);
    let moved_up = from_last.y > 0.0;
    if player.on_ground && !change.on_ground && moved_up {
        if !CONFIRM
            && region
                .extended_hooks
                .contains(mc_bamboo_plugin::abi::PLAYER_JUMP)
            && crate::plugin::player_jump(
                &mut region.plugins,
                region.global.time.0,
                player,
                change.target,
            )
        {
            movement::teleport(
                player,
                &mut region.links,
                &mut region.player_grid,
                region.tick,
                start,
            );
            return None;
        }
        jump_from_ground(player);
    }
    let stands = player.motion.vertical_collision_below;
    if change.on_ground
        && !stands
        && player.motion.tick_count >= player.motion.last_supported_blocks_send.wrapping_add(200)
    {
        player.motion.last_supported_blocks_send = player.motion.tick_count;
        send_support_blocks(player, &mut region.links, region.dim, blocks);
    }
    let simulated = simulate_move(player, from_last, blocks, &region.global.world_border);
    let end = start.add(simulated.movement);
    apply_simulated_state(player, &simulated);
    if simulated.sets_on_ground {
        emission::check_support(player, blocks, end, simulated.movement);
    }
    if let Some(step) = emission::step(
        player,
        blocks,
        end,
        simulated.movement,
        simulated.emission_velocity,
    ) {
        step.send(region, id, end);
    }
    let player = region.players.get_mut(&id)?;
    let grid = &mut region.player_grid;
    let links = &mut region.links;
    let now = region.tick;
    let border = &region.global.world_border;
    let blocks = &PlayerBlocks::new(&region.chunks, &region.block_entities);

    let mut x_error = change.target.x - end.x;
    let mut y_error = change.target.y - end.y;
    // 官方这个条件恒为真，竖直误差不计入 moved wrongly。
    //
    // This condition is always true in vanilla, so vertical error never counts as moved wrongly.
    if y_error > -0.5 || y_error < 0.5 {
        y_error = 0.0;
    }
    let z_error = change.target.z - end.z;
    let moved_wrongly = x_error * x_error + y_error * y_error + z_error * z_error;
    x_error = moved_wrongly;
    let creative = player.game_mode == GameMode::Creative;
    let spectator = player.game_mode == GameMode::Spectator;
    // 冲量宽限仅跳过位移误差，仍检查超速和新碰撞。
    // Impulse grace exempts only the residual error, leaving speed and new collisions checked.
    let fail = !player.teleport.changing_dimension
        && x_error > MOVED_WRONGLY
        && !creative
        && !spectator
        && player.carried_save.impulse_grace <= 0;
    if fail {
        warn!(
            requested = ?change.target,
            reached = ?end,
            "{} moved wrongly!",
            player.name
        );
    }
    let old_box = movement_box(player);
    let (old_hits_entity, newly_hits_entity) = entity_collisions(
        &region.entities,
        old_box,
        box_at(player, end).moved(
            change.target.x - end.x,
            change.target.y - end.y,
            change.target.z - end.z,
        ),
    );
    // 官方 `level.noCollision(player, oldAABB)` 是方块、实体、边界三样都不碰。
    // 方块在 `no_block_collision` 里，实体和边界单独补上。
    //
    // Vanilla `level.noCollision(player, oldAABB)` means no block, entity or border
    // collision. Blocks live in `no_block_collision`; entities and the border are added here.
    let old_clear = no_block_collision(
        old_box,
        context_at(player, end.y, false),
        CollisionBlocks {
            block_at: |pos: BlockPos| blocks.state(pos),
            piston_at: |pos| blocks.piston(pos),
            shulker_at: |pos| blocks.shulker(pos),
        },
    ) && !old_hits_entity
        && border.no_border_collision(player.position().x, player.position().z, old_box);
    let newly = newly_hits_entity
        || overlaps_new_blocks(
            old_box,
            box_at(player, end),
            end,
            change.target,
            context_at(player, old_box.min_y, true),
            CollisionBlocks {
                block_at: |pos: BlockPos| blocks.state(pos),
                piston_at: |pos| blocks.piston(pos),
                shulker_at: |pos| blocks.shulker(pos),
            },
        );
    let accept = player.motion.no_physics || (!fail || !old_clear) && !newly;
    let crossed = BlockPos::containing(start) != BlockPos::containing(change.target);
    if !CONFIRM
        && accept
        && region
            .extended_hooks
            .contains(mc_bamboo_plugin::abi::PLAYER_MOVE)
        && crate::plugin::player_move(
            &mut region.plugins,
            region.global.time.0,
            player,
            change.target,
            (change.yaw, change.pitch),
            change.on_ground,
        )
    {
        player.motion.reset_flying_ticks();
        movement::teleport(player, links, grid, now, start);
        return check_fall(player, blocks, Vec3::default(), change.on_ground);
    }
    let refused = accept
        && crossed
        && (region.hook_mask & crate::plugin::STEPS != 0
            && crate::plugin::crossing(
                &mut region.plugins,
                region.global.time.0,
                player,
                player.position(),
                change.target,
                region.hook_mask,
            )
            || region
                .extended_hooks
                .contains(mc_bamboo_plugin::abi::REGION_CROSS)
                && crate::plugin::regions::refuses_region(
                    &region.plugins,
                    region.global.time.0,
                    player,
                    change.target,
                    mc_bamboo_plugin::abi::CROSS_WALK,
                ));
    if !accept || refused {
        if refused {
            // 贴着不让进的地方往下掉，会一次次被拉回半空；那是服务端放的，不算他在飞。
            // Falling along a closed place means being put back in mid-air again and again. The
            // server does that, so it is not flying.
            player.motion.reset_flying_ticks();
        }
        set_rotation(player, change.yaw, change.pitch);
        movement::teleport(player, links, grid, now, start);
        return check_fall(player, blocks, Vec3::default(), change.on_ground);
    }

    player.set_position_after_cell_check(grid, change.target, crossed);
    set_rotation(player, change.yaw, change.pitch);
    player.motion.client_is_floating =
        floating_now(player, from_last.y, stands, change.allow_flight, blocks);
    player.on_ground = change.on_ground;
    player.motion.client_horizontal_collision = change.horizontal_collision;
    let client_delta = change.target.subtract(start);
    emission::check_support(player, blocks, change.target, client_delta);
    player.motion.record_known_movement(client_delta);
    // `ServerPlayer.checkMovementStatistics`：按客户端报告的位移算消耗的厘米数。
    // 水 / 梯子 / 游泳的判定直接从玩家当前所在格和脚下格读方块状态，
    // 和官方 `isEyeInFluid` / `isInWater` / `onClimbable` 的方块查询一致。
    let sprinting = player.sync.is_sprinting();
    let feet = BlockPos::containing(change.target);
    let eye = BlockPos::containing(Vec3::new(
        change.target.x,
        change.target.y + player.eye_height(),
        change.target.z,
    ));
    let eye_state = blocks.state(eye);
    let feet_state = blocks.state(feet);
    let eye_in_water = eye_state
        .fluid()
        .is_tagged(mc_bamboo_data::tags::fluid_tags::WATER);
    let fall_flying = player.sync.is_fall_flying();
    let in_water = if fall_flying {
        touches_fluid(player, blocks, fluid_tags::WATER)
    } else {
        feet_state.fluid().is_water()
    };
    let on_climbable = crate::player_glide::on_climbable(player, blocks);
    player.motion.travel_active |= on_climbable;
    // 走出边沿的第一步仍带着上一次碰地后的向下速度。
    // The first step off a ledge retains the downward velocity after the last floor collision.
    if was_supported
        && !player.motion.travel_active
        && !player.sync.flying
        && !fall_flying
        && !player.motion.no_physics
        && player.motion.tick_count > 0
        && (player.motion.supporting_block.is_none()
            || (crossed && !supported(&blocks.chunks, player)))
    {
        if player.motion.delta == Vec3::default() {
            player.motion.delta = riding_travel_delta(player);
        }
        player.motion.travel_active = true;
    }
    let move_state = crate::stats::movement::MoveState {
        swimming: player.motion.swimming,
        eye_in_water,
        in_water,
        on_climbable,
        on_ground: player.on_ground,
        sprinting,
        crouching: player.sync.is_crouching(),
        fall_flying,
    };
    if let Some((stat, centimeters)) =
        crate::stats::movement::on_foot(client_delta.x, client_delta.y, client_delta.z, move_state)
    {
        player.item_use_stats.award_custom(stat, centimeters);
    }
    if let Some(amount) = crate::player_exhaustion::movement(
        client_delta.x,
        client_delta.y,
        client_delta.z,
        player.motion.swimming,
        eye_in_water,
        in_water,
        on_climbable,
        player.on_ground,
        sprinting,
        fall_flying,
    ) {
        crate::player_exhaustion::add(player, amount);
    }
    let landing = check_fall(player, blocks, client_delta, change.on_ground);
    if moved_up && landing.is_none() {
        player.motion.fall_distance = 0.0;
    }
    remember_inside(player, start, end, simulated.attempted, change.target);
    player.motion.last_good = player.position();
    landing
}

fn send_support_blocks(
    player: &mut Player,
    links: &mut crate::links::Links,
    dim: mc_bamboo_core::DimId,
    blocks: &PlayerBlocks<'_>,
) {
    let feet = player.position();
    let half = f64::from(0.6_f32 / 2.0);
    let y = mth::floor(feet.y - f64::from(1.0e-5_f32));
    for z in mth::floor(feet.z - half)..=mth::floor(feet.z + half) {
        for x in mth::floor(feet.x - half)..=mth::floor(feet.x + half) {
            let pos = BlockPos::new(x, y, z);
            let state = blocks.state(pos).0;
            links.send(
                player.id,
                &mc_bamboo_protocol::packet::play::BlockUpdate {
                    pos,
                    state: state as i32,
                },
            );
            if let Some(data) = crate::chunk_broadcast::block_entity_data_frames(
                &blocks.chunks,
                blocks.entities,
                pos,
                state,
            ) {
                links.send_frames(player.id, &data);
            }
            crate::plugin::ghosts::reveal(player, dim, pos);
        }
    }
}

fn check_fall(
    player: &mut Player,
    blocks: &PlayerBlocks<'_>,
    movement: Vec3,
    on_ground: bool,
) -> Option<Landing> {
    let bounds = movement_box(player).inflated(1.0);
    let min = ChunkPos::containing(bounds.min_x.floor(), bounds.min_z.floor());
    let max = ChunkPos::containing(bounds.max_x.ceil(), bounds.max_z.ceil());
    for x in min.x..=max.x {
        for z in min.z..=max.z {
            if !blocks.chunks.is_loaded(ChunkPos::new(x, z)) {
                return None;
            }
        }
    }
    if player.motion.was_touching_water {
        player.motion.fall_distance = 0.0;
        return None;
    }
    let before = player.motion.fall_distance;
    if movement.y < 0.0 {
        player.motion.fall_distance -= f64::from(movement.y as f32);
    }
    if on_ground {
        if player.motion.fall_distance > 0.0 {
            return Some(Landing { movement, before });
        }
        player.motion.fall_distance = 0.0;
    }
    None
}

fn should_check_speed(player: &Player, rules: &crate::gamerules::GameRuleSet) -> bool {
    !player.teleport.changing_dimension
        && rules.bool(gamerules::PLAYER_MOVEMENT_CHECK)
        && (!player.sync.is_fall_flying() || rules.bool(gamerules::ELYTRA_MOVEMENT_CHECK))
}

fn reject_speed(
    player: &mut Player,
    change: &Attempt,
    rules: &crate::gamerules::GameRuleSet,
) -> bool {
    player.motion.received_move_packets = player.motion.received_move_packets.wrapping_add(1);
    let mut packets = player
        .motion
        .received_move_packets
        .wrapping_sub(player.motion.known_move_packets);
    if packets > PACKETS_BEFORE_PENALTY {
        debug!(
            "{} is sending move packets too frequently ({packets} packets since last tick)",
            player.name
        );
        packets = 1;
    }
    if !should_check_speed(player, rules) {
        return false;
    }
    let offset = change.target.subtract(player.motion.first_good);
    let moved = offset.length_sqr();
    let expected = player.motion.delta.length_sqr();
    let limit = if player.sync.is_fall_flying() {
        300.0
    } else {
        METRES_PER_TICK
    };
    // 官方只防原来的飞行速度。插件调快了的，照客户端加速度算出的极限（疾跑水平约每刻 22 格乘
    // 速度，再加上升）放宽。
    // Vanilla only expects the stock flying speed. For a plugin's faster one, allow what the
    // client's acceleration tops out at: about 22 blocks per tick times the speed when sprinting,
    // plus climbing.
    let limit = match player.extras.fly_speed() {
        Some(speed) if player.sync.flying => limit.max((24.0 * speed).powi(2)),
        _ => limit,
    };
    let limit = f64::from(limit * packets as f32);
    if moved - expected > limit {
        warn!(
            from = ?player.motion.first_good,
            "{} moved too quickly! {},{},{}",
            player.name, offset.x, offset.y, offset.z
        );
        return true;
    }
    false
}

struct Simulated {
    bounced: bool,
    emission_velocity: Vec3,
    movement: Vec3,
    attempted: Vec3,
    velocity: Vec3,
    stuck_speed: Vec3,
    /// `None` 表示这一步没有改 `verticalCollisionBelow`。
    ///
    /// `None` means this step left `verticalCollisionBelow` alone.
    vertical_collision_below: Option<bool>,
    sets_on_ground: bool,
}

fn apply_simulated_state(player: &mut Player, simulated: &Simulated) {
    player.motion.delta = simulated.velocity;
    player.motion.stuck_speed = simulated.stuck_speed;
    // 玩家在服务端不是 `isLocalInstanceAuthoritative`，所以只有竖直位移才改落地标记。
    // `move` 里的摔落记录被跳过，只留下后面那次 `doCheckFallDamage`。
    //
    // A server player is not `isLocalInstanceAuthoritative`, so only a vertical move updates the
    // ground flags. The fall record inside `move` is skipped; the later `doCheckFallDamage` remains.
    if let Some(below) = simulated.vertical_collision_below {
        player.motion.vertical_collision_below = below;
        if simulated.sets_on_ground {
            player.on_ground = below;
        }
    }
}

fn simulate_move(
    player: &Player,
    displacement: Vec3,
    blocks: &PlayerBlocks<'_>,
    border: &mc_bamboo_blocks::WorldBorder,
) -> Simulated {
    simulate_movement::<false>(player, displacement, blocks, border, None, false)
}

fn simulate_movement<const EXTERNAL: bool>(
    player: &Player,
    displacement: Vec3,
    blocks: &PlayerBlocks<'_>,
    border: &mc_bamboo_blocks::WorldBorder,
    source: Option<PushSource>,
    travel: bool,
) -> Simulated {
    let mut velocity = player.motion.delta;
    let mut stuck_speed = player.motion.stuck_speed;
    let mut delta = displacement;
    if stuck_speed.length_sqr() > 1.0e-7 {
        if !EXTERNAL || !matches!(source, Some(PushSource::Piston { .. })) {
            delta = delta.multiply(stuck_speed.x, stuck_speed.y, stuck_speed.z);
        }
        stuck_speed = Vec3::default();
        velocity = Vec3::default();
    }
    if player.motion.no_physics {
        return Simulated {
            bounced: false,
            emission_velocity: velocity,
            movement: delta,
            attempted: delta,
            velocity,
            stuck_speed,
            vertical_collision_below: Some(false),
            sets_on_ground: false,
        };
    }
    if !EXTERNAL {
        delta = back_off_from_edge(player, delta, blocks);
    }
    let resolved = sweep_movement(
        delta,
        if EXTERNAL || travel {
            push_bounds(player)
        } else {
            movement_box(player)
        },
        step_height(player),
        player.on_ground,
        move_context(player),
        CollisionBlocks {
            block_at: |pos| blocks.state(pos),
            piston_at: |pos| {
                if EXTERNAL && let Some(source) = source {
                    source.piston_shape(pos, blocks.entities.get::<PistonMoving>(pos))
                } else {
                    blocks.piston(pos)
                }
            },
            shulker_at: |pos| blocks.shulker(pos),
        },
        border,
    );
    let moved_vertically = delta.y.abs() > 0.0;
    let end = player.position().add(resolved);
    let factor = f64::from(block_speed_factor(player, end, blocks));
    let mut bounced = false;
    let hit_x = (delta.x - resolved.x).abs() >= 1.0e-5;
    let hit_z = (delta.z - resolved.z).abs() >= 1.0e-5;
    if (travel || player.sync.is_fall_flying()) && (hit_x || hit_z || delta.y != resolved.y) {
        let restitution = if player.sync.shift_key_down || !(hit_x || hit_z) {
            0.0
        } else {
            player.attributes.value(attribute::BOUNCINESS)
        };
        bounced = restitution > 0.0;
        if hit_x {
            velocity.x = -velocity.x * restitution;
        }
        if delta.y != resolved.y {
            velocity.y = 0.0;
        }
        if hit_z {
            velocity.z = -velocity.z * restitution;
        }
    }
    Simulated {
        emission_velocity: velocity,
        bounced,
        movement: resolved,
        attempted: delta,
        velocity: velocity.multiply(factor, 1.0, factor),
        stuck_speed,
        vertical_collision_below: moved_vertically
            .then_some(delta.y != resolved.y && delta.y < 0.0),
        sets_on_ground: moved_vertically,
    }
}

fn remember_inside(player: &mut Player, start: Vec3, end: Vec3, attempted: Vec3, target: Vec3) {
    let movement_length = end.subtract(start).length_sqr();
    let attempted_length = attempted.length_sqr();
    if movement_length > 1.0e-7 || attempted_length - movement_length < 1.0e-7 {
        player.motion.pending_inside.push(TravelSegment {
            from: start,
            to: end,
            original: Some(attempted),
        });
    }
    if end.distance_to_sqr(target) > f64::from(9.9999994e-11_f32) {
        player.motion.pending_inside.push(TravelSegment {
            from: end,
            to: target,
            original: None,
        });
    }
}

fn floating_now(
    player: &Player,
    oy: f64,
    stands_on_something: bool,
    allow_flight: bool,
    blocks: &PlayerBlocks<'_>,
) -> bool {
    oy >= -0.03125
        && !stands_on_something
        && player.game_mode != GameMode::Spectator
        && !allow_flight
        && !player.may_fly()
        // `ServerGamePacketListenerImpl.handleMovePlayer`：漂浮效果期间
        // 不把悬空记成飞行，80 刻的飞行踢出因此不会误伤。
        // `handleMovePlayer`: levitation exempts the player from the
        // floating check, so the 80-tick flying kick cannot fire.
        && !player.effects.has(mob_effect::LEVITATION)
        && !player.sync.is_fall_flying()
        && !player.auto_spin_attack.is_active()
        && enclosed_in_air(movement_box(player), &mut |pos| blocks.state(pos))
}

pub(crate) fn jump_from_ground(player: &mut Player) {
    // `LivingEntity.getJumpPower` = JUMP_STRENGTH * block factor + getJumpBoostPower()。
    // 跳跃提升每级 +0.1；移动校验要用同一份高度，否则跳跃时会被判成悬空。
    // `getJumpPower`: JUMP_STRENGTH times the block factor plus the jump-boost
    // power (0.1 per level). The movement check must use the same height.
    let boost = player
        .effects
        .amplifier(mob_effect::JUMP_BOOST)
        .map_or(0.0, |amplifier| 0.1 * (amplifier.max(0) as f32 + 1.0));
    let power = player.attributes.value(attribute::JUMP_STRENGTH) as f32 + boost;
    // `ServerPlayer.jumpFromGround`：`super.jumpFromGround()` 之后无条件 `awardStat(Stats.JUMP)`，
    // 跳跃力度太小、`LivingEntity.jumpFromGround` 什么都没做时也记。
    //
    // `ServerPlayer.jumpFromGround` awards `Stats.JUMP` unconditionally after
    // `super.jumpFromGround()`, even when the jump power is too small for
    // `LivingEntity.jumpFromGround` to do anything.
    player
        .item_use_stats
        .award_custom(mc_bamboo_data::registries::custom_stat::JUMP, 1);
    if power <= 1.0e-5 {
        return;
    }
    // `ServerPlayer.jumpFromGround`：疾跑 0.2 / 走路 0.05 点饥饿消耗。
    let sprinting = player.sync.shared_flags & ENTITY_FLAG_SPRINTING != 0;
    crate::player_exhaustion::add(player, crate::player_exhaustion::jump(sprinting));
    let mut delta = player.motion.delta;
    delta.y = f64::from(power).max(delta.y);
    if player.sync.shared_flags & ENTITY_FLAG_SPRINTING != 0 {
        // `(float)(Math.PI / 180)` 再乘 yaw，`Mth.sin` 的参数是这个 float 提升成的 double。
        //
        // `(float)(Math.PI / 180)` times yaw. `Mth.sin` takes that float promoted to double.
        let angle = f64::from(player.yaw * ((std::f64::consts::PI / 180.0) as f32));
        delta.x += f64::from(-mth::sin(angle)) * 0.2;
        delta.z += f64::from(mth::cos(angle)) * 0.2;
    }
    player.sync.needs_sync = true;
    player.motion.travel_active = true;
    player.motion.delta = delta;
}

fn back_off_from_edge(player: &Player, delta: Vec3, blocks: &PlayerBlocks<'_>) -> Vec3 {
    let max_down = step_height(player);
    if player.sync.flying
        || delta.y > 0.0
        || !player.sync.shift_key_down
        || !is_above_ground(player, max_down, blocks)
    {
        return delta;
    }
    let mut x = delta.x;
    let mut z = delta.z;
    let step_x = x.signum() * 0.05;
    let step_z = z.signum() * 0.05;
    while x != 0.0 && can_fall_at_least(player, x, 0.0, f64::from(max_down), blocks) {
        if x.abs() <= 0.05 {
            x = 0.0;
            break;
        }
        x -= step_x;
    }
    while z != 0.0 && can_fall_at_least(player, 0.0, z, f64::from(max_down), blocks) {
        if z.abs() <= 0.05 {
            z = 0.0;
            break;
        }
        z -= step_z;
    }
    while x != 0.0 && z != 0.0 && can_fall_at_least(player, x, z, f64::from(max_down), blocks) {
        if x.abs() <= 0.05 {
            x = 0.0;
        } else {
            x -= step_x;
        }
        if z.abs() <= 0.05 {
            z = 0.0;
        } else {
            z -= step_z;
        }
    }
    Vec3::new(x, delta.y, z)
}

fn is_above_ground(player: &Player, max_down: f32, blocks: &PlayerBlocks<'_>) -> bool {
    player.on_ground
        || player.motion.fall_distance < f64::from(max_down)
            && !can_fall_at_least(
                player,
                0.0,
                0.0,
                f64::from(max_down) - player.motion.fall_distance,
                blocks,
            )
}

fn can_fall_at_least(
    player: &Player,
    delta_x: f64,
    delta_z: f64,
    min_height: f64,
    blocks: &PlayerBlocks<'_>,
) -> bool {
    let bounds = movement_box(player);
    let probe = Aabb::new(
        bounds.min_x + 1.0e-7 + delta_x,
        bounds.min_y - min_height - 1.0e-7,
        bounds.min_z + 1.0e-7 + delta_z,
        bounds.max_x - 1.0e-7 + delta_x,
        bounds.min_y,
        bounds.max_z - 1.0e-7 + delta_z,
    );
    no_block_collision(
        probe,
        move_context(player),
        CollisionBlocks {
            block_at: |pos| blocks.state(pos),
            piston_at: |pos| blocks.piston(pos),
            shulker_at: |pos| blocks.shulker(pos),
        },
    )
}

fn block_speed_factor(player: &Player, position: Vec3, blocks: &PlayerBlocks<'_>) -> f32 {
    // `Player.getBlockSpeedFactor` 在能力飞行或滑翔中直接返回 1。
    // `Player.getBlockSpeedFactor` returns 1 during ability flight or gliding.
    if player.sync.flying || player.sync.is_fall_flying() {
        return 1.0;
    }
    let here_pos = BlockPos::containing(position);
    let state = blocks.state(here_pos);
    let here = state.block().speed_factor;
    if !state.is(blocks::WATER) && !state.is(blocks::BUBBLE_COLUMN) && here == 1.0 {
        let below = BlockPos::new(
            mth::floor(position.x),
            mth::floor(position.y - 0.500001),
            mth::floor(position.z),
        );
        blocks.state(below).block().speed_factor
    } else {
        here
    }
}

/// `canEntityWalkOnPowderSnow` 的 LivingEntity 分支：脚上穿皮革靴。
fn wears_leather_boots(player: &Player) -> bool {
    player
        .inventory
        .equipment(EquipmentSlot::Feet)
        .is_some_and(|boots| boots.item == items::LEATHER_BOOTS && !boots.is_empty())
}

/// 移动与落地支撑查询共用的实体碰撞上下文。
pub(crate) fn move_context(player: &Player) -> CollisionContext {
    CollisionContext::Entity(EntityContext {
        fall_distance: player.motion.fall_distance,
        bottom: player.position().y,
        falling_block: false,
        descending: player.sync.shift_key_down,
        placement: false,
        powder_snow_walkable: wears_leather_boots(player),
        stands_on_lava: false,
    })
}

fn context_at(player: &Player, bottom: f64, placement: bool) -> CollisionContext {
    CollisionContext::Entity(EntityContext {
        fall_distance: player.motion.fall_distance,
        bottom,
        falling_block: false,
        descending: player.sync.shift_key_down,
        placement,
        powder_snow_walkable: wears_leather_boots(player),
        stands_on_lava: false,
    })
}

/// `Player.updatePlayerPose`：想要的姿势依次是游泳、滑翔、激流自旋、蹲下、站立，放不下就蹲下，
/// 再放不下就趴下（爬行）；旁观者和乘客不看放不放得下。连趴着都放不下就保持原样。
///
/// `Player.updatePlayerPose`: the wanted pose is swimming, gliding, riptide spin, crouching or
/// standing, in that order; when it does not fit the player crouches, and lies down (crawls) when
/// that does not fit either. Spectators and passengers skip the fit test. The pose stays put when
/// not even lying down fits.
pub(crate) fn update_body(player: &mut Player, blocks: &PlayerBlocks<'_>) {
    let gliding = player.sync.is_fall_flying();
    let low_body = if gliding {
        FALL_FLYING_BODY
    } else {
        SWIMMING_BODY
    };
    if !body_fits(player, low_body, blocks) {
        return;
    }
    // 趴着的三种姿势刚查过放得下。 / The three low poses were just found to fit.
    let (desired, height) = if player.motion.swimming && !player.sync.flying {
        (Pose::Swimming, None)
    } else if gliding {
        (Pose::FallFlying, None)
    } else if player.auto_spin_attack.is_active() {
        (Pose::SpinAttack, None)
    } else if player.sync.shift_key_down && !player.sync.flying {
        (Pose::Crouching, Some(CROUCHING_BODY))
    } else {
        (Pose::Standing, Some(STANDING_BODY))
    };
    player.motion.pose = if height.is_none_or(|height| body_fits(player, height, blocks))
        || player.game_mode == GameMode::Spectator
        || player.riding.is_passenger()
    {
        desired
    } else if desired != Pose::Crouching && body_fits(player, CROUCHING_BODY, blocks) {
        Pose::Crouching
    } else {
        Pose::Swimming
    };
}

/// `Player.updateSwimming`：飞行时直接清掉，否则走 `Entity.updateSwimming` 的判定。
/// 已经在游泳的只要还在水里就保持，进入游泳要求眼睛也浸在水里。游泳状态按这一 tick
/// 结束时（也就是下一 tick 开始前）的位置算，实体阶段看到的就是官方 `baseTick`
/// 那一刻的值。
///
/// `Player.updateSwimming`: cleared while flying, otherwise the
/// `Entity.updateSwimming` test. A swimming player stays swimming while still in
/// water; entering requires the eye under water too. The flag is computed from the
/// position at the end of this tick (the start of the next one), which is what the
/// entity phase sees at vanilla's `baseTick` moment.
fn update_swimming(
    player: &mut Player,
    blocks: &PlayerBlocks<'_>,
    in_boat: bool,
    hooks: &hooks::EntityHooks,
) -> bool {
    let prev = player.motion.was_touching_water;
    // `Entity.updateInWaterStateAndDoWaterCurrentPushing`：坐在船里不记浸水也不溅水；
    // 否则从非浸水进入浸水且非首刻时调 `doWaterSplashEffect()` → `SPLASH`。
    // `Entity.updateInWaterStateAndDoWaterCurrentPushing`: riding a boat clears water state
    // and suppresses splash; otherwise dry -> wet after the first tick emits `SPLASH`.
    let in_water = !in_boat && touches_fluid(player, blocks, fluid_tags::WATER);
    let splashed = in_water && !prev && player.motion.water_checked;
    if in_water
        && !prev
        && !player.riding.is_passenger()
        // 气泡柱在移动后单独施加速度。 / Bubble columns apply their own velocity after travel.
        && !blocks.state(BlockPos::containing(player.position())).is(blocks::BUBBLE_COLUMN)
        && !supported(&blocks.chunks, player)
    {
        player.motion.travel_active = true;
    }
    player.motion.was_touching_water = in_water;
    player.motion.water_checked = true;
    let swimming = if player.sync.flying {
        false
    } else {
        let sprinting = player.sync.is_sprinting();
        let passenger = player.riding.is_passenger();
        if player.motion.swimming {
            sprinting && in_water && !passenger
        } else {
            let feet = player.position();
            let eye = BlockPos::containing(Vec3::new(feet.x, feet.y + player.eye_height(), feet.z));
            sprinting && !passenger && in_water && fluid_is_water(blocks, eye)
        }
    };
    if hooks.mask & hooks::SWIM != 0
        && swimming != player.motion.swimming
        && hooks.notify(player.entity_subject(), EntityEvent::Swim(swimming))
    {
        return splashed;
    }
    player.motion.swimming = swimming;
    splashed
}

/// 这一格的流体在 `#water` 里。
///
/// Whether the fluid in this cell is water.
fn fluid_is_water(blocks: &PlayerBlocks<'_>, pos: BlockPos) -> bool {
    blocks
        .state(pos)
        .fluid()
        .is_tagged(mc_bamboo_data::tags::fluid_tags::WATER)
}

/// 判断玩家的流体交互盒是否接触该类型的流体。
/// Whether the player's fluid interaction box touches fluid of this type.
pub(crate) fn touches_fluid(player: &Player, blocks: &PlayerBlocks<'_>, tag: FluidTag) -> bool {
    let aabb = movement_box(player).deflated(0.001);
    for x in mth::floor(aabb.min_x)..(aabb.max_x.ceil() as i32) {
        for z in mth::floor(aabb.min_z)..(aabb.max_z.ceil() as i32) {
            for y in mth::floor(aabb.min_y)..(aabb.max_y.ceil() as i32) {
                let pos = BlockPos::new(x, y, z);
                let fluid = blocks.state(pos).fluid();
                if !fluid.is_tagged(tag) {
                    continue;
                }
                let height = if blocks.state(pos.above()).fluid().is_tagged(tag) {
                    1.0
                } else {
                    f64::from(fluid.own_height())
                };
                if f64::from(y) + height >= aabb.min_y {
                    return true;
                }
            }
        }
    }
    false
}

fn body_fits(player: &Player, height: f64, blocks: &PlayerBlocks<'_>) -> bool {
    let box_ = body_box(player, height).deflated(1.0e-7);
    no_block_collision(
        box_,
        move_context(player),
        CollisionBlocks {
            block_at: |pos| blocks.state(pos),
            piston_at: |pos| blocks.piston(pos),
            shulker_at: |pos| blocks.shulker(pos),
        },
    )
}

/// 移动校验使用的当前姿势碰撞盒。
/// `handleMovePlayer` 里实体碰撞的两处：`noCollision(player, oldBox)` 的 `noEntityCollision`，和
/// `isEntityCollidingWithAnythingNew` 里 `getPreMoveCollisions` 的 `getEntityCollisions` 一半。挡玩家的
/// 是服务端 `canBeCollidedWith(player)` 为真的实体：船、活着的潜影贝、静止计时里的快乐恶魂。表里
/// 一个这类实体都没有时（绝大多数时候）什么都不查；有的话只按两个盒子查这一小块。
///
/// 返回（旧盒子 `inflate(1e-7)` 碰到这类实体，新盒子 `deflate(1e-5).inflate(1e-7)` 碰到了旧盒子
/// `deflate(1e-5)` 没碰到的这类实体）。
///
/// The entity half of `handleMovePlayer`'s two collision checks: `noEntityCollision` in
/// `noCollision(player, oldBox)`, and the `getEntityCollisions` part of `getPreMoveCollisions` in
/// `isEntityCollidingWithAnythingNew`. What stops a player is an entity whose server-side
/// `canBeCollidedWith(player)` holds: boats, living shulkers and happy ghasts on their still
/// timeout. With none of them in the table (nearly always) nothing is queried; otherwise only the
/// small area around both boxes is.
///
/// Returns (the old box `inflate(1e-7)` touches such an entity, the new box
/// `deflate(1e-5).inflate(1e-7)` touches one the old box `deflate(1e-5)` does not).
fn entity_collisions(
    entities: &mc_bamboo_blocks::entity::Entities,
    old_box: Aabb,
    new_box: Aabb,
) -> (bool, bool) {
    if !entities.has_hard_colliders() {
        return (false, false);
    }
    let pad = 1.0e-7;
    let shrink = f64::from(1.0e-5_f32);
    let old_query = old_box.inflated(pad);
    let old_deflated = old_box.deflated(shrink);
    let new_query = new_box.deflated(shrink).inflated(pad);
    let area = Aabb::new(
        old_query.min_x.min(new_query.min_x),
        old_query.min_y.min(new_query.min_y),
        old_query.min_z.min(new_query.min_z),
        old_query.max_x.max(new_query.max_x),
        old_query.max_y.max(new_query.max_y),
        old_query.max_z.max(new_query.max_z),
    );
    let (mut old_hit, mut newly) = (false, false);
    entities.for_each_in(area, &mut |other| {
        if other.removed || !entity::store::can_be_collided_with(other, false) {
            return;
        }
        let bounds = other.bounding_box();
        old_hit |= bounds.intersects(old_query);
        newly |= bounds.intersects(new_query) && !bounds.intersects(old_deflated);
    });
    (old_hit, newly)
}

pub(crate) fn movement_box(player: &Player) -> Aabb {
    body_box(player, player.motion.body_height())
}

fn body_box(player: &Player, height: f64) -> Aabb {
    let feet = player.position();
    let half_width = if player.sync.is_fall_flying() || player.motion.pose == Pose::FallFlying {
        f64::from(0.3_f32)
    } else {
        HALF_WIDTH
    };
    Aabb::new(
        feet.x - half_width,
        feet.y,
        feet.z - half_width,
        feet.x + half_width,
        feet.y + height,
        feet.z + half_width,
    )
}

fn box_at(player: &Player, feet: Vec3) -> Aabb {
    let delta = feet.subtract(player.position());
    movement_box(player).moved(delta.x, delta.y, delta.z)
}

pub(crate) fn step_height(player: &Player) -> f32 {
    player.attributes.value(attribute::STEP_HEIGHT) as f32
}

fn clamp_position(position: Vec3) -> Vec3 {
    Vec3::new(
        position.x.clamp(-MAX_HORIZONTAL, MAX_HORIZONTAL),
        position.y.clamp(-MAX_VERTICAL, MAX_VERTICAL),
        position.z.clamp(-MAX_HORIZONTAL, MAX_HORIZONTAL),
    )
}

fn block_state(chunks: &ChunkStoreRef<'_>, pos: BlockPos) -> BlockState {
    BlockState(chunks.block(pos).unwrap_or(blocks::VOID_AIR))
}

/// 玩家移动校验用到的只读方块视图。除了区块表还要带方块实体表：`moving_piston`
/// 是 `dynamicShape`，碰撞形状要从这一格的 [`PistonMoving`] 现算。
///
/// The read-only block view for player movement checks. Besides the chunk store it
/// carries the block-entity table: `moving_piston` is a dynamic shape whose collision
/// shape comes from the [`PistonMoving`] at that cell.
///
/// 读方块经 [`ChunkStoreRef`]：一次移动读的几十格大多在同一个区块里，记住它就不用每格都查
/// 区块表。
///
/// Blocks are read through a [`ChunkStoreRef`]: the dozens of cells one move reads are mostly in
/// the same chunk, and remembering it saves looking the chunk up for each.
pub(crate) struct PlayerBlocks<'a> {
    chunks: ChunkStoreRef<'a>,
    entities: &'a BlockEntities,
}

impl PlayerBlocks<'_> {
    pub(crate) fn new<'a>(chunks: &'a ChunkStore, entities: &'a BlockEntities) -> PlayerBlocks<'a> {
        PlayerBlocks {
            chunks: ChunkStoreRef::new(chunks),
            entities,
        }
    }

    pub(crate) fn state(&self, pos: BlockPos) -> BlockState {
        block_state(&self.chunks, pos)
    }

    pub(crate) fn piston(&self, pos: BlockPos) -> Option<Vec<Aabb>> {
        let entity = self.entities.find_dyn(pos)?;
        entity
            .as_any()
            .downcast_ref::<PistonMoving>()
            .map(PistonMoving::collision_shape)
    }

    pub(crate) fn shulker(&self, pos: BlockPos) -> Option<Aabb> {
        let entity = self.entities.find_dyn(pos)?;
        entity
            .as_any()
            .downcast_ref::<ShulkerBoxEntity>()
            .map(|shulker| shulker.bounding_box(self.state(pos)))
    }
}

/// 一次和官方 `handleMovePlayer` 对照的样本。调用方给出和官方相同的起点、方块和移动包。
///
/// One sample compared with official `handleMovePlayer`. The caller supplies the same start,
/// blocks, and move packets the official listener saw.
pub struct MoveReplay {
    pub mode: GameMode,
    pub shift: bool,
    pub sprint: bool,
    pub flying: bool,
    pub loaded: bool,
    pub blocks: Vec<(BlockPos, u32)>,
    pub start: Vec3,
    pub yaw: f32,
    pub pitch: f32,
    pub on_ground: bool,
    /// 脚上穿着皮革靴，细雪的碰撞形状要用。
    pub boots: bool,
    /// 场景开始时挂着的 (效果注册表 ID, 等级)；移动校验的漂浮 / 摔落 /
    /// 跳跃判定按官方读这些效果。
    ///
    /// The (effect id, amplifier) pairs active at the start. The movement
    /// check reads these for levitation, slow falling and jump boost.
    pub effects: Vec<(i32, i32)>,
    pub packets: Vec<MoveReplayPacket>,
}

/// 样本里的一个包，或者一个没有包的服务端 tick。
///
/// One packet in the sample, or a server tick with no packet.
pub enum MoveReplayPacket {
    Move {
        position: Option<Vec3>,
        rotation: Option<(f32, f32)>,
        on_ground: bool,
        horizontal_collision: bool,
    },
    /// 装备鞘翅，再发送开始滑翔命令。
    /// Equip elytra and send the start-gliding command.
    StartGlide,
    /// 进入睡眠。 / Mark the player as sleeping.
    Sleep,
    /// 正在跨维度。 / Begin changing dimensions.
    ChangeDimension,
    /// 施加突进宽限。 / Grant post-lunge grace.
    Impulse,
    /// 激流自旋。 / Start a riptide spin.
    Spin,
    /// 对拍样本预置服务端速度。
    /// Seed the server's velocity in the replay sample.
    Velocity(Vec3),
    /// 客户端载具位置。 / Client vehicle position.
    Vehicle(Vec3, bool),
    TickEnd,
    ServerTick,
}

/// 整串包跑完之后的结果。`kick` 优先于中途的拉回。
///
/// The result after the whole sequence. `kick` wins over an earlier rubber-band.
pub struct MoveReplayReport {
    pub outcome: &'static str,
    pub position: Vec3,
    pub kicked: bool,
    pub teleports: u32,
    pub fall_distance: f64,
    /// 样本结束时的共享滑翔状态。
    /// Shared glide state at the end of the sample.
    pub fall_flying: bool,
    /// 样本结束时的生命值。
    /// Health at the end of the sample.
    pub health: f32,
    /// 这一串包累计的饥饿消耗（`causeFoodExhaustion`，创造模式为 0）。
    pub exhaustion: f32,
    /// 落地场景的方块状态和每个收件人的原始出站包。
    pub landing: Option<MoveLandingReport>,
    /// 碰方块场景每一步之后的方块状态、计划刻和信号。
    pub inside: Option<MoveInsideReport>,
    /// 每步两名收件人的累计包数，以及感测体收到的事件和源坐标位模式。
    /// Cumulative recipient packet counts and the sensor event and source coordinate bits per step.
    pub steps: Vec<[i64; 6]>,
    /// 每个输入后的载具位置、摔落距离和悬空状态。 / Vehicle position, fall distance and floating state after each input.
    pub vehicle: Vec<[i64; 6]>,
}

/// 碰方块场景（压力板、绊线、甜浆果丛）每一步之后的观察，按样本方块的顺序。
///
/// Per-step observations of an inside-block case, in the order of the sample blocks.
#[derive(Debug, Default)]
pub struct MoveInsideReport {
    /// 方块状态 ID。
    pub states: Vec<Vec<u32>>,
    /// 这一格有没有排着当前方块的计划刻（`hasScheduledTick`）。
    pub ticks: Vec<Vec<bool>>,
    /// `getBestNeighborSignal`。
    pub signals: Vec<Vec<i32>>,
}

/// 回放的三种做法。
#[derive(Clone, Copy, PartialEq, Eq)]
enum ReplayMode {
    Plain,
    Steps,
    /// 落地场景：抓包，结束时补发血量和方块变化。值是 `fallDamage` 规则。
    Landing(bool),
    MountedFall(entity::mob::MobType, u8),
    Vehicle {
        boat: bool,
        no_gravity: bool,
        collider: bool,
    },
    /// 碰方块场景：同样抓包；服务端刻先跑到期的计划刻、广播方块变化，每一步记下观察。
    Inside,
    /// 身边有一个不 tick 的硬碰撞实体：船或潜影贝，放在起点 +x 两格，`overlap` 时就在起点。
    /// One hard-colliding entity that never ticks: a boat or shulker two blocks +x from the
    /// start, or at the start itself with `overlap`.
    Collider {
        shulker: bool,
        overlap: bool,
    },
}

/// 落地场景的实测方块与包体。
/// Observed block states and packet bodies for a landing case.
pub struct MoveLandingReport {
    pub blocks: Vec<u32>,
    pub player_packets: Vec<Vec<u8>>,
    pub observer_packets: Vec<Vec<u8>>,
}

/// 按官方的顺序重放一串移动包：先处理包，服务端 tick 再收尾。
///
/// Replays a move sequence in the official order: packets first, then the server tick epilogue.
pub fn replay_movement(sample: &MoveReplay) -> MoveReplayReport {
    replay_moves(sample, ReplayMode::Plain)
}

/// 重放落地场景，并记录落地玩家和观察者实际收到的包。
/// Replays a landing scene and captures packets received by the falling player and observer.
pub fn replay_landing(sample: &MoveReplay, fall_damage: bool) -> MoveReplayReport {
    replay_moves(sample, ReplayMode::Landing(fall_damage))
}

/// 重放载具与乘客的落地，记录两名玩家收到的包。
/// Replays a mount and rider landing and captures both recipients.
pub fn replay_mounted_fall(
    sample: &MoveReplay,
    kind: entity::mob::MobType,
    distance: u8,
) -> MoveReplayReport {
    replay_moves(sample, ReplayMode::MountedFall(kind, distance))
}

/// 用真实收包入口重放载具的移动序列。 / Replays vehicle packets through the game listener.
pub fn replay_vehicle(
    sample: &MoveReplay,
    boat: bool,
    no_gravity: bool,
    collider: bool,
) -> MoveReplayReport {
    replay_moves(
        sample,
        ReplayMode::Vehicle {
            boat,
            no_gravity,
            collider,
        },
    )
}

/// 重放脚步场景，逐步读附近感测体的真实候选和两条连接上的包。
/// Replay footsteps and observe a nearby sensor and both connections after each input.
pub fn replay_steps(sample: &MoveReplay) -> MoveReplayReport {
    replay_moves(sample, ReplayMode::Steps)
}

/// 重放身边有船或潜影贝的普通移动，检查移动校验把实体碰撞体算进去。
/// Replays a plain move next to a boat or shulker, checking that move validation counts
/// entity collision boxes.
pub fn replay_collider(sample: &MoveReplay, shulker: bool, overlap: bool) -> MoveReplayReport {
    replay_moves(sample, ReplayMode::Collider { shulker, overlap })
}

/// 重放碰方块场景：服务端刻里先跑到期的计划刻、广播方块变化，再收尾玩家的这一刻
/// （`applyEffectsFromBlocks`）；每一步之后记下样本方块的状态、计划刻和信号，并抓包。
///
/// Replays an inside-block scene: each server tick runs the due block ticks and broadcasts
/// changes before finishing the player's tick; records the sample blocks after every step.
pub fn replay_inside(sample: &MoveReplay) -> MoveReplayReport {
    replay_moves(sample, ReplayMode::Inside)
}

/// 样本方块此刻的状态、计划刻和信号。
fn observe_inside(region: &mut Region, sample: &MoveReplay, report: &mut MoveInsideReport) {
    let mut states = Vec::new();
    let mut ticks = Vec::new();
    let mut signals = Vec::new();
    let (mut level, block_ticks) = region.block_level();
    let world = mc_bamboo_blocks::World::new(&mut level, block_ticks);
    for (pos, _) in &sample.blocks {
        let state = world.block_state(*pos);
        states.push(state.0);
        ticks.push(world.has_scheduled_tick(*pos, state.block()));
        signals.push(world.best_neighbor_signal(*pos));
    }
    report.states.push(states);
    report.ticks.push(ticks);
    report.signals.push(signals);
}

fn replay_moves(sample: &MoveReplay, mode: ReplayMode) -> MoveReplayReport {
    let landing_fall_damage = match mode {
        ReplayMode::Plain | ReplayMode::Collider { .. } => None,
        ReplayMode::Landing(fall_damage) => Some(fall_damage),
        ReplayMode::Inside
        | ReplayMode::Steps
        | ReplayMode::MountedFall(_, _)
        | ReplayMode::Vehicle { .. } => Some(true),
    };
    let mut inside = (mode == ReplayMode::Inside).then(MoveInsideReport::default);
    let mut region = Region::new(8, 20, false);
    let sink = ReplaySink::default();
    let id = PlayerId(1);
    region.links.add(id, Box::new(sink.clone()));
    let mut player = Player::new(
        id,
        Uuid::nil(),
        "Oracle".to_owned(),
        sample.mode,
        ClientInformation::default(),
        sample.start,
    );
    player.yaw = sample.yaw;
    player.pitch = sample.pitch;
    player.on_ground = sample.on_ground;
    player.sync.shift_key_down = sample.shift;
    if sample.boots {
        player.inventory.slots[8] = ItemStack::new(items::LEATHER_BOOTS, 1);
    }
    player.sync.flying = sample.flying;
    if sample.sprint {
        player.sync.shared_flags |= ENTITY_FLAG_SPRINTING;
    }
    for &(effect, amplifier) in &sample.effects {
        player.effects.add(
            mc_bamboo_blocks::entity::mob::effects::EffectInstance::with_amplifier(
                effect,
                i32::MAX / 2,
                amplifier,
            ),
        );
    }
    crate::player_attributes::rebuild_player(&mut player, false);
    region.insert_player(player);
    for (pos, state) in &sample.blocks {
        region.chunks.set_block(*pos, *state);
    }
    if sample.loaded {
        on_player_loaded(&mut region, id);
    }
    // 官方在第一个 `tickPlayer` 之后 `tickCount` 才离开 0。样本从这一刻开始。
    //
    // Official `tickCount` leaves 0 after the first `tickPlayer`. The sample starts there.
    region.advance_tick();
    finish_tick_with::<false>(&mut region, false);

    let landing_observer = landing_fall_damage.map(|fall_damage| {
        std::sync::Arc::make_mut(&mut region.global.rules).set_saved(
            gamerules::FALL_DAMAGE,
            crate::gamerules::Stored::Bool(fall_damage),
        );
        let observer_id = PlayerId(2);
        let observer_sink = ReplaySink::default();
        let mut observer = Player::new(
            observer_id,
            Uuid::from_u128(2),
            "Observer".to_owned(),
            GameMode::Survival,
            ClientInformation::default(),
            sample.start.add(Vec3::new(2.0, 0.0, 0.0)),
        );
        let center = observer.chunk_pos();
        observer.chunks.set_view_for_test(center, 8);
        if let Some(chunk) = region.players.get(&id).map(|player| player.chunk_pos()) {
            region.set_player_view_for_test(id, chunk, 8);
        }
        region
            .links
            .add(observer_id, Box::new(observer_sink.clone()));
        region.insert_player(observer);
        for player in region.players.values_mut() {
            player.health_sync = crate::player_hurt::HealthSync::of(player);
        }
        crate::entity_sync::sync_entities(&mut region);
        region.links.flush();
        sink.clear();
        observer_sink.clear();
        region.random = mc_bamboo_blocks::LevelRandom::new(1);
        region.sound_seed_generator = mc_bamboo_blocks::LevelRandom::new(12345);
        observer_sink
    });

    if let ReplayMode::Collider { shulker, overlap } = mode {
        let at = if overlap {
            sample.start
        } else {
            sample.start.add(Vec3::new(2.0, 0.0, 0.0))
        };
        region.entities.spawn(if shulker {
            entity::Entity::by_mob_type(entity::mob::MobType::Shulker, at)
        } else {
            entity::Entity::boat(mc_bamboo_data::registries::entity_type::OAK_BOAT, at)
        });
    }
    if let ReplayMode::MountedFall(kind, distance) = mode {
        region.use_entity_ids(mc_bamboo_blocks::EntityIds::starting_at(3));
        let mut vehicle = entity::Entity::by_mob_type(kind, Vec3::new(0.5, 80.0, 0.5));
        vehicle.main_supporting_block = sample.blocks.first().map(|(pos, _)| *pos);
        vehicle.with_mob(|_, mob| mob.invulnerable = true);
        vehicle.passengers.push(id.0);
        let vehicle = region.entities.spawn(vehicle);
        region.players.get_mut(&id).expect("rider").riding.vehicle = Some(vehicle);
        let (mut level, ticks) = region.entity_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        world.cause_passenger_fall(vehicle, distance.into(), 1.0, entity::mob::DamageKind::Fall);
        let effects = world.into_effects();
        crate::interaction::send_effects(&mut region, None, &effects);
    }
    let vehicle = if let ReplayMode::Vehicle {
        boat,
        no_gravity,
        collider,
    } = mode
    {
        use mc_bamboo_data::registries::entity_type::OAK_BOAT;
        region.use_entity_ids(mc_bamboo_blocks::EntityIds::starting_at(3));
        let mut vehicle = if boat {
            entity::Entity::boat(OAK_BOAT, sample.start)
        } else {
            entity::Entity::by_mob_type(entity::mob::MobType::Horse, sample.start)
        };
        vehicle.with_mob(|_, mob| {
            mob.invulnerable = true;
            mob.no_gravity = no_gravity;
            mob.equipment
                .set(EquipmentSlot::Saddle, ItemStack::new(items::SADDLE, 1));
        });
        vehicle.passengers.push(id.0);
        let uid = region.entities.spawn(vehicle);
        region
            .entities
            .with_mut(uid, |e| e.random = entity::JavaRandom::new(7351));
        region.players.get_mut(&id).expect("rider").riding.vehicle = Some(uid);
        if collider {
            region.entities.spawn(entity::Entity::boat(
                OAK_BOAT,
                sample.start.add(Vec3::new(2.0, 0.0, 0.0)),
            ));
        }
        crate::riding::tick(&mut region);
        Some(uid)
    } else {
        None
    };
    let mut vehicle_rows = Vec::new();
    let sensor = BlockPos::new(3, 80, 2);
    let mut steps = Vec::new();
    if mode == ReplayMode::Steps {
        let player = region.players.get_mut(&id).expect("replay player");
        player.random = entity::JavaRandom::new(7351);
        let blocks = PlayerBlocks::new(&region.chunks, &region.block_entities);
        emission::check_support(player, &blocks, sample.start, Vec3::default());
    }
    if vehicle.is_some() {
        crate::entity_tracking::sync(&mut region);
        region.links.flush();
        sink.clear();
        landing_observer.as_ref().expect("observer").clear();
    }
    if mode == ReplayMode::Steps || vehicle.is_some() {
        region.chunks.set_block(sensor, blocks::SCULK_SENSOR);
        let (mut level, ticks) = region.block_level();
        mc_bamboo_blocks::World::new(&mut level, ticks).set_block_entity(
            mc_bamboo_blocks::behaviour::misc::sculk_entity::create_block_entity(sensor, false),
        );
    }
    for packet in &sample.packets {
        if !region.links.is_open(id) {
            break;
        }
        match packet {
            MoveReplayPacket::Move {
                position,
                rotation,
                on_ground,
                horizontal_collision,
            } => on_move_player(
                &mut region,
                id,
                *position,
                *rotation,
                *on_ground,
                *horizontal_collision,
            ),
            MoveReplayPacket::Vehicle(to, grounded) => {
                crate::riding::on_move_vehicle(&mut region, id, *to, 0.0, 0.0, *grounded)
            }
            MoveReplayPacket::Sleep => {
                if let Some(p) = region.players.get_mut(&id) {
                    p.sleep = Some(crate::sleep::Sleeping {
                        pos: BlockPos::containing(p.position()),
                        counter: 0,
                    });
                }
            }
            MoveReplayPacket::ChangeDimension => {
                if let Some(p) = region.players.get_mut(&id) {
                    p.teleport.changing_dimension = true;
                }
            }
            MoveReplayPacket::Impulse => {
                if let Some(p) = region.players.get_mut(&id) {
                    p.carried_save.apply_lunge_grace();
                }
            }
            MoveReplayPacket::Spin => {
                if let Some(p) = region.players.get_mut(&id) {
                    p.auto_spin_attack.ticks = 20;
                }
            }
            MoveReplayPacket::StartGlide => {
                if let Some(player) = region.players.get_mut(&id)
                    && let Some(chest) = player.inventory.equipment_mut(EquipmentSlot::Chest)
                {
                    *chest = ItemStack::new(items::ELYTRA, 1);
                }
                crate::entity_sync::on_player_command(
                    &mut region,
                    id,
                    mc_bamboo_protocol::packet::play::PlayerCommandKind::StartFallFlying,
                    0,
                );
            }
            MoveReplayPacket::Velocity(velocity) => {
                if let Some(player) = region.players.get_mut(&id) {
                    player.motion.delta = *velocity;
                }
            }
            MoveReplayPacket::TickEnd => on_client_tick_end(&mut region, id),
            MoveReplayPacket::ServerTick => {
                region.advance_tick();
                if mode == ReplayMode::Steps {
                    region
                        .players
                        .get_mut(&id)
                        .expect("replay player")
                        .entity_ticks += 1;
                }
                if inside.is_some() {
                    // 移动重放里没有命令方块，全局类命令无处可去：排队端口收下就丢。
                    // Movement replays hold no command blocks; a queued port is enough.
                    let mut effects = Vec::new();
                    crate::interaction::run_block_ticks(
                        &mut crate::global_port::GlobalPort::Queued(&mut effects),
                        &mut region,
                    );
                    crate::chunk_broadcast::broadcast_changes(&mut region);
                }
                if let Some(uid) = vehicle {
                    region.entities.with_mut(uid, |e| e.tick_count += 1);
                    crate::riding::tick(&mut region);
                }
                crate::player_glide::tick(&mut region);
                // 移动夹具只在滑翔时调用 travel，不跑 aiStep 的玩家互推。观察者只收包。
                // The movement fixture travels only while gliding and skips aiStep pushes. Observers only receive packets.
                finish_tick_with::<false>(&mut region, true);
            }
        }
        if let Some(uid) = vehicle {
            let v = region.entities.get(uid).expect("vehicle");
            let rider = &region.players[&id].riding;
            vehicle_rows.push([
                v.position.x.to_bits() as i64,
                v.position.y.to_bits() as i64,
                v.position.z.to_bits() as i64,
                v.fall_distance.to_bits() as i64,
                i64::from(rider.floating_ticks),
                i64::from(rider.client_vehicle_floating),
            ]);
        }
        if mode == ReplayMode::Steps || vehicle.is_some() {
            use mc_bamboo_blocks::behaviour::misc::sculk_entity::{
                SculkSensorEntity, create_block_entity,
            };
            region.links.flush();
            let mut row = [
                sink.packets().len() as i64,
                landing_observer.as_ref().expect("observer").packets().len() as i64,
                -1,
                0,
                0,
                0,
            ];
            if let Some((event, pos, _)) = region
                .block_entities
                .get::<SculkSensorEntity>(sensor)
                .and_then(SculkSensorEntity::candidate)
            {
                row[2..].copy_from_slice(&[
                    i64::from(event.id()),
                    pos.x.to_bits() as i64,
                    pos.y.to_bits() as i64,
                    pos.z.to_bits() as i64,
                ]);
                region
                    .block_entities
                    .insert(create_block_entity(sensor, false));
            }
            steps.push(row);
        }
        if let Some(report) = &mut inside {
            observe_inside(&mut region, sample, report);
        }
    }
    if landing_observer.is_some() {
        crate::player_hurt::tick(&mut region);
        crate::chunk_broadcast::broadcast_changes(&mut region);
    }
    region.links.flush();
    let teleports = sink.teleports();
    let kicked = !region.links.is_open(id);
    let player = region.players.get(&id).expect("replay player");
    MoveReplayReport {
        outcome: if kicked {
            "kick"
        } else if teleports > 0 {
            "rubber"
        } else {
            "accept"
        },
        position: player.position(),
        kicked,
        teleports,
        fall_distance: player.motion.fall_distance,
        fall_flying: player.sync.is_fall_flying(),
        health: player.health.health,
        exhaustion: player.pending_exhaustion,
        steps,
        vehicle: vehicle_rows,
        landing: landing_observer.map(|observer| MoveLandingReport {
            blocks: sample
                .blocks
                .iter()
                .map(|(pos, _)| region.chunks.block(*pos).unwrap_or(blocks::VOID_AIR))
                .collect(),
            player_packets: sink.packets(),
            observer_packets: observer.packets(),
        }),
        inside,
    }
}

#[derive(Default)]
struct ReplayBytes {
    bytes: Vec<u8>,
}

#[derive(Clone, Default)]
struct ReplaySink(std::sync::Arc<std::sync::Mutex<ReplayBytes>>);

impl PlayerSink for ReplaySink {
    fn send(&mut self, frames: Outgoing) -> bool {
        self.0
            .lock()
            .expect("replay sink")
            .bytes
            .extend(frames.to_raw_bytes());
        true
    }

    fn close(&mut self) {}
}

impl ReplaySink {
    fn clear(&self) {
        self.0.lock().expect("replay sink").bytes.clear();
    }

    fn packets(&self) -> Vec<Vec<u8>> {
        let locked = self.0.lock().expect("replay sink");
        let mut rest = locked.bytes.as_slice();
        let mut packets = Vec::new();
        while let Some(bounds) = find_frame(rest, MAX_FRAME_LEN).expect("replay frame") {
            let end = bounds.header_len + bounds.payload_len;
            packets.push(rest[bounds.header_len..end].to_vec());
            rest = &rest[end..];
        }
        packets
    }

    fn teleports(&self) -> u32 {
        self.packets()
            .iter()
            .filter(|packet| Reader::new(packet).varint().expect("packet id") == PlayerPosition::ID)
            .count() as u32
    }
}

#[cfg(test)]
mod client_load_tests {
    use super::*;

    #[test]
    fn movement_checks_skip_missing_columns_but_reject_new_collisions_even_with_grace() {
        for loaded in [false, true] {
            let (_, mut region, id) = crate::command::tests::world_with("Traveller", 2);
            region.chunks = ChunkStore::loaded();
            let from = Vec3::new(15.5, f64::from(mc_bamboo_world::flat::surface_y() - 1), 0.5);
            let dest = from.add(Vec3::new(1.0, 0.0, 0.0));
            let column = || Box::new(mc_bamboo_world::column::ChunkColumn::from_template());
            region.chunks.load(ChunkPos::new(0, 0), column());
            if loaded {
                region.chunks.load(ChunkPos::new(1, 0), column());
            }
            assert!(
                region
                    .chunks
                    .set_block(BlockPos::containing(from), blocks::AIR)
            );
            let player = region.players.get_mut(&id).unwrap();
            player.game_mode = GameMode::Survival;
            player.motion.mark_loaded();
            player.set_position(&mut region.player_grid, from);
            player.carried_save.apply_lunge_grace();
            on_move_player(&mut region, id, Some(dest), None, true, false);
            assert_eq!(
                region.players[&id].position(),
                if loaded { from } else { dest }
            );
            assert_eq!(
                region.players[&id].teleport.awaiting_position.is_some(),
                loaded
            );
        }
    }

    #[test]
    fn movement_checks_only_ignore_residual_error_during_impulse_grace() {
        for (grace, distance, accepted) in [(0, 3.0, false), (1, 3.0, true), (10, 20.0, false)] {
            let (_, mut region, id) = crate::command::tests::world_with("Traveller", 2);
            let from = Vec3::new(0.5, 80.0, 0.5);
            for y in [80, 81] {
                assert!(
                    region
                        .chunks
                        .set_block(BlockPos::new(1, y, 0), blocks::STONE)
                );
            }
            let player = region.players.get_mut(&id).unwrap();
            player.set_position(&mut region.player_grid, from);
            player.game_mode = GameMode::Survival;
            player.motion.mark_loaded();
            player.carried_save.impulse_grace = grace;
            let to = from.add(Vec3::new(distance, 0.0, 0.0));
            on_move_player(&mut region, id, Some(to), None, false, false);
            assert_eq!(
                region.players[&id].position(),
                if accepted { to } else { from }
            );
        }
    }

    #[test]
    fn movement_checks_sleep_and_spin_before_flying_kicks() {
        let (_, mut region, id) = crate::command::tests::world_with("Traveller", 2);
        let player = region.players.get_mut(&id).unwrap();
        player.motion.mark_loaded();
        let here = player.position();
        player.sleep = Some(crate::sleep::Sleeping {
            pos: BlockPos::containing(here),
            counter: 1,
        });
        player.motion.above_ground_ticks = 80;
        player.motion.client_is_floating = true;
        assert!(!flying_tick(player));
        assert_eq!(player.motion.above_ground_ticks, 0);
        on_move_player(
            &mut region,
            id,
            Some(here.add(Vec3::new(1.0, 0.0, 0.0))),
            Some((45.0, 10.0)),
            false,
            false,
        );
        assert_eq!(region.players[&id].position(), here);
        assert_eq!(region.players[&id].yaw, 0.0);
        on_client_tick_end(&mut region, id);
        on_move_player(
            &mut region,
            id,
            Some(here.add(Vec3::new(1.01, 0.0, 0.0))),
            Some((385.0, 10.0)),
            false,
            false,
        );
        let player = region.players.get_mut(&id).unwrap();
        assert_eq!(player.teleport.awaiting_position, Some(here));
        assert_eq!(player.yaw, 25.0);
        assert_eq!(player.motion.received_move_packets, 0);
        player.sleep = None;
        player.game_mode = GameMode::Survival;
        player.set_position(&mut region.player_grid, Vec3::new(0.5, 80.0, 0.5));
        let blocks = PlayerBlocks::new(&region.chunks, &region.block_entities);
        assert!(floating_now(player, 0.0, false, false, &blocks));
        player.auto_spin_attack.ticks = 20;
        assert!(!floating_now(player, 0.0, false, false, &blocks));
    }

    #[test]
    fn movement_checks_grace_expires_and_dimension_exemption_ends_before_confirmation() {
        let (_, mut region, id) = crate::command::tests::world_with("Traveller", 2);
        let player = region.players.get_mut(&id).unwrap();
        player.motion.mark_loaded();
        player.carried_save.apply_lunge_grace();
        assert_eq!(player.carried_save.impulse_grace, 10);
        for i in (0..10).rev() {
            crate::player_hurt::tick(&mut region);
            assert_eq!(region.players[&id].carried_save.impulse_grace, i);
        }
        let player = region.players.get_mut(&id).unwrap();
        player.teleport.changing_dimension = true;
        let here = player.position();
        assert!(!should_check_speed(player, &region.global.rules));
        player.teleport.awaiting_position = Some(here);
        let latest = player.teleport.latest_id;
        on_accept_teleportation(
            &mut region,
            id,
            latest,
            here.add(Vec3::new(20.0, 0.0, 0.0)),
            (0.0, 0.0),
        );
        let player = &region.players[&id];
        assert!(!player.teleport.changing_dimension);
        assert_eq!(player.teleport.awaiting_position, Some(here));
    }

    #[test]
    fn respawns_keep_the_connections_counts_and_allocate_a_new_teleport_id() {
        use crate::world::tests::{Harness, frames_with_id};
        use mc_bamboo_data::packets::play::clientbound;
        let mut server = Harness::new(2);
        let client = server.join_and_settle("Traveller");
        let region = server.region();
        client.take_frames();
        for credits in [false, true] {
            let player = region.players.get_mut(&client.id).unwrap();
            player.dead = !credits;
            player.motion.tick_count = 125;
            player.motion.last_supported_blocks_send = 99;
            player.motion.received_move_packets = 18;
            player.motion.known_move_packets = 15;
            player.motion.received_movement_this_tick = true;
            player.motion.received_position_this_tick = true;
            player.motion.client_is_floating = true;
            player.motion.above_ground_ticks = 70;
            player.motion.mark_loaded();
            player.motion.known_movement = Vec3::new(1.0, 2.0, 3.0);
            player.prediction.pending_ack = 17;
            player.teleport.changing_dimension = true;
            let previous_id = player.teleport.latest_id;
            let landing = player.position().add(Vec3::new(96.0, 0.0, 0.0));
            let spot = Some(mc_bamboo_blocks::respawn::RespawnSpot {
                position: landing,
                yaw: 10.0,
                pitch: 5.0,
            });
            if credits {
                crate::player_respawn::respawn_after_credits(region, client.id, spot, false);
            } else {
                crate::player_respawn::respawn_resolved(region, client.id, spot, false);
            }
            let player = &region.players[&client.id];
            let motion = &player.motion;
            assert_eq!((motion.first_good, motion.last_good), (landing, landing));
            assert_eq!(motion.tick_count, 125);
            assert_eq!(motion.last_supported_blocks_send, 99);
            assert_eq!(
                (motion.received_move_packets, motion.known_move_packets),
                (18, 15)
            );
            assert!(motion.received_movement_this_tick && motion.received_position_this_tick);
            assert!(motion.client_is_floating);
            assert_eq!(motion.above_ground_ticks, 70);
            assert_eq!(motion.client_loaded_timeout, 60);
            assert_eq!(motion.known_movement, Vec3::default());
            assert_eq!(player.prediction.pending_ack, 17);
            assert!(!player.teleport.changing_dimension);
            assert_eq!(player.teleport.latest_id, previous_id + 1);
            region.links.flush();
            let frames = client.take_frames();
            let positions = frames_with_id(&frames, clientbound::PLAYER_POSITION);
            assert_eq!(positions.len(), 1);
            assert_eq!(
                Reader::new(&positions[0].body).varint(),
                Ok(previous_id + 1)
            );
            on_accept_teleportation(region, client.id, previous_id + 1, landing, (10.0, 5.0));
            region.links.flush();
            assert!(frames_with_id(&client.take_frames(), clientbound::PLAYER_POSITION).is_empty());
        }
    }

    /// 跨维度到达只动 good 点、速度和这一刻的移动段：加载计时原样留着（走完的不重来，没走完
    /// 的接着走），连接的刻数、收包计数和悬空计数也照旧，飞行踢人不会因为过一次传送门清零。
    ///
    /// A cross-dimension arrival touches only the good points, the velocity and this tick's
    /// movement: the load timer stays as it was (an elapsed timer does not restart and a
    /// running one carries on), and so do the connection's tick, the move packet counts and the
    /// floating count, so a portal trip does not reset the flight kick.
    #[test]
    fn arriving_in_another_dimension_keeps_the_connection_counters() {
        let mut motion = Motion::new(Vec3::default());
        motion.client_loaded_timeout = 17;
        motion.tick_count = 40;
        motion.received_move_packets = 9;
        motion.known_move_packets = 8;
        motion.client_is_floating = true;
        motion.above_ground_ticks = 70;
        motion.delta = Vec3::new(0.5, 0.0, 0.5);
        motion.arrive_in_dimension(Vec3::new(1.0, 2.0, 3.0), Vec3::default());
        assert_eq!(motion.client_loaded_timeout, 17);
        assert_eq!(motion.tick_count, 40);
        assert_eq!(
            (motion.received_move_packets, motion.known_move_packets),
            (9, 8)
        );
        assert!(motion.client_is_floating);
        assert_eq!(motion.above_ground_ticks, 70);
        assert_eq!(motion.first_good, Vec3::new(1.0, 2.0, 3.0));
        assert_eq!(motion.last_good, Vec3::new(1.0, 2.0, 3.0));
        assert_eq!(motion.delta, Vec3::default());
        motion.reset_flying_ticks();
        assert_eq!(motion.above_ground_ticks, 0);
        motion.mark_loaded();
        motion.arrive_in_dimension(Vec3::default(), Vec3::default());
        assert!(motion.client_loaded());
    }
}

#[cfg(test)]
mod riding_delta_tests {
    use super::*;
    use mc_bamboo_blocks::entity::mob::effects::EffectInstance;

    fn rider(slow_falling: bool, in_water: bool) -> Vec3 {
        let mut player = Player::new(
            PlayerId(1),
            Uuid::nil(),
            String::new(),
            GameMode::Survival,
            ClientInformation::default(),
            Vec3::default(),
        );
        if slow_falling {
            let _ = player
                .effects
                .add(EffectInstance::new(mob_effect::SLOW_FALLING, 100));
        }
        player.motion.was_touching_water = in_water;
        riding_travel_delta(&player)
    }

    /// 官方 `rider_splash_*` 跑出来的值：脚不沾水时是重力乘 0.98F（缓降 0.01），沉进水里的船上
    /// `getFluidFallingAdjustedMovement` 给 -0.005（缓降 -0.003）。
    ///
    /// The values the official `rider_splash_*` run gives: with dry feet, gravity times 0.98F
    /// (0.01 under slow falling); in a sunken boat `getFluidFallingAdjustedMovement` gives -0.005
    /// (-0.003 under slow falling).
    #[test]
    fn a_rider_keeps_one_travel_step_of_gravity_from_zero() {
        assert_eq!(
            rider(false, false),
            Vec3::new(0.0, -0.0784000015258789, 0.0)
        );
        assert_eq!(
            rider(true, false),
            Vec3::new(0.0, -0.009800000190734863, 0.0)
        );
        assert_eq!(rider(false, true), Vec3::new(0.0, -0.005, 0.0));
        assert_eq!(rider(true, true), Vec3::new(0.0, -0.003, 0.0));
    }
}

#[cfg(test)]
mod exhaustion_tests {
    use super::*;
    use mc_bamboo_data::blocks;

    /// 用 `replay_movement` 走一段位移，方块表只放脚下 / 眼睛那一格。
    fn exhaust(state: u32, at: BlockPos, sprint: bool, creative: bool) -> f32 {
        let sample = MoveReplay {
            mode: if creative {
                GameMode::Creative
            } else {
                GameMode::Survival
            },
            shift: false,
            sprint,
            flying: false,
            loaded: true,
            blocks: vec![(at, state)],
            start: Vec3::new(0.5, 80.0, 0.5),
            yaw: 0.0,
            pitch: 0.0,
            on_ground: false,
            boots: false,
            effects: Vec::new(),
            packets: vec![MoveReplayPacket::Move {
                position: Some(Vec3::new(1.5, 80.0, 0.5)),
                rotation: None,
                on_ground: false,
                horizontal_collision: false,
            }],
        };
        replay_movement(&sample).exhaustion
    }

    #[test]
    fn water_and_climbable_movements_use_the_official_coefficients() {
        let feet = BlockPos::new(1, 80, 0);
        // 眼睛在水里：1 格 = 100 cm -> 0.01 * 100 * 0.01 = 0.01。
        let eye = BlockPos::new(1, 81, 0);
        let wet = exhaust(blocks::WATER, eye, false, false);
        assert!((wet - 0.01).abs() < 1.0e-6, "eye in water: {wet}");
        // 身体在水里同样按水平位移算。
        let body = exhaust(blocks::WATER, feet, false, false);
        assert!((body - 0.01).abs() < 1.0e-6, "in water: {body}");
        // 梯子上只发统计、不加饥饿消耗。
        let ladder = exhaust(blocks::LADDER, feet, false, false);
        assert_eq!(ladder, 0.0);
        // 创造模式整段跳过。
        assert_eq!(exhaust(blocks::WATER, eye, false, true), 0.0);
        // 改坏确认：眼睛在水里时按普通地面疾跑算会变成 0.1。
        assert_ne!(exhaust(blocks::WATER, eye, true, false), 0.1);
    }
}

#[cfg(test)]
mod inside_tests {
    use mc_bamboo_blocks::state::{AGE_3, POWERED};
    use mc_bamboo_data::blocks;

    use super::*;

    const PLATE: BlockPos = BlockPos::new(0, 79, 0);

    fn step(z: f64) -> [MoveReplayPacket; 3] {
        [
            MoveReplayPacket::Move {
                position: Some(Vec3::new(0.5, 79.0, z)),
                rotation: None,
                on_ground: true,
                horizontal_collision: false,
            },
            MoveReplayPacket::TickEnd,
            MoveReplayPacket::ServerTick,
        ]
    }

    fn idle(ticks: usize) -> Vec<MoveReplayPacket> {
        (0..ticks)
            .flat_map(|_| [MoveReplayPacket::TickEnd, MoveReplayPacket::ServerTick])
            .collect()
    }

    fn sample(mode: GameMode, center: u32, packets: Vec<MoveReplayPacket>) -> MoveReplay {
        let mut blocks = vec![(PLATE, center)];
        for z in -2..=2 {
            blocks.push((BlockPos::new(0, 78, z), blocks::STONE));
        }
        MoveReplay {
            mode,
            shift: false,
            sprint: false,
            flying: false,
            loaded: true,
            blocks,
            start: Vec3::new(0.5, 79.0, -0.31),
            yaw: 0.0,
            pitch: 0.0,
            on_ground: true,
            boots: false,
            effects: Vec::new(),
            packets,
        }
    }

    fn walk_on_and_off() -> Vec<MoveReplayPacket> {
        let mut packets = Vec::from(step(0.5));
        packets.extend(idle(2));
        packets.extend(step(1.31));
        packets.extend(idle(24));
        packets
    }

    fn plate_column(report: &MoveReplayReport) -> Vec<bool> {
        let inside = report.inside.as_ref().expect("inside observations");
        inside
            .states
            .iter()
            .map(|row| mc_bamboo_blocks::BlockState(row[0]).get(POWERED))
            .collect()
    }

    #[test]
    fn a_player_presses_a_wooden_plate_until_the_recheck_after_they_leave() {
        let report = replay_inside(&sample(
            GameMode::Survival,
            blocks::OAK_PRESSURE_PLATE,
            walk_on_and_off(),
        ));
        let pressed = plate_column(&report);
        // 第 1 个服务端刻（下标 2）按下；第 k 个服务端刻在下标 2k + 1（k ≥ 4）。
        // 第 4 个服务端刻已经走开，第 21 个（按下后 20 刻）复查时弹起，下标 43。
        assert!(!pressed[1] && pressed[2], "{pressed:?}");
        assert!(!pressed.last().copied().unwrap_or(true), "{pressed:?}");
        let last_pressed = pressed.iter().rposition(|&on| on).expect("was pressed");
        assert_eq!(last_pressed + 1, 2 * 21 + 1, "{pressed:?}");
    }

    #[test]
    fn spectators_never_press_a_plate() {
        let report = replay_inside(&sample(
            GameMode::Spectator,
            blocks::OAK_PRESSURE_PLATE,
            walk_on_and_off(),
        ));
        assert!(plate_column(&report).iter().all(|&on| !on));
    }

    /// `CampfireBlock.entityInside`：站上点着的营火受 1 点 `campfire` 伤害，灵魂营火 2 点，熄灭的
    /// 不伤人；之后的无敌时间挡住紧跟着的几刻。
    ///
    /// `CampfireBlock.entityInside`: standing on a lit campfire deals 1 `campfire` damage, a soul
    /// campfire 2, an unlit one nothing; the invulnerability that follows blocks the next ticks.
    #[test]
    fn a_player_on_a_lit_campfire_takes_its_fire_damage() {
        use mc_bamboo_blocks::state::LIT;
        let top = 79.0 + 7.0 / 16.0;
        let on_top = |z: f64| MoveReplayPacket::Move {
            position: Some(Vec3::new(0.5, top, z)),
            rotation: None,
            on_ground: true,
            horizontal_collision: false,
        };
        let health = |block: u32, lit: bool| {
            let state = mc_bamboo_blocks::BlockState(block).with(LIT, lit);
            let mut replay = sample(GameMode::Survival, state.0, Vec::new());
            replay.start = Vec3::new(0.5, top, 0.4);
            replay.packets = vec![
                on_top(0.5),
                MoveReplayPacket::TickEnd,
                MoveReplayPacket::ServerTick,
            ];
            replay.packets.extend(idle(3));
            replay_inside(&replay).health
        };
        assert_eq!(health(blocks::CAMPFIRE, true), 19.0);
        assert_eq!(health(blocks::SOUL_CAMPFIRE, true), 18.0);
        assert_eq!(health(blocks::CAMPFIRE, false), 20.0);
    }

    #[test]
    fn a_grown_bush_pricks_only_when_the_client_reported_movement() {
        let grown = mc_bamboo_blocks::BlockState(blocks::SWEET_BERRY_BUSH).with(AGE_3, 1);
        let young = mc_bamboo_blocks::BlockState(blocks::SWEET_BERRY_BUSH).with(AGE_3, 0);
        let walking = Vec3::new(0.0, 0.0, 0.2);
        assert!(berry_bush_pricks(grown, walking));
        assert!(!berry_bush_pricks(young, walking));
        assert!(!berry_bush_pricks(grown, Vec3::default()));
        // 两个轴都小于 0.003F 不算动。
        assert!(!berry_bush_pricks(grown, Vec3::new(0.002, 0.0, 0.002)));
        assert!(berry_bush_pricks(
            grown,
            Vec3::new(0.003_f32.into(), 0.0, 0.0)
        ));
        // 只有竖直位移也不算。
        assert!(!berry_bush_pricks(grown, Vec3::new(0.0, 0.5, 0.0)));
    }

    #[test]
    fn walking_into_a_grown_bush_hurts_once_and_slows_the_player() {
        let mut packets = Vec::from(step(0.3));
        packets.extend(idle(3));
        let grown = mc_bamboo_blocks::BlockState(blocks::SWEET_BERRY_BUSH)
            .with(AGE_3, 3)
            .0;
        let report = replay_inside(&sample(GameMode::Survival, grown, packets));
        assert_eq!(report.health, 19.0);
        let young = replay_inside(&sample(GameMode::Survival, blocks::SWEET_BERRY_BUSH, {
            let mut packets = Vec::from(step(0.3));
            packets.extend(idle(3));
            packets
        }));
        assert_eq!(young.health, 20.0);
    }

    #[test]
    fn flying_players_are_not_stuck() {
        let mut player = Player::new(
            PlayerId(1),
            Uuid::nil(),
            "Flyer".to_owned(),
            GameMode::Creative,
            ClientInformation::default(),
            Vec3::default(),
        );
        player.motion.fall_distance = 3.0;
        player.sync.flying = true;
        make_stuck_in_block(&mut player, Vec3::new(0.25, 0.05, 0.25));
        assert_eq!(player.motion.stuck_speed, Vec3::default());
        assert_eq!(player.motion.fall_distance, 3.0);
        player.sync.flying = false;
        make_stuck_in_block(&mut player, Vec3::new(0.25, 0.05, 0.25));
        assert_eq!(player.motion.stuck_speed, Vec3::new(0.25, 0.05, 0.25));
        assert_eq!(player.motion.fall_distance, 0.0);
    }

    /// 站在气泡柱顶格的玩家走 `onAboveBubbleColumn`：取 8 次世界随机数、速度往上加；
    /// 飞着的玩家什么都不做。
    ///
    /// A player on a bubble column's top cell takes `onAboveBubbleColumn`: eight level-random
    /// draws and an upward speed; a flying player does nothing.
    #[test]
    fn a_player_on_a_bubble_column_draws_the_particle_randoms() {
        for flying in [false, true] {
            let mut region = Region::new(2, 20, false);
            let id = PlayerId(1);
            let column = mc_bamboo_blocks::BlockState(blocks::BUBBLE_COLUMN)
                .with(mc_bamboo_blocks::state::DRAG, false)
                .0;
            for y in 62..=64 {
                region.chunks.set_block(BlockPos::new(0, y, 0), column);
            }
            let mut player = Player::new(
                id,
                Uuid::nil(),
                "Bubbler".to_owned(),
                GameMode::Survival,
                ClientInformation::default(),
                Vec3::new(0.5, 64.0, 0.5),
            );
            player.sync.flying = flying;
            region.insert_player(player);
            let expected = region.random.clone();
            if !flying {
                for _ in 0..8 {
                    expected.source().next_double();
                }
            }
            finish_player::<true>(&mut region, id, true);
            assert_eq!(
                region.random.source().seed(),
                expected.source().seed(),
                "flying {flying}"
            );
            let delta = region.players.get(&id).map(|player| player.motion.delta);
            let rise = if flying { 0.0 } else { 0.1 };
            assert_eq!(delta, Some(Vec3::new(0.0, rise, 0.0)), "flying {flying}");
        }
    }

    /// 只进方块形状、不碰流体的一次访问。 / A visit inside the block shape, no fluid.
    fn block_visit(pos: BlockPos, state: mc_bamboo_blocks::BlockState) -> entity::InsideVisit {
        entity::InsideVisit {
            pos,
            state,
            step: 0,
            block: true,
            fluid: false,
        }
    }

    /// 凋灵玫瑰给玩家挂 40 刻凋零：创造模式照挂；和平难度、临时无敌、客户端还没加载完时不挂；
    /// 旁观者整段跳过。
    ///
    /// A wither rose gives a player 40 ticks of wither, creative included; not in peaceful,
    /// during temporary invulnerability or before the client has loaded; spectators skip it.
    #[test]
    fn a_wither_rose_withers_players_unless_peaceful_or_invulnerable() {
        use crate::world_state::Difficulty;
        let rose = mc_bamboo_blocks::BlockState(blocks::WITHER_ROSE);
        let pos = BlockPos::new(0, 64, 0);
        let run = |mode: GameMode, difficulty: Difficulty, setup: &dyn Fn(&mut Player)| {
            let mut region = Region::new(2, 20, false);
            region.global.difficulty = difficulty;
            region.chunks.set_block(pos, rose.0);
            let id = PlayerId(1);
            let mut player = Player::new(
                id,
                Uuid::nil(),
                "Rose".to_owned(),
                mode,
                ClientInformation::default(),
                Vec3::new(0.5, 64.0, 0.5),
            );
            player.motion.mark_loaded();
            setup(&mut player);
            region.insert_player(player);
            apply_inside_cells(&mut region, id, vec![block_visit(pos, rose)]);
            let player = &region.players[&id];
            player
                .effects
                .entries()
                .into_iter()
                .find(|effect| effect.effect == mob_effect::WITHER)
                .map(|effect| (effect.duration, effect.amplifier))
        };
        let none = |_: &mut Player| {};
        assert_eq!(
            run(GameMode::Survival, Difficulty::Normal, &none),
            Some((WITHER_ROSE_TICKS, 0))
        );
        assert_eq!(
            run(GameMode::Creative, Difficulty::Easy, &none),
            Some((WITHER_ROSE_TICKS, 0))
        );
        assert_eq!(run(GameMode::Survival, Difficulty::Peaceful, &none), None);
        assert_eq!(run(GameMode::Spectator, Difficulty::Hard, &none), None);
        assert_eq!(
            run(GameMode::Survival, Difficulty::Normal, &|player| {
                player.health.invulnerable_time = 5;
            }),
            None
        );
        assert_eq!(
            run(GameMode::Survival, Difficulty::Normal, &|player| {
                player.motion.client_loaded_timeout = CLIENT_LOAD_TIMEOUT;
            }),
            None
        );
    }

    /// 着火的玩家在分层炼药锅里：锅降一层（细雪锅先换成水锅），火灭成 `-20`；出生点保护挡住
    /// 改锅但照样灭火；没着火的玩家不动锅。
    ///
    /// A burning player inside a layered cauldron lowers it one level (a powder snow cauldron
    /// becomes water first) and ends at `-20` fire ticks; spawn protection stops the cauldron
    /// change but not the extinguishing; a player not on fire leaves the cauldron alone.
    #[test]
    fn a_burning_player_lowers_a_layered_cauldron_unless_spawn_protected() {
        use mc_bamboo_blocks::state::LEVEL_CAULDRON;
        let pos = BlockPos::new(0, 64, 0);
        let run = |block: u32, level: i32, fire: i32, protected: bool| {
            let state = mc_bamboo_blocks::BlockState(block).with(LEVEL_CAULDRON, level);
            let mut region = Region::new(2, 20, false);
            if protected {
                region.global.has_ops = true;
                region.global.properties.spawn_protection = 16;
            }
            region.chunks.set_block(pos, state.0);
            let id = PlayerId(1);
            let mut player = Player::new(
                id,
                Uuid::nil(),
                "Cauldron".to_owned(),
                GameMode::Survival,
                ClientInformation::default(),
                Vec3::new(0.5, 64.25, 0.5),
            );
            player.motion.mark_loaded();
            player.environment.remaining_fire_ticks = fire;
            region.insert_player(player);
            apply_inside_cells(&mut region, id, vec![block_visit(pos, state)]);
            (
                region.chunks.block(pos),
                region.players[&id].environment.remaining_fire_ticks,
            )
        };
        let water = |level: i32| {
            Some(
                mc_bamboo_blocks::BlockState(blocks::WATER_CAULDRON)
                    .with(LEVEL_CAULDRON, level)
                    .0,
            )
        };
        assert_eq!(run(blocks::WATER_CAULDRON, 3, 100, false), (water(2), -20));
        assert_eq!(
            run(blocks::WATER_CAULDRON, 1, 100, false),
            (Some(blocks::CAULDRON), -20)
        );
        assert_eq!(
            run(blocks::POWDER_SNOW_CAULDRON, 2, 100, false),
            (water(1), -20)
        );
        assert_eq!(run(blocks::WATER_CAULDRON, 3, 100, true), (water(3), -20));
        assert_eq!(run(blocks::WATER_CAULDRON, 3, 0, false), (water(3), -20));
    }

    /// 玩家非首刻从空气进入水里时发出 `SPLASH`，首刻已在水里不发。
    ///
    /// Entering water after the first tick emits `SPLASH`; spawning already in water does not.
    #[test]
    fn player_entering_water_emits_splash_after_first_tick() {
        use mc_bamboo_blocks::{
            behaviour::misc::sculk_entity::{SculkSensorEntity, create_block_entity},
            game_event::GameEvent,
        };

        let mut region = Region::new(2, 20, false);
        let id = PlayerId(1);
        let sensor = BlockPos::new(3, 64, 0);
        region.chunks.set_block(sensor, blocks::SCULK_SENSOR);
        region
            .chunks
            .set_block(BlockPos::new(0, 64, 0), blocks::WATER);
        {
            let (mut level, ticks) = region.block_level();
            let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
            world.set_block_entity(create_block_entity(sensor, false));
        }
        // 首刻站在干燥位置，完成初始化。
        region.insert_player(Player::new(
            id,
            Uuid::nil(),
            "Swimmer".to_owned(),
            GameMode::Survival,
            ClientInformation::default(),
            Vec3::new(1.5, 64.0, 0.5),
        ));
        finish_player::<true>(&mut region, id, false);
        assert_eq!(
            region
                .block_entities
                .get::<SculkSensorEntity>(sensor)
                .and_then(SculkSensorEntity::candidate),
            None
        );

        // 下一刻走进水格：发 `SPLASH`。
        place_player(&mut region, id, Vec3::new(0.5, 64.0, 0.5));
        finish_player::<true>(&mut region, id, false);
        let candidate = region
            .block_entities
            .get::<SculkSensorEntity>(sensor)
            .and_then(SculkSensorEntity::candidate);
        assert_eq!(
            candidate.map(|(ev, pos, _)| (ev, pos)),
            Some((GameEvent::Splash, Vec3::new(0.5, 64.0, 0.5)))
        );
    }
}

mod block_push;
use block_push::push_bounds;
