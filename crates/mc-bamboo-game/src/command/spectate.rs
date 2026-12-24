//! `/spectate`：官方 `SpectateCommand`。
//!
//! `spectate` 让来源玩家回到自己身上，`spectate <target> [player]` 让旁观的玩家附身到目标上
//! （`ServerPlayer.setCamera`，见 [`crate::camera`]）。附身自己报 `commands.spectate.self`，
//! 玩家不在旁观模式报 `not_spectator`，客户端不跟踪的实体（`clientTrackingRange == 0`）报
//! `cannot_spectate`。成功不广播，返回 1。
//!
//! `/spectate`: official `SpectateCommand`. `spectate` returns the source player's camera
//! to itself, `spectate <target> [player]` lets a spectating player possess the target
//! (`ServerPlayer.setCamera`, see [`crate::camera`]). Possessing oneself fails with
//! `commands.spectate.self`, a player outside spectator mode with `not_spectator`, and an
//! entity the client never tracks (`clientTrackingRange == 0`) with `cannot_spectate`.
//! Success is not broadcast and returns 1.

use mc_bamboo_command::{ParsedCommand, Value};
use mc_bamboo_protocol::{packet::play::GameMode, text::Component};

use crate::command::{CommandWorld, command_world::Dims};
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

/// 官方 `CommandSourceStack.getPlayerOrException`。
///
/// Official `CommandSourceStack.getPlayerOrException`.
fn source_player(region: &Region, id: PlayerId) -> Result<PlayerId, CommandFail> {
    match source::of(region, id).entity {
        Some(Target::Player(player)) => Ok(player),
        _ => Err(fail("permissions.requires.player")),
    }
}

fn entity_id(target: Target) -> i32 {
    match target {
        Target::Player(id) => id.0,
        Target::World(uid) => uid,
    }
}

/// 官方 `EntityType.clientTrackingRange()`。
///
/// Official `EntityType.clientTrackingRange()`.
fn tracking_range(region: &Region, target: Target) -> i32 {
    let kind = match target {
        Target::Player(_) => mc_bamboo_data::registries::entity_type::PLAYER,
        Target::World(uid) => match region.entities.public_at(uid) {
            Some(public) => public.kind.entity_type(),
            None => return 0,
        },
    };
    usize::try_from(kind)
        .ok()
        .and_then(|index| mc_bamboo_data::entity_types::FACTS.get(index))
        .map_or(0, |facts| facts.client_tracking_range)
}

/// `/spectate`、`/spectate <target>`、`/spectate <target> <player>`。
pub(crate) fn spectate(
    _port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let level = source::level(region, id);
    let target = match parsed.get("target").and_then(Value::as_entity) {
        Some(selector) => Some(select::one_target(region, id, level, selector)?),
        None => None,
    };
    let player = match parsed.get("player").and_then(Value::as_entity) {
        Some(selector) => match select::one_target(region, id, level, selector)? {
            Target::Player(player) => player,
            Target::World(_) => return Err(fail("argument.entity.notfound.player")),
        },
        None => source_player(region, id)?,
    };
    if target == Some(Target::Player(player)) {
        return Err(fail("commands.spectate.self"));
    }
    if region
        .holder(Target::Player(player))
        .players
        .get(&player)
        .is_none_or(|data| data.game_mode != GameMode::Spectator)
    {
        let name = source::display_name(region, Target::Player(player))
            .unwrap_or_else(|| Component::text(""));
        return Err(fail_with("commands.spectate.not_spectator", [name.into()]));
    }
    if let Some(target) = target
        && tracking_range(region.holder(target), target) == 0
    {
        let name = source::display_name(region, target).unwrap_or_else(|| Component::text(""));
        return Err(fail_with(
            "commands.spectate.cannot_spectate",
            [name.into()],
        ));
    }
    // 官方 `ServerPlayer.setCamera` 把旁观者传到镜头实体所在的维度；跨维度时这里只登记换维度，
    // 到了以后不锁镜头（玩家看得到的差别：要自己再 `/spectate` 一次）。
    // Official `ServerPlayer.setCamera` teleports the spectator into the camera
    // entity's dimension; across dimensions this only requests the dimension change and
    // does not lock the camera on arrival (the visible difference: `/spectate` again).
    let to = target.and_then(|target| region.dim_of(target));
    let at = target.and_then(|target| {
        let holder = region.holder(target);
        match target {
            Target::Player(other) => holder.players.get(&other).map(|p| p.position()),
            Target::World(uid) => holder.entities.public_at(uid).map(|e| e.position),
        }
    });
    let from = region.dim_of(Target::Player(player));
    let here = region.region_of(Target::Player(player));
    match (to, at) {
        (Some(to), Some(pos)) if Some(to) != from => {
            let (yaw, pitch) = here
                .players
                .get(&player)
                .map_or((0.0, 0.0), |data| (data.yaw, data.pitch));
            crate::camera::set_camera(here, player, None);
            crate::dimension_change::request(
                here,
                player,
                to,
                crate::dimension_change::TransitTarget::Exact(
                    crate::dimension_change::DimensionTransition::absolute(pos, yaw, pitch)
                        .caused_by(mc_bamboo_plugin::abi::TELEPORT_BY_COMMAND),
                ),
            );
        }
        _ => crate::camera::set_camera(here, player, target.map(entity_id)),
    }
    let message = match target {
        Some(target) => Component::translate(
            "commands.spectate.success.started",
            [source::display_name(region, target)
                .unwrap_or_else(|| Component::text(""))
                .into()],
        ),
        None => Component::translate("commands.spectate.success.stopped", []),
    };
    feedback::success(region, id, message, false);
    feedback::set_result(1);
    Ok(())
}

#[cfg(test)]
mod tests;
