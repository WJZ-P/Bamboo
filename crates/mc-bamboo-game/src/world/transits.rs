//! 跨维度在途表的骨架（多维度设计稿 3.4）。
//!
//! 跨维度的东西全部经主控排队：非玩家实体过门（源岛的实体阶段离开，进离境清单，目标维度
//! 下一次开跑之前到达）、玩家换维度（「先订后搬」：登记一条在途，人留在源岛上，刻尾源岛和
//! 目标岛都停放、目的地就绪时原子地搬）。这里只有表、登记入口和刻尾的钩子；解析目的地、
//! 搬人、搬实体由换维度（D5）、下界传送门（D7）、末地（D8）的任务填进来。
//!
//! 刻尾的处理放在全部岛交回、拆合之前（[`World::process_transits`]）；片尾中的玩家不在任何
//! 岛上，他们的包由主控替他们收（[`World::credits_request`]）。
//!
//! The skeleton of the cross-dimension transit table (dimension design 3.4).
//! Everything crossing dimensions is queued through the master: non-player
//! entities going through a portal (they leave in the source island's entity
//! phase, enter the departure list and arrive before the target dimension's
//! next run) and players changing dimension ("book first, move later": a
//! transit is registered, the player stays on the source island, and at the
//! tick tail, with both islands parked and the destination ready, the move is
//! atomic). Only the table, the entry points and the tick-tail hooks are here;
//! resolving destinations and moving players and entities are filled in by the
//! dimension-change (D5), nether portal (D7) and end (D8) tasks. The tick-tail
//! step runs after every island has handed back and before structural changes
//! ([`World::process_transits`]); players in the end credits are on no island
//! and the master takes their packets ([`World::credits_request`]).

use mc_bamboo_blocks::entity::store::EntityUid;
use mc_bamboo_core::{BlockPos, DimId, Vec3};
use mc_bamboo_protocol::packet::play::PlayRequest;
use mc_bamboo_world::director::RegionId;

use super::World;
use crate::inbound::PlayerId;

/// 在途的人或物要去哪（设计稿 3.4 的 `target`）。
///
/// Where a traveller is going (design 3.4's `target`).
#[derive(Debug, Clone, PartialEq)]
// 留给换维度（D5）、传送门（D7）、末地（D8）的接口，现在只有测试构造。
// An interface for the dimension-change, portal and end tasks; only tests build it yet.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) enum TransitTarget {
    /// 精确的位置和朝向：`/tp`、`/execute in … tp`、珍珠、重生。
    ///
    /// An exact position and facing: `/tp`, `/execute in … tp`, pearls, respawn.
    Exact { pos: Vec3, yaw: f32, pitch: f32 },
    /// 下界传送门：缩放并夹进目标边界的点，找门 / 建门由传送门任务解析。
    ///
    /// A nether portal: the scaled and clamped target point; the portal task
    /// resolves finding or building the portal.
    NetherPortal { pos: BlockPos },
    /// 进末地：`END_SPAWN_POINT` 处建平台。
    ///
    /// Entering the end: build the platform at `END_SPAWN_POINT`.
    EndPlatform,
    /// 出末地：玩家的重生点 / 世界出生点。
    ///
    /// Leaving the end: the player's respawn point / the world spawn.
    EndReturn,
}

/// 一个离开了源维度的非玩家实体（连同骑在它上面的整棵树），等目标维度落地。
/// 实体行本身怎么带走由传送门任务定，这里先记根实体和去向。
///
/// A non-player entity (with its whole riding tree) that left its source
/// dimension and waits to land in the target. How the rows travel is the
/// portal task's choice; the root and the destination are recorded here.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Departure {
    /// 离开的岛。
    pub(crate) from: RegionId,
    /// 根实体在源岛上的编号。
    pub(crate) root: EntityUid,
    pub(crate) to: DimId,
    pub(crate) target: TransitTarget,
    /// 登记时的主控刻数（`director_tick`），超过 200 刻还没落地的退回源维度。
    pub(crate) since: u64,
}

/// 一名等着换维度的玩家：人还在源岛上，照常收发包。
///
/// A player waiting to change dimension: still on the source island,
/// sending and receiving as usual.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PlayerTransit {
    pub(crate) player: PlayerId,
    pub(crate) to: DimId,
    pub(crate) target: TransitTarget,
    pub(crate) since: u64,
}

