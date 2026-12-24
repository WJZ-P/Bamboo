//! 骑乘：上下载具、载具的位置来自客户端、骑手的位置跟着载具走。
//!
//! 官方把玩家控制的载具当成客户端权威：服务端不模拟它的运动（`canSimulateMovement()`
//! 为假），位置只从 `ServerboundMoveVehiclePacket` 来，服务端做移动校验；
//! 骑手的位置在 `rideTick → positionRider` 里由载具决定。这里照这个形状实现：
//! 每刻 `tick` 先处理下车和骑手位置，`on_move_vehicle` 处理车里报上来的位置。
//!
//! Riding: mounting and dismounting, the client-authoritative vehicle position and
//! the rider following it. Vanilla treats a player-controlled vehicle as
//! client-authoritative: the server does not simulate it (`canSimulateMovement()`
//! is false), the position only comes from `ServerboundMoveVehiclePacket` and is
//! validated, and the rider's position is set by `rideTick → positionRider`.
//! This module keeps that shape: [`tick`] handles dismounting and rider
//! placement, [`on_move_vehicle`] takes the position the client reports.

use std::collections::{BTreeMap, BTreeSet};

use mc_bamboo_blocks::entity::{
    EntityKind, EntityPublic, EntityUid, FIRST_ENTITY_ID, KindPublic, enclosed_in_air,
    no_block_collision, overlaps_new_blocks,
};
use mc_bamboo_blocks::{CollisionContext, EntityContext, world::CollisionBlocks};
use mc_bamboo_core::{BlockPos, Hand, Vec3, mth};
use mc_bamboo_data::registries::attribute;
use mc_bamboo_protocol::packet::play::MoveVehicle;

use crate::{inbound::PlayerId, region::Region};
use mc_bamboo_blocks::entity::hooks::{self, RideReason, Subject};

pub(crate) mod dismount;

/// 官方 `ServerGamePacketListenerImpl` 里和载具有关的那几个字段。
///
/// The vehicle fields of vanilla `ServerGamePacketListenerImpl`.
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct Riding {
    /// 这一刻骑着的载具。官方 `Entity.vehicle`。
    ///
    /// The vehicle ridden right now, vanilla `Entity.vehicle`.
    pub(crate) vehicle: Option<EntityUid>,
    /// 上一刻由这名玩家控制的载具。官方 `lastVehicle`，`move_vehicle` 只认它。
    ///
    /// The vehicle this player controlled last tick, vanilla `lastVehicle`;
    /// `move_vehicle` is only accepted for it.
    pub(crate) last_vehicle: Option<EntityUid>,
    /// 官方 `vehicleFirstGood*`：上一刻末的载具位置，用来判「移动太快」。
    ///
    /// Vanilla `vehicleFirstGood*`: the vehicle position at the end of the last
    /// tick, for the "moved too quickly" test.
    pub(crate) first_good: Vec3,
    pub(super) client_vehicle_floating: bool,
    pub(super) floating_ticks: i32,
    /// 官方 `vehicleLastGood*`：上一次接受的载具位置。
    ///
    /// Vanilla `vehicleLastGood*`: the last accepted vehicle position.
    pub(crate) last_good: Vec3,
    /// 官方 `vehiclePositionLastResetAt`，用刻数差代替。
    ///
    /// Vanilla `vehiclePositionLastResetAt`, kept as a tick count.
    pub(crate) last_reset_at: i64,
    /// 官方 `Entity.boardingCooldown`：下车后 60 刻内不能再上。放在骑乘状态里，
    /// 因为它只由上下车改动。
    ///
    /// Vanilla `Entity.boardingCooldown`: 60 ticks after dismounting before another
    /// mount. It lives here because only mounting and dismounting change it.
    pub(crate) boarding_cooldown: i32,
    /// 官方 `ServerPlayer.enteredLavaOnVehiclePosition`：载具进岩浆那一刻玩家的位置。
    ///
    /// Vanilla `ServerPlayer.enteredLavaOnVehiclePosition`: the player's position when the
    /// vehicle entered lava.
    pub(crate) entered_lava_on_vehicle_position: Option<Vec3>,
    /// 已经报给插件的去处，见 [`refuses_step`]；人到这一刻末才挪过去。
    ///
    /// The place already reported to plugins, see [`refuses_step`]; the player is moved there
    /// at the end of the tick.
    told: Option<Vec3>,
}

impl Riding {
    /// `isPassenger()`。
    ///
    /// `isPassenger()`.
    pub(crate) fn is_passenger(&self) -> bool {
        self.vehicle.is_some()
    }

    /// 坐骑被插件的拒绝留在半空：那不是他在飞，「飞行」的计时从头来。
    ///
    /// A plugin's refusal keeps the mount in mid-air. That is not the player flying, so the
    /// flying count starts over.
    fn held_in_place(&mut self) {
        self.client_vehicle_floating = false;
        self.floating_ticks = 0;
    }
}

/// 一份载具的乘客名单（官方 `Entity.getPassengers()`）。玩家和生物共用同一份
/// `MobPublic.passengers`：玩家 ID 小于 [`FIRST_ENTITY_ID`]，生物 ID 不小于它。
/// `getFirstPassenger()` 就是名单里的第 0 项，控制乘客由 `MobPublic` 按这份名单算。
///
/// One vehicle's passenger list (vanilla `Entity.getPassengers()`): players and
/// mobs share `MobPublic.passengers`, with player ids below
/// [`FIRST_ENTITY_ID`]. `getFirstPassenger()` is its first entry.
pub(crate) fn passengers(region: &Region, vehicle: EntityUid) -> Vec<EntityUid> {
    region
        .entities
        .public_at(vehicle)
        .map_or_else(Vec::new, |e| e.passengers.to_vec())
}

/// 玩家 → 载具的完整索引，由唯一的乘客名单反推。玩家侧的 `Riding.vehicle` 必须
/// 和这份名单双向一致；不一致的那一侧由 [`check_consistency`] 报出来。
///
/// The player→vehicle index derived from the one passenger list. A player's
/// `Riding.vehicle` must agree; [`check_consistency`] reports mismatches.
pub(crate) fn player_vehicles(region: &Region) -> BTreeMap<PlayerId, EntityUid> {
    let mut out = BTreeMap::new();
    for public in region.entities.iter_public() {
        let list = &public.passengers[..];
        for &passenger in list {
            if passenger < FIRST_ENTITY_ID {
                out.insert(PlayerId(passenger), public.uid);
            }
        }
    }
    out
}

/// 双向一致：每名在线玩家的 `Riding.vehicle` 恰好对应载具名单里的一个玩家 ID，
/// 名单里的玩家 ID 也都有在线玩家的 `Riding.vehicle`。返回不一致的说明（调试
/// 不变量检查和单测用），空表表示一致。
///
/// Bidirectional invariant: every online player's `Riding.vehicle` has that
/// player in the vehicle's list and vice versa. Returns human-readable
/// mismatches (empty when consistent).
pub(crate) fn check_consistency(region: &Region) -> Vec<String> {
    let mut problems = Vec::new();
    let listed = player_vehicles(region);
    for (id, player) in &region.players {
        match (player.riding.vehicle, listed.get(id)) {
            (Some(vehicle), Some(&other)) if vehicle == other => {}
            (Some(vehicle), None) if awaits_dismount(region, *id, vehicle) => {}
            (None, None) => {}
            (vehicle, found) => problems.push(format!(
                "player {:?}: riding.vehicle={vehicle:?}, passenger list={found:?}",
                id.0
            )),
        }
    }
    for (id, vehicle) in &listed {
        if !region.players.contains_key(id) {
            problems.push(format!(
                "passenger list has player {:?} on {vehicle} without an online player",
                id.0
            ));
        }
    }
    problems
}

/// 玩家骑的载具已经离表（比如刚被 `/kill`），他到这一刻的骑乘步骤（[`tick`]）才下来。
///
/// Whether the player's vehicle has already left (just `/kill`ed, say) and they get off in this
/// tick's riding step ([`tick`]).
pub(crate) fn awaits_dismount(region: &Region, id: PlayerId, vehicle: EntityUid) -> bool {
    region
        .entities
        .departed_vehicle(vehicle)
        .is_some_and(|departed| departed.passengers.contains(&id.0))
}

/// 玩家所在骑乘树的全部实体 uid（根 + 嵌套生物乘客，按 uid 升序）。
/// 跨岛搬迁时按这张表把整棵树从原表搬到目标表，链接原样保留。
///
/// Every entity uid in the player's riding tree (root plus nested mob
/// passengers, uid-ascending). Cross-island moves transfer the whole tree
/// with the links intact.
pub(crate) fn riding_entities(region: &Region, id: PlayerId) -> Vec<EntityUid> {
    let Some(vehicle) = region.players.get(&id).and_then(|p| p.riding.vehicle) else {
        return Vec::new();
    };
    riding_subtree(region, root_vehicle(region, vehicle))
}

/// 和玩家 `id` 在同一棵骑乘树上的玩家，含他自己；没骑着东西时只有他。
/// The players on the riding tree of player `id`, themselves included; just them when they ride
/// nothing.
pub(crate) fn riders_with(region: &Region, id: PlayerId) -> BTreeSet<PlayerId> {
    let mut riders: BTreeSet<PlayerId> = riding_entities(region, id)
        .into_iter()
        .filter_map(|uid| region.entities.public_at(uid))
        .flat_map(|public| public.passengers.iter())
        .map(|&passenger| PlayerId(passenger))
        .filter(|rider| region.players.contains_key(rider))
        .collect();
    riders.insert(id);
    riders
}

/// 取根和下面的全部非玩家乘客，挂载时整组跟着根走。
/// Collect the root and non-player passengers that travel with it on mounting.
pub(crate) fn riding_subtree(region: &Region, root: EntityUid) -> Vec<EntityUid> {
    let mut stack = vec![root];
    let mut seen = std::collections::BTreeSet::new();
    while let Some(uid) = stack.pop() {
        if !seen.insert(uid) || seen.len() > 64 {
            break;
        }
        stack.extend(
            passengers(region, uid)
                .into_iter()
                .filter(|&passenger| passenger >= FIRST_ENTITY_ID),
        );
    }
    seen.into_iter().collect()
}

/// 玩家所在骑乘树的全部实体所在区块（拆岛、跨岛搬迁时整组一起搬）。
/// 玩家不在实体表里，从他直接骑的载具开始，按双向链接遍历整棵树。
///
/// All chunks of the riding tree the player belongs to (an island split or a
/// cross-island move takes the whole group). Players are not in the entity
/// table, so the walk starts at the player's direct vehicle.
pub(crate) fn riding_tree_chunks(
    region: &Region,
    id: PlayerId,
) -> std::collections::BTreeSet<mc_bamboo_core::ChunkPos> {
    let mut out = std::collections::BTreeSet::new();
    let Some(vehicle) = region.players.get(&id).and_then(|p| p.riding.vehicle) else {
        return out;
    };
    let mut stack = vec![root_vehicle(region, vehicle)];
    let mut seen = std::collections::BTreeSet::new();
    while let Some(uid) = stack.pop() {
        if !seen.insert(uid) || seen.len() > 64 {
            break;
        }
        if let Some(public) = region.entities.public_at(uid) {
            out.insert(public.chunk_position());
        }
        stack.extend(
            passengers(region, uid)
                .into_iter()
                .filter(|&passenger| passenger >= FIRST_ENTITY_ID),
        );
    }
    out
}

/// 一棵骑乘树的根（官方 `Entity.getRootVehicle()`）：从玩家直接骑的载具沿
/// `Entity.vehicle` 往上走。玩家不在实体表里，所以第一跳从玩家的载具开始。
/// 坏数据里成环时停在 64 跳，不 panic。
///
/// The root of a riding tree (vanilla `Entity.getRootVehicle()`): walk up from
/// the player's direct vehicle. Players are not in the entity table, so the
/// first hop is their vehicle.
pub(crate) fn root_vehicle(region: &Region, vehicle: EntityUid) -> EntityUid {
    let mut root = vehicle;
    let mut seen = 0;
    while seen < 64
        && let Some(public) = region.entities.public_at(root)
        && let Some(next) = public.vehicle
    {
        root = next;
        seen += 1;
    }
    root
}

