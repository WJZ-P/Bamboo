//! `/tp` 和 `/teleport`。相对轴、局部坐标和朝向按官方 `TeleportCommand` 计算。
//!
//! `/tp` and `/teleport`. Relative axes, local coordinates, and facing follow official
//! `TeleportCommand`.

use mc_bamboo_command::{Coordinates, EntityAnchor, ParsedCommand, Rotation, Value, wrap_degrees};
use mc_bamboo_core::{BlockPos, Vec3};
use mc_bamboo_protocol::{
    packet::play::relative,
    text::{Component, TranslateArg},
};

use crate::{
    command::{
        CommandWorld,
        command_world::Dims,
        feedback::{self, CommandFail, fail},
        select::{self, Target},
        source,
    },
    entity_tracking::entity_rotation,
    global::Global,
    global_port::GlobalPort,
    inbound::PlayerId,
    movement::{self, CommandTeleport},
    player::Player,
    region::Region,
};
use mc_bamboo_plugin::abi;

const SPAWN_HORIZONTAL: i32 = 30_000_000;
const SPAWN_VERTICAL: i32 = 20_000_000;

pub(crate) fn teleport(
    port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let _ = port;
    let level = level_of(region, id);
    let command_source = source::of(region, id);
    let targets = if let Some(selector) = entity_arg(parsed, "targets") {
        select::targets(region, id, level, selector)?
    } else {
        // 只有不写目标的形式才要求来源是实体；控制台照样能传送别人。
        // Only the form without targets needs an entity source; the console may move others.
        vec![source::entity_or_exception(command_source)?]
    };
    if let Some(selector) = entity_arg(parsed, "destination") {
        let destination = select::one_target(region, id, level, selector)?;
        // 官方 `teleportToEntity`：送到目的实体所在的维度。
        // Official `teleportToEntity`: into the destination entity's dimension.
        let dim = region.dim_of(destination).unwrap_or(region.current());
        region.with_dim(dim, |region| {
            teleport_to_entity(region, id, &targets, destination)
        })
    } else {
        let location = parsed
            .get("location")
            .and_then(|value| value.as_vec3())
            .ok_or_else(|| fail("command.failed"))?;
        let absolute = source::position(location, command_source);
        let rotation = parsed.get("rotation").and_then(|value| value.as_rotation());
        let facing_entity = entity_arg(parsed, "facingEntity")
            .map(|selector| select::one_target(region, id, level, selector))
            .transpose()?;
        let facing_anchor = parsed
            .get("facingAnchor")
            .and_then(|value| value.as_entity_anchor())
            .unwrap_or(EntityAnchor::Feet);
        let facing_pos = parsed
            .get("facingLocation")
            .and_then(|value| value.as_vec3())
            .map(|coords| source::position(coords, command_source));
        teleport_to_location(
            region,
            id,
            &targets,
            location,
            absolute,
            rotation,
            Facing {
                entity: facing_entity,
                anchor: facing_anchor,
                position: facing_pos,
            },
        )
    }
}

fn teleport_to_entity(
    region: &mut CommandWorld<'_>,
    source: PlayerId,
    targets: &[Target],
    destination: Target,
) -> Result<(), CommandFail> {
    // 官方 `teleportToEntity` 的反馈两个名字都是 `getDisplayName()`。
    // Both names in vanilla `teleportToEntity`'s feedback are `getDisplayName()`.
    let name = source::display_name(region, destination).unwrap_or_else(|| Component::text(""));
    let (position, yaw, pitch) = match destination {
        Target::Player(id) => {
            let player = region
                .players
                .get(&id)
                .ok_or_else(|| fail("argument.entity.notfound.entity"))?;
            (player.position(), player.yaw, player.pitch)
        }
        Target::World(uid) => {
            let public = region
                .holder(destination)
                .entities
                .public_at(uid)
                .ok_or_else(|| fail("argument.entity.notfound.entity"))?;
            let (yaw, pitch) = match &public.kind {
                mc_bamboo_blocks::entity::KindPublic::Mob(mob) => (public.yaw, mob.x_rot),
                _ => (public.yaw, 0.0),
            };
            (public.position, yaw, pitch)
        }
    };
    ensure_spawnable(position)?;
    for target in targets {
        move_to(
            region,
            *target,
            position,
            RotationPlan::Absolute { yaw, pitch },
            abi::TELEPORT_BY_COMMAND,
        );
    }
    let message = if targets.len() == 1 {
        Component::translate(
            "commands.teleport.success.entity.single",
            [target_name(region, targets[0]).into(), name.into()],
        )
    } else {
        Component::translate(
            "commands.teleport.success.entity.multiple",
            [TranslateArg::from(targets.len() as i32), name.into()],
        )
    };
    feedback::success(region, source, message, true);
    // 官方 `teleportToEntity` 对每个目标 `track` 一次，返回目标数。
    // Official `teleportToEntity` tracks each target once and returns the count.
    feedback::set_count(targets.len());
    Ok(())
}

struct Facing {
    entity: Option<Target>,
    anchor: EntityAnchor,
    position: Option<Vec3>,
}

fn teleport_to_location(
    region: &mut CommandWorld<'_>,
    source: PlayerId,
    targets: &[Target],
    location: Coordinates,
    absolute: Vec3,
    rotation: Option<Rotation>,
    facing: Facing,
) -> Result<(), CommandFail> {
    ensure_spawnable(absolute)?;
    let command_source = source::of(region, source);
    let specified = rotation.map(|rotation| {
        let (yaw, pitch) = rotation.resolve(command_source.yaw, command_source.pitch);
        (yaw, pitch, rotation.yaw.relative, rotation.pitch.relative)
    });
    for target in targets {
        let plan = if let Some((yaw, pitch)) = facing_after_move(
            region,
            absolute,
            *target,
            facing.entity,
            facing.anchor,
            facing.position,
        ) {
            RotationPlan::Look {
                yaw,
                pitch,
                position_bits: relative_bits(location),
            }
        } else if let Some((yaw, pitch, yaw_relative, pitch_relative)) = specified {
            RotationPlan::Specified {
                yaw,
                pitch,
                yaw_relative,
                pitch_relative,
                position_bits: relative_bits(location),
            }
        } else {
            RotationPlan::Keep {
                position_bits: relative_bits(location),
            }
        };
        move_to(region, *target, absolute, plan, abi::TELEPORT_BY_COMMAND);
    }
    let position = format_position(absolute);
    let message = if targets.len() == 1 {
        Component::translate(
            "commands.teleport.success.location.single",
            [
                target_name(region, targets[0]).into(),
                position[0].clone().into(),
                position[1].clone().into(),
                position[2].clone().into(),
            ],
        )
    } else {
        Component::translate(
            "commands.teleport.success.location.multiple",
            [
                TranslateArg::from(targets.len() as i32),
                position[0].clone().into(),
                position[1].clone().into(),
                position[2].clone().into(),
            ],
        )
    };
    feedback::success(region, source, message, true);
    // 官方 `teleportToPos` 对每个目标 `track` 一次，返回目标数。
    // Official `teleportToPos` tracks each target once and returns the count.
    feedback::set_count(targets.len());
    Ok(())
}

