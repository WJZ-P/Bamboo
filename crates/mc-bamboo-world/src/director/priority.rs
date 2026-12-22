//! 玩家加载需求：排队优先级和每名玩家的在途上限（设计稿 5.4）。
//!
//! 这里只描述「一个区块任务对玩家有多急」，不认识区块内容、线程和存档。
//! 同一个排名函数给 Director 的待派队列、宿主的读盘队列、计算池待办和交付信箱用，
//! 免得三处各排各的、互相把对方的优先级抵消掉。
//!
//! Player load demand: queue priority and per-player in-flight caps. This module
//! only ranks chunk tasks; it knows nothing about chunk contents, threads or IO.
//! The same rank is used by the Director's dispatch queue, the host's read queue,
//! compute backlog and delivery mailbox, so they cannot work against each other.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use mc_bamboo_core::ChunkPos;

use crate::ticket::{ChunkHasherBuilder, anchor_cell};

/// 前方最多抵掉几个区块的距离。方向只用来打破远近的平局，不能让远处的
/// 区块抢到近处前面（`rank` 永远不小于 `distance - 2`）。
///
/// How many chunks of distance a forward position may discount. Direction only
/// breaks ties between nearby rings; a far chunk never outranks a nearer one.
pub const MAX_DIRECTION_BONUS: i64 = 2;
/// 每名玩家同时允许的「加载存档」任务数（`Read` / `Decode`）。
pub const DEFAULT_MAX_LOADS_PER_PLAYER: usize = 24;
/// 每名玩家同时允许的「新生成」任务数（`Generate`）。
pub const DEFAULT_MAX_GENERATES_PER_PLAYER: usize = 24;
/// 看得见这个任务的玩家半径：视距上限加一圈。超出的人不为它付费。
const OWNER_RADIUS: i64 = 33;
/// 玩家按边长 `1 << CELL_SHIFT`（64）个区块的格子分桶，见 [`DemandSnapshot::near`]。
///
/// Players are bucketed into cells `1 << CELL_SHIFT` (64) chunks wide; see
/// [`DemandSnapshot::near`].
const CELL_SHIFT: u32 = 6;
/// 不在一个位置周围九格里的玩家，离它至少隔着一整格：切比雪夫距离不小于 65，rank 不小于
/// `65 - MAX_DIRECTION_BONUS`。九格里比出来的 rank 不超过这个数时，别的玩家不用再比。
///
/// A player outside the nine cells around a position is at least a whole cell
/// away: a Chebyshev distance of 65 or more, so a rank of at least
/// `65 - MAX_DIRECTION_BONUS`. When the nine cells give a rank no larger than
/// this, no other player can beat it.
const FAR_RANK: i64 = (1 << CELL_SHIFT) + 1 - MAX_DIRECTION_BONUS;
/// 玩家少于这么多时不建分桶，逐个比更快。
///
/// With fewer players than this no buckets are built; comparing each is faster.
const INDEX_FROM: usize = 16;

/// 非玩家票附近的区块最多排到离玩家这么远的一档。官方按票的等级排，强制加载、传送门
/// 和珍珠的票与玩家脚下同一档；只按离玩家的距离排的话，计算池被跑图占满时它们一直轮不到，
/// 过传送门的人会卡在门里。留几格给玩家身边的区块，一大片强制加载不会挡住脚下的地面。
///
/// Chunks near a ticket no player holds rank at worst like this distance from a
/// player. Official orders by ticket level, where forced, portal and pearl
/// tickets equal a player's own chunk. Ranked only by distance to players they
/// would never get a turn while exploration saturates the compute pool, leaving
/// travellers stuck in portals. The few closer rings stay with the players, so a
/// large forced area does not hold back the ground under their feet.
const ANCHOR_RANK: i64 = 4;