/// 整棵树里的玩家乘客数（官方 `countPlayerPassengers` 的玩家侧近似：只数名单
/// 里的玩家 ID）。`hasExactlyOnePlayerPassenger` 用它决定下线时是否移除载具。
///
/// How many player passengers the root's whole tree has (vanilla
/// `countPlayerPassengers`). `hasExactlyOnePlayerPassenger` uses it on leave.
pub(crate) fn player_passenger_count(region: &Region, root: EntityUid) -> usize {
    let mut out = 0;
    let mut stack = vec![root];
    let mut seen = std::collections::BTreeSet::new();
    while let Some(uid) = stack.pop() {
        if !seen.insert(uid) || seen.len() > 64 {
            break;
        }
        for passenger in passengers(region, uid) {
            if passenger < FIRST_ENTITY_ID {
                out += 1;
            } else {
                stack.push(passenger);
            }
        }
    }
    out
}

/// 官方 `ServerPlayer.saveParentVehicle`：只有「骑着东西、根载具不是自己、整棵树
/// 恰好一名玩家乘客」时写 `RootVehicle`。`Attach` 是玩家**直接**骑着的载具的 UUID，
/// `Entity` 是根载具连整棵 `Passengers` 的存档（`Entity.save`）。
///
/// Vanilla `ServerPlayer.saveParentVehicle`: writes `RootVehicle` only while
/// riding, when the root is not the player and the tree has exactly one player
/// passenger. `Attach` is the UUID of the player's direct vehicle; `Entity` is
/// the root's whole `Passengers` tree.
pub(crate) fn root_vehicle_save(region: &Region, id: PlayerId) -> Option<mc_bamboo_nbt::Tag> {
    use mc_bamboo_blocks::archive::entity::write_entity_tree_with_data;
    use mc_bamboo_nbt::Tag;

    let player = region.players.get(&id)?;
    let vehicle = player.riding.vehicle?;
    let root = root_vehicle(region, vehicle);
    if root == id.0 || player_passenger_count(region, root) != 1 {
        return None;
    }
    let root_row = entity_row(region, root)?;
    let entity = write_entity_tree_with_data(
        &root_row,
        &|uid| entity_row(region, uid),
        region.entities.persistent_data(),
    )
    .ok()?;
    Some(Tag::Compound(vec![
        ("Attach".to_owned(), attach_of(region, vehicle)?),
        ("Entity".to_owned(), entity),
    ]))
}

pub(crate) fn unload_player_vehicle(region: &mut Region, id: PlayerId) {
    // 玩家档已有 RootVehicle。倒序遍历栈的结果，与 getPassengersAndSelf 一样
    // 先按上车顺序移除各乘客的子树，最后移除载具。
    // Reverse the stack traversal for passenger subtrees in boarding order, then the root.
    if let Some(vehicle) = region.players.get(&id).and_then(|p| p.riding.vehicle) {
        let root = root_vehicle(region, vehicle);
        if player_passenger_count(region, root) == 1 {
            dismount_with_reason(region, id, RideReason::PassengerRemoved);
            let mut tree = vec![root];
            let mut all = Vec::new();
            while let Some(uid) = tree.pop() {
                all.push(uid);
                if let Some(row) = region.entities.public_at(uid) {
                    tree.extend(
                        row.passengers
                            .iter()
                            .copied()
                            .filter(|&p| p >= FIRST_ENTITY_ID),
                    );
                }
            }
            for uid in all.into_iter().rev() {
                region.entities.unload(uid);
                crate::entity_tracking::remove_tracked(region, uid);
            }
        } else {
            remove_vehicle_with_reason(region, id, RideReason::PassengerRemoved);
        }
    }
}

/// 存档里的 UUID（官方 `UUIDUtil.CODEC` 的四项 int array）。
fn attach_of(region: &Region, vehicle: EntityUid) -> Option<mc_bamboo_nbt::Tag> {
    let public = region.entities.public_at(vehicle)?;
    Some(mc_bamboo_blocks::archive::entity::uuid_tag(&public.uuid))
}

fn entity_row(region: &Region, uid: EntityUid) -> Option<mc_bamboo_blocks::entity::EntityRow> {
    let row = region.entities.row_of(uid)?;
    region.entities.row_at(row).cloned()
}

/// 只有根载具或乘客带持久仇恨时，进服才需要借其他岛查询。
/// A joining rider needs other islands only for a persisted anger reference in the riding tree.
pub(crate) fn root_has_anger(tag: &mc_bamboo_nbt::Tag) -> bool {
    use mc_bamboo_blocks::archive::tag::field;
    use mc_bamboo_nbt::Tag;
    let mut tree: Vec<_> = field(tag, "Entity").into_iter().collect();
    while let Some(entity) = tree.pop() {
        if matches!(field(entity, "angry_at"), Some(Tag::IntArray(words)) if words.len() == 4) {
            return true;
        }
        if let Some(Tag::List(children)) = field(entity, "Passengers") {
            tree.extend(children);
        }
    }
    false
}

/// 官方 `ServerPlayer.loadAndSpawnParentVehicle`：把 `RootVehicle/Entity` 的根载具
/// 连整棵 `Passengers` 读回实体表，按 `Attach` 找到玩家该骑上的那一只，再
/// `startRiding(vehicle, force=true)`。读不出、找不到挂载点或不是生物时不改世界。
///
/// Vanilla `ServerPlayer.loadAndSpawnParentVehicle`: load the root and its whole
/// passenger tree, find the direct vehicle by `Attach` and mount the player.
pub(crate) fn load_root_vehicle(
    world: &mut impl crate::command::command_world::Dims,
    id: PlayerId,
    tag: &mc_bamboo_nbt::Tag,
) {
    use mc_bamboo_blocks::archive::entity::read_entity_tree_with_data;
    use mc_bamboo_nbt::Tag;

    let Tag::Compound(entries) = tag else {
        return;
    };
    let attach = entries
        .iter()
        .rev()
        .find(|(key, _)| key == "Attach")
        .and_then(|(_, value)| match value {
            Tag::IntArray(words) if words.len() == 4 => {
                let mut bytes = [0_u8; 16];
                for (index, word) in words.iter().enumerate() {
                    bytes[index * 4..index * 4 + 4].copy_from_slice(&(*word as u32).to_be_bytes());
                }
                Some(bytes)
            }
            _ => None,
        });
    let Some(entity_tag) = entries
        .iter()
        .rev()
        .find(|(key, _)| key == "Entity")
        .map(|(_, value)| value)
    else {
        return;
    };
    let mut next_uid = FIRST_ENTITY_ID;
    let mut data = Default::default();
    let Ok(Some(mut rows)) = read_entity_tree_with_data(entity_tag, &mut next_uid, &mut data)
    else {
        return;
    };
    if rows.is_empty() {
        return;
    }
    for row in &mut rows {
        crate::region::prepare_loaded_anger(world, row);
    }
    let region = world.here_mut();
    let spawned = region.entities.spawn_saved_tree_with_data(rows, data);
    if let Some(uid) = attach.and_then(|uuid| region.entities.uid_by_uuid(&uuid))
        && spawned.contains(&uid)
        && reattach_passenger(region, id, uid)
    {
        return;
    }
    for uid in spawned {
        region.entities.remove(uid);
        region.entities.cancel_spawn_snapshot(uid);
    }
}

/// 官方 `handleMoveVehicle` 的水平和竖直夹取（`clampHorizontal` / `clampVertical`）。
///
/// Vanilla `handleMoveVehicle`'s horizontal and vertical clamps.
fn clamp_horizontal(value: f64) -> f64 {
    value.clamp(-3.0e7, 3.0e7)
}

fn clamp_vertical(value: f64) -> f64 {
    value.clamp(-2.0e7, 2.0e7)
}

/// `Mth.wrapDegrees`。
///
/// `Mth.wrapDegrees`.
fn wrap_degrees(value: f32) -> f32 {
    mth::wrap_degrees(value)
}

pub(crate) fn rejects_ride(
    region: &Region,
    rider: EntityUid,
    vehicle: EntityUid,
    mounting: bool,
    reason: RideReason,
) -> bool {
    if region.entities.hooks.mask & hooks::RIDE == 0 {
        return false;
    }
    let anchor = if let Some(p) = region.players.get(&PlayerId(rider)) {
        Subject {
            uid: rider,
            uuid: *p.uuid.as_bytes(),
            kind: mc_bamboo_data::registries::entity_type::PLAYER,
            position: p.position(),
        }
    } else if let Some(p) = region
        .entities
        .public_at(rider)
        .or_else(|| region.entities.public_at(vehicle))
    {
        Subject::published(p)
    } else {
        return false;
    };
    region
        .entities
        .hooks
        .rejects_ride(|| anchor, rider, vehicle, mounting, reason)
}

/// 骑手要跟着坐骑、或者上下坐骑到 `to`：换了格就按走路那样问 12 和 13，返回真表示不许去。
/// 许了只记下报到了哪儿，下一次从那儿算起；人真的过去以后由 [`settle`] 核对。
///
/// A rider is about to be at `to`, carried by the mount or getting on or off it. Another cell
/// is asked about like a walked one, events 12 and 13; true refuses it. An allowed step only
/// notes how far plugins were told, where the next one starts; [`settle`] checks it once the
/// player has really moved.
fn refuses_step(region: &mut Region, id: PlayerId, to: Vec3) -> bool {
    if !crate::plugin::hears_steps(region) {
        return false;
    }
    let Some(player) = region.players.get_mut(&id) else {
        return false;
    };
    // 退服时的下坐骑，插件已经听说他走了。 / Getting off while quitting, after plugins heard of it.
    if player.presence.is_gone() {
        return false;
    }
    let from = player.riding.told.unwrap_or_else(|| player.position());
    if BlockPos::containing(from) != BlockPos::containing(to)
        && crate::plugin::crossing(
            &mut region.plugins,
            region.global.time.0,
            player,
            from,
            to,
            region.hook_mask,
        )
    {
        return true;
    }
    player.riding.told = Some(to);
    region
        .extended_hooks
        .contains(mc_bamboo_plugin::abi::REGION_CROSS)
        && crate::plugin::regions::refuses_region(
            &region.plugins,
            region.global.time.0,
            player,
            to,
            mc_bamboo_plugin::abi::CROSS_RIDE,
        )
}

/// 报过的去处和人最后在的地方不是一格时（问过以后坐骑又被拉了回去），补报一次，让跟着
/// 位置走的插件对得上。人已经在那儿，拒绝不算数。
///
/// When the player ended up in another cell than the one reported (the mount was pulled back
/// after the question), report that too, so that plugins tracking positions agree. The player
/// is already there; a refusal does not count.
fn settle(region: &mut Region, id: PlayerId, told: Option<Vec3>) {
    if let Some(player) = region.players.get(&id)
        && let Some(told) = told
        && BlockPos::containing(told) != BlockPos::containing(player.position())
    {
        crate::plugin::crossing(
            &mut region.plugins,
            region.global.time.0,
            player,
            told,
            player.position(),
            region.hook_mask,
        );
    }
}

/// 坐骑换成 `change` 之后的样子时，这名玩家坐在哪儿。
///
/// Where this player would sit once `change` has been applied to the mount.
fn seat_after(
    region: &Region,
    id: PlayerId,
    vehicle: EntityUid,
    change: impl FnOnce(&mut EntityPublic),
) -> Option<Vec3> {
    let player = region.players.get(&id)?;
    let scale = player.attributes.value(attribute::SCALE) as f32;
    let mut public = region.entities.public_at(vehicle)?.clone();
    change(&mut public);
    Some(seat(&public, id, scale, region.tick.game_time()))
}

/// 玩家要坐上去的座位在另一格：像走过去一样问，不许就坐不上。46 已经报过「上车」，补一次
/// 「下车」。
///
/// The seat this player is about to take is in another cell: asked about like walking there,
/// and a refusal keeps them off. Event 46 has already reported getting on, so getting off
/// follows.
pub(crate) fn refuses_seat(region: &mut Region, id: PlayerId, vehicle: EntityUid) -> bool {
    if !crate::plugin::hears_steps(region) {
        return false;
    }
    let seat = seat_after(region, id, vehicle, |public| {
        mc_bamboo_blocks::entity::riding::add_passenger(&mut public.passengers, id.0, true);
    });
    if !seat.is_some_and(|seat| refuses_step(region, id, seat)) {
        return false;
    }
    rejects_ride(region, id.0, vehicle, false, RideReason::Other);
    true
}

