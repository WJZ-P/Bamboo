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
pub(crate) fn send_entity_through(region: &mut Region, uid: EntityUid, entry: BlockPos) {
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
    dimension_change::send_entity(region, uid, to, target);
}

/// 每名玩家的 `handlePortal`（实体阶段之后、骑乘之后）：冷却减一、计时，到了就登记换维度。
///
/// Every player's `handlePortal` (after the entity phase and riding): count
/// the cooldown down, advance the timer and request the dimension change when
/// it fires.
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
        if let Some(entry) =
            player
                .portal
                .tick(can_use, transition, portal_travel::DelayKind::Player)
        {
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
            _ => send_player_through(region, id, entry),
        }
    }
}

/// 玩家的计时到了：登记换维度请求，人留在源岛上，刻尾由主控搬。
///
/// A player's timer fired: record a dimension-change request; the player
/// stays on the source island until the master moves them at the tick tail.
fn send_player_through(region: &mut Region, id: PlayerId, entry: BlockPos) {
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
    dimension_change::request(region, id, to, target);
}