/// 朝向算进同一次传送包。协议里没有 `ClientboundPlayerLookAtPacket`。
/// 源锚点固定脚底：Bamboo 没有 `/execute anchored`。
///
/// Facing is folded into the same teleport packet. The protocol crate has no
/// `ClientboundPlayerLookAtPacket`. The source anchor is the feet: Bamboo has no
/// `/execute anchored`.
fn facing_after_move(
    region: &impl Dims,
    absolute: Vec3,
    target: Target,
    facing_entity: Option<Target>,
    facing_anchor: EntityAnchor,
    facing_pos: Option<Vec3>,
) -> Option<(f32, f32)> {
    let to = if let Some(entity) = facing_entity {
        // 被看的实体就是这次要传的目标时，官方先传送再 `lookAt`，眼睛和脚底都在落点上。
        //
        // When the looked-at entity is the target, official teleports first and then
        // `lookAt`, so both anchors sit at the destination.
        if entity == target {
            Some(anchor_at(
                absolute,
                eye_height(region, entity, target),
                facing_anchor,
            ))
        } else {
            anchor_point(region, entity, facing_anchor)
        }
    } else {
        facing_pos
    }?;
    Some(look_angles(absolute, to))
}

enum RotationPlan {
    /// 没有写旋转，每个目标保留自己的朝向，相对位是旋转。
    ///
    /// No rotation was written. Each target keeps its own facing, sent as a relative rotation.
    Keep {
        position_bits: i32,
    },
    Specified {
        yaw: f32,
        pitch: f32,
        yaw_relative: bool,
        pitch_relative: bool,
        position_bits: i32,
    },
    Look {
        yaw: f32,
        pitch: f32,
        position_bits: i32,
    },
    Absolute {
        yaw: f32,
        pitch: f32,
    },
    /// 已经算好的玩家乘客：包里的相对位和两个角、存下的两个角都照用。
    ///
    /// A player passenger worked out already: the packet's bits and angles
    /// and the stored angles are used as they are.
    Exact {
        bits: i32,
        packet_yaw: f32,
        packet_pitch: f32,
        stored_yaw: f32,
        stored_pitch: f32,
    },
}

/// 官方 `ServerGamePacketListenerImpl.handleTeleportToEntityPacket`：玩家是旁观者时按
/// `getAllLevels()` 的顺序在每个维度里按 UUID 找实体（含玩家），找到就
/// `teleportTo(那个维度, 实体的坐标, 实体的朝向, setCamera = true)`；不同维度走跨维度那一支。
///
/// Vanilla `ServerGamePacketListenerImpl.handleTeleportToEntityPacket`: for a spectator,
/// look the UUID up (players included) in each dimension in `getAllLevels()` order and
/// `teleportTo(that level, the entity's position and rotation, setCamera = true)`; another
/// dimension takes the cross-dimension branch.
pub(crate) fn spectator_teleport(world: &mut CommandWorld<'_>, player: PlayerId, uuid: uuid::Uuid) {
    let spectator = world
        .holder(Target::Player(player))
        .players
        .get(&player)
        .is_some_and(|p| p.game_mode == mc_bamboo_protocol::packet::play::GameMode::Spectator);
    if !spectator {
        return;
    }
    let sight = super::select::Sight::of(world, player);
    let dims: Vec<mc_bamboo_core::DimId> = world.dims().collect();
    for dim in dims {
        let Some(region) = world.region_mut(dim) else {
            continue;
        };
        let found = region
            .players
            .values()
            .find(|candidate| candidate.uuid == uuid && sight.sees(candidate))
            .map(|candidate| (candidate.position(), candidate.yaw, candidate.pitch))
            .or_else(|| {
                let target = super::select::entity_by_uuid_in(region, uuid)?;
                let Target::World(uid) = target else {
                    return None;
                };
                let public = region.entities.public_at(uid)?;
                let (yaw, pitch) = entity_rotation(public);
                Some((public.position, yaw, pitch))
            });
        let Some((position, yaw, pitch)) = found else {
            continue;
        };
        world.with_dim(dim, |world| {
            move_to(
                world,
                Target::Player(player),
                position,
                RotationPlan::Absolute { yaw, pitch },
                abi::TELEPORT_BY_SPECTATOR,
            );
        });
        return;
    }
}

/// 官方 `TeleportCommand.performTeleport` 的 `teleportTo(来源的维度, …)`：目标在来源的维度
/// （`with_dim` 换过的当前维度）就走同维度那一支，在别的维度就走跨维度那一支，都在目标
/// 自己那一份 `Region` 上做。
///
/// Official `TeleportCommand.performTeleport` calling `teleportTo(the source's level,
/// …)`: a target already in that dimension (the current one, after any `with_dim`) takes
/// the same-dimension branch, one elsewhere the cross-dimension branch, each on the
/// target's own `Region`.
fn move_to(
    world: &mut CommandWorld<'_>,
    target: Target,
    absolute: Vec3,
    plan: RotationPlan,
    cause: u32,
) -> bool {
    let to = world.current();
    let from = world.dim_of(target).unwrap_or(to);
    if from == to {
        let region = standing(world, target, absolute);
        move_target(region, target, absolute, plan, cause)
    } else {
        let region = world.region_around(target);
        move_across(region, target, to, absolute, plan, cause)
    }
}

/// 目标在当前维度里挪到 `to` 之前站好：玩家要起床、下车，站在他脚下的地上；实体见
/// [`CommandWorld::stand_to_move`]。
///
/// Stand before the target moves to `to` within the current dimension: on the ground under a
/// player, who may wake up or dismount; for an entity see [`CommandWorld::stand_to_move`].
fn standing<'w>(world: &'w mut CommandWorld<'_>, target: Target, to: Vec3) -> &'w mut Region {
    match target {
        Target::Player(_) => world.region_around(target),
        Target::World(_) => world.stand_to_move(target, to),
    }
}

/// 界面用的：把一个人送到当前维度的 `position`，朝向不变。插件不让时返回假。
/// For the admin UI: send someone to `position` in the current dimension, facing as before. False
/// when a plugin refuses.
pub(crate) fn send(world: &mut CommandWorld<'_>, id: PlayerId, position: Vec3) -> bool {
    let plan = RotationPlan::Keep { position_bits: 0 };
    let cause = abi::TELEPORT_BY_COMMAND;
    move_to(world, Target::Player(id), position, plan, cause)
}

/// 一名在线玩家现在在哪；正在看片尾的不在任何地方。
/// Where a player online is now; someone watching the end credits is nowhere.
pub(crate) fn place_of(
    global: &Global,
    world: &mut CommandWorld<'_>,
    uuid: uuid::Uuid,
) -> Option<(mc_bamboo_core::DimId, Vec3)> {
    let id = global.player_with_uuid(uuid)?;
    let dim = world.dim_of(Target::Player(id))?;
    let player = world.region_of(Target::Player(id)).players.get(&id)?;
    Some((dim, player.position()))
}

