//! `/ride`：官方 `RideCommand` 的 `mount` / `dismount`。
//!
//! `mount` 走 `startRiding(vehicle, force=true, emitEvent=true)`：不看潜行、冷却
//! 和已有乘客数，只保留防环与「不能骑玩家」的前置判定。`dismount` 走共用的
//! `Entity.stopRiding`，玩家和方块层的生物乘客从同一份名单里摘掉。
//!
//! `/ride`: vanilla `RideCommand`'s `mount` / `dismount`. Mounting uses
//! `startRiding(vehicle, true, true)`, bypassing the sneak/cooldown/passenger
//! checks but keeping the no-cycle and no-player-vehicle rules. Dismounting
//! uses the shared `Entity.stopRiding` path.

use mc_bamboo_blocks::entity::{EntityUid, FIRST_ENTITY_ID};
use mc_bamboo_command::{ParsedCommand, Value};
use mc_bamboo_protocol::text::{Component, TranslateArg};

use crate::command::CommandWorld;
use crate::{
    command::{
        feedback::{self, CommandFail, fail, fail_with},
        select::{self, Target},
        source,
    },
    global_port::GlobalPort,
    inbound::PlayerId,
    region::Region,
};

fn display(region: &Region, target: Target) -> Option<TranslateArg> {
    source::display_name(region, target).map(Into::into)
}

fn level_of(region: &impl crate::command::command_world::Dims, id: PlayerId) -> u8 {
    crate::command::source::level(region, id)
}

fn entity_arg<'a>(
    parsed: &'a ParsedCommand,
    name: &str,
) -> Option<&'a mc_bamboo_command::EntitySelector> {
    parsed.get(name).and_then(Value::as_entity)
}

/// 官方 `RideCommand.register`：`<target> dismount` 或 `<target> mount <vehicle>`。
pub(crate) fn ride(
    port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let _ = port;
    let level = level_of(region, id);
    let Some(selector) = entity_arg(parsed, "target") else {
        return Err(fail("command.failed"));
    };
    let target = select::one_target(region, id, level, selector)?;
    let vehicle = entity_arg(parsed, "vehicle")
        .map(|vehicle| select::one_target(region, id, level, vehicle))
        .transpose()?;
    // 目标所在的维度；载具在别的维度时 `mount` 报 `wrong_dimension`（官方
    // `target.level() != vehicle.level()`）。
    // The target's dimension; with the vehicle elsewhere `mount` fails with
    // `wrong_dimension` (official `target.level() != vehicle.level()`).
    let dim = region.dim_of(target).unwrap_or(region.current());
    let same = vehicle.is_none_or(|vehicle| region.dim_of(vehicle).unwrap_or(dim) == dim);
    let involved: Vec<Target> = std::iter::once(target).chain(vehicle).collect();
    region.with_dim(dim, |region| {
        region.stand_to_ride(dim, &involved);
        ride_in(region, id, target, vehicle, same)
    })
}