/// 让这名玩家骑上 `vehicle`：官方 `Player.startRiding`，加上 `AbstractHorse.doPlayerRide` 里
/// 先设朝向的那一步。已经在骑同一只时什么都不做。
///
/// Puts the player on `vehicle`: vanilla `Player.startRiding` plus the facing
/// assignment `AbstractHorse.doPlayerRide` does first. Riding the same vehicle
/// already is a no-op.
pub(crate) fn mount(region: &mut Region, id: PlayerId, vehicle: EntityUid) {
    let Some(public) = region.entities.public_at(vehicle) else {
        return;
    };
    if matches!(public.kind, KindPublic::Boat(_)) {
        mount_boat(region, id, vehicle);
        return;
    }
    if matches!(public.kind, KindPublic::Minecart(_)) {
        mount_minecart(region, id, vehicle);
        return;
    }
    if matches!(public.kind, KindPublic::Cushion(_)) {
        mount_cushion(region, id, vehicle);
        return;
    }
    // 官方 `canAddPassenger`：默认只坐一个人；`HappyGhast` 覆写成最多四人；`Camel` 覆写成
    // 已有乘客不超过两个就能再加（上骆驼的 `mobInteract` 自己限两人）。
    //
    // Vanilla `canAddPassenger`: one by default; `HappyGhast` allows up to four; `Camel` takes
    // another while it has at most two (its `mobInteract` limits riders to two itself).
    let KindPublic::Mob(mob) = &public.kind else {
        return;
    };
    let happy_ghast = mob.mob_type == mc_bamboo_blocks::entity::mob::MobType::HappyGhast;
    if happy_ghast {
        if !mc_bamboo_blocks::entity::mob::happy_ghast::can_add_passenger(public.passengers.len()) {
            return;
        }
    } else if mob.mob_type.is_camel() {
        if public.passengers.len() > 2 {
            return;
        }
    } else if !public.passengers.is_empty() {
        return;
    }
    // `Strider.canAddPassenger`：没有乘客，且眼睛不在岩浆里。
    // `Strider.canAddPassenger`: no passenger and the eyes out of lava.
    if mob.mob_type == mc_bamboo_blocks::entity::mob::MobType::Strider && mob.eye_in_lava {
        return;
    }
    let (yaw, pitch, position) = (public.yaw, mob.x_rot, public.position);
    let (box_width, box_height) = public.kind.dimensions();
    let Some(player) = region.players.get(&id) else {
        return;
    };
    if player.riding.vehicle == Some(vehicle) {
        return;
    }
    // 官方 `canRide`：按着潜行键或还在下车冷却里就不能上。官方先判这一条，
    // 再 `stopRiding` 旧载具，所以下车设的冷却不会拦住这次上车。
    //
    // Vanilla `canRide`: the sneak key or the dismount cooldown blocks mounting.
    // Vanilla checks this before `stopRiding` on the old vehicle, so the cooldown
    // that dismount sets does not block this mount.
    if player.sync.shift_key_down || player.riding.boarding_cooldown > 0 {
        return;
    }
    // 官方 `startRiding`：已经骑着别的载具时先 `stopRiding`。
    //
    // Vanilla `startRiding`: a passenger already on another vehicle dismounts first.
    if rejects_ride(region, id.0, vehicle, true, RideReason::Voluntary) {
        return;
    }
    if player.riding.is_passenger() && !dismount_with_reason(region, id, RideReason::Voluntary) {
        return;
    }
    if refuses_seat(region, id, vehicle) {
        return;
    }
    let Some(player) = region.players.get_mut(&id) else {
        return;
    };
    // `doPlayerRide` 先把玩家的朝向设成载具的，再 `startRiding`。
    //
    // `doPlayerRide` copies the vehicle's facing to the player before `startRiding`.
    player.yaw = yaw;
    player.head_yaw = yaw;
    player.pitch = pitch;
    player.riding.vehicle = Some(vehicle);
    player.riding.last_vehicle = Some(vehicle);
    player.riding.first_good = position;
    player.riding.last_good = position;
    // 官方 `Entity.addPassenger`：玩家乘客由服务端插到生物乘客前面，名单是
    // 一份，玩家和生物共用。先设 `vehicle` 再挂名单，正是 `startRiding` 的前提。
    // 快乐恶魂另跑 `HappyGhast.addPassenger` 的护目镜音效和悬停超时。
    // Happy ghasts also run `HappyGhast.addPassenger`'s goggle sound and hover.
    if happy_ghast {
        let (min, max) = mc_bamboo_blocks::entity::mob::happy_ghast::player_above_box(
            position, box_width, box_height,
        );
        let player_above = region.players.values().any(|other| {
            other.id != id
                && !other.absent()
                && other.riding.vehicle != Some(vehicle)
                && mc_bamboo_blocks::entity::mob::happy_ghast::is_above(other.position(), min, max)
        });
        region.entities.with_mut(vehicle, |entity| {
            let was_vehicle = !entity.passengers.is_empty();
            let at = entity.position;
            entity.with_mob(|me, mob| {
                mc_bamboo_blocks::entity::riding::add_passenger(&mut me.passengers, id.0, true);
                mc_bamboo_blocks::entity::mob::happy_ghast::after_add_passenger(
                    at,
                    mob,
                    was_vehicle,
                    player_above,
                );
            });
        });
    } else {
        region.entities.with_mut(vehicle, |entity| {
            entity.with_mob(|me, _| {
                mc_bamboo_blocks::entity::riding::add_passenger(&mut me.passengers, id.0, true);
            })
        });
    }
    started_riding(region, id.0, vehicle);
    after_start_riding(region, id, vehicle);
}

/// `Minecart.interact` 里的 `player.startRiding(this)`：非潜行、车里没人时上车，
/// 官方最多一名乘客（`canAddPassenger`）。
///
/// `Minecart.interact`'s `player.startRiding(this)`: mount when not sneaking and
/// the cart is empty; vanilla allows a single passenger.
fn mount_minecart(region: &mut Region, id: PlayerId, vehicle: EntityUid) {
    let Some((passenger_count, position)) = region
        .entities
        .with_mut(vehicle, |entity| {
            if let EntityKind::Minecart(_) = &entity.kind {
                Some((entity.passengers.len(), entity.position))
            } else {
                None
            }
        })
        .flatten()
    else {
        return;
    };
    if passenger_count != 0 {
        return;
    }
    let Some(player) = region.players.get(&id) else {
        return;
    };
    if player.riding.vehicle == Some(vehicle) {
        return;
    }
    // `canRide`：潜行键或下车冷却拦住上车。
    if player.sync.shift_key_down || player.riding.boarding_cooldown > 0 {
        return;
    }
    if rejects_ride(region, id.0, vehicle, true, RideReason::Voluntary) {
        return;
    }
    if player.riding.is_passenger() && !dismount_with_reason(region, id, RideReason::Voluntary) {
        return;
    }
    if refuses_seat(region, id, vehicle) {
        return;
    }
    let Some(player) = region.players.get_mut(&id) else {
        return;
    };
    // 官方 `AbstractMinecart.getControllingPassenger()` 始终返回 null：矿车由服务端
    // `OldMinecartBehavior` 驱动，不设 `last_vehicle`，也不接受客户端 `MoveVehicle`。
    //
    // Vanilla `AbstractMinecart.getControllingPassenger()` always returns null: the
    // server owns cart movement, so `last_vehicle` stays `None`.
    player.riding.vehicle = Some(vehicle);
    player.riding.last_vehicle = None;
    player.riding.first_good = position;
    player.riding.last_good = position;
    region.entities.with_mut(vehicle, |entity| {
        mc_bamboo_blocks::entity::riding::add_passenger(&mut entity.passengers, id.0, true);
    });
    started_riding(region, id.0, vehicle);
    after_start_riding(region, id, vehicle);
}

/// `Cushion.interact` 里的 `player.startRiding(this)`：`Entity.canAddPassenger` 只坐一个人；
/// 坐垫不由玩家控制（`getControllingPassenger` 是空的），不记 `last_vehicle`。
///
/// `Cushion.interact`'s `player.startRiding(this)`: `Entity.canAddPassenger`
/// allows one rider; nobody controls a cushion, so `last_vehicle` stays empty.
fn mount_cushion(region: &mut Region, id: PlayerId, vehicle: EntityUid) {
    let Some((occupied, position)) =
        region
            .entities
            .public_at(vehicle)
            .and_then(|public| match &public.kind {
                KindPublic::Cushion(_) => Some((!public.passengers.is_empty(), public.position)),
                _ => None,
            })
    else {
        return;
    };
    if occupied {
        return;
    }
    let Some(player) = region.players.get(&id) else {
        return;
    };
    if player.riding.vehicle == Some(vehicle) {
        return;
    }
    // `canRide`：潜行键或下车冷却拦住上车。
    if player.sync.shift_key_down || player.riding.boarding_cooldown > 0 {
        return;
    }
    if rejects_ride(region, id.0, vehicle, true, RideReason::Voluntary) {
        return;
    }
    if player.riding.is_passenger() && !dismount_with_reason(region, id, RideReason::Voluntary) {
        return;
    }
    if refuses_seat(region, id, vehicle) {
        return;
    }
    let Some(player) = region.players.get_mut(&id) else {
        return;
    };
    player.riding.vehicle = Some(vehicle);
    player.riding.last_vehicle = None;
    player.riding.first_good = position;
    player.riding.last_good = position;
    region.entities.with_mut(vehicle, |entity| {
        mc_bamboo_blocks::entity::riding::add_passenger(&mut entity.passengers, id.0, true);
    });
    started_riding(region, id.0, vehicle);
    after_start_riding(region, id, vehicle);
}

/// 官方 `AbstractBoat.interact` 里的 `player.startRiding(this)`。船最多两名乘客
/// （运输船一名，`getMaxPassengers`），`canAddPassenger` 还要求眼睛不在水里；
/// 玩家乘客按 `add_passenger` 插到名单最前。
///
/// Vanilla `AbstractBoat.interact`'s `player.startRiding(this)`: up to two
/// passengers (one for a chest boat), with players inserted first in the list.
fn mount_boat(region: &mut Region, id: PlayerId, vehicle: EntityUid) {
    // `AbstractBoat.interact` 要 `outOfControlTicks < 60`；`canAddPassenger` 要
    // `getPassengers().size() < getMaxPassengers()` 且 `!isEyeInFluid(WATER)`。
    let Some((entity_type, passengers, out_of_control, eye_in_water, yaw, position)) = region
        .entities
        .with_mut(vehicle, |entity| {
            if let EntityKind::Boat(boat) = &entity.kind {
                Some((
                    boat.entity_type,
                    entity.passengers.len(),
                    boat.out_of_control_ticks,
                    boat.eye_in_water,
                    entity.y_rot,
                    entity.position,
                ))
            } else {
                None
            }
        })
        .flatten()
    else {
        return;
    };
    let max = if mc_bamboo_blocks::entity::boat::is_chest(entity_type) {
        1
    } else {
        2
    };
    if passengers >= max || out_of_control >= 60.0 || eye_in_water {
        return;
    }
    let Some(player) = region.players.get(&id) else {
        return;
    };
    if player.riding.vehicle == Some(vehicle) {
        return;
    }
    // `canRide`：按着潜行键或还在下车冷却里就不能上。
    if player.sync.shift_key_down || player.riding.boarding_cooldown > 0 {
        return;
    }
    if rejects_ride(region, id.0, vehicle, true, RideReason::Voluntary) {
        return;
    }
    if player.riding.is_passenger() && !dismount_with_reason(region, id, RideReason::Voluntary) {
        return;
    }
    if refuses_seat(region, id, vehicle) {
        return;
    }
    let Some(player) = region.players.get_mut(&id) else {
        return;
    };
    // 船只限制乘客相对船头的转角，下船方向取决于乘客朝向。
    // Boats only clamp relative yaw. Dismount direction depends on the passenger's yaw.
    let delta = wrap_degrees(player.yaw - yaw);
    player.yaw = player.yaw + delta.clamp(-105.0, 105.0) - delta;
    player.riding.vehicle = Some(vehicle);
    player.riding.last_vehicle = Some(vehicle);
    player.riding.first_good = position;
    player.riding.last_good = position;
    region.entities.with_mut(vehicle, |entity| {
        mc_bamboo_blocks::entity::riding::add_passenger(&mut entity.passengers, id.0, true);
    });
    started_riding(region, id.0, vehicle);
    after_start_riding(region, id, vehicle);
}

/// 跨维度换岛后把玩家乘客重新挂回载具（官方 `Entity.teleportCrossDimension` 末尾的
/// `passenger.startRiding(vehicle, true, false)`）：不检查潜行键和下车冷却、不覆盖
/// 已经按出口转角算好的玩家朝向、不重复触发 `started_riding`。矿车不设 `last_vehicle`。
///
/// Re-attach a player passenger to their vehicle after a cross-dimension
/// transit (vanilla `Entity.teleportCrossDimension`'s trailing
/// `passenger.startRiding(vehicle, true, false)`): skips sneak/cooldown
/// checks, keeps the player's exit-rotated facing, and leaves `last_vehicle`
/// empty for minecarts.
pub(crate) fn reattach_passenger(region: &mut Region, id: PlayerId, vehicle: EntityUid) -> bool {
    reattach_after_transit(region, id, vehicle, None)
}