/// 一名玩家当前的加载需求。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlayerDemand {
    /// 和票表里的玩家编号一致。
    pub id: u64,
    /// 玩家所在的区块。
    pub center: ChunkPos,
    /// 移动方向：每跨一个区块的 `(dx, dz)`，只取符号，模长不影响结果。
    /// `(0, 0)` 表示站着或方向未知，此时排名退化成纯距离。
    pub direction: (i32, i32),
}

/// 一组玩家需求。快照由宿主每刻更新，玩家跨格才变。
#[derive(Debug, Clone, Default)]
pub struct DemandSnapshot {
    players: Vec<PlayerDemand>,
    max_loads: usize,
    max_generates: usize,
    /// 每个格子周围九格（自己和八个邻居）里的玩家在 `players` 里的下标，升序。玩家不到
    /// [`INDEX_FROM`] 名时是空的。
    ///
    /// 排名和归属都是「在全部玩家里取最小」，原来每问一个位置就把全部玩家比一遍；待派任务
    /// 的数量和玩家数成正比，玩家一跨格就要给每个待派任务重算一次，合起来是玩家数的平方
    /// （200 名分散玩家加载时一次重排 9 ms）。离得远的玩家不可能是最小的那个，所以只比
    /// 位置所在格子周围九格里的玩家，结果和全部比一遍相同。
    ///
    /// For every cell, the indices into `players` of the players in the nine
    /// cells around it (itself and its eight neighbours), ascending. Empty
    /// with fewer than [`INDEX_FROM`] players.
    ///
    /// Rank and ownership are minima over all players, and used to compare
    /// every player for every position asked. Pending tasks grow with the
    /// player count and are all re-ranked whenever a player crosses a chunk,
    /// so the total grew with the square of the player count (9 ms per
    /// re-rank while 200 spread-out players were loading). A far player can
    /// never be the minimum, so only the players in the nine cells around the
    /// position are compared, with the same result as comparing them all.
    near: HashMap<(i32, i32), Vec<u32>, ChunkHasherBuilder>,
    /// 有非玩家票的格子和它们周围一圈，见 [`ANCHOR_RANK`]。由 Director 从票表填。
    /// Cells with a ticket no player holds plus one ring around them, see
    /// [`ANCHOR_RANK`]. Filled in by the Director from the ticket table.
    anchored: Arc<HashSet<(i32, i32), ChunkHasherBuilder>>,
}

/// 两份快照相同看的是玩家和上限；分桶是从玩家算出来的，非玩家票的格子由 Director 填。
///
/// Snapshots are equal by players and caps; the buckets derive from the players
/// and the ticket cells are filled in by the Director.
impl PartialEq for DemandSnapshot {
    fn eq(&self, other: &Self) -> bool {
        self.players == other.players
            && self.max_loads == other.max_loads
            && self.max_generates == other.max_generates
    }
}

impl Eq for DemandSnapshot {}

/// 位置所在的格子。
///
/// The cell a position lies in.
const fn cell_of(pos: ChunkPos) -> (i32, i32) {
    (pos.x >> CELL_SHIFT, pos.z >> CELL_SHIFT)
}

impl DemandSnapshot {
    /// 按当前玩家位置建一份快照。上限为 0 表示不限（测试可以关掉限速）。
    pub fn new(players: Vec<PlayerDemand>) -> Self {
        Self::with_caps(
            players,
            DEFAULT_MAX_LOADS_PER_PLAYER,
            DEFAULT_MAX_GENERATES_PER_PLAYER,
        )
    }

    /// 指定每名玩家的在途上限。
    pub fn with_caps(
        mut players: Vec<PlayerDemand>,
        max_loads: usize,
        max_generates: usize,
    ) -> Self {
        // 按编号排，遍历顺序不依赖哈希图；同编号只留第一个。
        players.sort_by_key(|player| player.id);
        players.dedup_by_key(|player| player.id);
        let mut near: HashMap<(i32, i32), Vec<u32>, ChunkHasherBuilder> = HashMap::default();
        if players.len() >= INDEX_FROM {
            for (index, player) in players.iter().enumerate() {
                let (x, z) = cell_of(player.center);
                for dx in -1..=1 {
                    for dz in -1..=1 {
                        near.entry((x + dx, z + dz)).or_default().push(index as u32);
                    }
                }
            }
        }
        Self {
            players,
            max_loads,
            max_generates,
            near,
            anchored: Arc::default(),
        }
    }

