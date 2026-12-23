//! 按水平位置把玩家分进 64×64 的格子，广播时只看附近几格里的人。
//!
//! 官方 `PlayerList.broadcast` 对每个包都遍历全服玩家再算距离。这里先按格子挑出候选，
//! 再做和官方一样的距离判断，所以收到包的人一个不差，只是不用再看远处的玩家。
//! 每名玩家有自己的出站缓冲区，候选的先后不影响任何人收到的字节和顺序。
//!
//! 网格只有跟玩家的真实位置一致才可靠，所以位置只能经 [`Player::set_position`](crate::player::Player::set_position) 改，
//! 进入和离开世界分别经 `Region::insert_player` 和 [`PlayerGrid::remove`]。
//!
//! Players bucketed into 64×64 horizontal cells, so a broadcast only looks at the cells nearby.
//!
//! Vanilla `PlayerList.broadcast` walks every player on the server for every packet and checks
//! the distance. Here the grid picks candidates first and the same distance check runs on them,
//! so exactly the same players receive the packet; distant players are simply never looked at.
//! Each player has its own outbound buffer, so the order of candidates changes nobody's bytes
//! or their order.
//!
//! The grid is only as good as its agreement with real positions: positions change only through
//! [`Player::set_position`](crate::player::Player::set_position), and players enter and leave
//! through `Region::insert_player` and [`PlayerGrid::remove`].

use std::collections::HashMap;

use mc_bamboo_core::Vec3;

use crate::inbound::PlayerId;

/// 格子的边长。和世界事件、方块事件的广播半径一样，查一次最多看 3×3 格。
///
/// Cell edge length. It equals the level event and block event broadcast radius, so a query
/// looks at no more than 3×3 cells.
const CELL_SIZE: f64 = 64.0;

/// 近处查询（推挤、音效）用的小格边长。必须整除 [`CELL_SIZE`]，小格才能反推出它所在的大格。
///
/// Cell edge length for close-range queries (pushes, sounds). It must divide [`CELL_SIZE`] so
/// that a small cell tells which large cell it lies in.
const CONTACT_SIZE: f64 = 4.0;

/// 附近大格里有这么多人才按小格查。
///
/// How many players the large cells nearby must hold before small cells are used.
const CROWD: usize = 48;

const CONTACTS_PER_CELL: i64 = (CELL_SIZE / CONTACT_SIZE) as i64;

type Cell = (i64, i64);

/// 一个坐标落在第几格。移动包已经把坐标限制在 ±3×10⁷ 以内，转成 `i64` 不会溢出。
///
/// Which cell a coordinate falls in. Movement already clamps coordinates to ±3×10⁷, so the
/// `i64` conversion cannot overflow.
fn cell_index(coordinate: f64) -> i64 {
    (coordinate / CELL_SIZE).floor() as i64
}

fn contact_index(coordinate: f64) -> i64 {
    (coordinate / CONTACT_SIZE).floor() as i64
}

fn contact_at(position: Vec3) -> Cell {
    (contact_index(position.x), contact_index(position.z))
}

fn cell_at(position: Vec3) -> Cell {
    cell_of(contact_at(position))
}

fn cell_of((x, z): Cell) -> Cell {
    (
        x.div_euclid(CONTACTS_PER_CELL),
        z.div_euclid(CONTACTS_PER_CELL),
    )
}

#[derive(Clone, Copy)]
struct Placed {
    contact: Cell,
    order: u64,
}

#[derive(Clone, Copy)]
struct Contact {
    id: PlayerId,
    /// 进入所在大格的先后，和 [`PlayerGrid::cells`] 里的先后相同。
    /// When it entered its large cell: the same order as in [`PlayerGrid::cells`].
    order: u64,
    position: Vec3,
}

/// 每名玩家在哪一格。
///
/// Which cell each player is in.
#[derive(Default)]
pub(crate) struct PlayerGrid {
    cells: HashMap<Cell, Vec<PlayerId>>,
    /// 同一批玩家连同位置再按小格分一遍：人扎堆时近处的查询只看身边几格，不用逐个去玩家表里
    /// 取大格里那几百人的位置。
    /// The same players again in small cells, with their positions: in a crowd a close-range
    /// query looks at the cells around it instead of fetching the positions of the hundreds
    /// sharing a large cell from the player table.
    contacts: HashMap<Cell, Vec<Contact>>,
    placed: HashMap<PlayerId, Placed>,
    entered: u64,
}