pub(crate) fn transit_reason(from: mc_bamboo_core::DimId, to: mc_bamboo_core::DimId) -> RideReason {
    if from == to {
        RideReason::Other
    } else {
        RideReason::Dimension
    }
}

pub(crate) fn reattach_after_transit(
    region: &mut Region,
    id: PlayerId,
    vehicle: EntityUid,
    reason: Option<RideReason>,
) -> bool {
    let Some(public) = region.entities.public_at(vehicle) else {
        return false;
    };
    if !mc_bamboo_blocks::entity::riding::accepts_passengers(public.kind.entity_type()) {
        return false;
    }
    let position = public.position;
    let is_minecart = matches!(
        public.kind,
        KindPublic::Minecart(_) | KindPublic::Cushion(_)
    );
    if region
        .players
        .get(&id)
        .is_none_or(|p| p.dead || p.riding.is_passenger())
    {
        return false;
    }
    if let Some(reason) = reason {
        rejects_ride(region, id.0, vehicle, true, reason);
    }
    let Some(player) = region.players.get_mut(&id) else {
        return false;
    };
    player.riding.vehicle = Some(vehicle);
    player.riding.last_vehicle = if is_minecart { None } else { Some(vehicle) };
    player.riding.first_good = position;
    player.riding.last_good = position;
    player.riding.boarding_cooldown = 0;
    region.entities.with_mut(vehicle, |entity| {
        mc_bamboo_blocks::entity::riding::add_passenger(&mut entity.passengers, id.0, true);
    });
    after_start_riding(region, id, vehicle);
    true
}

/// 方块层生物乘客的 `stopRiding`：摘掉乘客自己的 `vehicle`、给 60 刻冷却，
/// 位置不动（官方只有玩家 `Avatar.removeVehicle` 会重新落位）。载具名单由
/// 调用方在同一刻摘，和玩家侧共用一份名单。
///
/// The block-layer mob passenger's `stopRiding`: clear its `vehicle` link and
/// set the 60-tick cooldown, without moving it (vanilla repositions only
/// players). The caller drops the vehicle's list in the same step.
pub(crate) fn entity_stop(region: &mut Region, passenger: EntityUid, vehicle: EntityUid) {
    if passenger < FIRST_ENTITY_ID {
        return;
    }
    region.entities.with_mut(passenger, |entity| {
        if entity.vehicle == Some(vehicle) {
            mc_bamboo_blocks::entity::riding::dismount(entity, None);
        }
    });
}

/// 实体乘客的 `Entity.removeVehicle`（`Entity.teleport` 不是作为乘客传送时先 `stopRiding`）：
/// 摘掉乘客的 `vehicle` 和载具名单里的它（生物、船、矿车三种名单），不挪位置，传送随后
/// 给位置。没在骑就什么都不做。
///
/// The entity passenger's `Entity.removeVehicle` (`Entity.teleport` calls
/// `stopRiding` first unless teleporting as a passenger): clear its
/// `vehicle` and drop it from the vehicle's list (mob, boat or minecart),
/// without moving it; the teleport sets the position next. A no-op when
/// not riding.
pub(crate) fn entity_remove_vehicle(region: &mut Region, passenger: EntityUid, reason: RideReason) {
    let Some(vehicle) = region
        .entities
        .public_at(passenger)
        .and_then(|public| public.vehicle)
    else {
        return;
    };
    rejects_ride(region, passenger, vehicle, false, reason);
    entity_stop(region, passenger, vehicle);
    region
        .entities
        .with_mut(vehicle, |entity| entity.passengers.remove_uid(passenger));
}

/// 共用的 `stopRiding` / `removePassenger`：载具死亡、被移除、`/ride dismount`、
/// 按潜行键下车全走这里。玩家按官方 `getDismountLocationForPassenger` 找落点，
/// 生物乘客由方块层在同一刻停原地；两边关系一起摘，`set_passengers` 由同步阶段
/// 按名单变化发一次。
///
/// The shared `stopRiding` / `removePassenger`: vehicle death, removal,
/// `/ride dismount` and sneaking all land here. Players use vanilla's
/// `getDismountLocationForPassenger`; mob passengers stay put in the block
/// layer. Both sides are cleared and `set_passengers` is sent once by the sync
/// stage when the list changes.
pub(crate) fn stop_riding(region: &mut Region, id: PlayerId) {
    let reason = if region
        .players
        .get(&id)
        .and_then(|p| p.riding.vehicle)
        .is_some_and(|v| region.entities.public_at(v).is_none())
    {
        RideReason::VehicleRemoved
    } else {
        RideReason::Other
    };
    dismount_with_reason(region, id, reason);
}

/// 下车。官方 `Player.rideTick → stopRiding`：按载具的位置算好落点，清掉两边的关系，
/// 60 刻内不能再上。
///
/// Dismounts. Vanilla `Player.rideTick → stopRiding`: compute the landing spot from
/// the vehicle, clear both sides and block mounting for 60 ticks.
pub(crate) fn dismount(region: &mut Region, id: PlayerId) {
    dismount_with_reason(region, id, RideReason::Voluntary);
}

pub(crate) fn dismount_with_reason(region: &mut Region, id: PlayerId, reason: RideReason) -> bool {
    let Some(player) = region.players.get(&id) else {
        return false;
    };
    let Some(vehicle) = player.riding.vehicle else {
        return false;
    };
    if rejects_ride(region, id.0, vehicle, false, reason) {
        return false;
    }
    let mut target = dismount_target(region, id, vehicle);
    // 离服的人已经报过 `PlayerQuit`，不再问他去哪儿。
    // `PlayerQuit` has already been reported for someone leaving; nothing more is asked.
    let leaving = matches!(reason, RideReason::PassengerRemoved);
    // 落点在插件不让去的格子里：就在座位上下来。
    // The landing spot is in a cell plugins refuse: get off right at the seat.
    if !leaving && target.is_some_and(|at| refuses_step(region, id, at)) {
        target = None;
    }
    let told = region
        .players
        .get(&id)
        .and_then(|player| player.riding.told);
    // 官方 `Entity.stopRiding` → `removeVehicle`：`Entity.removePassenger` 先给乘客 60 刻冷却，
    // 玩家的 `Player.removeVehicle` 随后又把它清成 0，所以玩家下车后马上就能再上。
    //
    // Vanilla `Entity.stopRiding` → `removeVehicle`: `Entity.removePassenger` sets a
    // 60-tick cooldown, then `Player.removeVehicle` clears it, so a player may mount
    // again right away.
    if unlink(region, id, target, 0) {
        teleport_after_dismount(region, id);
        if !leaving {
            settle(region, id, told);
        }
        return true;
    }
    false
}

fn dismount_target(region: &mut Region, id: PlayerId, vehicle: EntityUid) -> Option<Vec3> {
    let player = region.players.get(&id)?;
    if let Some(departed) = region.entities.departed_vehicle(vehicle) {
        let mut feet = player.position();
        feet.y = feet.y.max(departed.y);
        let context = crate::player_move::move_context(player);
        let bb = player.bounding_box_at(Vec3::new(0.0, 0.0, 0.0));
        let (mut level, ticks) = region.block_level();
        let world = mc_bamboo_blocks::World::new(&mut level, ticks);
        return Some(mc_bamboo_blocks::entity::removed_vehicle_landing(
            &world,
            context,
            feet,
            (bb.max_x - bb.min_x, bb.max_y),
        ));
    }
    region.entities.public_at(vehicle).and_then(|public| {
        if matches!(public.kind, KindPublic::Boat(_)) {
            // `AbstractBoat.getDismountLocationForPassenger`：
            // `getCollisionHorizontalEscapeVector(bbWidth*SQRT_OF_TWO, ...)` +
            // `DismountHelper`，参数是船宽和船 AABB 顶。
            return dismount::boat_dismount_location(
                &region.chunks,
                &region.global.world_border,
                player,
                public.position,
                1.375,
                public.bounding_box().max_y,
            );
        }
        if let KindPublic::Minecart(cart) = &public.kind {
            // `AbstractMinecart.getDismountLocationForPassenger`：按 `getMotionDirection`
            // 与 `POSE_DISMOUNT_HEIGHTS` 扫八邻格，全不行时落在车顶。
            // `AbstractMinecart.getDismountLocationForPassenger`: scan the 8 offsets
            // of `getMotionDirection` across `POSE_DISMOUNT_HEIGHTS`, fallback to top.
            return dismount::minecart_dismount_location(
                &region.chunks,
                &region.global.world_border,
                player,
                public.position,
                public.bounding_box().max_y,
                public.yaw,
                cart.flipped,
            );
        }
        // 坐垫没有覆写：`Entity.getDismountLocationForPassenger` = `(x, bb.maxY, z)`。
        // A cushion keeps `Entity.getDismountLocationForPassenger` = `(x, bb.maxY, z)`.
        if matches!(public.kind, KindPublic::Cushion(_)) {
            return Some(Vec3::new(
                public.position.x,
                public.bounding_box().max_y,
                public.position.z,
            ));
        }
        let KindPublic::Mob(mob) = &public.kind else {
            return None;
        };
        let (width, height, _) = mob.mob_type.dimensions(mob.baby);
        // `HappyGhast.getDismountLocationForPassenger` = `(x, bb.maxY, z)`，
        // 不是 `Animal` 的八邻格版本。
        // `HappyGhast.getDismountLocationForPassenger` = `(x, bb.maxY, z)`,
        // not `Animal`'s eight-neighbour version.
        if mob.mob_type == mc_bamboo_blocks::entity::mob::MobType::HappyGhast {
            return Some(
                mc_bamboo_blocks::entity::mob::happy_ghast::dismount_location(
                    public.position,
                    height,
                ),
            );
        }
        // 猪没有自己的下车逻辑，走 `Animal` 的八邻格版本；马科走 `AbstractHorse` 的。
        //
        // Pigs have no dismount of their own and use `Animal`'s eight-neighbour version;
        // equines use `AbstractHorse`'s.
        if mob.mob_type == mc_bamboo_blocks::entity::mob::MobType::Strider {
            return Some(dismount::strider_dismount_location(
                &region.chunks,
                &region.global.world_border,
                player,
                public.position,
                f64::from(width),
                f64::from(height),
            ));
        }
        if mob.mob_type == mc_bamboo_blocks::entity::mob::MobType::Pig {
            return Some(dismount::animal_dismount_location(
                &region.chunks,
                &region.global.world_border,
                player,
                public.position,
                f64::from(height),
                public.yaw,
            ));
        }
        dismount::dismount_location(
            &region.chunks,
            &region.global.world_border,
            player,
            public.position,
            f64::from(width),
            f64::from(height),
            public.yaw,
        )
    })
}

/// `Entity.setRemoved` 里的 `stopRiding`：已经被移除的玩家（死后第 20 刻、提前重生）
/// `dismountVehicle` 不找落点，落在自己现在的位置，但 `dismountTo` 照样发位置同步。
///
/// The `stopRiding` inside `Entity.setRemoved`: a player already removed (20 ticks after
/// death, or an earlier respawn) gets no landing spot from `dismountVehicle` and stays where it
/// is, yet `dismountTo` still sends the position sync.
pub(crate) fn stop_riding_in_place(region: &mut Region, id: PlayerId) {
    if let Some(v) = region.players.get(&id).and_then(|p| p.riding.vehicle) {
        rejects_ride(region, id.0, v, false, RideReason::PassengerRemoved);
    }
    if unlink(region, id, None, 0) {
        teleport_after_dismount(region, id);
    }
}

/// `LivingEntity.dismountVehicle → dismountTo → ServerPlayer.teleportTo(x, y, z)`：落点已经
/// 写在玩家身上，按 `Relative.union(DELTA, ROTATION)` 发一次位置同步，速度和朝向不变。
/// 确认之前右键方块同样不作数。
///
/// `LivingEntity.dismountVehicle → dismountTo → ServerPlayer.teleportTo(x, y, z)`: the landing
/// spot is already on the player; send one position sync with `Relative.union(DELTA,
/// ROTATION)`, keeping velocity and facing. Block uses do not count until it is confirmed.
fn teleport_after_dismount(region: &mut Region, id: PlayerId) {
    let Some(player) = region.players.get_mut(&id) else {
        return;
    };
    let at = player.position();
    crate::movement::teleport_keeping_motion(
        player,
        &mut region.links,
        &mut region.player_grid,
        region.tick,
        at,
    );
}

