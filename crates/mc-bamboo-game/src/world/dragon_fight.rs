//! 主控这一侧的龙战（多维度设计稿 8.3）：开服读回或新建、每刻对账（龙战交给拥有末地 (0, 0)
//! 区块的岛，没有这样的岛时主控替它存着）、`DRAGON` 票、存盘。
//!
//! 龙战只在持有它的岛上 tick（`ServerLevel.tick` 的位置）。原点没加载时主控存着它不 tick；这时
//! 192 格内有活玩家（官方会在下一次 `updatePlayers` 把他们加进血条、挂 `DRAGON` 票），主控替它把票
//! 挂上，竞技场加载好以后龙战落到岛上接着跑。
//!
//! The master's side of the dragon fight: load or create at start-up,
//! reconcile each tick (the fight goes to the island owning the end's chunk
//! (0, 0); the master keeps it when no island does), the `DRAGON` ticket and
//! saving. While the master holds it the fight does not tick; a living
//! player within 192 blocks makes the master place the ticket so the arena
//! loads and the fight lands on its island.

use mc_bamboo_core::{ChunkPos, DimId, Vec3};
use mc_bamboo_world::{
    director::{RegionId, TicketOp},
    ticket::TicketType,
};

use super::World;
use crate::{
    dragon_fight::{ARENA_TICKET_LEVEL, DRAGON_SPAWN_Y, DragonFight, PLAYER_RANGE},
    island::dim_of,
    save_session::SaveSession,
};