    /// 换上非玩家票所在的格子。 / Replace the cells holding tickets no player owns.
    pub(crate) fn set_anchors(&mut self, cells: impl Iterator<Item = (i32, i32)>) {
        let mut anchored = HashSet::default();
        for (x, z) in cells {
            for dx in -1..=1 {
                for dz in -1..=1 {
                    anchored.insert((x + dx, z + dz));
                }
            }
        }
        self.anchored = Arc::new(anchored);
    }

    /// 沿用上一份快照的格子。 / Keep the cells of the previous snapshot.
    pub(crate) fn keep_anchors(&mut self, previous: &Self) {
        self.anchored = Arc::clone(&previous.anchored);
    }

    /// 位置周围九格里的玩家；没建分桶时是全部玩家。第二项说这是不是全部玩家。
    ///
    /// The players in the nine cells around a position, or every player when
    /// no buckets were built. The flag says whether these are all players.
    fn near(&self, pos: ChunkPos) -> (impl Iterator<Item = &PlayerDemand>, bool) {
        let (indices, all): (&[u32], bool) = if self.near.is_empty() {
            (&[], true)
        } else {
            (
                self.near.get(&cell_of(pos)).map_or(&[], Vec::as_slice),
                false,
            )
        };
        let listed = indices.iter().map(|&index| &self.players[index as usize]);
        let everyone = self.players.iter().take(if all { usize::MAX } else { 0 });
        (listed.chain(everyone), all)
    }

    pub fn players(&self) -> &[PlayerDemand] {
        &self.players
    }

    pub const fn max_loads(&self) -> usize {
        self.max_loads
    }

    pub const fn max_generates(&self) -> usize {
        self.max_generates
    }

    /// 这个区块归哪名玩家：视距内离得最近的那个，同距离按编号小的。
    /// 只归一个人，每名玩家的在途配额才真的互相独立；多个人都看得见的
    /// 区块也只占一个人的额度。没有玩家时返回 `None`。
    ///
    /// Which player owns this chunk: the nearest one within view range,
    /// ties broken by id. Exactly one owner keeps per-player quotas disjoint.
    pub fn owner(&self, pos: ChunkPos) -> Option<u64> {
        // 归属只看 `OWNER_RADIUS` 以内的玩家，都在周围九格里。
        // Only players within `OWNER_RADIUS` can own it, all in the nine cells.
        self.near(pos)
            .0
            .map(|player| (chebyshev(pos, player.center), player.id))
            .filter(|&(distance, _)| distance <= OWNER_RADIUS)
            .min()
            .map(|(_, id)| id)
    }

    /// 排队用的 rank：越小越急。没有玩家或方向未知时是纯切比雪夫距离。
    ///
    /// 前方加权按「朝玩家移动方向投多少区块」线性折算，最多抵 `MAX_DIRECTION_BONUS`；
    /// 背后的区块同样最多加这么多。多名玩家取各自 rank 的最小值。
    /// 排名用 `i64`，坐标差先转宽类型，客户端能到的坐标也不会溢出。
    pub fn rank(&self, pos: ChunkPos) -> i64 {
        let (near, all) = self.near(pos);
        let mut best = Self::best_rank(pos, near);
        if !all && best > FAR_RANK {
            // 周围九格里没有人，或者都比隔一格的人还不急（只有离所有玩家都很远的位置）：
            // 全部比一遍。
            // Nobody in the nine cells, or none more urgent than someone a
            // cell away could be (only positions far from every player):
            // compare them all.
            best = Self::best_rank(pos, self.players.iter());
        }
        if best == i64::MAX {
            return 0;
        }
        if best > ANCHOR_RANK && self.anchored.contains(&anchor_cell(pos)) {
            best = ANCHOR_RANK;
        }
        best
    }