/// 官方 `Player.removeVehicle`：`ServerPlayer.teleport` 不是作为乘客传送时（`/tp`、末影珍珠）
/// 先调它。只摘两边的关系，不找落点（传送随后给位置）；`Player` 覆写成摘完以后
/// `boardingCooldown = 0`。
///
/// Vanilla `Player.removeVehicle`, called first by `ServerPlayer.teleport`
/// unless teleporting as a passenger (`/tp`, ender pearls). It only clears
/// both sides, with no landing spot (the teleport sets the position next);
/// `Player` overrides it to leave `boardingCooldown = 0`.
pub(crate) fn remove_vehicle(region: &mut Region, id: PlayerId) {
    remove_vehicle_with_reason(region, id, RideReason::Other);
}
pub(crate) fn remove_vehicle_with_reason(region: &mut Region, id: PlayerId, reason: RideReason) {
    if let Some(v) = region.players.get(&id).and_then(|p| p.riding.vehicle) {
        rejects_ride(region, id.0, v, false, reason);
    }
    let _ = unlink(region, id, None, 0);
}

/// 普通下车和珍珠传送共用的双向摘除。返回载具和可能的坐垫起身声位置。
/// Unlink both sides for a normal dismount or pearl teleport. Return the vehicle and any cushion sound position.
pub(crate) fn detach_rider(
    entities: &mut mc_bamboo_blocks::entity::Entities,
    player: &mut crate::player::Player,
    cooldown: i32,
) -> Option<(EntityUid, Option<Vec3>)> {
    let mut got_up = None;
    let id = player.id;
    let vehicle = player.riding.vehicle.take()?;
    player.riding.last_vehicle = None;
    player.riding.told = None;
    player.riding.boarding_cooldown = cooldown;
    entities.with_mut(vehicle, |entity| {
        entity.passengers.remove_uid(id.0);
        if let EntityKind::Minecart(cart) = &mut entity.kind {
            cart.rider_intent = Vec3::default();
            return;
        }
        if let EntityKind::Cushion(cushion) = &mut entity.kind {
            // `Cushion.removePassenger`：坐垫还在时播起身的音效。
            // `Cushion.removePassenger`: the get-up sound while the cushion remains.
            if !entity.removed && !cushion.base.silent {
                got_up = Some(entity.position);
            }
            return;
        }
        let at = entity.position;
        let happy = entity
            .kind
            .mob()
            .is_some_and(|mob| mob.mob_type == mc_bamboo_blocks::entity::mob::MobType::HappyGhast);
        entity.with_mob(|me, mob| {
            // `HappyGhast.removePassenger`：设 10 刻悬停、没人时清家并抬起护目镜。
            // `HappyGhast.removePassenger`: ten ticks of hover, clear the home and
            // raise the goggles once empty.
            if happy {
                mc_bamboo_blocks::entity::mob::happy_ghast::after_remove_passenger(
                    at,
                    mob,
                    me.passengers.is_empty(),
                );
            }
        });
    });
    Some((vehicle, got_up))
}

/// 摘掉玩家和载具两边的关系：给了落点就站过去，下车冷却设成 `cooldown`。没在骑时什么都不做，
/// 返回假。
///
/// Clear both sides of a player's ride: stand at `target` when given and
/// set the boarding cooldown to `cooldown`. Returns false, doing nothing, when not riding.
fn unlink(region: &mut Region, id: PlayerId, target: Option<Vec3>, cooldown: i32) -> bool {
    let Some(player) = region.players.get_mut(&id) else {
        return false;
    };
    let Some((vehicle, got_up)) = detach_rider(&mut region.entities, player, cooldown) else {
        return false;
    };
    if let Some(target) = target {
        player.set_position(&mut region.player_grid, target);
    }
    if let Some(at) = got_up {
        crate::decor::play_entity_sound(region, at, "minecraft:entity.cushion.get_up");
    }
    // `removeVehicle`：`removePassenger` 之后从乘客发 `ENTITY_DISMOUNT`，坐标是载具的。
    // `removeVehicle`: `ENTITY_DISMOUNT` from the passenger after `removePassenger`, at the
    // vehicle's position.
    ride_event(
        region,
        id,
        mc_bamboo_blocks::game_event::GameEvent::EntityDismount,
        vehicle,
    );
    after_remove_vehicle(&region.entities, &mut region.links, id, vehicle);
    true
}

/// `Entity.startRiding(vehicle, force, true)` 在 `addPassenger` 之后的两步：乘客发
/// `ENTITY_MOUNT`（载具的坐标），再给载具的间接乘客（`getIndirectPassengersStream`，按名单
/// 先序）里每名玩家触发 `started_riding`，不只是刚上去的那一个。
///
/// The two steps `Entity.startRiding(vehicle, force, true)` takes after `addPassenger`: the
/// passenger posts `ENTITY_MOUNT` (at the vehicle), then every player among the vehicle's
/// indirect passengers (`getIndirectPassengersStream`, list pre-order) triggers
/// `started_riding`, not only the one who just got on.
pub(crate) fn started_riding(region: &mut Region, passenger: EntityUid, vehicle: EntityUid) {
    vehicle_event(
        region,
        passenger,
        mc_bamboo_blocks::game_event::GameEvent::EntityMount,
        vehicle,
    );
    started_riding_triggers(region, vehicle);
}

/// [`started_riding`] 的后一半：载具的间接乘客里每名玩家触发 `started_riding`。方块层让实体
/// 骑上载具时自己发了 `ENTITY_MOUNT`，再经 [`mc_bamboo_blocks::Effect::StartedRiding`] 走到
/// 这里。
///
/// The second half of [`started_riding`]: every player among the vehicle's indirect
/// passengers triggers `started_riding`. When the block layer puts an entity on a vehicle it
/// posts `ENTITY_MOUNT` itself and comes here through
/// [`mc_bamboo_blocks::Effect::StartedRiding`].
pub(crate) fn started_riding_triggers(region: &mut Region, vehicle: EntityUid) {
    let mut riders = Vec::new();
    let mut pending: Vec<EntityUid> = region
        .entities
        .public_at(vehicle)
        .map(|public| public.passengers.iter().rev().copied().collect())
        .unwrap_or_default();
    while let Some(uid) = pending.pop() {
        // 按玩家表认人，不按 ID 段：玩家不会再载人，这一支就到头了。
        // Players are found in the player table, not by id range; nobody rides a player, so
        // this branch ends here.
        if region.players.contains_key(&PlayerId(uid)) {
            riders.push(PlayerId(uid));
        } else if let Some(public) = region.entities.public_at(uid) {
            pending.extend(public.passengers.iter().rev().copied());
        }
    }
    for rider in riders {
        crate::advancement_triggers::record(
            region,
            rider,
            "minecraft:started_riding",
            serde_json::json!({}),
        );
    }
}

/// `level.gameEvent(passenger, ENTITY_MOUNT / ENTITY_DISMOUNT, vehicle.position)`。载具已经
/// 不在实体表里时没有坐标可用，不发。
///
/// `level.gameEvent(passenger, ENTITY_MOUNT / ENTITY_DISMOUNT, vehicle.position)`. A vehicle
/// already gone from the entity table has no position, so nothing is emitted.
fn ride_event(
    region: &mut Region,
    id: PlayerId,
    event: mc_bamboo_blocks::game_event::GameEvent,
    vehicle: EntityUid,
) {
    vehicle_event(region, id.0, event, vehicle);
}

/// [`ride_event`] 的乘客可以是任何实体。 / [`ride_event`] for any passenger entity.
fn vehicle_event(
    region: &mut Region,
    source: EntityUid,
    event: mc_bamboo_blocks::game_event::GameEvent,
    vehicle: EntityUid,
) {
    let Some(at) = region
        .entities
        .public_at(vehicle)
        .map(|public| public.position)
    else {
        return;
    };
    let effects = {
        let (mut level, ticks) = region.block_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        if !world.has_game_event_observers() {
            return;
        }
        world.game_event_with_entity(event, at, Some(source), None);
        world.into_effects()
    };
    crate::interaction::send_effects(region, None, &effects);
}

/// `Mob.interact` 的 `gameEvent(ENTITY_INTERACT, player)`，在生物的位置。骑上去的交互由
/// 这里在 [`mount`] 之后发（方块层的 `World::interact_mob` 对 `ride` 结果不发），顺序才和官方
/// 一样是先 `ENTITY_MOUNT`。生物已经不在实体表里时不发。
///
/// `Mob.interact`'s `gameEvent(ENTITY_INTERACT, player)` at the mob. For an interaction that
/// mounts, this is emitted after [`mount`] (the block layer's `World::interact_mob` leaves it
/// out for a `ride` outcome), so `ENTITY_MOUNT` comes first as in vanilla. Nothing is emitted
/// once the mob is gone from the entity table.
pub(crate) fn interacted_event(region: &mut Region, id: PlayerId, mob: EntityUid, sneaking: bool) {
    let Some(at) = region.entities.public_at(mob).map(|public| public.position) else {
        return;
    };
    let spectator = region.players.get(&id).is_some_and(|p| p.absent());
    let effects = {
        let (mut level, ticks) = region.block_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        world.game_event(
            mc_bamboo_blocks::game_event::GameEvent::EntityInteract,
            at,
            mc_bamboo_blocks::game_event::dispatch::EventContext {
                sneaking,
                spectator,
                source_player: Some(id.0),
                source_entity: Some(id.0),
                ..Default::default()
            },
        );
        world.into_effects()
    };
    crate::interaction::send_effects(region, None, &effects);
}

/// `OPEN_INVENTORY`：骑着驯服的马科时打开坐骑物品栏。官方
/// `AbstractHorse.openCustomInventoryScreen` 的条件是「没人在骑，或者骑的就是这名玩家」
/// 再加 `isTamed()`；骑着的时候前一半恒真。骆驼（和尸壳骆驼）覆写成直接打开，什么都不看。
///
/// `OPEN_INVENTORY`: open the mount's inventory while riding a tamed equine.
/// Vanilla `AbstractHorse.openCustomInventoryScreen` needs "not ridden, or ridden
/// by this player" and `isTamed()`; the first half is always true while riding. Camels (and
/// camel husks) override it to open outright, checking nothing.
pub(crate) fn open_vehicle_inventory(region: &mut Region, id: PlayerId) {
    let Some(player) = region.players.get(&id) else {
        return;
    };
    let Some(vehicle) = player.riding.vehicle else {
        return;
    };
    let Some(public) = region.entities.public_at(vehicle) else {
        return;
    };
    // `AbstractChestBoat.openCustomInventoryScreen`：骑着箱船按物品栏键打开船上的箱子。
    // `AbstractChestBoat.openCustomInventoryScreen`: the inventory key opens the chest of the
    // chest boat being ridden.
    if let KindPublic::Boat(boat) = &public.kind
        && mc_bamboo_blocks::entity::boat::is_chest(boat.entity_type)
    {
        crate::menu::open_entity_container(region, id, vehicle);
        return;
    }
    let KindPublic::Mob(mob) = &public.kind else {
        return;
    };
    if mob.mob_type.is_camel() {
        crate::menu::station::open_mount(region, id, vehicle);
        return;
    }
    if !public.passengers.contains(&id.0) {
        return;
    }
    let tamed = region
        .entities
        .with_mut(vehicle, |row| {
            row.with_mob(|_, mob| {
                mob.tame.is_tame() || mob.equine.as_ref().is_some_and(|state| state.tame)
            })
        })
        .flatten()
        .unwrap_or(false);
    if !tamed {
        return;
    }
    crate::menu::station::open_mount(region, id, vehicle);
}

/// 坐骑的乘客附着点。马科扬蹄时调整偏移，羊驼保持默认值。
///
/// The mount's passenger attachment point. Rearing changes the offset for equines except llamas.
fn passenger_offset(
    mob: &mc_bamboo_blocks::entity::mob::MobPublic,
    yaw: f32,
    index: usize,
) -> Vec3 {
    // `Vec3.yRot(-yRot * PI / 180)`，和官方附着点的旋转方向相同。
    //
    // `Vec3.yRot(-yRot * PI / 180)`, the same direction as the vanilla attachment point.
    let angle = -yaw * (std::f32::consts::PI / 180.0);
    let sin = f64::from(mth::sin(f64::from(angle)));
    let cos = f64::from(mth::cos(f64::from(angle)));
    if mob.mob_type == mc_bamboo_blocks::entity::mob::MobType::HappyGhast {
        // `EntityTypes.HAPPY_GHAST` 的四个 PASSENGER 点；按乘客下标 clamp。
        // The four PASSENGER points of `EntityTypes.HAPPY_GHAST`, clamped by index.
        let at = mc_bamboo_blocks::entity::mob::happy_ghast::passenger_attachment(index);
        return Vec3::new(at.x * cos + at.z * sin, at.y, at.z * cos - at.x * sin);
    }
    let (y, z) = mc_bamboo_blocks::entity::mob::equine::passenger_attachment(mob.mob_type);
    let mut offset = Vec3::new(f64::from(z) * sin, f64::from(y), f64::from(z) * cos);
    if !mob.mob_type.is_llama()
        && let Some(equine) = mob.equine
        && equine.stand_anim_o != 0.0
    {
        let stand = f64::from(equine.stand_anim_o);
        let rear_z = -0.7 * stand;
        offset = offset.add(Vec3::new(rear_z * sin, 0.15 * stand, rear_z * cos));
    }
    offset
}