/// [`ride`] 的主体：目标在当前那一份里；`same` 是载具和它在同一个维度。
///
/// The body of [`ride`]: the target is in the current share; `same` is whether the
/// vehicle is in the same dimension.
fn ride_in(
    region: &mut Region,
    id: PlayerId,
    target: Target,
    vehicle: Option<Target>,
    same: bool,
) -> Result<(), CommandFail> {
    if let Some(vehicle) = vehicle {
        // 官方 `RideCommand.mount` 先查「已经骑着别的」「目标不能是玩家」「不能成环」。
        let current = match target {
            Target::Player(player) => region
                .players
                .get(&player)
                .filter(|p| p.riding.is_passenger())
                .and_then(|p| p.riding.vehicle),
            Target::World(uid) => region
                .entities
                .public_at(uid)
                .and_then(|public| public.vehicle),
        };
        // 官方 `ERROR_ALREADY_RIDING.create(目标名, 现在的载具名)`。
        // Official `ERROR_ALREADY_RIDING.create(target name, current vehicle name)`.
        if let Some(current) = current {
            return Err(fail_with(
                "commands.ride.already_riding",
                [
                    display(region, target),
                    display(region, Target::World(current)),
                ]
                .into_iter()
                .flatten(),
            ));
        }
        let vehicle_uid = match vehicle {
            Target::World(uid) => uid,
            _ => return Err(fail("commands.ride.mount.failure.cant_ride_players")),
        };
        if same && would_loop(region, target, vehicle_uid) {
            return Err(fail("commands.ride.mount.failure.loop"));
        }
        if !same {
            return Err(fail("commands.ride.mount.failure.wrong_dimension"));
        }
        if !force_mount(region, target, vehicle_uid) {
            return Err(fail_with(
                "commands.ride.mount.failure.generic",
                [display(region, target), display(region, vehicle)]
                    .into_iter()
                    .flatten(),
            ));
        }
        feedback::success(
            region,
            id,
            Component::translate(
                "commands.ride.mount.success",
                [display(region, target), display(region, vehicle)]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>(),
            ),
            true,
        );
    } else {
        let riding = match target {
            Target::Player(player) => region.players.get(&player).and_then(|p| p.riding.vehicle),
            Target::World(uid) => region
                .entities
                .public_at(uid)
                .and_then(|public| public.vehicle),
        };
        // 官方 `ERROR_NOT_RIDING.create(目标名)`。
        // Official `ERROR_NOT_RIDING.create(target name)`.
        let Some(vehicle) = riding else {
            return Err(fail_with(
                "commands.ride.not_riding",
                display(region, target),
            ));
        };
        if !force_dismount(region, target, vehicle) {
            return Err(CommandFail {
                message: Component::text("Dismount refused"),
                cursor: None,
            });
        }
        let vehicle_name = display(region, Target::World(vehicle));
        feedback::success(
            region,
            id,
            Component::translate(
                "commands.ride.dismount.success",
                [display(region, target), vehicle_name]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>(),
            ),
            true,
        );
    }
    Ok(())
}

/// `Entity.startRiding` 的防环判定：从载具沿 `vehicle` 往上走，遇到目标就拒绝。
pub(crate) fn would_loop(region: &Region, target: Target, vehicle: EntityUid) -> bool {
    let target_uid = match target {
        Target::Player(id) => id.0,
        Target::World(uid) => uid,
    };
    let mut at = Some(vehicle);
    let mut seen = 0;
    while let Some(uid) = at {
        if uid == target_uid {
            return true;
        }
        seen += 1;
        if seen > 64 {
            return true;
        }
        at = region
            .entities
            .public_at(uid)
            .and_then(|public| public.vehicle);
    }
    false
}