    /// `players` 里各自 rank 的最小值；一个都没有时是 `i64::MAX`。
    ///
    /// The smallest rank among `players`, or `i64::MAX` without any.
    fn best_rank<'a>(pos: ChunkPos, players: impl Iterator<Item = &'a PlayerDemand>) -> i64 {
        let mut best = i64::MAX;
        for player in players {
            let distance = chebyshev(pos, player.center);
            let dx = i64::from(pos.x) - i64::from(player.center.x);
            let dz = i64::from(pos.z) - i64::from(player.center.z);
            let (vx, vz) = (i64::from(player.direction.0), i64::from(player.direction.1));
            // 投影落在 [-distance, distance]，只有朝前时才减 rank。用比较而不是
            // 归一化，避免除零和浮点；`vx*dx + vz*dz` 不会溢出 i64（坐标到 ±2^31）。
            let ahead = vx * dx + vz * dz;
            let denom = vx.abs() + vz.abs();
            let bonus = if denom == 0 || ahead == 0 {
                0
            } else if ahead > 0 {
                -Self::discount(ahead, denom)
            } else {
                Self::discount(-ahead, denom)
            };
            best = best.min((distance + bonus).max(0));
            // 已经是最急的一档，再比也只会相等。
            // Already the most urgent rank there is; the rest can only tie.
            if best == 0 {
                break;
            }
        }
        best
    }

    /// `min(ahead / denom, MAX_DIRECTION_BONUS)`，要求 `ahead > 0`、`denom > 0`。
    ///
    /// 方向向量只取符号，所以 `denom <= 2`，而投影在视距里通常远大于 `2 * denom`：
    /// 先比一次上限就能在绝大多数位置上省掉整除（整堆重算时每名玩家一次）。
    ///
    /// Direction is a sign vector, so `denom <= 2` while the projection is
    /// usually far beyond `2 * denom`: one comparison skips the division for
    /// nearly every position (one per player on a full re-key).
    const fn discount(ahead: i64, denom: i64) -> i64 {
        if ahead >= MAX_DIRECTION_BONUS * denom {
            MAX_DIRECTION_BONUS
        } else {
            ahead / denom
        }
    }
}

/// 两个区块的切比雪夫距离，先转 i64 再相减，坐标到 i32 边界也不会溢出。
pub fn chebyshev(a: ChunkPos, b: ChunkPos) -> i64 {
    let dx = i64::from(a.x) - i64::from(b.x);
    let dz = i64::from(a.z) - i64::from(b.z);
    dx.abs().max(dz.abs())
}

/// 任务属于哪种每玩家限速。`Save` / `Assemble` 返回 `None`：它们是收尾路径，
/// 卡住反而会让在途任务永远不释放。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DemandKind {
    Load,
    Generate,
    /// 不受每玩家上限约束。
    Unbounded,
}