/// Player.aiStep 在 positionRider 之后执行。这里只投影本刻座位，不提前更新骑乘统计。
/// Player.aiStep runs after positionRider. Project the current seat without advancing riding statistics.
pub(crate) fn pickup_reach(
    region: &mut Region,
    id: PlayerId,
    vehicle: EntityUid,
) -> Option<mc_bamboo_core::Aabb> {
    let player = region.players.get(&id)?;
    let public = region.entities.public_at(vehicle);
    // 本刻下车时只用落地后的玩家碰撞盒，摘链和同步仍交给骑乘阶段。
    // Use the dismounted player's box on this tick. Leave unlinking and sync to the riding phase.
    if player.sync.shift_key_down
        || public.is_none_or(|p| p.removed || !p.passengers.contains(&id.0))
    {
        let feet = dismount_target(region, id, vehicle)?;
        return Some(
            region
                .players
                .get(&id)?
                .bounding_box_at(feet)
                .inflate(1.0, 0.5, 1.0),
        );
    }
    let public = public?;
    let scale = player.attributes.value(attribute::SCALE) as f32;
    let rider = player.bounding_box_at(seat(public, player.id, scale, region.tick.game_time()));
    let mount = public.bounding_box();
    Some(
        mc_bamboo_core::Aabb::new(
            rider.min_x.min(mount.min_x),
            rider.min_y.min(mount.min_y),
            rider.min_z.min(mount.min_z),
            rider.max_x.max(mount.max_x),
            rider.max_y.max(mount.max_y),
            rider.max_z.max(mount.max_z),
        )
        .inflate(1.0, 0.0, 1.0),
    )
}

/// 官方 `Entity.positionRider`：载具的乘客挂点减去玩家缩放后的
/// `Avatar.DEFAULT_VEHICLE_ATTACHMENT`（0.6 格）。`time` 是 `getGameTime()`：骆驼背的高度随
/// 坐下 / 站起的过渡变。
///
/// Vanilla `Entity.positionRider`: the vehicle's passenger point minus the player's scaled
/// `Avatar.DEFAULT_VEHICLE_ATTACHMENT` (0.6 blocks). `time` is `getGameTime()`: a camel's back
/// moves through its sit / stand transitions.
fn seat(
    public: &mc_bamboo_blocks::entity::EntityPublic,
    id: PlayerId,
    scale: f32,
    time: i64,
) -> Vec3 {
    let listed = &public.passengers;
    let index = listed.iter().position(|&uid| uid == id.0).unwrap_or(0);
    let offset = match &public.kind {
        // 玩家不是 `Animal`。 / A player is no `Animal`.
        KindPublic::Mob(mob) if mob.mob_type.is_camel() => {
            mc_bamboo_blocks::entity::mob::camel::passenger_attachment(
                mob,
                public.yaw,
                time,
                index,
                listed.len(),
                false,
            )
        }
        KindPublic::Mob(mob) => passenger_offset(mob, public.yaw, index),
        KindPublic::Boat(boat) => {
            // 玩家不是动物；`passenger_attachment_point` 已按 `-yRot` 旋转。
            mc_bamboo_blocks::entity::boat::passenger_attachment_point(
                boat.entity_type,
                public.yaw,
                index,
                listed.len(),
                false,
            )
        }
        KindPublic::Minecart(_) => mc_bamboo_blocks::entity::minecart::passenger_attachment_point(),
        // `EntityAttachment.PASSENGER` 的缺省挂点：`(0, 碰撞箱高, 0)`。
        // The default `EntityAttachment.PASSENGER` point: `(0, height, 0)`.
        KindPublic::Cushion(_) => Vec3::new(
            0.0,
            f64::from(mc_bamboo_blocks::entity::cushion::HEIGHT),
            0.0,
        ),
        _ => Vec3::new(0.0, f64::from(public.kind.dimensions().1), 0.0),
    };
    public
        .position
        .add(offset)
        .subtract(Vec3::new(0.0, 0.6 * f64::from(scale), 0.0))
}

/// `ServerPlayer.startRiding` 在 `Entity.startRiding` 成功之后补的那几步：`positionRider`
/// 把玩家放到座位上，`connection.teleport` 发一次位置同步并等客户端确认（确认之前右键方块、
/// 载具移动都不作数），载具是生物时 `sendActiveEffects` 补发它身上的效果，最后单独给这名
/// 玩家发一次载具的 `set_passengers`。`/ride`、跨维度和进服重新挂上去
/// （`startRiding(vehicle, true, false)`）也走这里：官方覆写不看那两个参数。
///
/// The steps `ServerPlayer.startRiding` adds once `Entity.startRiding` succeeded:
/// `positionRider` seats the player, `connection.teleport` sends a position sync the client must
/// confirm (block uses and vehicle moves do not count before that), `sendActiveEffects` sends a
/// living vehicle's effects, and the vehicle's `set_passengers` goes to this player alone.
/// `/ride` and re-attaching across dimensions or on join (`startRiding(vehicle, true, false)`)
/// come here as well: the override ignores both flags.
pub(crate) fn after_start_riding(region: &mut Region, id: PlayerId, vehicle: EntityUid) {
    let Some(public) = region.entities.public_at(vehicle) else {
        return;
    };
    let Some(player) = region.players.get_mut(&id) else {
        return;
    };
    let scale = player.attributes.value(attribute::SCALE) as f32;
    let at = seat(public, id, scale, region.tick.game_time());
    crate::movement::teleport_with_relative_rotation(
        player,
        &mut region.links,
        &mut region.player_grid,
        region.tick,
        at,
    );
    if let KindPublic::Mob(mob) = &public.kind {
        for instance in mob.status_effects.iter() {
            region.links.send(
                id,
                &mc_bamboo_protocol::packet::play::UpdateMobEffect {
                    entity_id: vehicle,
                    effect: instance.effect,
                    amplifier: instance.amplifier,
                    duration: instance.duration,
                    ambient: instance.ambient,
                    visible: instance.visible,
                    show_icon: instance.show_icon,
                    blend: false,
                },
            );
        }
    }
    region.links.send(
        id,
        &mc_bamboo_protocol::packet::play::SetPassengers {
            vehicle,
            passengers: &public.passengers,
        },
    );
}

/// `ServerPlayer.removeVehicle` 在 `Entity.removeVehicle` 之后补的包：载具是生物时把它的效果
/// 逐个 `remove_mob_effect`，再单独给这名玩家发一次载具的 `set_passengers`。官方不看载具还在
/// 不在世界里；载具已经离表时按它离表时记下的样子发（[`DepartedVehicle`]）：名单是排在这名
/// 玩家后面的乘客，官方 `setRemoved` 就是按名单顺序一个个让乘客下车的。
///
/// The packets `ServerPlayer.removeVehicle` adds after `Entity.removeVehicle`: a
/// `remove_mob_effect` per effect of a living vehicle, then the vehicle's `set_passengers` to
/// this player alone. Vanilla does not care whether the vehicle is still in the world; once it
/// has left the entity table, they are sent from the record kept when it left
/// ([`DepartedVehicle`]): the list holds the passengers after this player, since vanilla
/// `setRemoved` stops them one by one in list order.
///
/// [`DepartedVehicle`]: mc_bamboo_blocks::entity::DepartedVehicle
pub(crate) fn after_remove_vehicle(
    entities: &mc_bamboo_blocks::entity::Entities,
    links: &mut crate::links::Links,
    id: PlayerId,
    vehicle: EntityUid,
) {
    let Some(public) = entities.public_at(vehicle) else {
        let Some(departed) = entities.departed_vehicle(vehicle) else {
            return;
        };
        for &effect in &departed.effects {
            links.send(
                id,
                &mc_bamboo_protocol::packet::play::RemoveMobEffect {
                    entity_id: vehicle,
                    effect,
                },
            );
        }
        let after = departed
            .passengers
            .iter()
            .position(|&uid| uid == id.0)
            .map_or(&departed.passengers[..], |at| {
                &departed.passengers[at + 1..]
            });
        links.send(
            id,
            &mc_bamboo_protocol::packet::play::SetPassengers {
                vehicle,
                passengers: after,
            },
        );
        return;
    };
    if let KindPublic::Mob(mob) = &public.kind {
        for instance in mob.status_effects.iter() {
            links.send(
                id,
                &mc_bamboo_protocol::packet::play::RemoveMobEffect {
                    entity_id: vehicle,
                    effect: instance.effect,
                },
            );
        }
    }
    links.send(
        id,
        &mc_bamboo_protocol::packet::play::SetPassengers {
            vehicle,
            passengers: &public.passengers,
        },
    );
}

/// 每刻一趟：要下车的下车，其余骑手的位置跟到载具上，最后记下这一刻末的载具位置。
///
/// One pass per tick: riders that want off dismount, the rest follow their
/// vehicle, and the vehicle position at the end of the tick is recorded.
pub(crate) fn tick(region: &mut Region) {
    // 官方 `Entity.baseTick`：下车冷却每刻减一，不管有没有在骑。
    //
    // Vanilla `Entity.baseTick`: the dismount cooldown ticks down every tick,
    // riding or not.
    for player in region.players.values_mut() {
        player.riding.boarding_cooldown = player.riding.boarding_cooldown.saturating_sub(1);
        if player.riding.vehicle.is_none() {
            player.riding.client_vehicle_floating = false;
            player.riding.floating_ticks = 0;
        }
    }
    // 载具在实体阶段死亡 / 被移除 / `ejectPassengers`：方块层只记下被甩的玩家，
    // 官方的 `Avatar.removeVehicle` 落位在这里和玩家自己的阶段一起做。
    for ejected in region.entities.take_ejected_players() {
        stop_riding(region, PlayerId(ejected));
    }
    let riders: Vec<PlayerId> = region
        .players
        .iter()
        .filter(|(_, player)| player.riding.is_passenger())
        .map(|(id, _)| *id)
        .collect();
    let asks = crate::plugin::hears_steps(region);
    let kept = if asks {
        ask_riders(region, &riders)
    } else {
        Vec::new()
    };
    for id in riders {
        let Some(player) = region.players.get(&id) else {
            continue;
        };
        // 官方 `Player.rideTick`：按着潜行键就下车。
        //
        // Vanilla `Player.rideTick`: the sneak key dismounts.
        if player.sync.shift_key_down {
            dismount(region, id);
            continue;
        }
        let Some(vehicle) = player.riding.vehicle else {
            continue;
        };
        let scale = player.attributes.value(attribute::SCALE) as f32;
        let (is_passenger, position, target, distance_stat) = {
            let Some(public) = region.entities.public_at(vehicle) else {
                stop_riding(region, id);
                continue;
            };
            (
                public.passengers.contains(&id.0),
                public.position,
                seat(public, id, scale, region.tick.game_time()),
                crate::stats::movement::vehicle_stat(&public.kind),
            )
        };
        // 官方 `ejectPassengers`：载具的乘客名单里没有这名玩家了，就当场摘掉两边的关系。
        // 未驯服的马科被骑时 `RunAroundLikeCrazyGoal` 就是这样甩人的。
        //
        // Vanilla `ejectPassengers`: once the vehicle's passenger list no longer
        // holds this player, both sides are cleared. That is how
        // `RunAroundLikeCrazyGoal` throws the rider off an untamed equine.
        if !is_passenger {
            stop_riding(region, id);
            continue;
        }
        // 官方 `ServerGamePacketListenerImpl.tickPlayer` 只在载具的
        // `getControllingPassenger()` 是这名玩家时才记 `lastVehicle`，而
        // `AbstractHorse.getControllingPassenger` 要求上了鞍。没上鞍的载具能骑，
        // 位置却由它自己的 AI 决定，`move_vehicle` 一律不认。
        //
        // Vanilla `tickPlayer` only records `lastVehicle` when the vehicle's
        // `getControllingPassenger()` is this player, and
        // `AbstractHorse.getControllingPassenger` needs a saddle. An unsaddled
        // mount can be ridden but its AI owns the position; `move_vehicle` is never
        // accepted for it.
        let saddled = controls_vehicle(region, id, vehicle);
        if let Some(player) = region.players.get_mut(&id) {
            // `Entity.rideTick` 先 `setDeltaMovement(ZERO)`；这一刻末 `doTick` 的 `travel` 再填上，
            // 见 `player_move::riding_travel_delta`。
            // `Entity.rideTick` starts with `setDeltaMovement(ZERO)`; the `travel` in this tick's
            // `doTick` fills it in later, see `player_move::riding_travel_delta`.
            player.motion.delta = Vec3::default();
            player.motion.fall_distance = 0.0;
            player.riding.first_good = position;
            player.riding.last_good = position;
            player.riding.last_vehicle = saddled.then_some(vehicle);
            if saddled && player.riding.client_vehicle_floating {
                player.riding.floating_ticks = player.riding.floating_ticks.saturating_add(1);
                let gravity = region
                    .entities
                    .public_at(vehicle)
                    .map_or(0.0, |e| match &e.kind {
                        KindPublic::Mob(mob) => mob.attributes.value(attribute::GRAVITY),
                        KindPublic::Boat(_) => mc_bamboo_blocks::entity::boat::DEFAULT_GRAVITY,
                        _ => 0.0,
                    });
                if player.riding.floating_ticks > crate::player_move::flying_tick_limit(gravity) {
                    region.links.kick(
                        id,
                        &mc_bamboo_protocol::text::Component::translate(
                            "multiplayer.disconnect.flying",
                            [],
                        ),
                    );
                    continue;
                }
            } else {
                player.riding.client_vehicle_floating = false;
                player.riding.floating_ticks = 0;
            }
            // 官方 `ServerPlayer.rideTick`：`super.rideTick()` 前后的位置差交给
            // `checkRidingStatistics`，按载具类型记距离。
            //
            // Official `ServerPlayer.rideTick`: the position change across
            // `super.rideTick()` goes to `checkRidingStatistics`, which counts the
            // distance by vehicle type.
            let target = if kept.contains(&id) {
                player.position()
            } else {
                target
            };
            let moved = target.subtract(player.position());
            player.set_position(&mut region.player_grid, target);
            if let Some(stat) = distance_stat
                && let Some(centimeters) =
                    crate::stats::movement::riding_centimeters(moved.x, moved.y, moved.z)
            {
                player.item_use_stats.award_custom(stat, centimeters);
            }
            if asks {
                let told = player.riding.told.take();
                settle(region, id, told);
            }
        }
    }
    // 离表载具的记录只给上面这两趟下车用。 / The departed vehicle records only serve the
    // dismounts above.
    region.entities.clear_departed_vehicles();
    debug_assert!(
        check_consistency(region).is_empty(),
        "riding links disagree: {:?}",
        check_consistency(region)
    );
}

