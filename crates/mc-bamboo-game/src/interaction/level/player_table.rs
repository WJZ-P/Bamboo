//! [`RegionLevel`](super::RegionLevel) 借来的玩家表，带一份按需建好的 [`PlayerView`] 缓存。
//!
//! The player table a [`RegionLevel`](super::RegionLevel) borrows, with a
//! [`PlayerView`] cache built on first use.

use std::{cell::OnceCell, collections::BTreeMap, ops::Deref};

use mc_bamboo_blocks::entity::{EntityUid, ctx::PlayerView};

use crate::{inbound::PlayerId, player::Player, scoreboard::Scoreboard};

/// 一次方块 / 实体操作借用的玩家表和它的 [`PlayerView`] 缓存（按 `PlayerId` 升序，和
/// 官方 `ServerLevel.players()` 的进服顺序一致）。
///
/// 精确驱动的整个实体阶段只建一个 `RegionLevel`，每只生物每刻要把全岛玩家遍历好几次
/// （`checkDespawn`、推挤、找目标、按 uid 找骑手）。视图在第一次用到时建好，之后直接
/// 遍历切片、按 uid 二分查找。只读访问走 `Deref`；要改玩家只能经过
/// [`Self::players_mut`]，它把缓存作废，下次用到时重建。计分板在 `RegionLevel` 活着
/// 的时候只读，队伍下标不会变。
///
/// The player table one block or entity operation borrows, with its
/// [`PlayerView`] cache in `PlayerId` order (vanilla's join order of
/// `ServerLevel.players()`). The exact driver builds one `RegionLevel` for the
/// whole entity phase and every mob walks all players several times per tick;
/// the views are built on first use, then iterated as a slice and searched by
/// uid. Reads go through `Deref`; writes only through [`Self::players_mut`],
/// which drops the cache. The scoreboard is read-only while the `RegionLevel`
/// lives, so team indices cannot change underneath.
pub(crate) struct PlayerTable<'a> {
    players: &'a mut BTreeMap<PlayerId, Player>,
    scoreboard: &'a Scoreboard,
    views: OnceCell<Vec<PlayerView>>,
}

impl<'a> PlayerTable<'a> {
    pub(crate) fn new(
        players: &'a mut BTreeMap<PlayerId, Player>,
        scoreboard: &'a Scoreboard,
    ) -> Self {
        Self {
            players,
            scoreboard,
            views: OnceCell::new(),
        }
    }

    /// 可变的玩家表。视图缓存随之作废。
    ///
    /// The mutable player table; the view cache is dropped.
    pub(crate) fn players_mut(&mut self) -> &mut BTreeMap<PlayerId, Player> {
        self.views.take();
        self.players
    }

    /// 全部玩家的视图，按 `PlayerId` 升序。调试构建里每次都和现造的一份比一遍，
    /// 漏了作废的地方当场断言失败。
    ///
    /// Every player's view in `PlayerId` order. Debug builds compare it with a
    /// freshly built copy on every call, so a missed invalidation fails at once.
    pub(crate) fn views(&self) -> &[PlayerView] {
        let views = self
            .views
            .get_or_init(|| crate::player::player_views(self.players, self.scoreboard));
        debug_assert!(
            *views == crate::player::player_views(self.players, self.scoreboard),
            "PlayerView 缓存没跟上玩家表的改动"
        );
        views
    }

    /// 按 uid 找一名玩家的视图（二分查找）。
    ///
    /// One player's view by uid (binary search).
    pub(crate) fn view(&self, uid: EntityUid) -> Option<&PlayerView> {
        let views = self.views();
        views
            .binary_search_by_key(&uid, |view| view.uid)
            .ok()
            .map(|index| &views[index])
    }
}

impl Deref for PlayerTable<'_> {
    type Target = BTreeMap<PlayerId, Player>;

    fn deref(&self) -> &Self::Target {
        self.players
    }
}

#[cfg(test)]
mod tests {
    use mc_bamboo_core::Vec3;
    use mc_bamboo_protocol::packet::play::{ClientInformation, GameMode};
    use uuid::Uuid;

    use super::*;

    fn players(ids: &[i32]) -> BTreeMap<PlayerId, Player> {
        ids.iter()
            .map(|&id| {
                let player = Player::new(
                    PlayerId(id),
                    Uuid::from_u128(id as u128),
                    format!("p{id}"),
                    GameMode::Survival,
                    ClientInformation::default(),
                    Vec3::new(f64::from(id), 64.0, 0.0),
                );
                (PlayerId(id), player)
            })
            .collect()
    }

    /// 视图按 `PlayerId` 升序；按 uid 能找到在表里的每一名玩家，不在的找不到。
    #[test]
    fn views_follow_player_order_and_lookup_by_uid() {
        let mut table = players(&[7, 2, 40]);
        let board = Scoreboard::default();
        let table = PlayerTable::new(&mut table, &board);
        let uids: Vec<_> = table.views().iter().map(|view| view.uid).collect();
        assert_eq!(uids, [2, 7, 40]);
        for uid in [2, 7, 40] {
            assert_eq!(table.view(uid).map(|view| view.uid), Some(uid));
        }
        assert!(table.view(3).is_none());
        assert!(table.view(-1).is_none());
    }

    /// 经 `players_mut` 改过之后，下一次读到的是新的视图：改位置、进一名、走一名。
    #[test]
    fn players_mut_drops_the_cache() {
        let mut table = players(&[1, 2]);
        let board = Scoreboard::default();
        let mut table = PlayerTable::new(&mut table, &board);
        assert_eq!(table.view(1).unwrap().position.x, 1.0);

        let mut grid = crate::player_grid::PlayerGrid::default();
        table
            .players_mut()
            .get_mut(&PlayerId(1))
            .unwrap()
            .set_position(&mut grid, Vec3::new(9.0, 64.0, 0.0));
        assert_eq!(table.view(1).unwrap().position.x, 9.0);

        let extra = players(&[5]).remove(&PlayerId(5)).unwrap();
        table.players_mut().insert(PlayerId(5), extra);
        table.players_mut().remove(&PlayerId(2));
        let uids: Vec<_> = table.views().iter().map(|view| view.uid).collect();
        assert_eq!(uids, [1, 5]);
    }
}