/// 官方 `Entity.teleport`：不是作为乘客传送时先下车（玩家 `Player.removeVehicle`，
/// 实体 `stopRiding`），再按 `teleportSameDimension` 先把乘客一个个带过去、最后放自己。
///
/// Vanilla `Entity.teleport`: unless teleporting as a passenger, get off
/// first (`Player.removeVehicle` for players, `stopRiding` for entities),
/// then, as `teleportSameDimension` does, carry each passenger over before
/// placing the entity itself.
fn move_target(
    region: &mut Region,
    target: Target,
    absolute: Vec3,
    plan: RotationPlan,
    cause: u32,
) -> bool {
    match target {
        Target::Player(id) => {
            if crate::plugin::refuses_teleport(region, id, region.dim, absolute, cause) {
                return false;
            }
        }
        Target::World(uid) => {
            if crate::plugin::hears_teleports(region)
                && let Some(from) = region.entities.public_at(uid).map(|e| e.position)
                && crate::plugin::refuses_passenger_teleport(
                    region,
                    uid,
                    absolute.subtract(from),
                    cause,
                    0,
                )
            {
                return false;
            }
        }
    }
    move_accepted(region, target, absolute, plan);
    true
}

/// [`move_target`] 问过插件之后的那一半，自己不问。
/// The half of [`move_target`] after plugins were asked; it asks nobody.
fn move_accepted(region: &mut Region, target: Target, absolute: Vec3, plan: RotationPlan) {
    match target {
        Target::Player(id) => {
            // `ServerPlayer.teleportTo(..., setCamera = true)`：被传送的旁观者先回到自己的镜头。
            // `ServerPlayer.teleportTo(..., setCamera = true)`: a teleported spectator first
            // gets its own camera back.
            crate::camera::set_camera(region, id, None);
            crate::riding::remove_vehicle(region, id);
            move_player(region, id, absolute, plan);
            // `ServerPlayer.teleportTo` 成功以后 `connection.resetFlyingTicks()`。
            // `ServerPlayer.teleportTo` calls `connection.resetFlyingTicks()` once it succeeds.
            if let Some(player) = region.players.get_mut(&id) {
                player.motion.reset_flying_ticks();
            }
        }
        Target::World(uid) => {
            crate::riding::entity_remove_vehicle(
                region,
                uid,
                mc_bamboo_blocks::entity::hooks::RideReason::Other,
            );
            let before = region
                .entities
                .public_at(uid)
                .map(|public| (public.position, public.on_ground));
            let turn = Turn::of_root(region, uid, &plan);
            if let Some(turn) = turn {
                move_passengers(region, uid, absolute, turn, 0);
            }
            move_entity(region, uid, absolute, plan);
            if let (Some((from, on_ground)), Some(turn)) = (before, turn) {
                send_teleport_transition(region, uid, from, on_ground, turn);
            }
        }
    }
}

/// 插件已经同意的一次同维度传送：玩家先下来，实体带着乘客一起；`turn` 是在原来朝向上加的
/// 偏航和俯仰。
/// A same-dimension teleport plugins have agreed to: a player gets off first, an entity brings
/// its passengers; `turn` is the yaw and pitch added to the current facing.
pub(crate) fn place_accepted(region: &mut Region, target: Target, to: Vec3, turn: (f32, f32)) {
    let Some((yaw, pitch)) = rotation_of(region, target) else {
        return;
    };
    let plan = RotationPlan::Absolute {
        yaw: wrap_degrees(yaw + turn.0),
        pitch: (pitch + turn.1).clamp(-90.0, 90.0),
    };
    move_accepted(region, target, to, plan);
}

pub(crate) fn rotation_of(region: &Region, target: Target) -> Option<(f32, f32)> {
    match target {
        Target::Player(id) => region.players.get(&id).map(|p| (p.yaw, p.pitch)),
        Target::World(uid) => region.entities.public_at(uid).map(entity_rotation),
    }
}

/// 官方 `Entity.sendTeleportTransitionToPlayers`：根实体放好以后，每个（含间接）玩家乘客收到
/// 一份这个实体的 `teleport_entity`：控制它的那位收到传送本身（位置按相对位是增量、速度为零、
/// 转向和相对位照命令），其余收到它现在的绝对状态。实体类型没有同步间隔、或者服务端和客户端
/// 都模拟它的移动（掉落物、经验球、TNT、下落方块、投射物）时，其余看得见它的玩家也收到绝对状态。
///
/// Vanilla `Entity.sendTeleportTransitionToPlayers`: once the root entity is placed, every
/// (direct or indirect) player passenger gets a `teleport_entity` for it: the controlling one
/// gets the transition itself (positions are deltas on relative bits, zero velocity, the
/// command's rotation and bits), the others its current absolute state. When the type has no
/// update interval, or both sides simulate its movement (items, orbs, TNT, falling blocks,
/// projectiles), the other players seeing it get the absolute state too.
fn send_teleport_transition(
    region: &mut Region,
    uid: i32,
    from: Vec3,
    on_ground: bool,
    turn: Turn,
) {
    let Some(to) = region.entities.public_at(uid).map(|public| public.position) else {
        return;
    };
    let offset = |bit: i32, to: f64, from: f64| {
        if turn.position_bits & bit != 0 {
            to - from
        } else {
            to
        }
    };
    let transition = PlacedTransition {
        position: Vec3::new(
            offset(relative::X, to.x, from.x),
            offset(relative::Y, to.y, from.y),
            offset(relative::Z, to.z, from.z),
        ),
        delta: Vec3::default(),
        y_rot: turn.y_rot,
        x_rot: turn.x_rot,
        relatives: turn.bits(),
    };
    send_teleport_entity(region, uid, on_ground, transition);
}

/// 官方 `PositionMoveRotation.of(transition)` 加上 `transition.relatives()`：控制载具的玩家
/// 收到的那一份 `teleport_entity` 的内容。标了相对的分量是增量。
///
/// Vanilla `PositionMoveRotation.of(transition)` with `transition.relatives()`: what the
/// player controlling the vehicle gets in `teleport_entity`. Relative components are deltas.
#[derive(Clone, Copy)]
pub(crate) struct PlacedTransition {
    pub(crate) position: Vec3,
    pub(crate) delta: Vec3,
    pub(crate) y_rot: f32,
    pub(crate) x_rot: f32,
    pub(crate) relatives: i32,
}