/// `RideCommand.mount` 的 `startRiding(vehicle, force=true, sendEventAndTriggers=true)`：跳过
/// `canRide` / `canAddPassenger`，两边关系仍从唯一一份 `passengers` 名单建立；挂上之后照样从
/// 乘客发 `ENTITY_MOUNT`、给载具上的玩家触发 `started_riding`。
///
/// `RideCommand.mount`'s `startRiding(vehicle, force=true, sendEventAndTriggers=true)`: skips
/// `canRide` / `canAddPassenger`, still building both sides from the single `passengers` list;
/// once on, the passenger still posts `ENTITY_MOUNT` and the players on the vehicle trigger
/// `started_riding`.
pub(crate) fn force_mount(region: &mut Region, target: Target, vehicle: EntityUid) -> bool {
    if region
        .entities
        .public_at(vehicle)
        .is_none_or(|v| !mc_bamboo_blocks::entity::riding::accepts_passengers(v.kind.entity_type()))
    {
        return false;
    }
    let rider = match target {
        Target::Player(player) if region.players.contains_key(&player) => player.0,
        Target::World(uid) if region.entities.public_at(uid).is_some() => uid,
        _ => return false,
    };
    if crate::riding::rejects_ride(
        region,
        rider,
        vehicle,
        true,
        mc_bamboo_blocks::entity::hooks::RideReason::Voluntary,
    ) {
        return false;
    }
    match target {
        Target::Player(id) => {
            let Some(player) = region.players.get_mut(&id) else {
                return false;
            };
            if player.riding.is_passenger()
                && !crate::riding::dismount_with_reason(
                    region,
                    id,
                    mc_bamboo_blocks::entity::hooks::RideReason::Voluntary,
                )
            {
                return false;
            }
            if crate::riding::refuses_seat(region, id, vehicle) {
                return false;
            }
            let Some(player) = region.players.get_mut(&id) else {
                return false;
            };
            player.riding.vehicle = Some(vehicle);
            player.riding.last_vehicle = Some(vehicle);
            player.riding.boarding_cooldown = 0;
            if let Some(public) = region.entities.public_at(vehicle) {
                player.riding.first_good = public.position;
                player.riding.last_good = public.position;
            }
            let uid = id.0;
            region.entities.with_mut(vehicle, |entity| {
                mc_bamboo_blocks::entity::riding::add_passenger(&mut entity.passengers, uid, true)
            });
            crate::riding::started_riding(region, uid, vehicle);
            // `ServerPlayer.startRiding` 的覆写不看 `force`：照样发位置同步、效果和乘客名单。
            // The `ServerPlayer.startRiding` override ignores `force`: the position sync, the
            // effects and the passenger list still go out.
            crate::riding::after_start_riding(region, id, vehicle);
        }
        Target::World(uid) => {
            if uid < FIRST_ENTITY_ID {
                return false;
            }
            let already = region
                .entities
                .public_at(uid)
                .and_then(|public| public.vehicle);
            if let Some(old) = already
                && !force_dismount(region, target, old)
            {
                return false;
            }
            // startRiding 只建立关系，首次 rideTick 后才定位。命令拆岛时树已经跟着根走。
            // startRiding only links the tree. It follows the root across the split
            // before the first rideTick positions the passengers.
            let root = crate::riding::root_vehicle(region, vehicle);
            if region.tick_levels.enabled()
                && let Some(mount) = region.entities.public_at(root)
                && region
                    .entities
                    .public_at(uid)
                    .is_some_and(|p| p.chunk_position() != mount.chunk_position())
            {
                for rider in crate::riding::riding_subtree(region, uid) {
                    if let Some(public) = region.entities.public_at(rider) {
                        let chunk = public.chunk_position();
                        let listed = region.tick_levels.entity_listed(chunk);
                        region
                            .tick_levels
                            .rider_origins
                            .insert(rider, (chunk, listed));
                    }
                }
            }
            region.entities.with_mut(uid, |entity| {
                entity.vehicle = Some(vehicle);
                mc_bamboo_blocks::entity::mob::shulker::on_start_riding(entity);
            });
            let view = region.entities.with_mut(vehicle, |entity| {
                mc_bamboo_blocks::entity::riding::add_passenger(&mut entity.passengers, uid, false);
                mc_bamboo_blocks::entity::riding::horse_mount_view(entity)
            });
            // `AbstractHorse.addPassenger`：乘客转成马的视角。
            // `AbstractHorse.addPassenger`: the passenger snaps to the horse's view.
            if let Some(Some((y_rot, x_rot))) = view {
                region.entities.with_mut(uid, |entity| {
                    mc_bamboo_blocks::entity::riding::abs_snap_rotation_to(entity, y_rot, x_rot);
                });
            }
            crate::riding::started_riding(region, uid, vehicle);
        }
    }
    true
}

