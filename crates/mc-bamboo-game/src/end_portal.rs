//! 末地传送门在岛这一侧的部分（多维度设计稿 8.1、8.2）：`EndPortalBlock.entityInside` 和
//! 计时到了以后的 `getPortalDestination` 的目标。
//!
//! - 不在末地：去末地，主控在 `END_SPAWN_POINT` 下面补平台再放人（[`TransitTarget::EndPlatform`]）；
//! - 在末地：回世界出生点所在的维度，玩家落在自己的重生点或世界出生点，别的实体落在世界出生点
//!   那一列的地面上（[`TransitTarget::EndReturn`]）；
//! - 在末地、没看过片尾的玩家碰到门不计时，当场 `showEndCredits`：发 `WIN_GAME`、记下看过片尾，
//!   主控在刻尾把他从岛上取进片尾表（[`TransitTarget::Credits`]）。
//!
//! 门的等待是接口缺省的 0：碰到门的下一次 `handlePortal` 就走。
//!
//! The island side of end portals (dimension design 8.1, 8.2):
//! `EndPortalBlock.entityInside` and the target of `getPortalDestination`
//! once the timer fires. Outside the end the trip goes to the platform the
//! master rebuilds below `END_SPAWN_POINT`; in the end it goes back to the
//! world spawn's dimension (a player to their respawn point or the world
//! spawn, another entity onto the ground of the world spawn column). A player
//! in the end who has not seen the credits does not start the timer but gets
//! `showEndCredits` at once: `WIN_GAME`, the credits are recorded as seen and
//! the master takes them off the island into the credits table at the tick
//! tail. The portal's wait is the interface default of 0.

use mc_bamboo_blocks::{
    entity::{EntityUid, FIRST_ENTITY_ID},
    portal_travel::{DelayKind, PortalKind},
};
use mc_bamboo_core::{BlockPos, DimId};
use mc_bamboo_protocol::packet::play::GameEvent;

use crate::{
    dimension_change::{self, TransitTarget},
    inbound::PlayerId,
    region::Region,
};

/// `EndPortalBlock.getPortalDestination` 的目标维度和在途目标：在末地时回世界出生点所在的维度，
/// 否则去末地。
///
/// The target dimension and transit target of
/// `EndPortalBlock.getPortalDestination`: from the end back to the world
/// spawn's dimension, otherwise to the end.
pub(crate) fn destination(region: &Region) -> (DimId, TransitTarget) {
    if region.dim == DimId::End {
        (region.global.spawn.dim, TransitTarget::EndReturn)
    } else {
        (DimId::End, TransitTarget::EndPlatform)
    }
}

/// 玩家的 `EndPortalBlock.entityInside`（调用方已经排除了旁观者和死人）：骑着东西时
/// （`canUsePortal(false)` 为假）什么都不做；在末地没看过片尾就放片尾，否则开始计时。
///
/// A player's `EndPortalBlock.entityInside` (the caller already ruled out
/// spectators and the dead): nothing while riding (`canUsePortal(false)` is
/// false); in the end without the credits seen, the credits; otherwise the
/// timer.
pub(crate) fn player_inside(region: &mut Region, id: PlayerId, pos: BlockPos) {
    let in_end = region.dim == DimId::End;
    let Some(player) = region.players.get_mut(&id) else {
        return;
    };
    if player.won_game || player.riding.vehicle.is_some() {
        return;
    }
    #[cfg(test)]
    let credits = !dimension_change::broken(dimension_change::TransitBreak::EndNoCredits);
    #[cfg(not(test))]
    let credits = true;
    if in_end && credits && !player.carried_save.seen_credits() {
        show_end_credits(region, id);
        return;
    }
    player
        .portal
        .set_inside_portal(PortalKind::End, pos, DelayKind::Player);
}

/// `ServerPlayer.showEndCredits`：`wonGame`、`WIN_GAME`（参数 0）、`seenCredits`。下车、离开这个
/// 维度、进片尾表由主控在刻尾做（[`TransitTarget::Credits`]）；在那之前这名玩家不再碰传送门。
///
/// `ServerPlayer.showEndCredits`: `wonGame`, `WIN_GAME` (parameter 0) and
/// `seenCredits`. Getting off, leaving the dimension and entering the credits
/// table are the master's at the tick tail ([`TransitTarget::Credits`]); the
/// player touches no portal until then.
pub(crate) fn show_end_credits(region: &mut Region, id: PlayerId) {
    let Some(player) = region.players.get_mut(&id) else {
        return;
    };
    if player.won_game {
        return;
    }
    player.won_game = true;
    player.carried_save.set_seen_credits(true);
    region.links.send(
        id,
        &GameEvent {
            event: GameEvent::WIN_GAME,
            param: 0.0,
        },
    );
    dimension_change::request(region, id, DimId::Overworld, TransitTarget::Credits);
}

/// 玩家在末地传送门里的计时到了：登记换维度，人留在源岛上，刻尾由主控搬。
///
/// A player's end portal timer fired: record the dimension change; the
/// player stays on the source island until the master moves them.
pub(crate) fn send_player_through(region: &mut Region, id: PlayerId) {
    let (to, target) = destination(region);
    dimension_change::request(region, id, to, target);
}

/// 非玩家实体在末地传送门里的计时到了（`Entity.handlePortal`）：照 `teleportToPortalDestination`
/// 先看 `canTeleport`——从末地回主世界时，直接骑在它上面的玩家有没看过片尾的就不走——再连同乘客
/// 整棵树送走。
///
/// A non-player entity's end portal timer fired (`Entity.handlePortal`): as
/// `teleportToPortalDestination`, `canTeleport` first (from the end to the
/// overworld a direct passenger who has not seen the credits keeps it
/// here), then the whole riding tree leaves.
pub(crate) fn send_entity_through(region: &mut Region, uid: EntityUid) {
    let Some(public) = region.entities.public_at(uid) else {
        return;
    };
    if public.removed {
        return;
    }
    let (to, target) = destination(region);
    #[cfg(test)]
    let checked = !dimension_change::broken(dimension_change::TransitBreak::EndIgnoresCanTeleport);
    #[cfg(not(test))]
    let checked = true;
    if checked
        && region.dim == DimId::End
        && to == DimId::Overworld
        && carries_player_without_credits(region, uid)
    {
        return;
    }
    dimension_change::send_entity(region, uid, to, target);
}

/// `Entity.canTeleport` 的条件：直接骑在 `uid` 上的玩家里有没看过片尾的。
///
/// The `Entity.canTeleport` condition: a direct passenger of `uid` is a
/// player who has not seen the credits.
fn carries_player_without_credits(region: &Region, uid: EntityUid) -> bool {
    crate::riding::passengers(region, uid)
        .into_iter()
        .filter(|&passenger| passenger < FIRST_ENTITY_ID)
        .any(|passenger| {
            region
                .players
                .get(&PlayerId(passenger))
                .is_some_and(|player| !player.carried_save.seen_credits())
        })
}