/// `sendTeleportTransitionToPlayers` 的分发：根实体已经放好，`on_ground` 是它的着地标志
/// （官方 `teleportSetPosition` 不碰这个字段，所以是传送前的值）。
///
/// The fan-out of `sendTeleportTransitionToPlayers`: the root entity is already placed and
/// `on_ground` is its ground flag (vanilla `teleportSetPosition` leaves the field alone, so it
/// is the value from before the teleport).
pub(crate) fn send_teleport_entity(
    region: &mut Region,
    uid: i32,
    on_ground: bool,
    transition: PlacedTransition,
) {
    use mc_bamboo_blocks::entity::KindPublic;
    use mc_bamboo_protocol::packet::play::TeleportEntity;
    let Some(public) = region.entities.public_at(uid) else {
        return;
    };
    let (y_rot, x_rot) = entity_rotation(public);
    let current = TeleportEntity {
        entity_id: uid,
        position: public.position,
        delta: public.delta,
        y_rot,
        x_rot,
        relatives: 0,
        on_ground,
    };
    let transition = TeleportEntity {
        position: transition.position,
        delta: transition.delta,
        y_rot: transition.y_rot,
        x_rot: transition.x_rot,
        relatives: transition.relatives,
        ..current
    };
    let interval = mc_bamboo_data::entity_types::FACTS
        .get(usize::try_from(public.kind.entity_type()).unwrap_or(usize::MAX))
        .map_or(0, |facts| facts.update_interval);
    let both_sides = matches!(
        public.kind,
        KindPublic::FallingBlock { .. }
            | KindPublic::Tnt { .. }
            | KindPublic::Item { .. }
            | KindPublic::ExperienceOrb { .. }
            | KindPublic::WindCharge(_)
            | KindPublic::WitherSkull(_)
            | KindPublic::DragonFireball(_)
            | KindPublic::ShulkerBullet(_)
            | KindPublic::FireworkRocket(_)
            | KindPublic::FishingHook(_)
            | KindPublic::Arrow(_)
            | KindPublic::LlamaSpit(_)
            | KindPublic::Egg(_)
            | KindPublic::SplashPotion(_)
            | KindPublic::SmallFireball(_)
            | KindPublic::LargeFireball(_)
    );
    let mut riders = Vec::new();
    indirect_player_passengers(region, uid, 0, &mut riders);
    for &rider in &riders {
        let packet = if crate::riding::controls_vehicle(region, rider, uid) {
            transition
        } else {
            current
        };
        region.links.send(rider, &packet);
    }
    // `hasUpdateInterval()` 为假就是间隔是 `Integer.MAX_VALUE`（生成表里记成 -1）。
    // `hasUpdateInterval()` is false for `Integer.MAX_VALUE` (recorded as -1 in the table).
    if interval == -1 || both_sides {
        for viewer in region.entity_tracking.seen_by(uid) {
            if !riders.contains(&viewer) {
                region.links.send(viewer, &current);
            }
        }
    }
}

/// 官方 `getIndirectPassengersStream` 里的玩家：每个乘客，接着是它自己的间接乘客。
///
/// The players of vanilla `getIndirectPassengersStream`: each passenger, then its own
/// indirect passengers.
fn indirect_player_passengers(region: &Region, vehicle: i32, depth: u32, out: &mut Vec<PlayerId>) {
    if depth >= 64 {
        return;
    }
    for passenger in crate::riding::passengers(region, vehicle) {
        if passenger < mc_bamboo_blocks::entity::FIRST_ENTITY_ID {
            out.push(PlayerId(passenger));
        } else {
            indirect_player_passengers(region, passenger, depth + 1, out);
        }
    }
}

/// 官方 `Entity.teleport` 目标维度不同的那一支。玩家先回到自己的镜头、下车，记一条换维度请求，
/// 刻尾由主控搬（发重生包那一串，多维度设计稿 3.4）；非玩家实体连同骑在上面的整棵树取出来进
/// 离境清单，目的地加载出来后放进去。朝向和同维度时算法一样，按到达后的绝对值传过去。
///
/// The cross-dimension branch of vanilla `Entity.teleport`. A player gets
/// their own camera back, dismounts and a dimension change is requested,
/// which the master carries out at the tick tail (dimension design 3.4); a
/// non-player entity leaves with its whole riding tree and is put in once the
/// destination is loaded. Rotations are computed as in the same dimension and
/// passed on as absolute values.
fn move_across(
    region: &mut Region,
    target: Target,
    dim: mc_bamboo_core::DimId,
    absolute: Vec3,
    plan: RotationPlan,
    cause: u32,
) -> bool {
    match target {
        Target::Player(id) => {
            if crate::plugin::refuses_teleport(region, id, dim, absolute, cause) {
                return false;
            }
            crate::camera::set_camera(region, id, None);
            crate::riding::remove_vehicle_with_reason(
                region,
                id,
                mc_bamboo_blocks::entity::hooks::RideReason::Dimension,
            );
            let Some(player) = region.players.get(&id) else {
                return false;
            };
            let (_, _, _, yaw, pitch) = player_rotation(player, plan);
            let mut landing = crate::dimension_change::DimensionTransition::absolute(
                absolute,
                wrap_degrees(yaw),
                pitch.clamp(-90.0, 90.0),
            );
            landing.checked_teleport = true;
            crate::dimension_change::request(
                region,
                id,
                dim,
                crate::dimension_change::TransitTarget::Exact(landing),
            );
        }
        Target::World(uid) => {
            let Some(public) = region.entities.public_at(uid) else {
                return false;
            };
            let current = entity_rotation(public);
            let (yaw, pitch) = match plan {
                RotationPlan::Exact {
                    stored_yaw,
                    stored_pitch,
                    ..
                } => (stored_yaw, stored_pitch),
                _ => {
                    Turn::of_root(region, uid, &plan).map_or(current, |turn| turn.absolute(current))
                }
            };
            crate::dimension_change::send_entity(
                region,
                uid,
                dim,
                crate::dimension_change::TransitTarget::Exact(
                    crate::dimension_change::DimensionTransition::absolute(absolute, yaw, pitch)
                        .caused_by(cause),
                ),
            );
        }
    }
    true
}

/// 官方 `TeleportTransition` 里和乘客有关的那部分：这一层要落到的绝对位置、转向的值
/// （相对时是增量）、哪两个角是相对的，以及位置的相对位（乘客照抄）。
///
/// The part of vanilla `TeleportTransition` passengers need: the absolute
/// destination of this level, the rotation values (deltas when relative),
/// which angles are relative, and the position bits passengers inherit.
#[derive(Clone, Copy)]
struct Turn {
    y_rot: f32,
    x_rot: f32,
    relative_y: bool,
    relative_x: bool,
    position_bits: i32,
}

impl Turn {
    /// 根实体这一层：官方 `TeleportCommand.performTeleport` 传给 `teleportTo` 的值。没写
    /// 旋转（含 `facing`）时两个角都相对、增量是 0；写了旋转时相对的那个角是「目标角 −
    /// 自己的角」；传送到实体是绝对角。都先 `wrapDegrees`。
    ///
    /// The root level: what vanilla `performTeleport` hands to `teleportTo`.
    /// Without a rotation (`facing` included) both angles are relative with a
    /// zero delta; a written rotation is "target − own angle" on the relative
    /// angles; teleporting to an entity uses absolute angles. All wrapped.
    fn of_root(region: &Region, vehicle: i32, plan: &RotationPlan) -> Option<Self> {
        let public = region.entities.public_at(vehicle)?;
        let (own_yaw, own_pitch) = entity_rotation(public);
        Some(match *plan {
            RotationPlan::Keep { position_bits } | RotationPlan::Look { position_bits, .. } => {
                Self {
                    y_rot: 0.0,
                    x_rot: 0.0,
                    relative_y: true,
                    relative_x: true,
                    position_bits,
                }
            }
            RotationPlan::Specified {
                yaw,
                pitch,
                yaw_relative,
                pitch_relative,
                position_bits,
            } => Self {
                y_rot: wrap_degrees(if yaw_relative { yaw - own_yaw } else { yaw }),
                x_rot: wrap_degrees(if pitch_relative {
                    pitch - own_pitch
                } else {
                    pitch
                }),
                relative_y: yaw_relative,
                relative_x: pitch_relative,
                position_bits,
            },
            RotationPlan::Absolute { yaw, pitch } => Self {
                y_rot: wrap_degrees(yaw),
                x_rot: wrap_degrees(pitch),
                relative_y: false,
                relative_x: false,
                position_bits: 0,
            },
            RotationPlan::Exact { .. } => return None,
        })
    }