/// `Entity.stopRiding`：玩家按官方 `Avatar.removeVehicle` 找落点，生物乘客停原地。
pub(crate) fn force_dismount(region: &mut Region, target: Target, vehicle: EntityUid) -> bool {
    match target {
        Target::Player(id) => {
            return crate::riding::dismount_with_reason(
                region,
                id,
                mc_bamboo_blocks::entity::hooks::RideReason::Voluntary,
            );
        }
        Target::World(uid) => {
            if crate::riding::rejects_ride(
                region,
                uid,
                vehicle,
                false,
                mc_bamboo_blocks::entity::hooks::RideReason::Voluntary,
            ) {
                return false;
            }
            crate::riding::entity_stop(region, uid, vehicle);
            region.entities.with_mut(vehicle, |entity| {
                entity.passengers.remove_uid(uid);
            });
        }
    }
    true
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

    fn scene() -> (crate::global::Global, Region, PlayerId, i32, i32) {
        let (global, mut region, id) = world_with("Rider", 4);
        let horse = region.entities.spawn(Entity::by_mob_type(
            MobType::Horse,
            Vec3::new(8.5, -60.0, 8.5),
        ));
        let cow = region
            .entities
            .spawn(Entity::cow(Vec3::new(9.5, -60.0, 8.5)));
        (global, region, id, horse, cow)
    }

    /// `/ride <player> mount <horse>` 和 `/ride <player> dismount` 走同一份名单：
    /// 上车不看冷却和乘客数（force），下车后玩家和载具两边都清干净。
    #[test]
    fn ride_mount_and_dismount_share_the_passenger_list() {
        let (mut global, mut region, id, horse, _) = scene();
        on_command(
            &mut global,
            &mut region,
            id,
            "ride @s mount @e[type=horse,limit=1]",
            None,
        );
        assert_eq!(region.players[&id].riding.vehicle, Some(horse));
        assert_eq!(crate::riding::passengers(&region, horse), vec![id.0]);
        assert!(crate::riding::check_consistency(&region).is_empty());

        on_command(&mut global, &mut region, id, "ride @s dismount", None);
        assert_eq!(region.players[&id].riding.vehicle, None);
        assert!(crate::riding::passengers(&region, horse).is_empty());
        assert!(crate::riding::check_consistency(&region).is_empty());
    }

    /// `/ride` 走的也是 `ServerPlayer.startRiding`（覆写不看 force 参数）：上车后发座位的位置
    /// 同步并等确认；`/ride dismount` 的 `stopRiding` 同样发落点并等确认。
    ///
    /// `/ride` goes through `ServerPlayer.startRiding` too (the override ignores `force`): the
    /// seat is synced and awaited; `/ride dismount`'s `stopRiding` syncs the landing spot the same
    /// way.
    #[test]
    fn ride_mount_and_dismount_await_the_position_sync() {
        let (mut global, mut region, id, horse, _) = scene();
        region
            .players
            .get_mut(&id)
            .expect("rider")
            .teleport
            .awaiting_position = None;
        let before = region.players[&id].teleport.latest_id;
        on_command(
            &mut global,
            &mut region,
            id,
            "ride @s mount @e[type=horse,limit=1]",
            None,
        );
        assert_eq!(region.players[&id].riding.vehicle, Some(horse));
        let rider = &region.players[&id];
        assert_eq!(rider.teleport.latest_id, before + 1);
        assert_eq!(rider.teleport.awaiting_position, Some(rider.position()));

        rider_confirms(&mut region, id);
        on_command(&mut global, &mut region, id, "ride @s dismount", None);
        let rider = &region.players[&id];
        assert_eq!(rider.riding.vehicle, None);
        assert_eq!(rider.teleport.latest_id, before + 2);
        assert_eq!(rider.teleport.awaiting_position, Some(rider.position()));
    }

    /// 官方 `ServerPlayer.setGameMode` 切到旁观时 `stopRiding`：人从载具上下来，落点同样要确认。
    ///
    /// Vanilla `ServerPlayer.setGameMode` calls `stopRiding` when switching to spectator: the
    /// player gets off, and the landing spot awaits a confirmation too.
    #[test]
    fn switching_to_spectator_dismounts() {
        let (mut global, mut region, id, horse, _) = scene();
        on_command(
            &mut global,
            &mut region,
            id,
            "ride @s mount @e[type=horse,limit=1]",
            None,
        );
        rider_confirms(&mut region, id);
        on_command(&mut global, &mut region, id, "gamemode spectator", None);
        let rider = &region.players[&id];
        assert_eq!(rider.riding.vehicle, None);
        assert!(crate::riding::passengers(&region, horse).is_empty());
        assert!(rider.teleport.is_awaiting());
    }

    /// 像客户端那样确认最近一次传送。
    ///
    /// Confirms the latest teleport as a client does.
    fn rider_confirms(region: &mut Region, id: PlayerId) {
        let rider = &region.players[&id];
        let teleport_id = rider.teleport.latest_id;
        let at = rider.teleport.awaiting_position.expect("a teleport awaits");
        let rotation = (rider.yaw, rider.pitch);
        crate::player_move::on_accept_teleportation(region, id, teleport_id, at, rotation);
        assert!(!region.players[&id].teleport.is_awaiting());
    }

    /// 生物乘客的 `/ride dismount` 同样只改这一份名单和自己的 `vehicle`，不挪位置。
    #[test]
    fn ride_dismount_drops_a_mob_passenger_without_moving_it() {
        let (mut global, mut region, id, horse, cow) = scene();
        region.entities.with_mut(horse, |entity| {
            mc_bamboo_blocks::entity::riding::add_passenger(&mut entity.passengers, cow, false)
        });
        region.entities.with_mut(cow, |entity| {
            entity.vehicle = Some(horse);
        });
        let before = region.entities.public_at(cow).unwrap().position;
        on_command(
            &mut global,
            &mut region,
            id,
            "ride @e[type=cow,limit=1] dismount",
            None,
        );
        assert_eq!(region.entities.public_at(cow).unwrap().vehicle, None);
        assert_eq!(region.entities.public_at(cow).unwrap().position, before);
        assert!(crate::riding::passengers(&region, horse).is_empty());
    }

    /// 官方 `RideCommand.mount` 是 `startRiding(vehicle, true, true)`：生物乘客上车也从自己
    /// 发 `ENTITY_MOUNT`（载具的坐标），附近的幽匿感测体能听到。
    ///
    /// Vanilla `RideCommand.mount` is `startRiding(vehicle, true, true)`: a mob passenger
    /// posts `ENTITY_MOUNT` (at the vehicle) too, so a nearby sculk sensor hears it.
    #[test]
    fn ride_mount_posts_entity_mount_from_a_mob_passenger() {
        use mc_bamboo_blocks::{
            BlockState, World, behaviour::misc::sculk_entity::SculkSensorEntity,
            game_event::GameEvent, world::UPDATE_ALL,
        };
        use mc_bamboo_core::BlockPos;

        let (mut global, mut region, id, horse, _) = scene();
        let sensor = BlockPos::new(8, -60, 11);
        let effects = {
            let (mut level, ticks) = region.block_level();
            let mut world = World::new(&mut level, ticks);
            assert!(world.set_block(
                sensor,
                BlockState(mc_bamboo_data::blocks::SCULK_SENSOR),
                UPDATE_ALL
            ));
            world.into_effects()
        };
        crate::interaction::send_effects(&mut region, None, &effects);
        region.touch(sensor);
        let heard = |region: &Region| {
            region
                .block_entities
                .get::<SculkSensorEntity>(sensor)
                .and_then(SculkSensorEntity::candidate)
                .map(|(event, position, _)| (event, position))
        };
        assert_eq!(heard(&region), None);

        on_command(
            &mut global,
            &mut region,
            id,
            "ride @e[type=cow,limit=1] mount @e[type=horse,limit=1]",
            None,
        );
        assert_eq!(
            heard(&region),
            Some((GameEvent::EntityMount, Vec3::new(8.5, -60.0, 8.5))),
            "{:?}",
            region
                .entities
                .public_at(horse)
                .map(|public| public.position)
        );
    }

    /// `startRiding` 的 `sendEventAndTriggers` 给载具的所有间接乘客里的玩家触发
    /// `started_riding`：牛被 `/ride` 上到玩家骑着的马上，玩家再触发一次。
    ///
    /// `startRiding`'s `sendEventAndTriggers` fires `started_riding` for every player among the
    /// vehicle's indirect passengers: when `/ride` puts a cow on the horse the player rides, the
    /// player triggers again.
    #[test]
    fn ride_mount_triggers_started_riding_for_the_players_already_on_board() {
        let (mut global, mut region, id, _, _) = scene();
        let started = |region: &Region| {
            region
                .pending_triggers
                .iter()
                .filter(|event| event.player == id && event.trigger == "minecraft:started_riding")
                .count()
        };
        on_command(
            &mut global,
            &mut region,
            id,
            "ride @s mount @e[type=horse,limit=1]",
            None,
        );
        assert_eq!(started(&region), 1);
        on_command(
            &mut global,
            &mut region,
            id,
            "ride @e[type=cow,limit=1] mount @e[type=horse,limit=1]",
            None,
        );
        assert_eq!(started(&region), 2);
    }

    /// 官方 `RideCommand.mount` 拒绝「已经在骑」和「骑玩家」。
    #[test]
    fn ride_mount_reports_the_official_failures() {
        let (mut global, mut region, id, horse, cow) = scene();
        on_command(
            &mut global,
            &mut region,
            id,
            "ride @s mount @e[type=horse,limit=1]",
            None,
        );
        on_command(
            &mut global,
            &mut region,
            id,
            "ride @s mount @e[type=cow,limit=1]",
            None,
        );
        assert_eq!(region.players[&id].riding.vehicle, Some(horse));
        // 上的还是第一只马，没有偷偷换车；牛的名单也是空的。
        assert_eq!(crate::riding::passengers(&region, horse), vec![id.0]);
        assert!(crate::riding::passengers(&region, cow).is_empty());
    }
}
