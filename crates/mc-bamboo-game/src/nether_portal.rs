//! 下界传送门的游戏层（多维度设计稿第 7 节）：计时到了以后在源岛上算好入口信息，交给在途表。
//!
//! The game-layer side of nether portals (dimension design section 7): once
//! the timer fires, the entry details are computed on the source island and
//! handed to the transit table.

use mc_bamboo_blocks::{
    entity::EntityUid,
    portal_travel,
    state::{BlockState, HORIZONTAL_AXIS},
};
use mc_bamboo_core::{Axis, BlockPos, DimId, Vec3};
use mc_bamboo_data::{blocks, dimension::DimensionFacts};

use crate::{
    dimension_change::{self, TransitTarget},
    inbound::PlayerId,
    region::Region,
};

/// 门的另一边：在下界就去主世界，否则去下界（`NetherPortalBlock.getPortalDestination`）。
///
/// The other side: the overworld from the nether, otherwise the nether.
pub(crate) fn other_side(from: DimId) -> DimId {
    if from == DimId::Nether {
        DimId::Overworld
    } else {
        DimId::Nether
    }
}

/// 这一格的方块状态，没加载时是虚空空气。
fn state_at(region: &Region, pos: BlockPos) -> BlockState {
    BlockState(region.chunks.block(pos).unwrap_or(blocks::VOID_AIR))
}

/// 在源岛上算出过门的目标：`getPortalDestination` 的缩放和夹取，加上
/// `getDimensionTransitionFromExit` 里只读源维度的那部分（入口的轴、矩形和相对位置）。
///
/// The portal target computed on the source island: the scaling and clamping
/// of `getPortalDestination`, plus the source-only part of
/// `getDimensionTransitionFromExit` (entry axis, rectangle and relative
/// position).
pub(crate) fn departure_target(
    region: &Region,
    position: Vec3,
    entry: BlockPos,
    (width, height): (f32, f32),
    reset_forward: bool,
) -> (DimId, TransitTarget) {
    let to = other_side(region.dim);
    let scale =
        DimensionFacts::of(region.dim).coordinate_scale / DimensionFacts::of(to).coordinate_scale;
    // Bamboo 的世界边界全服一份。 / Bamboo keeps one world border for the server.
    let pos = portal_travel::scaled_target(position, scale, &region.global.world_border);
    let entry_state = state_at(region, entry);
    let (axis, relative) = if entry_state.has(HORIZONTAL_AXIS) {
        let axis = entry_state.get(HORIZONTAL_AXIS);
        let rect = portal_travel::largest_rectangle_around(entry, axis, 21, Axis::Y, 21, |at| {
            state_at(region, at) == entry_state
        });
        let mut rel = portal_travel::relative_position(rect, axis, position, width, height);
        // `LivingEntity` / `AbstractBoat` / `AbstractMinecart` 覆盖 `getRelativePortalPosition`，
        // 调 `LivingEntity.resetForwardDirectionOfRelativePortalPosition` 把横穿轴偏移归零。
        // `LivingEntity`, `AbstractBoat`, and `AbstractMinecart` override
        // `getRelativePortalPosition` to zero the across-portal component.
        if reset_forward {
            rel.z = 0.0;
        }
        (axis, rel)
    } else {
        (Axis::X, Vec3::new(0.5, 0.0, 0.0))
    };
    (
        to,
        TransitTarget::NetherPortal {
            pos,
            axis,
            relative,
        },
    )
}