    /// 官方 `Entity.calculatePassengerTransition` 的转向：绝对的角加上「乘客 − 载具」的差，
    /// 相对的角照抄增量。
    ///
    /// The rotation of vanilla `calculatePassengerTransition`: an absolute
    /// angle adds "passenger − vehicle", a relative one keeps the delta.
    fn for_passenger(self, vehicle: (f32, f32), passenger: (f32, f32)) -> Self {
        Self {
            y_rot: self.y_rot
                + if self.relative_y {
                    0.0
                } else {
                    passenger.0 - vehicle.0
                },
            x_rot: self.x_rot
                + if self.relative_x {
                    0.0
                } else {
                    passenger.1 - vehicle.1
                },
            ..self
        }
    }

    /// 官方 `PositionMoveRotation.calculateAbsolute` 的两个角：相对的加上原来的角，俯仰
    /// 夹到 ±90。
    ///
    /// The angles of vanilla `PositionMoveRotation.calculateAbsolute`: a
    /// relative one adds the current angle, and pitch is clamped to ±90.
    fn absolute(self, current: (f32, f32)) -> (f32, f32) {
        let yaw = if self.relative_y { current.0 } else { 0.0 } + self.y_rot;
        let pitch = (if self.relative_x { current.1 } else { 0.0 } + self.x_rot).clamp(-90.0, 90.0);
        (yaw, pitch)
    }

    /// 玩家乘客的 `player_position` 相对位：位置照抄，相对的角再加上旋转位。
    ///
    /// A player passenger's `player_position` bits: the position bits plus the
    /// rotation bits of the relative angles.
    fn bits(self) -> i32 {
        let mut bits = self.position_bits;
        if self.relative_y {
            bits |= relative::Y_ROT;
        }
        if self.relative_x {
            bits |= relative::X_ROT;
        }
        bits
    }
}

/// 官方 `teleportSameDimension` 的前半段：载具 `vehicle` 要落到 `destination`，它的每个乘客
/// （按名单顺序）作为乘客传送到「目的地 + 乘客相对载具的偏移」，乘客自己的乘客同样递归；
/// 不下车。玩家乘客收到一次 `player_position`（`ServerPlayer.teleport` 的同维度分支）。
///
/// The first half of vanilla `teleportSameDimension`: with `vehicle` going to
/// `destination`, each passenger (in list order) is teleported as a passenger
/// to "destination + its offset from the vehicle", recursively, without
/// dismounting. A player passenger gets one `player_position` (the
/// same-dimension branch of `ServerPlayer.teleport`).
fn move_passengers(region: &mut Region, vehicle: i32, destination: Vec3, turn: Turn, depth: u32) {
    // 坏数据里成环时停在 64 层，和 `riding::root_vehicle` 一样。
    // Stop at 64 levels on a cycle in bad data, as `riding::root_vehicle` does.
    if depth >= 64 {
        return;
    }
    let Some(public) = region.entities.public_at(vehicle) else {
        return;
    };
    let (from, vehicle_rotation) = (public.position, entity_rotation(public));
    for passenger in crate::riding::passengers(region, vehicle) {
        if passenger < mc_bamboo_blocks::entity::FIRST_ENTITY_ID {
            let id = PlayerId(passenger);
            let Some(player) = region.players.get(&id) else {
                continue;
            };
            let own = (player.yaw, player.pitch);
            let to = destination.add(player.position().subtract(from));
            let turn = turn.for_passenger(vehicle_rotation, own);
            let (stored_yaw, stored_pitch) = turn.absolute(own);
            let plan = RotationPlan::Exact {
                bits: turn.bits(),
                packet_yaw: turn.y_rot,
                packet_pitch: turn.x_rot,
                stored_yaw,
                stored_pitch,
            };
            move_player(region, id, to, plan);
            continue;
        }
        let Some(rider) = region.entities.public_at(passenger) else {
            continue;
        };
        let own = entity_rotation(rider);
        let to = destination.add(rider.position.subtract(from));
        let turn = turn.for_passenger(vehicle_rotation, own);
        move_passengers(region, passenger, to, turn, depth + 1);
        let (yaw, pitch) = turn.absolute(own);
        move_entity(region, passenger, to, RotationPlan::Absolute { yaw, pitch });
    }
}

/// 重生落地后发确认包，并把连接的移动基准放到落点（`handleClientCommand` 调用 `resetPosition`）。
/// Send the respawn teleport and reset the listener's movement baselines to the landing.
pub(crate) fn place_player_at_respawn(
    region: &mut Region,
    id: PlayerId,
    position: Vec3,
    yaw: f32,
    pitch: f32,
) {
    if let Some(player) = region.players.get_mut(&id) {
        player.yaw = mc_bamboo_command::wrap_degrees(yaw);
        player.head_yaw = player.yaw;
        player.pitch = pitch.clamp(-90.0, 90.0);
        player.on_ground = true;
        crate::movement::teleport(
            player,
            &mut region.links,
            &mut region.player_grid,
            region.tick,
            position,
        );
        player.motion.sync_goods(position);
        player.presence.expect(abi::CROSS_RESPAWN);
        if region.hook_mask & (1 << abi::PLAYER_RESPAWN) != 0 {
            crate::plugin::respawn(region, id);
        }
    }
}

/// 官方 `Entity.teleportTo`：非玩家实体没有传送确认包，位置直接写进实体表，
/// 下一刻的 `entity_tracking::sync` 按新位置发同步包。
///
/// Official `Entity.teleportTo`: a non-player entity has no teleport-confirmation
/// packet; its position is written into the store and the next
/// `entity_tracking::sync` sends the update.
fn move_entity(region: &mut Region, uid: i32, absolute: Vec3, plan: RotationPlan) {
    let (yaw, pitch) = match plan {
        RotationPlan::Keep { .. } => (None, None),
        RotationPlan::Specified { yaw, pitch, .. }
        | RotationPlan::Look { yaw, pitch, .. }
        | RotationPlan::Absolute { yaw, pitch } => (Some(yaw), Some(pitch)),
        RotationPlan::Exact {
            stored_yaw,
            stored_pitch,
            ..
        } => (Some(stored_yaw), Some(stored_pitch)),
    };
    region.entities.with_mut(uid, |entity| {
        entity.position = absolute;
        entity.old_position = absolute;
        entity.delta = Vec3::default();
        entity.on_ground = false;
        if let Some(yaw) = yaw {
            entity.y_rot = yaw;
        }
        if let Some(mob) = entity.kind.mob_mut() {
            if let Some(pitch) = pitch {
                mob.x_rot = pitch;
            }
            mob.y_head_rot = if mob.mob_type == mc_bamboo_blocks::entity::mob::MobType::Goat {
                mc_bamboo_blocks::entity::mob::goat::clamped_head_rot(mob.y_body_rot, entity.y_rot)
            } else {
                entity.y_rot
            };
        }
    });
}