/// 坐骑这一刻带着骑手走进了别的格子：把人挪过去之前先问。有人不许时他留在原地，整棵骑乘树
/// 退回上一刻末的地方停下。返回留在原地的那些人。
///
/// The mounts carried their riders into other cells this tick: ask before moving the players.
/// A refused rider stays, and the whole riding tree goes back to where it ended the last tick
/// and stops there. Returns the riders who stay.
#[cold]
fn ask_riders(region: &mut Region, riders: &[PlayerId]) -> Vec<PlayerId> {
    let mut kept = Vec::new();
    for &id in riders {
        // 这一刻要下来的、坐骑没了的由下车那边问。
        // Those getting off this tick, or whose mount is gone, are asked about there.
        let Some(player) = region.players.get(&id).filter(|p| !p.sync.shift_key_down) else {
            continue;
        };
        let Some(vehicle) = player.riding.vehicle else {
            continue;
        };
        let Some(public) = region.entities.public_at(vehicle) else {
            continue;
        };
        let scale = player.attributes.value(attribute::SCALE) as f32;
        let seat = seat(public, id, scale, region.tick.game_time());
        let back = player.riding.first_good.subtract(public.position);
        // 没离开自己站的那一格就没什么可拦的。 / Nothing to refuse without leaving the cell.
        if public.passengers.contains(&id.0)
            && BlockPos::containing(player.position()) != BlockPos::containing(seat)
            && refuses_step(region, id, seat)
        {
            kept.push(id);
            pull_back(region, vehicle, back);
        }
    }
    kept
}

/// 把 `vehicle` 那棵骑乘树整个挪开 `by` 并停下。控制它的客户端自己算位置，得单独告诉它。
///
/// Shift the whole riding tree of `vehicle` by `by` and stop it. A client controlling it works
/// out the position itself, so it has to be told.
fn pull_back(region: &mut Region, vehicle: EntityUid, by: Vec3) {
    let root = root_vehicle(region, vehicle);
    for uid in riding_subtree(region, root) {
        region.entities.with_mut(uid, |entity| {
            entity.position = entity.position.add(by);
            entity.delta = Vec3::default();
        });
    }
    let Some(public) = region.entities.public_at(root) else {
        return;
    };
    let back = MoveVehicle {
        position: public.position,
        yaw: public.yaw,
        pitch: match &public.kind {
            KindPublic::Mob(mob) => mob.x_rot,
            _ => 0.0,
        },
    };
    for &passenger in public.passengers.iter() {
        let id = PlayerId(passenger);
        if let Some(player) = region.players.get_mut(&id)
            && player.riding.last_vehicle == Some(root)
        {
            player.riding.held_in_place();
            region.links.send(id, &back);
        }
    }
}

/// 客户端要把根坐骑 `root` 开到 `to`、转到 `yaw`：树上每名玩家的座位换了格就问，有一个不许
/// 就返回真。骑在别的乘客身上的人按上一刻末以来根挪了多少（`moved`）估算，差的那点转角到
/// 这一刻末再核对。
///
/// The client drives the root mount `root` to `to`, facing `yaw`: every player in the tree
/// whose seat changes cell is asked about, and true means one was refused. A player on top of
/// another passenger is estimated from how far the root has gone since the last tick
/// (`moved`); the little that turning adds is checked at the end of the tick.
#[cold]
fn refuses_drive(region: &mut Region, root: EntityUid, to: Vec3, yaw: f32, moved: Vec3) -> bool {
    let mut stack = vec![root];
    while let Some(vehicle) = stack.pop() {
        for passenger in passengers(region, vehicle) {
            if passenger >= FIRST_ENTITY_ID {
                stack.push(passenger);
                continue;
            }
            let id = PlayerId(passenger);
            let seat = seat_after(region, id, vehicle, |public| {
                if vehicle == root {
                    (public.position, public.yaw) = (to, yaw);
                } else {
                    public.position = public.position.add(moved);
                }
            });
            if seat.is_some_and(|seat| refuses_step(region, id, seat)) {
                return true;
            }
        }
    }
    false
}

/// `ServerboundPaddleBoatPacket`：把左右桨状态写到玩家骑的船上。同步层按
/// `pairing_values` 的前后帧 diff 把变化发给观察者。
///
/// `ServerboundPaddleBoatPacket`: write the left/right paddle state onto the
/// player's boat. The sync layer sends the change via its metadata diff.
pub(crate) fn set_paddle(region: &mut Region, id: PlayerId, left: bool, right: bool) {
    let Some(vehicle) = region
        .players
        .get(&id)
        .and_then(|player| player.riding.vehicle)
    else {
        return;
    };
    // `AbstractBoat.getControllingPassenger()`：第一乘客是这个玩家才收桨状态。
    let controls = region.entities.public_at(vehicle).is_some_and(|public| {
        matches!(&public.kind, KindPublic::Boat(_) if public.passengers.first() == Some(&id.0))
    });
    if !controls {
        return;
    }
    region.entities.with_mut(vehicle, |entity| {
        if let EntityKind::Boat(boat) = &mut entity.kind {
            boat.paddle_left = left;
            boat.paddle_right = right;
        }
    });
}

/// 官方 `getControllingPassenger() == player`：载具上了鞍，猪还要求这名玩家是第一位乘客、
/// 任一只手拿着胡萝卜钓竿。
///
/// Vanilla `getControllingPassenger() == player`: the vehicle is saddled, and a pig
/// additionally needs this player as first passenger holding a carrot on a stick in
/// either hand.
pub(crate) fn controls_vehicle(region: &mut Region, id: PlayerId, vehicle: EntityUid) -> bool {
    let holds = |item: i32| {
        region.players.get(&id).is_some_and(|player| {
            [Hand::Main, Hand::Off]
                .into_iter()
                .any(|hand| player.inventory.held(hand).item == item)
        })
    };
    let holds_stick = holds(mc_bamboo_data::items::CARROT_ON_A_STICK);
    // `Strider.getControllingPassenger`：上鞍、第一位乘客、任一只手拿诡异菌钓竿。
    // `Strider.getControllingPassenger`: saddled, first passenger, a warped fungus on a
    // stick in either hand.
    let holds_fungus_stick = holds(mc_bamboo_data::items::WARPED_FUNGUS_ON_A_STICK);
    let first_passenger = passengers(region, vehicle).first() == Some(&id.0);
    // `AbstractBoat.getControllingPassenger`：第一乘客是玩家时就是他；
    // `AbstractMinecart` 没有覆写 `getControllingPassenger()`，始终返回 null（服务端权威）。
    //
    // `AbstractBoat.getControllingPassenger`: the first passenger when it is a
    // player. `AbstractMinecart` does not override it and stays server-authoritative.
    if let Some(public) = region.entities.public_at(vehicle) {
        if matches!(public.kind, KindPublic::Boat(_)) {
            return first_passenger;
        }
        if matches!(public.kind, KindPublic::Minecart(_)) {
            return false;
        }
    }
    region
        .entities
        .with_mut(vehicle, |row| {
            row.with_mob(|_, mob| {
                if mob.mob_type == mc_bamboo_blocks::entity::mob::MobType::Pig {
                    mc_bamboo_blocks::entity::mob::pig::is_saddled(mob)
                        && first_passenger
                        && holds_stick
                } else if mob.mob_type == mc_bamboo_blocks::entity::mob::MobType::Strider {
                    mc_bamboo_blocks::entity::mob::strider::is_saddled(mob)
                        && first_passenger
                        && holds_fungus_stick
                } else if mob.mob_type == mc_bamboo_blocks::entity::mob::MobType::HappyGhast {
                    // `HappyGhast.getControllingPassenger`：穿了挽具、不在悬停超时、
                    // 第一位乘客是玩家。
                    // `HappyGhast.getControllingPassenger`: harnessed, out of the
                    // hover timeout, with a player as first passenger.
                    mc_bamboo_blocks::entity::mob::happy_ghast::controls(
                        mob,
                        first_passenger.then_some(id.0),
                    )
                } else {
                    !mob.equipment
                        .get(mc_bamboo_protocol::packet::play::EquipmentSlot::Saddle)
                        .is_empty()
                }
            })
        })
        .flatten()
        .unwrap_or(false)
}

