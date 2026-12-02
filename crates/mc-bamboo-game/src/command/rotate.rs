//! `/rotate`：官方 `RotateCommand`。
//!
//! `<target> <rotation>` 走 `Entity.forceSetRotation`：旋转参数按来源的朝向解开，相对的角换成
//! 「解开的角 − 目标现在的角」交给 `forceSetRotation(yRot, relY, xRot, relX)`；玩家另外收一个
//! `player_rotation`。`facing <位置>` / `facing entity <实体> [锚点]` 走 `Entity.lookAt`，玩家
//! 收 `player_look_at`。成功都发 `commands.rotate.success`，返回 1。
//!
//! `/rotate`: official `RotateCommand`. `<target> <rotation>` goes through
//! `Entity.forceSetRotation`: the rotation resolves against the source's facing, a relative
//! angle becomes "resolved angle − the target's current angle", and
//! `forceSetRotation(yRot, relY, xRot, relX)` applies it; a player also gets
//! `player_rotation`. `facing <pos>` / `facing entity <entity> [anchor]` go through
//! `Entity.lookAt`, and a player gets `player_look_at`. Success sends
//! `commands.rotate.success` and returns 1.

use mc_bamboo_command::{EntityAnchor, ParsedCommand, Value, wrap_degrees};
use mc_bamboo_core::{Vec3, mth};
use mc_bamboo_protocol::{
    packet::play::{LookAnchor, PlayerLookAt, PlayerRotation},
    text::Component,
};

use crate::command::{CommandWorld, command_world::Dims};
use crate::{
    command::{
        feedback::{self, CommandFail, fail},
        select::{self, Target},
        source::{self, Source},
    },
    global_port::GlobalPort,
    inbound::PlayerId,
    region::Region,
};

/// `Entity.lookAt` 里弧度换角度的常数：`(double)(180f / (float)Math.PI)`。
///
/// The radians-to-degrees constant in `Entity.lookAt`: `(double)(180f / (float)Math.PI)`.
const DEGREES: f64 = 57.295_776_367_187_5;

fn entity<'a>(
    parsed: &'a ParsedCommand,
    name: &str,
) -> Result<&'a mc_bamboo_command::EntitySelector, CommandFail> {
    parsed
        .get(name)
        .and_then(Value::as_entity)
        .ok_or_else(|| fail("command.failed"))
}

/// 目标现在的（偏航, 俯仰）和脚底位置；没有俯仰的实体按 0。
///
/// The target's current (yaw, pitch) and feet position; entities without a pitch use 0.
fn pose(region: &impl Dims, target: Target) -> Option<(f32, f32, Vec3)> {
    let region = region.holder(target);
    match target {
        Target::Player(id) => region
            .players
            .get(&id)
            .map(|player| (player.yaw, player.pitch, player.position())),
        Target::World(uid) => {
            let public = region.entities.public_at(uid)?;
            let pitch = match &public.kind {
                mc_bamboo_blocks::entity::KindPublic::Mob(mob) => mob.x_rot,
                _ => 0.0,
            };
            Some((public.yaw, pitch, public.position))
        }
    }
}

/// 官方 `EntityAnchorArgument.Anchor.apply`：脚底是 `position()`，眼睛是 `getEyePosition()`。
///
/// Official `EntityAnchorArgument.Anchor.apply`: feet is `position()`, eyes is
/// `getEyePosition()`.
fn anchored(region: &impl Dims, target: Target, anchor: EntityAnchor) -> Option<Vec3> {
    let (_, _, feet) = pose(region, target)?;
    Some(match anchor {
        EntityAnchor::Feet => feet,
        EntityAnchor::Eyes => Vec3::new(
            feet.x,
            feet.y + crate::command::execute::eye_height(region, target),
            feet.z,
        ),
    })
}

const fn look_anchor(anchor: EntityAnchor) -> LookAnchor {
    match anchor {
        EntityAnchor::Feet => LookAnchor::Feet,
        EntityAnchor::Eyes => LookAnchor::Eyes,
    }
}

/// 写回目标的朝向：`setYRot` / `setYHeadRot` / `setXRot`（不是有限数时官方不改）、
/// `setOldRot`；生物另外按 `LivingEntity.lookAt` 把身体转到头的方向（`body` 为真时）。
///
/// Write the target's facing back: `setYRot` / `setYHeadRot` / `setXRot` (vanilla leaves a
/// non-finite value alone) and `setOldRot`; a mob also turns its body to its head as
/// `LivingEntity.lookAt` does (when `body` is set).
fn store(region: &mut Region, target: Target, yaw: f32, pitch: f32, body: bool) {
    let pitch = pitch
        .is_finite()
        .then(|| (pitch % 360.0).clamp(-90.0, 90.0));
    let yaw = yaw.is_finite().then_some(yaw);
    match target {
        Target::Player(id) => {
            if let Some(player) = region.players.get_mut(&id) {
                if let Some(yaw) = yaw {
                    player.yaw = yaw;
                    player.head_yaw = yaw;
                }
                if let Some(pitch) = pitch {
                    player.pitch = pitch;
                }
            }
        }
        Target::World(uid) => {
            region.entities.with_mut(uid, |entity| {
                if let Some(yaw) = yaw {
                    entity.y_rot = yaw;
                }
                if let Some(mob) = entity.kind.mob_mut() {
                    if let Some(yaw) = yaw {
                        mob.y_head_rot = yaw;
                        mob.y_rot_o = yaw;
                    }
                    if let Some(pitch) = pitch {
                        mob.x_rot = pitch;
                        mob.x_rot_o = pitch;
                    }
                    if body {
                        mob.y_head_rot_o = mob.y_head_rot;
                        mob.y_body_rot = mob.y_head_rot;
                        mob.y_body_rot_o = mob.y_body_rot;
                    }
                }
            });
        }
    }
}