/// 压测场景用：把玩家放到 `absolute`，和 `/tp <玩家> <x> <y> <z>` 走同一段移动（朝向不变）。
/// 控制台的 `/tp` 现在也能带坐标，但它是主控上的命令，多岛时要等全部岛停放才执行（计划
/// 5.5），进服时成批分组送人会一再卡住；钩子用这个在玩家自己的岛上当场放人。长时间压测
/// （`islands-roam`）另外照常从控制台发 `/tp`。
///
/// For load-test scenes: put a player at `absolute` through the same move as
/// `/tp <player> <x> <y> <z>` (rotation kept). The console's `/tp` takes
/// coordinates now too, but it is a master command that waits for every
/// island to park with several islands (plan 5.5), which would stall again
/// and again while bots are sent to their groups on joining; the hooks use
/// this to place a player on their own island at once. The long run
/// (`islands-roam`) also sends console `/tp` as usual.
pub(crate) fn place_player(region: &mut Region, id: PlayerId, absolute: Vec3) {
    move_player(
        region,
        id,
        absolute,
        RotationPlan::Keep { position_bits: 0 },
    );
}

/// 官方 `Entity.teleportTo(level, x, y, z, Set.of(), getYRot(), getXRot(), true)`：绝对坐标、
/// 保留目标自己的朝向（玩家先回到自己的镜头、先下车）。`/spreadplayers` 用它。
///
/// Official `Entity.teleportTo(level, x, y, z, Set.of(), getYRot(), getXRot(), true)`:
/// absolute coordinates keeping the target's own rotation (a player first gets its own
/// camera back and dismounts). `/spreadplayers` uses it.
pub(crate) fn teleport_keeping_rotation(
    region: &mut Region,
    target: Target,
    absolute: Vec3,
    cause: u32,
) -> bool {
    let plan = match target {
        Target::Player(id) => match region.players.get(&id) {
            Some(player) => RotationPlan::Exact {
                bits: 0,
                packet_yaw: player.yaw,
                packet_pitch: player.pitch,
                stored_yaw: player.yaw,
                stored_pitch: player.pitch,
            },
            None => return false,
        },
        // 实体走绝对朝向那条路，乘客照 `teleportSameDimension` 一起带过去。
        // Entities take the absolute-rotation path so passengers come along as
        // `teleportSameDimension` does.
        Target::World(uid) => match region.entities.public_at(uid) {
            Some(public) => {
                let (yaw, pitch) = entity_rotation(public);
                RotationPlan::Absolute { yaw, pitch }
            }
            None => return false,
        },
    };
    move_target(region, target, absolute, plan, cause)
}

/// 同 [`teleport_keeping_rotation`]，送到当前维度：目标在别的维度时走跨维度那一支（官方
/// `teleportTo(来源的维度, …)`）。
///
/// Like [`teleport_keeping_rotation`], into the current dimension: a target elsewhere
/// takes the cross-dimension branch (official `teleportTo(the source's level, …)`).
pub(crate) fn teleport_keeping_rotation_into(
    world: &mut CommandWorld<'_>,
    target: Target,
    absolute: Vec3,
) {
    let cause = abi::TELEPORT_BY_COMMAND;
    let to = world.current();
    if world.dim_of(target).unwrap_or(to) == to {
        let region = standing(world, target, absolute);
        teleport_keeping_rotation(region, target, absolute, cause);
        return;
    }
    let region = world.region_around(target);
    let plan = match target {
        Target::Player(id) => match region.players.get(&id) {
            Some(player) => RotationPlan::Absolute {
                yaw: player.yaw,
                pitch: player.pitch,
            },
            None => return,
        },
        Target::World(uid) => match region.entities.public_at(uid) {
            Some(public) => {
                let (yaw, pitch) = entity_rotation(public);
                RotationPlan::Absolute { yaw, pitch }
            }
            None => return,
        },
    };
    move_across(region, target, to, absolute, plan, cause);
}

/// 和 `/tp` 一样把玩家放到同一维度的 `absolute`：先问插件，被拒就什么都不动；通过了才回到
/// 自己的镜头、下车、搬人、清浮空计时。
///
/// Put a player at `absolute` in the same dimension the way `/tp` does: plugins are asked
/// first and a refusal changes nothing; only then the player's own camera returns, they get
/// off, are moved, and the flying counters reset.
pub(crate) fn teleport_player(
    region: &mut Region,
    id: PlayerId,
    absolute: Vec3,
    yaw: f32,
    pitch: f32,
    cause: u32,
) -> bool {
    let plan = RotationPlan::Absolute { yaw, pitch };
    move_target(region, Target::Player(id), absolute, plan, cause)
}

/// 官方 `ServerPlayer.teleportTo(level, x, y, z, Set.of(), yRot, xRot, false)`：绝对坐标、
/// 绝对朝向的一次传送，不下车、不换镜头。`ServerPlayer.setCamera` 用它。
///
/// Official `ServerPlayer.teleportTo(level, x, y, z, Set.of(), yRot, xRot, false)`: one
/// teleport with absolute coordinates and rotation, without dismounting or changing the
/// camera. `ServerPlayer.setCamera` uses it.
pub(crate) fn snap_player(
    region: &mut Region,
    id: PlayerId,
    absolute: Vec3,
    yaw: f32,
    pitch: f32,
    cause: u32,
) -> bool {
    if crate::plugin::refuses_teleport(region, id, region.dim, absolute, cause) {
        return false;
    }
    move_player(
        region,
        id,
        absolute,
        RotationPlan::Exact {
            bits: 0,
            packet_yaw: yaw,
            packet_pitch: pitch,
            stored_yaw: yaw,
            stored_pitch: pitch,
        },
    );
    true
}

fn move_player(region: &mut Region, id: PlayerId, absolute: Vec3, plan: RotationPlan) {
    crate::sleep::force_wake(region, id);
    let Some(player) = region.players.get(&id) else {
        return;
    };
    let current = player.position();
    let (bits, packet_yaw, packet_pitch, stored_yaw, stored_pitch) = player_rotation(player, plan);
    let motion = CommandTeleport {
        absolute,
        packet_x: if bits & relative::X != 0 {
            absolute.x - current.x
        } else {
            absolute.x
        },
        packet_y: if bits & relative::Y != 0 {
            absolute.y - current.y
        } else {
            absolute.y
        },
        packet_z: if bits & relative::Z != 0 {
            absolute.z - current.z
        } else {
            absolute.z
        },
        yaw: stored_yaw,
        pitch: stored_pitch,
        packet_yaw,
        packet_pitch,
        relative: bits,
    };
    let tick = region.tick;
    let Region {
        players,
        links,
        player_grid,
        ..
    } = region;
    let Some(player) = players.get_mut(&id) else {
        return;
    };
    movement::teleport_command(player, links, player_grid, tick, motion);
}