/// 非生物实体或生物的计时到了：送去另一个维度（连同乘客整棵树）。
///
/// A non-player entity's timer fired: send it (with its riding tree) to the
/// other dimension.
/// `ServerLevel.isAllowedToEnterPortal(newLevel)`：只有去下界要看
/// `allow_entering_nether_using_portals`。官方在 `teleportToPortalDestination` 里判，那时冷却已经
/// 设上、目标（含下界那边可能新建的门）已经算过；Bamboo 的目标在目的岛上才找，规则关着时不送过去，
/// 下界那边也就不会预先建门（玩家看不到那一侧）。
///
/// `ServerLevel.isAllowedToEnterPortal(newLevel)`: only entering the nether checks
/// `allow_entering_nether_using_portals`. Vanilla checks it in `teleportToPortalDestination`,
/// after the cooldown is set and the destination (with any portal it builds in the nether) is
/// resolved; Bamboo resolves the destination on the destination island, so with the rule off
/// nothing is sent and no portal is built ahead on the nether side (players cannot see it).
pub(crate) fn allowed_to_enter(region: &Region, to: DimId) -> bool {
    allows_target(&region.global, to)
}

/// 源岛在交接前检查目标维度。 / Check destination access before handing off the row.
pub(crate) fn allows_target(global: &crate::global::GlobalView, to: DimId) -> bool {
    to != DimId::Nether
        || global
            .rules
            .bool(mc_bamboo_data::gamerules::ALLOW_ENTERING_NETHER_USING_PORTALS)
}

pub(crate) fn send_entity_through(region: &mut Region, uid: EntityUid, entry: BlockPos) {
    if !allowed_to_enter(region, other_side(region.dim)) {
        return;
    }
    let Some(public) = region.entities.public_at(uid) else {
        return;
    };
    if public.removed {
        return;
    }
    let reset_forward = matches!(
        public.kind,
        mc_bamboo_blocks::entity::KindPublic::Mob(_)
            | mc_bamboo_blocks::entity::KindPublic::Boat(_)
            | mc_bamboo_blocks::entity::KindPublic::Minecart(_)
    );
    let (to, target) = departure_target(
        region,
        public.position,
        entry,
        public.kind.dimensions(),
        reset_forward,
    );
    if dimension_change::vetoes_portal(region, uid, to, mc_bamboo_plugin::abi::PORTAL_NETHER) {
        return;
    }
    dimension_change::send_entity(region, uid, to, target);
}

/// 每名玩家的 `handlePortal`（玩家段开头，方块实体之后）：冷却减一、计时，到了就登记换维度。
///
/// Every player's `handlePortal` (at the start of the player segment, after the
/// block entities): count the cooldown down, advance the timer and request the
/// dimension change when it fires.
pub(crate) fn tick_players(region: &mut Region) {
    let rules = &region.global.rules;
    let default_delay = rules.int(mc_bamboo_data::gamerules::PLAYERS_NETHER_PORTAL_DEFAULT_DELAY);
    let creative_delay = rules.int(mc_bamboo_data::gamerules::PLAYERS_NETHER_PORTAL_CREATIVE_DELAY);
    let mut fired = Vec::new();
    for (&id, player) in &mut region.players {
        // 在去看片尾的路上（`wonGame`）：官方这时已经不在世界里了。
        // On the way to the credits (`wonGame`): vanilla has already removed them.
        if player.won_game
            || portal_travel::PortalState::idle(player.portal.cooldown, player.portal.process)
        {
            continue;
        }
        let can_use = player.riding.vehicle.is_none()
            && player.sleep.is_none()
            && !player.dead
            && player.health.health > 0.0;
        // `Abilities.invulnerable`：创造和旁观。 / Creative and spectator.
        let invulnerable = matches!(
            player.game_mode,
            mc_bamboo_protocol::packet::play::GameMode::Creative
                | mc_bamboo_protocol::packet::play::GameMode::Spectator
        );
        // 末地传送门和折跃门用接口缺省的 0。
        // The end portal and gateway use the interface default of zero.
        let kind = player.portal.kind();
        let transition = if kind == Some(portal_travel::PortalKind::Nether) {
            portal_travel::transition_time(Some(invulnerable), default_delay, creative_delay)
        } else {
            0
        };
        // `ServerPlayer.processPortalCooldown`：换维度途中（新维度的传送还没确认）冷却不走。
        // `ServerPlayer.processPortalCooldown`: the cooldown stands still while changing
        // dimension (the teleport in the new dimension is unconfirmed).
        let delay = portal_travel::DelayKind::Player;
        let entry = if player.teleport.changing_dimension {
            player.portal.tick_process(can_use, transition, delay)
        } else {
            player.portal.tick(can_use, transition, delay)
        };
        if let Some(entry) = entry {
            fired.push((id, entry, kind));
        }
    }
    for (id, entry, kind) in fired {
        match kind {
            Some(portal_travel::PortalKind::End) => {
                crate::end_portal::send_player_through(region, id)
            }
            Some(portal_travel::PortalKind::EndGateway) => {
                crate::end_gateway::send_player_through(region, id, entry);
            }
            _ => send_player_through(region, id, entry, false),
        }
    }
}

