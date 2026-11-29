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
        feedback::{self, CommandFail, fail},
        select::{self, Target},
        source,
    },
    global_port::GlobalPort,
    inbound::PlayerId,
    movement::{self, CommandTeleport},
    player::Player,
    region::Region,
};

const SPAWN_HORIZONTAL: i32 = 30_000_000;
const SPAWN_VERTICAL: i32 = 20_000_000;

pub(crate) fn teleport(
    port: &mut GlobalPort<'_>,
    region: &mut Region,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let _ = port;
    let level = level_of(region, id);
    let command_source = source::of(region, id);
    let self_target = source::entity_or_exception(command_source)?;
    let targets = if let Some(selector) = entity_arg(parsed, "targets") {
        select::targets(region, id, level, selector)?
    } else {
        vec![self_target]
    };
    if let Some(selector) = entity_arg(parsed, "destination") {
        let destination = select::one_target(region, id, level, selector)?;
        teleport_to_entity(region, id, &targets, destination)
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
    region: &mut Region,
    source: PlayerId,
    targets: &[Target],
    destination: Target,
) -> Result<(), CommandFail> {
    let (position, yaw, pitch, name) = match destination {
        Target::Player(id) => {
            let player = region
                .players
                .get(&id)
                .ok_or_else(|| fail("argument.entity.notfound.entity"))?;
            (
                player.position(),
                player.yaw,
                player.pitch,
                player.name.clone(),
            )
        }
        Target::World(uid) => {
            let public = region
                .entities
                .public_at(uid)
                .ok_or_else(|| fail("argument.entity.notfound.entity"))?;
            let name = source::entity_name(region, destination).unwrap_or_default();
            let (yaw, pitch) = match &public.kind {
                mc_bamboo_blocks::entity::KindPublic::Mob(mob) => (public.yaw, mob.x_rot),
                _ => (public.yaw, 0.0),
            };
            (public.position, yaw, pitch, name)
        }
    };
    ensure_spawnable(position)?;
    for target in targets {
        move_target(
            region,
            *target,
            position,
            RotationPlan::Absolute { yaw, pitch },
        );
    }
    let message = if targets.len() == 1 {
        Component::translate(
            "commands.teleport.success.entity.single",
            [
                Component::text(target_name(region, targets[0])).into(),
                Component::text(name).into(),
            ],
        )
    } else {
        Component::translate(
            "commands.teleport.success.entity.multiple",
            [
                TranslateArg::from(targets.len() as i32),
                Component::text(name).into(),
            ],
        )
    };
    feedback::success(region, source, message, true);
    Ok(())
}

struct Facing {
    entity: Option<Target>,
    anchor: EntityAnchor,
    position: Option<Vec3>,
}

fn teleport_to_location(
    region: &mut Region,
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
        move_target(region, *target, absolute, plan);
    }
    let position = format_position(absolute);
    let message = if targets.len() == 1 {
        Component::translate(
            "commands.teleport.success.location.single",
            [
                Component::text(target_name(region, targets[0])).into(),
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
    Ok(())
}

/// 朝向算进同一次传送包。协议里没有 `ClientboundPlayerLookAtPacket`。
/// 源锚点固定脚底：Bamboo 没有 `/execute anchored`。
///
/// Facing is folded into the same teleport packet. The protocol crate has no
/// `ClientboundPlayerLookAtPacket`. The source anchor is the feet: Bamboo has no
/// `/execute anchored`.
fn facing_after_move(
    region: &Region,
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
}

fn move_target(region: &mut Region, target: Target, absolute: Vec3, plan: RotationPlan) {
    match target {
        Target::Player(id) => move_player(region, id, absolute, plan),
        Target::World(uid) => move_entity(region, uid, absolute, plan),
    }
}

/// 重生时把玩家放到出生点：和 `/tp` 的 `RotationPlan::Absolute` 走同一段移动，
/// `player_grid`、朝向和带确认的 `player_position` 都交给 `move_player`。
/// 重生点在别的岛时，主控按玩家所在区块整行搬过去。
///
/// Respawn placement: the same move as `/tp` with an absolute rotation. The
/// grid, facing and teleport-confirmation packet all come from `move_player`;
/// a spawn on another island is relocated by the master.
pub(crate) fn place_player_at_respawn(
    region: &mut Region,
    id: PlayerId,
    position: Vec3,
    yaw: f32,
    pitch: f32,
) {
    // `PlayerList.respawn` 的 `connection.teleport` 已经发过 player_position；
    // 这里只更新服务端位置 / 朝向 / player_grid，不再发第二包。
    let tick = region.tick;
    let Region {
        players,
        player_grid,
        ..
    } = region;
    if let Some(player) = players.get_mut(&id) {
        let yaw = mc_bamboo_command::wrap_degrees(yaw);
        let pitch = pitch.clamp(-90.0, 90.0);
        player.yaw = yaw;
        player.head_yaw = yaw;
        player.pitch = pitch;
        player.on_ground = true;
        player.teleport.sent_at = tick;
        crate::movement::teleport_command_state(player, player_grid, position);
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
    };
    region.entities.with_mut(uid, |entity| {
        entity.position = absolute;
        entity.old_position = absolute;
        entity.delta = Vec3::default();
        entity.on_ground = false;
        if let Some(yaw) = yaw {
            entity.y_rot = yaw;
        }
        if let Some(pitch) = pitch
            && let Some(mob) = entity.kind.mob_mut()
        {
            mob.x_rot = pitch;
            mob.y_head_rot = yaw.unwrap_or(mob.y_head_rot);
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

fn move_player(region: &mut Region, id: PlayerId, absolute: Vec3, plan: RotationPlan) {
    let Some(player) = region.players.get(&id) else {
        return;
    };
    let current = player.position();
    let (bits, packet_yaw, packet_pitch, stored_yaw, stored_pitch) = match plan {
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
    };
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

fn anchor_point(region: &Region, target: Target, anchor: EntityAnchor) -> Option<Vec3> {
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

fn eye_height(region: &Region, entity: Target, target: Target) -> f64 {
    // 目标是被看的实体时，锚点按它自己算；其余按目标此刻的身高。
    // When the target is the looked-at entity, use its own eye height.
    let _ = target;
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

fn level_of(region: &Region, id: PlayerId) -> u8 {
    region
        .players
        .get(&id)
        .map(|player| player.permission_level)
        .unwrap_or(0)
}

fn target_name(region: &Region, target: Target) -> String {
    source::entity_name(region, target).unwrap_or_default()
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