/// 玩家这次传送的（相对位, 包里的偏航, 包里的俯仰, 存下的偏航, 存下的俯仰）。
///
/// A player teleport's (relative bits, packet yaw, packet pitch, stored yaw,
/// stored pitch).
fn player_rotation(player: &Player, plan: RotationPlan) -> (i32, f32, f32, f32, f32) {
    match plan {
        RotationPlan::Keep { position_bits } => (
            position_bits | relative::Y_ROT | relative::X_ROT,
            0.0,
            0.0,
            player.yaw,
            player.pitch,
        ),
        RotationPlan::Specified {
            yaw,
            pitch,
            yaw_relative,
            pitch_relative,
            position_bits,
        } => specified_rotation(
            player,
            position_bits,
            yaw,
            pitch,
            yaw_relative,
            pitch_relative,
        ),
        RotationPlan::Look {
            yaw,
            pitch,
            position_bits,
        } => (
            position_bits,
            yaw,
            pitch.clamp(-90.0, 90.0),
            yaw,
            pitch.clamp(-90.0, 90.0),
        ),
        RotationPlan::Absolute { yaw, pitch } => {
            let yaw = wrap_degrees(yaw);
            let pitch = pitch.clamp(-90.0, 90.0);
            (0, yaw, pitch, yaw, pitch)
        }
        RotationPlan::Exact {
            bits,
            packet_yaw,
            packet_pitch,
            stored_yaw,
            stored_pitch,
        } => (bits, packet_yaw, packet_pitch, stored_yaw, stored_pitch),
    }
}

fn specified_rotation(
    player: &Player,
    position_bits: i32,
    yaw: f32,
    pitch: f32,
    yaw_relative: bool,
    pitch_relative: bool,
) -> (i32, f32, f32, f32, f32) {
    let mut bits = position_bits;
    let packet_yaw = wrap_degrees(if yaw_relative { yaw - player.yaw } else { yaw });
    let packet_pitch = wrap_degrees(if pitch_relative {
        pitch - player.pitch
    } else {
        pitch
    });
    let stored_yaw = if yaw_relative {
        player.yaw + packet_yaw
    } else {
        packet_yaw
    };
    let stored_pitch = (if pitch_relative {
        player.pitch + packet_pitch
    } else {
        packet_pitch
    })
    .clamp(-90.0, 90.0);
    if yaw_relative {
        bits |= relative::Y_ROT;
    }
    if pitch_relative {
        bits |= relative::X_ROT;
    }
    (bits, packet_yaw, packet_pitch, stored_yaw, stored_pitch)
}

fn relative_bits(coords: Coordinates) -> i32 {
    let mut bits = 0;
    if coords.is_x_relative() {
        bits |= relative::X | relative::DELTA_X;
    }
    if coords.is_y_relative() {
        bits |= relative::Y | relative::DELTA_Y;
    }
    if coords.is_z_relative() {
        bits |= relative::Z | relative::DELTA_Z;
    }
    bits
}

fn look_angles(from: Vec3, to: Vec3) -> (f32, f32) {
    let xd = to.x - from.x;
    let yd = to.y - from.y;
    let zd = to.z - from.z;
    let sd = (xd * xd + zd * zd).sqrt();
    let pi = std::f64::consts::PI as f32;
    let yaw =
        wrap_degrees((f64::atan2(zd, xd) * f64::from(180.0f32) / f64::from(pi)) as f32 - 90.0);
    let pitch = wrap_degrees((-(f64::atan2(yd, sd) * f64::from(180.0f32) / f64::from(pi))) as f32);
    (yaw, pitch)
}

fn anchor_point(region: &impl Dims, target: Target, anchor: EntityAnchor) -> Option<Vec3> {
    let region = region.holder(target);
    match target {
        Target::Player(id) => {
            let player = region.players.get(&id)?;
            Some(anchor_at(player.position(), player.eye_height(), anchor))
        }
        Target::World(uid) => {
            let public = region.entities.public_at(uid)?;
            let height = f64::from(public.kind.dimensions().1);
            Some(anchor_at(public.position, height * 0.85, anchor))
        }
    }
}

fn anchor_at(feet: Vec3, eye_height: f64, anchor: EntityAnchor) -> Vec3 {
    match anchor {
        EntityAnchor::Feet => feet,
        EntityAnchor::Eyes => Vec3::new(feet.x, feet.y + eye_height, feet.z),
    }
}

fn eye_height(region: &impl Dims, entity: Target, target: Target) -> f64 {
    // 目标是被看的实体时，锚点按它自己算；其余按目标此刻的身高。
    // When the target is the looked-at entity, use its own eye height.
    let _ = target;
    let region = region.holder(entity);
    match entity {
        Target::Player(id) => region
            .players
            .get(&id)
            .map(|player| player.eye_height())
            .unwrap_or(1.62),
        Target::World(uid) => region
            .entities
            .public_at(uid)
            .map(|public| f64::from(public.kind.dimensions().1) * 0.85)
            .unwrap_or(1.62),
    }
}

fn ensure_spawnable(position: Vec3) -> Result<(), CommandFail> {
    let pos = BlockPos::containing(position);
    let inside = (-SPAWN_HORIZONTAL..SPAWN_HORIZONTAL).contains(&pos.x)
        && (-SPAWN_HORIZONTAL..SPAWN_HORIZONTAL).contains(&pos.z)
        && (-SPAWN_VERTICAL..SPAWN_VERTICAL).contains(&pos.y);
    if inside {
        Ok(())
    } else {
        Err(fail("commands.teleport.invalidPosition"))
    }
}

fn format_position(position: Vec3) -> [String; 3] {
    [
        format_double(position.x),
        format_double(position.y),
        format_double(position.z),
    ]
}

/// 官方 `String.format(Locale.ROOT, "%f", value)`，固定六位小数。
///
/// Official `String.format(Locale.ROOT, "%f", value)`, six digits after the decimal.
fn format_double(value: f64) -> String {
    format!("{value:.6}")
}

fn entity_arg<'a>(
    parsed: &'a ParsedCommand,
    name: &str,
) -> Option<&'a mc_bamboo_command::EntitySelector> {
    parsed.get(name).and_then(Value::as_entity)
}

fn level_of(region: &impl Dims, id: PlayerId) -> u8 {
    crate::command::source::level(region, id)
}

/// 官方反馈里的目标名：`Entity.getDisplayName()`。
///
/// The target name in vanilla feedback: `Entity.getDisplayName()`.
fn target_name(region: &impl Dims, target: Target) -> Component {
    source::display_name(region, target).unwrap_or_else(|| Component::text(""))
}

#[cfg(test)]
mod tests {
    use mc_bamboo_blocks::entity::{Entity, mob::MobType};
    use mc_bamboo_core::Vec3;

    use crate::{
        command::{on_command, tests::world_with},
        inbound::PlayerId,
        region::Region,
    };

    #[test]
    fn teleport_clamps_goat_head_yaw_around_its_body() {
        let (mut global, mut region, player) = world_with("Goatherd", 4);
        let uid = region.entities.spawn(Entity::by_mob_type(
            MobType::Goat,
            Vec3::new(8.5, -60.0, 8.5),
        ));
        region.entities.with_mut(uid, |entity| {
            entity.kind.mob_mut().unwrap().y_body_rot = 170.0;
        });
        for (yaw, head) in [(-135, 185.0), (100, 155.0), (-179, 181.0)] {
            on_command(
                &mut global,
                &mut region,
                player,
                &format!("tp @e[type=goat,limit=1] 8 -60 8 {yaw} 7"),
                None,
            );
            let goat = region.entities.get(uid).unwrap();
            let mob = goat.kind.mob().unwrap();
            assert_eq!(mob.y_head_rot, head);
            assert_eq!(mob.x_rot, 7.0);
        }
    }