impl PlayerGrid {
    /// 记下玩家现在的位置。
    ///
    /// Records the player's current position.
    pub(crate) fn place(&mut self, id: PlayerId, position: Vec3) {
        let contact = contact_at(position);
        let cell = cell_of(contact);
        let order = match self.placed.get(&id) {
            Some(old) if old.contact == contact => {
                let placed = self.contacts.get_mut(&contact).into_iter().flatten();
                for there in placed.filter(|there| there.id == id) {
                    there.position = position;
                }
                return;
            }
            Some(&old) => {
                self.take_from_contact(id, old.contact);
                if cell_of(old.contact) == cell {
                    old.order
                } else {
                    self.take_from_cell(id, cell_of(old.contact));
                    self.enter_cell(id, cell)
                }
            }
            None => self.enter_cell(id, cell),
        };
        self.enter_contact(id, order, position);
    }

    /// 玩家离开世界。
    ///
    /// The player leaves the world.
    pub(crate) fn remove(&mut self, id: PlayerId) {
        self.take_out(id);
    }

    fn take_out(&mut self, id: PlayerId) -> Option<Vec3> {
        let old = self.placed.remove(&id)?;
        self.take_from_cell(id, cell_of(old.contact));
        self.take_from_contact(id, old.contact)
    }

    fn enter(&mut self, id: PlayerId, position: Vec3) {
        let order = self.enter_cell(id, cell_at(position));
        self.enter_contact(id, order, position);
    }

    fn enter_contact(&mut self, id: PlayerId, order: u64, position: Vec3) {
        let contact = contact_at(position);
        self.contacts.entry(contact).or_default().push(Contact {
            id,
            order,
            position,
        });
        self.placed.insert(id, Placed { contact, order });
    }

    fn enter_cell(&mut self, id: PlayerId, cell: Cell) -> u64 {
        self.cells.entry(cell).or_default().push(id);
        self.entered += 1;
        self.entered
    }

    fn take_from_cell(&mut self, id: PlayerId, cell: Cell) {
        if let Some(ids) = self.cells.get_mut(&cell) {
            ids.retain(|&other| other != id);
            if ids.is_empty() {
                self.cells.remove(&cell);
            }
        }
    }

    fn take_from_contact(&mut self, id: PlayerId, contact: Cell) -> Option<Vec3> {
        let there = self.contacts.get_mut(&contact)?;
        let at = there.iter().position(|other| other.id == id)?;
        let position = there.swap_remove(at).position;
        if there.is_empty() {
            self.contacts.remove(&contact);
        }
        Some(position)
    }

    /// 岛拆分：把 `players` 的格子登记搬进一份新网格。格子里的先后不影响任何人收到的包。
    ///
    /// Island split: move the cells of `players` into a new grid.
    pub(crate) fn split_off(&mut self, players: &std::collections::BTreeSet<PlayerId>) -> Self {
        let mut out = Self::default();
        for &id in players {
            if let Some(position) = self.take_out(id) {
                out.enter(id, position);
            }
        }
        out
    }

    /// 岛合并：按玩家编号把另一份网格的登记并进来。
    ///
    /// Island merge: add the other grid's players in id order.
    pub(crate) fn absorb(&mut self, other: Self) {
        let mut there: Vec<Contact> = other.contacts.into_values().flatten().collect();
        there.sort_unstable_by_key(|player| player.id);
        for player in there {
            debug_assert!(!self.placed.contains_key(&player.id), "玩家在两个岛上");
            self.enter(player.id, player.position);
        }
    }

    /// 登记过的玩家，按编号升序。测试核对拆合用。
    #[cfg(test)]
    pub(crate) fn placed_players(&self) -> Vec<PlayerId> {
        let mut out: Vec<PlayerId> = self.placed.keys().copied().collect();
        out.sort_unstable();
        out
    }