fn succeed(region: &mut CommandWorld<'_>, id: PlayerId, target: Target) {
    let name = source::display_name(region, target).unwrap_or_else(|| Component::text(""));
    feedback::success(
        region,
        id,
        Component::translate("commands.rotate.success", [name.into()]),
        true,
    );
    feedback::set_result(1);
}

/// `/rotate <target> <rotation>`。
pub(crate) fn rotation(
    _port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let level = source::level(region, id);
    let target = select::one_target(region, id, level, entity(parsed, "target")?)?;
    let rotation = parsed
        .get("rotation")
        .and_then(Value::as_rotation)
        .ok_or_else(|| fail("command.failed"))?;
    let from = source::of(region, id);
    let (yaw, pitch) = rotation.resolve(from.yaw, from.pitch);
    let (own_yaw, own_pitch, _) = pose(region, target).ok_or_else(|| fail("command.failed"))?;
    let (relative_yaw, relative_pitch) = (rotation.yaw.relative, rotation.pitch.relative);
    // `RotateCommand.rotate`：相对的角先减去目标自己的角，`forceSetRotation` 里再按
    // `PositionMoveRotation.calculateAbsolute` 加回去（俯仰夹到 ±90）。
    // `RotateCommand.rotate`: a relative angle first subtracts the target's own angle,
    // and `forceSetRotation` adds it back through `PositionMoveRotation.calculateAbsolute`
    // (pitch clamped to ±90).
    let packet_yaw = if relative_yaw { yaw - own_yaw } else { yaw };
    let packet_pitch = if relative_pitch {
        pitch - own_pitch
    } else {
        pitch
    };
    let new_yaw = if relative_yaw { own_yaw } else { 0.0 } + packet_yaw;
    let new_pitch =
        (if relative_pitch { own_pitch } else { 0.0 } + packet_pitch).clamp(-90.0, 90.0);
    // 目标在它自己那一份里转向。
    // The target turns in its own share.
    store(region.region_of(target), target, new_yaw, new_pitch, false);
    if let Target::Player(player) = target {
        region.region_of(target).links.send(
            player,
            &PlayerRotation {
                yaw: packet_yaw,
                relative_yaw,
                pitch: packet_pitch,
                relative_pitch,
            },
        );
    }
    succeed(region, id, target);
    Ok(())
}

/// 官方 `Entity.lookAt(anchor, to)`：从目标身上的 `from` 锚点看向 `to`。
///
/// Official `Entity.lookAt(anchor, to)`: look from the target's `from` anchor towards `to`.
fn look(region: &mut CommandWorld<'_>, target: Target, from: EntityAnchor, to: Vec3) {
    let Some(eye) = anchored(region, target, from) else {
        return;
    };
    let dx = to.x - eye.x;
    let dy = to.y - eye.y;
    let dz = to.z - eye.z;
    let horizontal = (dx * dx + dz * dz).sqrt();
    let pitch = wrap_degrees((-(mth::atan2(dy, horizontal) * DEGREES)) as f32);
    let yaw = wrap_degrees((mth::atan2(dz, dx) * DEGREES) as f32 - 90.0);
    store(region.region_of(target), target, yaw, pitch, true);
}

/// `/rotate <target> facing <location>`。
pub(crate) fn facing_location(
    _port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let level = source::level(region, id);
    let target = select::one_target(region, id, level, entity(parsed, "target")?)?;
    let from: Source = source::of(region, id);
    let to = source::coordinates(parsed, "facingLocation", from, from.position)?;
    look(region, target, from.anchor, to);
    if let Target::Player(player) = target {
        region.region_of(target).links.send(
            player,
            &PlayerLookAt {
                from: look_anchor(from.anchor),
                x: to.x,
                y: to.y,
                z: to.z,
                entity: None,
            },
        );
    }
    succeed(region, id, target);
    Ok(())
}

/// `/rotate <target> facing entity <facingEntity> [facingAnchor]`，锚点缺省是脚底。
///
/// `/rotate <target> facing entity <facingEntity> [facingAnchor]`; the anchor defaults
/// to the feet.
pub(crate) fn facing_entity(
    _port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let level = source::level(region, id);
    let target = select::one_target(region, id, level, entity(parsed, "target")?)?;
    let facing = select::one_target(region, id, level, entity(parsed, "facingEntity")?)?;
    let anchor = parsed
        .get("facingAnchor")
        .and_then(Value::as_entity_anchor)
        .unwrap_or(EntityAnchor::Feet);
    let from = source::of(region, id).anchor;
    let to = anchored(region, facing, anchor).ok_or_else(|| fail("command.failed"))?;
    look(region, target, from, to);
    if let Target::Player(player) = target {
        let entity_id = match facing {
            Target::Player(id) => id.0,
            Target::World(uid) => uid,
        };
        region.region_of(target).links.send(
            player,
            &PlayerLookAt {
                from: look_anchor(from),
                x: to.x,
                y: to.y,
                z: to.z,
                entity: Some((entity_id, look_anchor(anchor))),
            },
        );
    }
    succeed(region, id, target);
    Ok(())
}

#[cfg(test)]
mod tests;