/// 玩家的计时到了：登记换维度请求，人留在源岛上，刻尾由主控搬。
///
/// A player's timer fired: record a dimension-change request; the player
/// stays on the source island until the master moves them at the tick tail.
pub(crate) fn send_player_through(
    region: &mut Region,
    id: PlayerId,
    entry: BlockPos,
    spectator_use: bool,
) {
    if !spectator_use && !allowed_to_enter(region, other_side(region.dim)) {
        return;
    }
    let Some(player) = region.players.get(&id) else {
        return;
    };
    let position = player.position();
    // 姿势的尺寸（站、蹲、鞘翅）从碰撞盒反推。
    // The pose dimensions (standing, crouching, gliding) from the box.
    let bounds = player.bounding_box();
    let dimensions = (
        (bounds.max_x - bounds.min_x) as f32,
        (bounds.max_y - bounds.min_y) as f32,
    );
    let (to, target) = departure_target(region, position, entry, dimensions, true);
    dimension_change::request_portal(region, id, to, target, spectator_use);
}

#[cfg(test)]
mod tests {
    use mc_bamboo_data::gamerules;
    use mc_bamboo_protocol::packet::play::{ClientInformation, GameMode};

    use super::*;
    use crate::player::Player;

    fn region_with_player(dim: DimId) -> (Region, PlayerId) {
        let mut region = Region::new(2, 20, false);
        region.dim = dim;
        let id = PlayerId(1);
        region.insert_player(Player::new(
            id,
            uuid::Uuid::nil(),
            "Test".to_owned(),
            GameMode::Survival,
            ClientInformation::default(),
            Vec3::new(0.5, 64.0, 0.5),
        ));
        (region, id)
    }

    /// `ServerLevel.isAllowedToEnterPortal`：`allow_entering_nether_using_portals` 关掉时，从主世界
    /// 过门的玩家不再登记换维度；从下界回主世界不受它管；开着时照常登记。
    /// `ServerLevel.isAllowedToEnterPortal`: with `allow_entering_nether_using_portals` off a
    /// player stepping through from the overworld no longer requests a dimension change;
    /// leaving the nether is not gated; with it on the request is made as usual.
    #[test]
    fn the_nether_rule_blocks_only_entering_the_nether() {
        let entry = BlockPos::new(0, 64, 0);
        let (mut region, id) = region_with_player(DimId::Overworld);
        send_player_through(&mut region, id, entry, false);
        assert_eq!(region.dimension_requests.len(), 1);
        assert_eq!(region.dimension_requests[0].to, DimId::Nether);

        let (mut region, id) = region_with_player(DimId::Overworld);
        let _ = std::sync::Arc::make_mut(&mut region.global.rules)
            .assign(gamerules::ALLOW_ENTERING_NETHER_USING_PORTALS, "false");
        send_player_through(&mut region, id, entry, false);
        assert!(region.dimension_requests.is_empty());

        let (mut region, id) = region_with_player(DimId::Nether);
        let _ = std::sync::Arc::make_mut(&mut region.global.rules)
            .assign(gamerules::ALLOW_ENTERING_NETHER_USING_PORTALS, "false");
        send_player_through(&mut region, id, entry, false);
        assert_eq!(region.dimension_requests.len(), 1);
        assert_eq!(region.dimension_requests[0].to, DimId::Overworld);
    }
}