    /// 一名 OP 骑在马上，旁边一头牛。
    fn riding() -> (crate::global::Global, Region, PlayerId, i32, i32) {
        let (mut global, mut region, id) = world_with("Rider", 4);
        let horse = region.entities.spawn(Entity::by_mob_type(
            MobType::Horse,
            Vec3::new(8.5, -60.0, 8.5),
        ));
        let cow = region
            .entities
            .spawn(Entity::cow(Vec3::new(10.5, -60.0, 8.5)));
        on_command(
            &mut global,
            &mut region,
            id,
            "ride @s mount @e[type=horse,limit=1]",
            None,
        );
        assert_eq!(region.players[&id].riding.vehicle, Some(horse));
        (global, region, id, horse, cow)
    }

    /// 官方 `ServerPlayer.teleport`：`/tp` 一名骑着东西的玩家先 `removeVehicle`（下车，
    /// `Player` 覆写成冷却 0），再落到目的地；以前不下车，下一刻骑乘又把人拉回载具上。
    ///
    /// Vanilla `ServerPlayer.teleport`: `/tp` of a riding player calls
    /// `removeVehicle` first (dismount, with `Player`'s cooldown of 0) and then
    /// lands; it used to stay mounted and be pulled back the next tick.
    #[test]
    fn teleporting_a_riding_player_dismounts_them() {
        let (mut global, mut region, id, horse, _) = riding();
        on_command(&mut global, &mut region, id, "tp @s 40 -60 40", None);
        let player = &region.players[&id];
        assert_eq!(player.riding.vehicle, None, "下车了");
        assert_eq!(player.riding.boarding_cooldown, 0);
        assert!(crate::riding::passengers(&region, horse).is_empty());
        assert!(crate::riding::check_consistency(&region).is_empty());
        crate::riding::tick(&mut region);
        let at = region.players[&id].position();
        assert_eq!((at.x, at.z), (40.5, 40.5), "没被拉回马上");
    }

    /// 官方 `Entity.teleportSameDimension`：`/tp` 一个有乘客的载具，乘客作为乘客跟着走
    /// （不下车），落在「目的地 + 相对载具的偏移」；玩家乘客收到一次 `player_position`。
    ///
    /// Vanilla `teleportSameDimension`: `/tp` of a vehicle carries its
    /// passengers as passengers (no dismount) to "destination + offset"; a
    /// player passenger gets one `player_position`.
    #[test]
    fn teleporting_a_vehicle_carries_its_passengers() {
        let (mut global, mut region, id, horse, _) = riding();
        let horse_at = region.entities.public_at(horse).unwrap().position;
        let offset = region.players[&id].position().subtract(horse_at);
        let yaw = region.players[&id].yaw;
        let awaiting = region.players[&id].teleport.awaiting_position;
        on_command(
            &mut global,
            &mut region,
            id,
            "tp @e[type=horse,limit=1] 40 -60 40",
            None,
        );
        let destination = Vec3::new(40.5, -60.0, 40.5);
        assert_eq!(
            region.entities.public_at(horse).unwrap().position,
            destination
        );
        let player = &region.players[&id];
        assert_eq!(player.riding.vehicle, Some(horse), "还骑着");
        assert_eq!(player.position(), destination.add(offset), "跟着马走");
        assert_eq!(player.yaw, yaw, "没写旋转时朝向不变");
        assert_ne!(
            player.teleport.awaiting_position, awaiting,
            "玩家乘客收到了传送包"
        );
        assert!(crate::riding::check_consistency(&region).is_empty());
    }

    /// 官方 `sendTeleportTransitionToPlayers`：载具放好以后，玩家乘客马上收到这匹马的
    /// `teleport_entity`；没上鞍的马不归他控制，所以是马现在的绝对状态、没有相对位。
    ///
    /// Vanilla `sendTeleportTransitionToPlayers`: once the vehicle is placed, the player
    /// passenger gets the horse's `teleport_entity` at once; an unsaddled horse is not under
    /// their control, so it is the horse's absolute state with no relative bits.
    #[test]
    fn a_player_passenger_learns_where_the_vehicle_went() {
        use mc_bamboo_data::packets::play::clientbound;
        let (mut global, mut region, id, horse, _) = riding();
        let sink = crate::command::test_support::Sink::default();
        region.links.add(id, Box::new(sink.clone()));
        on_command(
            &mut global,
            &mut region,
            id,
            "tp @e[type=horse,limit=1] 40 -60 40",
            None,
        );
        region.links.flush();
        let frames = sink.take_frames();
        let bodies: Vec<&Vec<u8>> = frames
            .iter()
            .filter(|(packet, _)| *packet == clientbound::TELEPORT_ENTITY)
            .map(|(_, body)| body)
            .collect();
        assert_eq!(bodies.len(), 1, "只发一次");
        let mut reader = mc_bamboo_protocol::codec::Reader::new(bodies[0]);
        assert_eq!(reader.varint(), Ok(horse));
        assert_eq!(reader.f64(), Ok(40.5));
        assert_eq!(reader.f64(), Ok(-60.0));
        assert_eq!(reader.f64(), Ok(40.5));
        let _delta_and_rotation = reader.bytes(32).unwrap();
        assert_eq!(reader.i32(), Ok(0), "不是控制者：没有相对位");
    }

    /// 生物乘客也跟着走；被传送的实体自己骑着东西时先下车（`Entity.teleport → stopRiding`）。
    ///
    /// A mob passenger follows too; an entity that is itself riding gets off
    /// first (`Entity.teleport → stopRiding`).
    #[test]
    fn mob_passengers_follow_and_a_riding_target_gets_off() {
        let (mut global, mut region, id, horse, cow) = riding();
        on_command(&mut global, &mut region, id, "ride @s dismount", None);
        on_command(
            &mut global,
            &mut region,
            id,
            "ride @e[type=cow,limit=1] mount @e[type=horse,limit=1]",
            None,
        );
        assert_eq!(region.entities.public_at(cow).unwrap().vehicle, Some(horse));
        let gap = region
            .entities
            .public_at(cow)
            .unwrap()
            .position
            .subtract(region.entities.public_at(horse).unwrap().position);
        on_command(
            &mut global,
            &mut region,
            id,
            "tp @e[type=horse,limit=1] 40 -60 40",
            None,
        );
        let cow_at = region.entities.public_at(cow).unwrap();
        assert_eq!(cow_at.vehicle, Some(horse), "牛还骑着马");
        assert_eq!(cow_at.position, Vec3::new(40.5, -60.0, 40.5).add(gap));
        on_command(
            &mut global,
            &mut region,
            id,
            "tp @e[type=cow,limit=1] 60 -60 60",
            None,
        );
        let cow_at = region.entities.public_at(cow).unwrap();
        assert_eq!(cow_at.vehicle, None, "被传送的牛先下了马");
        assert_eq!(cow_at.position, Vec3::new(60.5, -60.0, 60.5));
        assert!(crate::riding::passengers(&region, horse).is_empty());
    }
}