/// 主控独占的在途表。
///
/// The master's transit table.
#[derive(Debug, Default)]
pub(crate) struct Transits {
    /// 这一刻各岛交回的离境实体，主控收下后登记在途。
    ///
    /// Entities the islands handed back as departed this tick.
    pub(crate) departures: Vec<Departure>,
    /// 等着换维度的玩家，按登记顺序。
    ///
    /// Players waiting to change dimension, in registration order.
    pub(crate) players: Vec<PlayerTransit>,
}

impl Transits {
    /// 在途表是空的（平时一直是空的，刻尾的钩子据此什么都不做）。
    ///
    /// Whether nothing is in transit (the usual case; the tick-tail hook then
    /// does nothing).
    pub(crate) fn is_empty(&self) -> bool {
        self.departures.is_empty() && self.players.is_empty()
    }
}

impl crate::world::Master {
    /// 玩家换维度的统一入口（设计稿第 6 节）：登记一条在途，玩家留在源岛上；同一名玩家已经
    /// 在途时以新的为准。落地在刻尾（[`World::process_transits`]），现在还没有落地的实现，
    /// 登记的在途原样留着。
    ///
    /// The single entry for a player changing dimension (design section 6):
    /// register a transit and keep the player on the source island; a newer
    /// request for the same player replaces the older. Landing happens at the
    /// tick tail ([`World::process_transits`]), which has no implementation
    /// yet, so registered transits simply stay.
    // 留给换维度（D5）、传送门（D7）、末地（D8）的接口，现在只有测试调用。
    // An interface for the dimension-change, portal and end tasks; only tests call it yet.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn request_player_transit(
        &mut self,
        player: PlayerId,
        to: DimId,
        target: TransitTarget,
    ) {
        let since = self.director_tick;
        let transits = &mut self.dim_transits.players;
        transits.retain(|transit| transit.player != player);
        transits.push(PlayerTransit {
            player,
            to,
            target,
            since,
        });
    }

    /// 收下一个岛这一刻的离境实体（岛交回时调）。
    ///
    /// Take an island's departed entities for this tick (called at hand-back).
    // 留给换维度（D5）、传送门（D7）、末地（D8）的接口，现在只有测试调用。
    // An interface for the dimension-change, portal and end tasks; only tests call it yet.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn accept_departures(&mut self, departures: impl IntoIterator<Item = Departure>) {
        self.dim_transits.departures.extend(departures);
    }

    /// 一名玩家下线或者死了：他的在途作废。
    ///
    /// A player left or died: their transit is void.
    pub(crate) fn cancel_player_transit(&mut self, player: PlayerId) {
        self.dim_transits
            .players
            .retain(|transit| transit.player != player);
    }
}

impl World {
    /// 刻尾处理在途表（设计稿 3.4）：全部岛交回、停放之后，拆合之前。目的地就绪的实体放进
    /// 目标岛、玩家原子地搬过去；现在没有实现，表平时是空的，这里只判一次。
    ///
    /// The tick-tail step for the transit table (design 3.4): after every
    /// island has handed back and parked, before structural changes. Ready
    /// entities go into their target island and ready players move
    /// atomically; nothing is implemented yet, the table is normally empty
    /// and this is a single check.
    pub(super) fn process_transits(&mut self) {
        if self.master.dim_transits.is_empty() {
            return;
        }
        // 换维度和传送门的任务在这里落地；在那之前在途的东西原样留着。
        // The dimension-change and portal tasks land things here; until then
        // whatever is in transit stays.
        tracing::trace!(
            players = self.master.dim_transits.players.len(),
            departures = self.master.dim_transits.departures.len(),
            "cross-dimension transits are waiting; landing them is not implemented yet"
        );
    }

    /// 主控替不在任何岛上的玩家（片尾中）收一个包。返回 `None` 表示主控处理掉了；
    /// 返回 `Some` 表示这名玩家不归主控管，请求原样交回去按平常的路走。现在没有片尾，
    /// 一律交回。
    ///
    /// The master takes a packet for a player who is on no island (in the end
    /// credits). `None` means the master handled it; `Some` hands the request
    /// back to take the usual path because the master does not own this
    /// player. There are no credits yet, so it always hands back.
    pub(super) fn credits_request(
        &mut self,
        _player: PlayerId,
        request: PlayRequest,
    ) -> Option<PlayRequest> {
        Some(request)
    }
}