impl DemandKind {
    pub const fn cap(self, snapshot: &DemandSnapshot) -> usize {
        match self {
            Self::Load => snapshot.max_loads,
            Self::Generate => snapshot.max_generates,
            Self::Unbounded => usize::MAX,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn demand(x: i32, z: i32, dx: i32, dz: i32) -> PlayerDemand {
        PlayerDemand {
            id: 1,
            center: ChunkPos::new(x, z),
            direction: (dx, dz),
        }
    }

    #[test]
    fn rank_is_distance_without_a_direction() {
        let snapshot = DemandSnapshot::new(vec![demand(0, 0, 0, 0)]);
        assert_eq!(snapshot.rank(ChunkPos::new(3, -4)), 4);
        assert_eq!(snapshot.rank(ChunkPos::new(-9, 2)), 9);
        assert_eq!(DemandSnapshot::default().rank(ChunkPos::new(7, 7)), 0);
    }

    #[test]
    fn forward_chunks_get_at_most_a_two_chunk_bonus() {
        let snapshot = DemandSnapshot::new(vec![demand(0, 0, 1, 0)]);
        assert_eq!(snapshot.rank(ChunkPos::new(2, 0)), 0);
        assert_eq!(snapshot.rank(ChunkPos::new(5, 0)), 3);
        assert_eq!(snapshot.rank(ChunkPos::new(5, 5)), 3);
        assert_eq!(snapshot.rank(ChunkPos::new(-5, 0)), 7);
        assert_eq!(snapshot.rank(ChunkPos::new(0, 5)), 5);
        // 方向最多抵 2，永远不会让 5 格外的前方胜过 2 格外的侧面。
        assert!(snapshot.rank(ChunkPos::new(5, 0)) > snapshot.rank(ChunkPos::new(2, 2)));
    }

    /// 非玩家票附近的区块不会排到外圈后面，但也不抢玩家脚下的。
    /// Chunks near a non-player ticket never fall behind the outer rings, nor
    /// ahead of the ground under a player.
    #[test]
    fn chunks_near_a_non_player_ticket_do_not_wait_for_every_player() {
        let far = ChunkPos::new(1000, -1000);
        let mut snapshot = DemandSnapshot::new(vec![demand(0, 0, 0, 0)]);
        assert_eq!(snapshot.rank(far), 1000);
        snapshot.set_anchors([anchor_cell(far)].into_iter());
        assert_eq!(snapshot.rank(far), ANCHOR_RANK);
        // 生成依赖最远 8 格，也得跟着提前。
        // Generation depends on chunks up to 8 away; they move up too.
        for (dx, dz) in [(8, 0), (-8, 0), (0, 8), (0, -8), (8, 8), (-8, -8)] {
            assert_eq!(
                snapshot.rank(ChunkPos::new(far.x + dx, far.z + dz)),
                ANCHOR_RANK
            );
        }
        assert_eq!(snapshot.rank(ChunkPos::new(500, 0)), 500);
        assert_eq!(snapshot.rank(ChunkPos::new(2, 0)), 2);
        // 玩家就在旁边时按更急的那个算。
        // A player right next to it wins with the more urgent rank.
        snapshot.set_anchors([(0, 0)].into_iter());
        assert_eq!(snapshot.rank(ChunkPos::new(1, 0)), 1);
    }

    /// 斜着走时分母是 2，抵扣先向下取整、到 2 格封顶；上限那一步不能提前一格。
    ///
    /// 直着走（分母 1）看不出这件事：投影 1 的那个区块抵 1 还是抵 2，`rank` 都被
    /// `max(0)` 压成 0。
    ///
    /// Diagonal movement makes the denominator 2, where the discount rounds down
    /// before the cap. Walking straight hides this: the only position that
    /// differs is clamped to 0 anyway.
    #[test]
    fn the_direction_discount_rounds_down_before_the_cap() {
        let snapshot = DemandSnapshot::new(vec![demand(0, 0, 1, 1)]);
        // 投影 3、分母 2：抵 1 格，不是上限 2。
        assert_eq!(snapshot.rank(ChunkPos::new(3, 0)), 2);
        assert_eq!(snapshot.rank(ChunkPos::new(0, 3)), 2);
        // 投影 4 起才到上限。
        assert_eq!(snapshot.rank(ChunkPos::new(4, 0)), 2);
        assert_eq!(snapshot.rank(ChunkPos::new(5, 5)), 3);
        // 身后同样先向下取整再封顶。
        assert_eq!(snapshot.rank(ChunkPos::new(-3, 0)), 4);
        assert_eq!(snapshot.rank(ChunkPos::new(-5, -5)), 7);
    }

    #[test]
    fn nearest_player_wins_and_owners_are_deterministic() {
        let snapshot = DemandSnapshot::new(vec![
            PlayerDemand {
                id: 7,
                center: ChunkPos::new(10, 0),
                direction: (1, 0),
            },
            demand(0, 0, 0, 0),
            demand(0, 0, 1, 0),
        ]);
        assert_eq!(snapshot.players().len(), 2, "重复的玩家编号只留一个");
        // 离 7 号玩家 2 格但在它身后（+2 罚），离 1 号玩家 8 格；取较小的 rank。
        assert_eq!(snapshot.rank(ChunkPos::new(8, 0)), 4);
        assert_eq!(snapshot.owner(ChunkPos::new(0, 0)), Some(1));
        assert_eq!(snapshot.owner(ChunkPos::new(10, 0)), Some(7));
        let mut many: Vec<PlayerDemand> = (0..8)
            .map(|i| PlayerDemand {
                id: i,
                center: ChunkPos::new(0, 0),
                direction: (0, 0),
            })
            .collect();
        many.reverse();
        let many = DemandSnapshot::new(many);
        assert_eq!(many.owner(ChunkPos::new(0, 0)), Some(0));
        assert_eq!(many.owner(ChunkPos::new(100, 100)), None);
    }

    /// 玩家多到建了分桶以后，排名和归属仍然和把全部玩家比一遍一样：格子边界两侧、离所有
    /// 玩家都很远的位置、负坐标都算在内。
    ///
    /// With enough players for the buckets, rank and owner still equal a
    /// comparison against every player: across cell borders, far from
    /// everyone, and at negative coordinates.
    #[test]
    fn bucketed_players_rank_and_own_like_a_full_scan() {
        let mut state = 0x9E37_79B9_7F4A_7C15_u64;
        let mut next = move |span: i64| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state % (2 * span as u64 + 1)) as i64 - span
        };
        for round in 0..40 {
            // 一半的轮次把玩家挤在几个格子里，一半摊开；摊开时很多位置周围九格里没有人。
            // Half the rounds crowd the players into a few cells and half
            // spread them, leaving many positions with nobody in the nine cells.
            let span = if round % 2 == 0 { 150 } else { 3000 };
            let players: Vec<PlayerDemand> = (0..200)
                .map(|id| PlayerDemand {
                    id,
                    center: ChunkPos::new(next(span) as i32, next(span) as i32),
                    direction: (next(1) as i32, next(1) as i32),
                })
                .collect();
            let indexed = DemandSnapshot::new(players.clone());
            assert!(!indexed.near.is_empty(), "200 名玩家建了分桶");
            let plain = DemandSnapshot {
                near: HashMap::default(),
                ..indexed.clone()
            };
            assert_eq!(indexed, plain, "分桶不算进快照的相等");
            let mut probes: Vec<ChunkPos> = (0..2000)
                .map(|_| ChunkPos::new(next(span + 200) as i32, next(span + 200) as i32))
                .collect();
            // 每名玩家周围、格子边界上的位置也都问一遍。
            // Positions around each player and on cell borders as well.
            for player in players.iter().take(40) {
                for (dx, dz) in [(0, 0), (33, -33), (-34, 5), (63, 64), (-65, -64), (70, 1)] {
                    probes.push(ChunkPos::new(player.center.x + dx, player.center.z + dz));
                }
                let (x, z) = cell_of(player.center);
                probes.push(ChunkPos::new(x << CELL_SHIFT, z << CELL_SHIFT));
                probes.push(ChunkPos::new(
                    (x << CELL_SHIFT) - 1,
                    ((z + 1) << CELL_SHIFT) - 1,
                ));
            }
            for pos in probes {
                assert_eq!(indexed.rank(pos), plain.rank(pos), "round {round} {pos:?}");
                assert_eq!(
                    indexed.owner(pos),
                    plain.owner(pos),
                    "round {round} {pos:?}"
                );
            }
        }
    }

    #[test]
    fn coordinates_at_the_i32_limit_do_not_overflow() {
        let snapshot = DemandSnapshot::new(vec![demand(i32::MIN, i32::MIN, -1, -1)]);
        let _ = snapshot.rank(ChunkPos::new(i32::MAX, i32::MAX));
        assert_eq!(
            chebyshev(ChunkPos::new(i32::MIN, 0), ChunkPos::new(i32::MAX, 0)),
            4_294_967_295
        );
    }
}