    /// 水平方向上 x、z 各自离得不到 `radius` 的玩家都在里面。
    ///
    /// 结果可能多出几个远一点的人，调用方要再按真实距离筛一遍。
    ///
    /// Every player whose x and z are each less than `radius` away is included. The result may
    /// contain a few players further away, so callers filter again by the real distance.
    pub(crate) fn near(&self, x: f64, z: f64, radius: f64) -> impl Iterator<Item = PlayerId> + '_ {
        let (min_x, max_x) = (cell_index(x - radius), cell_index(x + radius));
        let (min_z, max_z) = (cell_index(z - radius), cell_index(z + radius));
        (min_x..=max_x)
            .flat_map(move |cell_x| (min_z..=max_z).map(move |cell_z| (cell_x, cell_z)))
            .filter_map(|cell| self.cells.get(&cell))
            .flatten()
            .copied()
    }

    /// 水平方向上 x、z 各自离得不到 `radius` 的玩家，不多不少，先后和 [`Self::near`] 给出他们
    /// 的先后相同。只看小格，给很小的 `radius` 用。
    ///
    /// Exactly the players whose x and z are each less than `radius` away, in the order
    /// [`Self::near`] gives them. Looks at small cells, so it is meant for a small `radius`.
    pub(crate) fn touching(&self, x: f64, z: f64, radius: f64) -> Vec<PlayerId> {
        let mut found: Vec<(Cell, u64, PlayerId)> = Vec::new();
        self.contacts_around(x, z, radius, |contact, there| {
            let cell = cell_of(contact);
            found.extend(
                there
                    .iter()
                    .filter(|other| {
                        (other.position.x - x).abs() < radius
                            && (other.position.z - z).abs() < radius
                    })
                    .map(|other| (cell, other.order, other.id)),
            );
        });
        found.sort_unstable();
        found.into_iter().map(|(_, _, id)| id).collect()
    }

    /// `x`、`z` 各自离得不到 `radius` 的玩家最多有几个：只加小格里的人数，不看位置。
    ///
    /// An upper bound on the players whose x and z are each less than `radius` away: it adds up
    /// the small cells and looks at no positions.
    pub(crate) fn at_most(&self, x: f64, z: f64, radius: f64) -> usize {
        let mut count = 0;
        self.contacts_around(x, z, radius, |_, there| count += there.len());
        count
    }

    /// [`Self::touching`] 会给出几名玩家，不分配也不排序。
    ///
    /// How many players [`Self::touching`] would return, without allocating or sorting.
    pub(crate) fn count_touching(&self, x: f64, z: f64, radius: f64) -> usize {
        let mut count = 0;
        self.contacts_around(x, z, radius, |_, there| {
            for other in there {
                let close =
                    (other.position.x - x).abs() < radius && (other.position.z - z).abs() < radius;
                count += usize::from(close);
            }
        });
        count
    }

    /// 附近的大格里人多得值得改走 [`Self::within`]：人少时大格里只有几个候选，翻几十个小格
    /// 反而慢。
    ///
    /// Whether the large cells nearby hold enough players for [`Self::within`]: with few
    /// players they give a handful of candidates and walking dozens of small cells is slower.
    pub(crate) fn crowded(&self, x: f64, z: f64, radius: f64) -> bool {
        let (min_x, max_x) = (cell_index(x - radius), cell_index(x + radius));
        let (min_z, max_z) = (cell_index(z - radius), cell_index(z + radius));
        (min_x..=max_x)
            .flat_map(|cell_x| (min_z..=max_z).map(move |cell_z| (cell_x, cell_z)))
            .filter_map(|cell| self.cells.get(&cell))
            .map(Vec::len)
            .sum::<usize>()
            >= CROWD
    }

    /// 离 `origin` 不到 `radius` 的玩家，不多不少，先后不定。
    ///
    /// Exactly the players less than `radius` from `origin`, in no particular order.
    pub(crate) fn within(&self, origin: Vec3, radius: f64, mut visit: impl FnMut(PlayerId)) {
        self.contacts_around(origin.x, origin.z, radius, |_, there| {
            for other in there {
                if other.position.distance_to_sqr(origin) < radius * radius {
                    visit(other.id);
                }
            }
        });
    }

    fn contacts_around(
        &self,
        x: f64,
        z: f64,
        radius: f64,
        mut visit: impl FnMut(Cell, &[Contact]),
    ) {
        let (min_x, max_x) = (contact_index(x - radius), contact_index(x + radius));
        let (min_z, max_z) = (contact_index(z - radius), contact_index(z + radius));
        for contact_x in min_x..=max_x {
            for contact_z in min_z..=max_z {
                let contact = (contact_x, contact_z);
                if let Some(there) = self.contacts.get(&contact) {
                    visit(contact, there);
                }
            }
        }
    }

    /// 水平距离不超过 `radius` 的玩家，按 uid 升序；距离用玩家表里的真实位置算，
    /// 网格只负责给出候选。这个查询不依赖视距，也不要求区块已经发到客户端。
    ///
    /// Players within `radius` horizontally, in ascending uid order. The grid
    /// only supplies candidates; the real positions from the player table give
    /// the exact distance. No view-distance or tracked-chunk condition applies.
    /// 第一批生物接进降频 / 刷怪阶段之前没有调用方，允许暂时未被使用。
    /// The first mob batch is not wired yet, so this has no caller for now.
    #[allow(dead_code)]
    pub(crate) fn players_within<'a>(
        &'a self,
        x: f64,
        z: f64,
        radius: f64,
        players: &'a crate::player::PlayerMap,
    ) -> impl Iterator<Item = (PlayerId, f64)> + 'a {
        let radius_sq = radius * radius;
        let mut found: Vec<(PlayerId, f64)> = self
            .near(x, z, radius)
            .filter_map(|id| players.get(&id))
            .filter_map(|player| {
                let dx = player.position().x - x;
                let dz = player.position().z - z;
                let distance_sq = dx * dx + dz * dz;
                (distance_sq <= radius_sq).then_some((player.id, distance_sq.sqrt()))
            })
            .collect();
        found.sort_unstable_by_key(|(id, _)| *id);
        found.into_iter()
    }

    /// 离得最近的水平距离；没有玩家时是 `None`。`radius` 限制网格候选范围，
    /// 超出这个距离的一律不算（设计稿的休眠档阈值由调用方给）。
    ///
    /// Distance to the nearest player, or `None` when there is none. `radius`
    /// bounds the grid candidate search; the caller supplies the design's
    /// sleep-tier threshold. Also unused until the first mob batch arrives.
    #[allow(dead_code)]
    pub(crate) fn nearest_distance(
        &self,
        x: f64,
        z: f64,
        radius: f64,
        players: &crate::player::PlayerMap,
    ) -> Option<f64> {
        let mut best = f64::INFINITY;
        for id in self.near(x, z, radius) {
            let Some(player) = players.get(&id) else {
                continue;
            };
            let dx = player.position().x - x;
            let dz = player.position().z - z;
            best = best.min((dx * dx + dz * dz).sqrt());
        }
        (best <= radius).then_some(best)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near_ids(grid: &PlayerGrid, x: f64, z: f64) -> Vec<i32> {
        let mut ids: Vec<i32> = grid.near(x, z, 64.0).map(|id| id.0).collect();
        ids.sort_unstable();
        ids
    }

    #[test]
    fn players_within_the_radius_are_always_candidates() {
        let mut grid = PlayerGrid::default();
        // 格子边界两侧、负坐标，都要在 64 格以内被找到。
        // Both sides of a cell border, and negative coordinates, are found within 64 blocks.
        grid.place(PlayerId(1), Vec3::new(63.9, 0.0, 0.0));
        grid.place(PlayerId(2), Vec3::new(-0.1, 0.0, -63.9));
        grid.place(PlayerId(3), Vec3::new(-127.9, 0.0, 0.0));
        grid.place(PlayerId(4), Vec3::new(500.0, 0.0, 500.0));

        assert_eq!(near_ids(&grid, 0.0, 0.0), [1, 2]);
        // 候选可以多：1 号离得超过 64 格，但和 2、3 号在相邻的格子里。
        // Candidates may be extra: player 1 is over 64 blocks away but shares the neighbouring cells.
        assert_eq!(near_ids(&grid, -64.0, 0.0), [1, 2, 3]);
        assert_eq!(near_ids(&grid, 480.0, 480.0), [4]);
    }

    #[test]
    fn moving_and_leaving_update_the_cells() {
        let mut grid = PlayerGrid::default();
        grid.place(PlayerId(1), Vec3::new(0.0, 0.0, 0.0));
        grid.place(PlayerId(1), Vec3::new(1000.0, 0.0, 0.0));

        assert!(near_ids(&grid, 0.0, 0.0).is_empty());
        assert_eq!(near_ids(&grid, 1000.0, 0.0), [1]);

        grid.remove(PlayerId(1));
        assert!(near_ids(&grid, 1000.0, 0.0).is_empty());
        assert!(grid.cells.is_empty());
        assert!(grid.contacts.is_empty());
    }

    /// 走动、跨大格、离开、拆分、合并之后，小格查询给出的人和先后都和大格查询一样：推挤按
    /// 这个先后累加速度，换了先后结果就不同。
    ///
    /// After walking, changing large cells, leaving, splitting and merging, the small cells give
    /// the same players in the same order as the large ones: pushes add up in this order, so
    /// another order would give another velocity.
    #[test]
    fn small_cells_give_the_same_players_in_the_same_order() {
        fn check(grid: &PlayerGrid, at: &HashMap<PlayerId, Vec3>) -> usize {
            let mut total = 0;
            for &center in at.values() {
                for radius in [0.5, 1.0, 6.0] {
                    let expected: Vec<PlayerId> = grid
                        .near(center.x, center.z, radius)
                        .filter(|id| {
                            let other = at[id];
                            (other.x - center.x).abs() < radius
                                && (other.z - center.z).abs() < radius
                        })
                        .collect();
                    let found = grid.touching(center.x, center.z, radius);
                    assert_eq!(found, expected, "around {center:?} within {radius}");
                    total += found.len();

                    let mut heard = Vec::new();
                    grid.within(center, radius, |id| heard.push(id));
                    heard.sort_unstable();
                    let mut expected: Vec<PlayerId> = expected
                        .into_iter()
                        .filter(|id| at[id].distance_to_sqr(center) < radius * radius)
                        .collect();
                    expected.sort_unstable();
                    assert_eq!(heard, expected, "heard from {center:?} within {radius}");
                }
            }
            total
        }

        let random = mc_bamboo_blocks::random::LegacyRandom::new(20_261_222);
        let spot = |spread: f64| {
            Vec3::new(
                random.next_double() * spread - spread / 2.0,
                64.0 + random.next_double() * 3.0,
                random.next_double() * spread - spread / 2.0,
            )
        };
        let mut grid = PlayerGrid::default();
        let mut at = HashMap::new();
        for id in (1..=160).map(PlayerId) {
            at.insert(id, spot(24.0));
            grid.place(id, at[&id]);
        }
        let mut met = 0;
        for round in 0..40 {
            for id in (1..=160).map(PlayerId) {
                if id.0 % 41 == round {
                    grid.remove(id);
                    at.remove(&id);
                    continue;
                }
                let Some(old) = at.get(&id) else { continue };
                let step = spot(if id.0 % 13 == 0 { 150.0 } else { 3.0 });
                let to = Vec3::new(old.x + step.x, step.y, old.z + step.z);
                at.insert(id, to);
                grid.place(id, to);
            }
            met += check(&grid, &at);
            if round % 9 == 4 {
                let away = at.keys().copied().filter(|id| id.0 % 3 == 0).collect();
                let other = grid.split_off(&away);
                let (there, here): (HashMap<_, _>, HashMap<_, _>) = at
                    .iter()
                    .map(|(&id, &pos)| (id, pos))
                    .partition(|(id, _)| away.contains(id));
                met += check(&grid, &here) + check(&other, &there);
                grid.absorb(other);
                met += check(&grid, &at);
            }
        }
        assert!(met > 20_000, "only {met} meetings");
    }

    /// 「某个区块若干格内有哪些玩家、最近的玩家多远」的查询接口：
    /// 网格给候选，玩家表给真实坐标，结果按 uid 升序。
    #[test]
    fn nearby_player_queries_use_real_positions_and_uid_order() {
        use mc_bamboo_core::Vec3;
        use mc_bamboo_protocol::packet::play::{ClientInformation, GameMode};
        use uuid::Uuid;

        fn player(id: i32, x: f64, z: f64) -> crate::player::Player {
            crate::player::Player::new(
                PlayerId(id),
                Uuid::nil(),
                format!("P{id}"),
                GameMode::Creative,
                ClientInformation::default(),
                Vec3::new(x, 64.0, z),
            )
        }

        let mut grid = PlayerGrid::default();
        let mut players = crate::player::PlayerMap::new();
        for (id, x, z) in [
            (9, 30.0, 40.0), // 距离 50
            (2, 3.0, 4.0),   // 距离 5
            (7, 100.0, 0.0), // 100，在 64 格外
            (5, -64.1, 0.0), // 64.1，网格相邻但精确距离超了
        ] {
            let p = player(id, x, z);
            grid.place(PlayerId(id), p.position());
            players.insert(PlayerId(id), Box::new(p));
        }
        let found: Vec<_> = grid.players_within(0.0, 0.0, 64.0, &players).collect();
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].0, PlayerId(2));
        assert_eq!(found[1].0, PlayerId(9));
        assert!((found[0].1 - 5.0).abs() < 1.0e-9);
        assert!((found[1].1 - 50.0).abs() < 1.0e-9);
        assert_eq!(grid.nearest_distance(0.0, 0.0, 64.0, &players), Some(5.0));
        assert_eq!(grid.nearest_distance(0.0, 0.0, 4.0, &players), None);
        assert_eq!(grid.nearest_distance(1000.0, 1000.0, 64.0, &players), None);

        // 玩家跨格子移动后，查询跟着真实位置走；离开世界后不再出现。
        let moved = player(2, 300.0, 300.0);
        grid.place(PlayerId(2), moved.position());
        players.insert(PlayerId(2), Box::new(moved));
        assert_eq!(grid.nearest_distance(0.0, 0.0, 64.0, &players), Some(50.0));
        grid.remove(PlayerId(9));
        players.remove(&PlayerId(9));
        assert!(
            grid.players_within(0.0, 0.0, 64.0, &players)
                .next()
                .is_none()
        );
    }

    /// 改坏确认：网格里留着旧格子、或者玩家表给了错的位置，查询都必须看得出来。
    #[test]
    fn stale_grid_cells_would_fail_the_nearby_player_queries() {
        use mc_bamboo_core::Vec3;
        use mc_bamboo_protocol::packet::play::{ClientInformation, GameMode};
        use uuid::Uuid;

        let id = PlayerId(1);
        let mut grid = PlayerGrid::default();
        let mut players = crate::player::PlayerMap::new();
        grid.place(id, Vec3::new(0.0, 64.0, 0.0));
        let player = crate::player::Player::new(
            id,
            Uuid::nil(),
            "P1".to_owned(),
            GameMode::Creative,
            ClientInformation::default(),
            Vec3::new(0.0, 64.0, 0.0),
        );
        players.insert(id, Box::new(player));
        assert_eq!(grid.nearest_distance(0.0, 0.0, 64.0, &players), Some(0.0));

        // 把格子改坏（玩家其实已经走远，但网格没更新），精确距离会排除这个候选。
        grid.place(id, Vec3::new(0.0, 64.0, 0.0));
        let moved = crate::player::Player::new(
            id,
            Uuid::nil(),
            "P1".to_owned(),
            GameMode::Creative,
            ClientInformation::default(),
            Vec3::new(500.0, 64.0, 0.0),
        );
        players.insert(id, Box::new(moved));
        assert_eq!(grid.nearest_distance(0.0, 0.0, 64.0, &players), None);
        assert!(
            grid.players_within(0.0, 0.0, 64.0, &players)
                .next()
                .is_none()
        );
    }
}