/// `handleMoveVehicle`：客户端报上来的载具位置。校验通过就落地，否则把它拉回去。
///
/// `handleMoveVehicle`: the vehicle position the client reported. It is stored
/// when it passes the checks, otherwise the client is snapped back.
pub(crate) fn on_move_vehicle(
    region: &mut Region,
    id: PlayerId,
    position: Vec3,
    yaw: f32,
    pitch: f32,
    on_ground: bool,
) {
    let now = region.tick.game_time();
    let Some(player) = region.players.get(&id) else {
        return;
    };
    if contains_invalid_values(position, yaw, pitch) {
        region.links.kick(
            id,
            &mc_bamboo_protocol::text::Component::translate(
                "multiplayer.disconnect.invalid_vehicle_movement",
                [],
            ),
        );
        return;
    }
    // 官方 `updateAwaitingTeleport() || !hasClientLoaded()`：没确认的位置同步先按 20 刻重发，
    // 再看客户端有没有加载完。
    // Vanilla `updateAwaitingTeleport() || !hasClientLoaded()`: an unconfirmed position sync
    // is re-sent after 20 ticks before the client load state is looked at.
    if let Some(awaiting) = player.teleport.awaiting_position {
        if region.tick.since(player.teleport.sent_at) > crate::movement::TELEPORT_RESEND_TICKS
            && let Some(player) = region.players.get_mut(&id)
        {
            crate::movement::teleport(
                player,
                &mut region.links,
                &mut region.player_grid,
                region.tick,
                awaiting,
            );
        }
        return;
    }
    if !player.motion.client_loaded() {
        return;
    }
    let Some(vehicle) = player.riding.vehicle else {
        return;
    };
    let vehicle = root_vehicle(region, vehicle);
    let controls =
        player.riding.last_vehicle == Some(vehicle) && controls_vehicle(region, id, vehicle);
    let Some(player) = region.players.get_mut(&id) else {
        return;
    };
    // 只有「上一刻由这名玩家控制的那只」才收位置；其余的按官方那样把载具位置发回去。
    // 官方在「距上次重置超过 20 刻」或「包里的位置离载具超过 1 格」时重置。
    //
    // Only the vehicle this player controlled last tick is accepted; otherwise the
    // vehicle position is sent back, as vanilla does. Vanilla resets after 20 ticks
    // or as soon as the packet position is more than one block from the vehicle.
    if !controls {
        let snap = region.entities.public_at(vehicle).map(|public| {
            let pitch = match &public.kind {
                KindPublic::Mob(mob) => mob.x_rot,
                KindPublic::Boat(_) | KindPublic::Minecart(_) => 0.0,
                _ => player.pitch,
            };
            (public.position, public.yaw, pitch)
        });
        let far = snap.is_some_and(|(at, _, _)| position.distance_to_sqr(at) > 1.0);
        if far || now.saturating_sub(player.riding.last_reset_at) > 20 {
            player.riding.last_reset_at = now;
            if let Some((position, yaw, pitch)) = snap {
                region.links.send(
                    id,
                    &MoveVehicle {
                        position,
                        yaw,
                        pitch,
                    },
                );
            }
        }
        return;
    }
    let target = Vec3::new(
        clamp_horizontal(position.x),
        clamp_vertical(position.y),
        clamp_horizontal(position.z),
    );
    let target_yaw = wrap_degrees(yaw);
    let target_pitch = wrap_degrees(pitch);
    let Some(public) = region.entities.public_at(vehicle) else {
        return;
    };
    let (vehicle_pitch, exempt, boat) = match &public.kind {
        KindPublic::Mob(mob) => (
            mob.x_rot,
            mob.no_gravity || mob.mob_type == mc_bamboo_blocks::entity::mob::MobType::HappyGhast,
            false,
        ),
        KindPublic::Boat(_) => (0.0, false, true),
        _ => return,
    };
    // 「移动太快」：和上一刻末的位置差太多就拉回去，官方阈值是 100 个平方格。
    //
    // "Moved too quickly": too far from the end of the last tick snaps back; the
    // vanilla threshold is 100 squared blocks.
    let moved = target
        .add(player.riding.first_good.scale(-1.0))
        .length_sqr();
    let expected = public.delta.length_sqr();
    if moved - expected > 100.0 {
        // 官方同样用 `ClientboundMoveVehiclePacket.fromEntity(vehicle)`，位置和朝向
        // 都是载具的当前值。
        //
        // Vanilla also uses `fromEntity(vehicle)`: the vehicle's current position
        // and rotation.
        let back = MoveVehicle {
            position: public.position,
            yaw: public.yaw,
            pitch: vehicle_pitch,
        };
        region.links.send(id, &back);
        return;
    }
    // 官方 `vehicle.move(MoverType.PLAYER, 从 lastGood 到包里的位置)`：先用方块碰撞
    // 走一遍，再和客户端报的位置比。载具的位置由客户端模拟，服务端这一步只做校验。
    //
    // Vanilla `vehicle.move(MoverType.PLAYER, from lastGood to the packet position)`:
    // sweep the blocks once, then compare with the client's position. The client
    // simulates the vehicle; the server only validates here.
    let (start, start_yaw) = (public.position, public.yaw);
    let since_last_tick = target.subtract(player.riding.first_good);
    let old_box = public.bounding_box();
    // 炽足兽的 `CollisionContext.of(vehicle)` 能站在岩浆源上（`canStandOnFluid`）。
    // A strider's `CollisionContext.of(vehicle)` stands on lava sources (`canStandOnFluid`).
    let stands_on_lava = matches!(
        &public.kind,
        KindPublic::Mob(mob) if mob.mob_type == mc_bamboo_blocks::entity::mob::MobType::Strider
    );
    // 别的快乐恶魂背着东西时只挡快乐恶魂（`HappyGhast.canBeCollidedWith`）。
    // Another happy ghast carrying something only blocks happy ghasts
    // (`HappyGhast.canBeCollidedWith`).
    let happy_ghast = matches!(
        &public.kind,
        KindPublic::Mob(mob) if mob.mob_type == mc_bamboo_blocks::entity::mob::MobType::HappyGhast
    );
    let requested = target.subtract(player.riding.last_good);
    let area = old_box
        .expanded_towards(requested.x, requested.y, requested.z)
        .expanded_towards(
            target.x - start.x - requested.x,
            target.y - start.y - requested.y,
            target.z - start.z - requested.z,
        )
        .inflated(1.0e-7);
    let colliders = vehicle_colliders(region, vehicle, boat, happy_ghast, area);
    let (mut level, ticks) = region.entity_level();
    let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
    let Some((swept, stood, distance)) = world.run_on_entity(vehicle, |entity, ctx| {
        let stood = entity.vertical_collision_below;
        entity.move_client_vehicle(ctx, requested, &colliders);
        (entity.position, stood, entity.fall_distance)
    }) else {
        return;
    };
    let effects = world.into_effects();
    crate::interaction::send_effects(region, None, &effects);

    let blocks = crate::player_move::PlayerBlocks::new(&region.chunks, &region.block_entities);
    let error = target.subtract(swept);
    let moved_wrongly = error.x * error.x + error.z * error.z > 0.0625;
    let collision_blocks = || CollisionBlocks {
        block_at: |p| blocks.state(p),
        piston_at: |p| blocks.piston(p),
        shulker_at: |p| blocks.shulker(p),
    };
    let pre_move = vehicle_context(start, stands_on_lava, distance, true);
    let new_box = old_box.moved(target.x - start.x, target.y - start.y, target.z - start.z);
    let shrink = f64::from(1.0e-5_f32);
    let old_deflated = old_box.deflated(shrink);
    let new_deflated = new_box.deflated(shrink);
    let reject = moved_wrongly
        && no_block_collision(
            old_box,
            vehicle_context(swept, stands_on_lava, distance, false),
            collision_blocks(),
        )
        && !colliders.iter().any(|other| old_box.intersects(*other))
        && region
            .global
            .world_border
            .no_border_collision(swept.x, swept.z, old_box)
        || overlaps_new_blocks(
            old_box,
            old_box,
            start,
            target,
            pre_move,
            collision_blocks(),
        )
        || colliders
            .iter()
            .any(|other| new_deflated.intersects(*other) && !old_deflated.intersects(*other));
    let floating = !reject
        && requested.y >= -0.03125
        && !stood
        && !exempt
        && !region.global.properties.allow_flight
        && enclosed_in_air(new_box, |pos| blocks.state(pos));
    let refused = !reject
        && crate::plugin::hears_steps(region)
        && refuses_drive(region, vehicle, target, target_yaw, since_last_tick);
    if reject || refused {
        // 插件不许时连朝向也还原：光是转身就能把后座的人甩进别的格子。
        // A plugin's refusal restores the facing too: turning alone can swing the back seat
        // into another cell.
        if refused && let Some(player) = region.players.get_mut(&id) {
            player.riding.held_in_place();
        }
        let (yaw, pitch) = if refused {
            (start_yaw, vehicle_pitch)
        } else {
            (target_yaw, target_pitch)
        };
        region.entities.with_mut(vehicle, |entity| {
            set_pose(entity, start, yaw, pitch);
            entity.remove_latest_movement_recording();
        });
        region.links.send(
            id,
            &MoveVehicle {
                position: start,
                yaw,
                pitch,
            },
        );
        return;
    }
    let movement = target.subtract(start);
    if let Some(player) = region.players.get_mut(&id) {
        player.motion.record_known_movement(movement);
        player.riding.last_good = target;
        player.riding.client_vehicle_floating = floating;
    }
    let (mut level, ticks) = region.entity_level();
    let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
    world.run_on_entity(vehicle, |entity, ctx| {
        set_pose(entity, target, target_yaw, target_pitch);
        entity.check_client_vehicle_fall(ctx, movement, on_ground);
    });
    let effects = world.into_effects();
    crate::interaction::send_effects(region, None, &effects);
}

fn vehicle_colliders(
    region: &Region,
    vehicle: EntityUid,
    boat: bool,
    happy_ghast: bool,
    area: mc_bamboo_blocks::Aabb,
) -> Vec<mc_bamboo_blocks::Aabb> {
    let mut result = Vec::new();
    if boat || region.entities.has_hard_colliders() {
        region.entities.for_each_in(area, &mut |other| {
            if other.uid == vehicle || other.removed {
                return;
            }
            let pushable = boat
                && match &other.kind {
                    KindPublic::Mob(mob) => mob.pushable_at(
                        other.block_position(),
                        !other.passengers.is_empty(),
                        || {
                            region.tick_levels.chunk_ticks_entities(
                                mc_bamboo_core::ChunkPos::containing(
                                    other.position.x,
                                    other.position.z,
                                ),
                            )
                        },
                        |pos| {
                            mc_bamboo_blocks::BlockState(
                                region
                                    .chunks
                                    .block(pos)
                                    .unwrap_or(mc_bamboo_data::blocks::VOID_AIR),
                            )
                        },
                    ),
                    KindPublic::Minecart(_) => true,
                    _ => false,
                };
            if (pushable
                || mc_bamboo_blocks::entity::store::can_be_collided_with(other, happy_ghast))
                && root_vehicle(region, other.uid) != vehicle
            {
                result.push(other.bounding_box());
            }
        });
    }
    if boat {
        let x = (area.min_x + area.max_x) * 0.5;
        let z = (area.min_z + area.max_z) * 0.5;
        let radius = (area.max_x - area.min_x).max(area.max_z - area.min_z) * 0.5 + 1.0;
        for id in region.player_grid.near(x, z, radius) {
            if let Some(player) = region.players.get(&id)
                && !player.dead
                && !player.absent()
                && player
                    .riding
                    .vehicle
                    .is_none_or(|v| root_vehicle(region, v) != vehicle)
            {
                let at = player.position();
                let half = f64::from(0.3_f32);
                let bounds = mc_bamboo_blocks::Aabb::new(
                    at.x - half,
                    at.y,
                    at.z - half,
                    at.x + half,
                    at.y + f64::from(player.height()),
                    at.z + half,
                );
                if area.intersects(bounds)
                    && !crate::player_glide::on_climbable_for_push(
                        player,
                        &crate::player_move::PlayerBlocks::new(
                            &region.chunks,
                            &region.block_entities,
                        ),
                    )
                {
                    result.push(bounds);
                }
            }
        }
    }
    result
}

/// 官方的 `absSnapTo(x, y, z, yRot, xRot)`：位置、朝向、头身朝向一起设，不改落地标记。
///
/// Vanilla `absSnapTo(x, y, z, yRot, xRot)`: position, rotation and head/body yaw in
/// one go, without touching the ground flag.
fn set_pose(entity: &mut mc_bamboo_blocks::entity::Entity, position: Vec3, yaw: f32, pitch: f32) {
    entity.position = position;
    entity.y_rot = yaw;
    entity.with_mob(|_, mob| {
        mob.x_rot = mc_bamboo_blocks::entity::mob::control::clamp_x_rot(pitch, mob.x_rot);
        mob.y_body_rot = yaw;
        mob.y_head_rot = yaw;
    });
}

/// 载具的碰撞上下文：官方 `CollisionContext.of(vehicle)`。马科不会潜行，
/// `isDescending()` 恒假；也不在 `powder_snow_walkable_mobs` 里。
///
/// The vehicle's collision context, vanilla `CollisionContext.of(vehicle)`. Equines
/// never sneak, so `isDescending()` is false, and they are not powder-snow walkable.
fn vehicle_context(
    position: Vec3,
    stands_on_lava: bool,
    fall_distance: f64,
    placement: bool,
) -> CollisionContext {
    CollisionContext::Entity(EntityContext {
        fall_distance,
        bottom: position.y,
        falling_block: false,
        descending: false,
        placement,
        powder_snow_walkable: false,
        stands_on_lava,
    })
}

/// 官方 `containsInvalidValues`。
///
/// Vanilla `containsInvalidValues`.
fn contains_invalid_values(position: Vec3, yaw: f32, pitch: f32) -> bool {
    !position.x.is_finite()
        || !position.y.is_finite()
        || !position.z.is_finite()
        || !yaw.is_finite()
        || !pitch.is_finite()
}

#[cfg(test)]
mod tests;