#[cfg(test)]
thread_local! {
    /// 测试专用：主控不对账（龙战一直留在主控手上），改坏确认用。
    ///
    /// Test only: the master never reconciles (the fight stays with it), for
    /// the break check.
    pub(crate) static NO_RECONCILE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// `Mth.createInsecureUUID(level.getRandom())` 的替身：官方用末地 `ServerLevel` 的随机源，Bamboo 从
/// 世界种子派生一个（血条 UUID 不存档，客户端只拿它当键）。
///
/// Stand-in for the end level's `Mth.createInsecureUUID`: derived from the
/// world seed (the bar's UUID is never saved; clients only use it as a key).
fn boss_uuid(seed: i64) -> [u8; 16] {
    let mut random = mc_bamboo_blocks::entity::JavaRandom::new(seed ^ 0x6472_6167_6f6e);
    mc_bamboo_blocks::entity::mob::insecure_uuid(&mut random)
}

/// 开服时的龙战：`ender_dragon_fight.dat` 读得出来就用它，否则照官方 `computeIfAbsent` 新建；
/// 都跟着 `init`（种子洗折跃门）。
///
/// The fight at start-up: the saved one when it decodes, else a fresh one.
pub(crate) fn startup_fight(save: Option<&SaveSession>, seed: i64) -> Box<DragonFight> {
    let uuid = boss_uuid(seed);
    Box::new(
        save.and_then(SaveSession::dragon_fight_tag)
            .and_then(|tag| DragonFight::from_tag(tag, seed, uuid))
            .unwrap_or_else(|| DragonFight::create(seed, uuid)),
    )
}

impl World {
    /// 末地里停放着的、手上有龙战的岛。
    fn dragon_fight_holder(&self) -> Option<RegionId> {
        self.islands
            .parked()
            .find(|island| dim_of(island.id) == DimId::End && island.region.dragon_fight.is_some())
            .map(|island| island.id)
    }

    /// 每刻（收包阶段挂完玩家票之后）对账：龙战落到拥有末地 (0, 0) 区块的停放着的岛上，没有就收回
    /// 主控；再按龙战要不要 `DRAGON` 票挂票撤票。持有它的岛不在主控手里（混合驱动）时这一刻不动。
    ///
    /// Each tick: move the fight to the parked island owning the end's chunk
    /// (0, 0), or back to the master, then follow its `DRAGON` ticket wish.
    pub(super) fn sync_dragon_fight(&mut self) {
        if !self.master.host.contains(DimId::End) {
            return;
        }
        #[cfg(test)]
        if NO_RECONCILE.with(std::cell::Cell::get) {
            return;
        }
        let origin = ChunkPos::new(0, 0);
        let Some(owner) = self.reconcile_dragon_fight() else {
            return;
        };
        let wanted = match owner {
            Some(id) => self
                .islands
                .parked()
                .find(|island| island.id == id)
                .and_then(|island| island.region.dragon_fight.as_ref())
                .is_some_and(|fight| fight.ticket),
            None => self.dragon_fight_player_near(),
        };
        if wanted != self.master.dragon_ticket {
            self.master.dragon_ticket = wanted;
            self.apply_ticket_ops_in(
                DimId::End,
                [TicketOp::WithRadius {
                    ty: TicketType::Dragon,
                    pos: origin,
                    radius: ARENA_TICKET_LEVEL,
                    add: wanted,
                }],
            );
        }
    }

    /// 把龙战放到拥有末地 (0, 0) 的停放着的岛上，没有这样的岛就收回主控。返回拥有者
    /// （外层 `None` 表示龙战在一个不在主控手里的岛上，这次不动）。拆空岛之前也调，免得龙战跟着
    /// 空岛一起没了。
    ///
    /// Put the fight on the parked island owning the end's chunk (0, 0), or
    /// back with the master. Returns the owner (outer `None` while the fight
    /// is on an island that is away). Also called before empty islands are
    /// dropped, so the fight never goes with one.
    pub(super) fn reconcile_dragon_fight(&mut self) -> Option<Option<RegionId>> {
        if !self.master.host.contains(DimId::End) {
            return Some(None);
        }
        #[cfg(test)]
        if NO_RECONCILE.with(std::cell::Cell::get) {
            return None;
        }
        let owner = self
            .islands
            .island_of_chunk_in(DimId::End, ChunkPos::new(0, 0));
        let holder = self.dragon_fight_holder();
        if self.master.dragon_fight.is_none() && holder.is_none() {
            // 在一个不在主控手里的岛上。 / On an island that is away.
            return None;
        }
        if holder != owner {
            let fight = match holder {
                Some(id) => self
                    .islands
                    .parked_mut()
                    .find(|island| island.id == id)
                    .and_then(|island| {
                        let mut fight = island.region.dragon_fight.take()?;
                        // 离开这个岛：血条上的玩家都摘下来（可见时发 remove）。
                        // Leaving this island: everyone comes off the bar.
                        let players = std::mem::take(&mut fight.boss.players);
                        if fight.boss.visible {
                            let frame = fight.boss.remove_frame();
                            for player in players {
                                island.region.links.send_frames(player, &frame);
                            }
                        }
                        Some(fight)
                    }),
                None => self.master.dragon_fight.take(),
            };
            match owner.and_then(|id| self.islands.parked_mut().find(|island| island.id == id)) {
                Some(island) => island.region.dragon_fight = fight,
                None => self.master.dragon_fight = fight,
            }
        }
        Some(owner)
    }

    /// 末地里有没有离 (0, 128, 0) 192 格以内的活玩家（`validPlayer`）。
    fn dragon_fight_player_near(&self) -> bool {
        let center = Vec3::new(0.0, f64::from(DRAGON_SPAWN_Y), 0.0);
        let range = PLAYER_RANGE * PLAYER_RANGE;
        self.islands
            .parked()
            .filter(|island| dim_of(island.id) == DimId::End)
            .flat_map(|island| island.region.players.values())
            .any(|player| {
                player.health.health > 0.0 && player.position().distance_to_sqr(center) <= range
            })
    }

    /// 存盘前把龙战（在岛上的或者主控存着的）交给存档会话编码。
    ///
    /// Hand the fight (on its island or with the master) to the save session.
    pub(super) fn stage_dragon_fight_save(&mut self) {
        let tag = self
            .islands
            .parked()
            .find_map(|island| island.region.dragon_fight.as_ref())
            .or(self.master.dragon_fight.as_ref())
            .map(|fight| fight.to_tag());
        if let (Some(tag), Some(save)) = (tag, self.master.save.as_mut()) {
            save.set_dragon_fight(tag);
        }
    }
}
