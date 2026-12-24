//! 座位：主控执行一条命令时，全部停放着的岛并排坐着，谁也不拼谁（岛的实施计划 4.5.1）。
//!
//! 每个维度的玩家都借到这个维度的家（发起人的岛，别的维度取编号最小的岛），连同随机源、
//! 全局快照这些「跟着命令走」的状态，合起来是一顶帽子（`Region::swap_hat`）。帽子平时在家；
//! 命令要在哪个岛上动手，就把帽子换过去，换一次和岛有多大无关。只看不动的（选择器、读方块）
//! 直接看那个岛，帽子不用动。一件事同时要几个岛的地时（跨两个岛的方块盒），才把那几个岛的
//! `Region` 拼进家，和以前按需借的做法一样；拼进来的岛直到命令做完都跟家在一起。
//!
//! 命令做完，帽子回家，拼进来的岛按原样拆回去，借来的玩家还回去（[`Islands::with_seats`]）。
//! 结果和把全部岛拼成一个（[`super::Borrow::World`]）时逐字节相同：帽子上的东西到哪都是同一份，
//! 地上的东西各在各的岛上，岛和岛之间至少隔两个没加载的区块。
//!
//! Seats: while the master runs a command every parked island sits side by side and none is
//! joined (island plan 4.5.1). Each dimension's players are lent to that dimension's home (the
//! sender's island; elsewhere the lowest island), which together with the random sources, the
//! global snapshot and the rest of what follows the command makes one hat
//! (`Region::swap_hat`). The hat rests at home; to act on an island the command moves it there,
//! at a cost that does not depend on the island's size. Looking without touching (selectors,
//! reading blocks) reads that island directly. Only when one action needs the ground of several
//! islands at once (a block box spanning two) are those `Region`s joined into home, as
//! on-demand borrowing did before; they stay with home until the command ends. Afterwards the
//! hat goes home, joined islands are split back and lent players returned
//! ([`Islands::with_seats`]). The outcome equals joining every island
//! ([`super::Borrow::World`]) byte for byte.

use std::{
    cell::{OnceCell, RefCell},
    collections::{BTreeMap, HashMap},
    time::{Duration, Instant},
};

use mc_bamboo_core::{BlockPos, ChunkPos, DimId};
use mc_bamboo_world::director::RegionId;

use super::{
    BorrowBreak, Gathered, IslandSlot, Islands, Unified, UnifiedIsland, absorb_slot, bind_joined,
    broken, dim_of, plugin_owners,
};
use crate::{
    command::CommandWorld,
    inbound::PlayerId,
    region::{Region, island_split::LentViews},
};

/// 方块盒向外扩几个区块：即时方块逻辑每一跳最多 2 格，岛之间隔着 2 个未加载区块，外扩 2 个
/// 区块既盖住更新链又碰不到别的岛（计划 4.5.1）。
///
/// How many chunks a block box grows by: each immediate block-logic hop reaches at most 2
/// blocks and islands are 2 unloaded chunks apart, so two chunks cover the chain without
/// reaching another island (plan 4.5.1).
const MARGIN: i32 = 2;

/// 一个盒里最多逐个查多少个区块位置；再大就按每个岛的外接矩形算（宁多勿少）。
///
/// Cap on the chunk positions of a box looked up one by one; past it each island's bounding
/// rectangle decides (never too few).
const MAX_BOX_CHUNKS: i64 = 4096;

/// 主控借来的全部岛，见模块说明。
///
/// Every island the master borrowed; see the module docs.
pub(crate) struct Seats<'a> {
    /// 按岛编号升序，所以同一个维度的连在一起。
    /// By ascending island id, so a dimension's seats are adjacent.
    seats: Vec<Seat<'a>>,
    dims: [Option<DimSeats>; DimId::COUNT],
    /// 选中过的实体在哪个座位，下次直接去看（实体走了就重新找）。
    /// Where selected entities sit, looked at first next time (searched again once gone).
    located: RefCell<HashMap<i32, usize>>,
    /// 还借玩家时要不要按时钟差平移（只有改坏确认时是假）。
    shift: bool,
    joining: Duration,
    everything: bool,
}

/// 一个维度的那几个座位。 / One dimension's seats.
#[derive(Clone, Copy)]
struct DimSeats {
    first: usize,
    end: usize,
    home: usize,
    /// 戴着帽子的座位。 / The seat wearing the hat.
    worn: usize,
}

struct Seat<'a> {
    id: RegionId,
    slot: &'a mut IslandSlot,
    /// 它借给家的玩家借出时的跟踪范围。 / The views its players were lent home with.
    lent: LentViews,
    /// 拼进了家：槽位空着，这里是拆回去要的东西。它很大，多数命令又用不上，不跟着座位搬。
    /// Joined into home: the slot is empty and this is what splitting back needs. Large and
    /// unused by most commands, so it does not move along with the seat.
    joined: Option<Box<UnifiedIsland>>,
    /// 命令在这个岛上动过手。 / The command acted on this island.
    visited: bool,
    /// 实体表上的插件钩子接到了家的桥上（`plugin::bind_visited`），离座时接回来。
    /// The plugin hooks on its entity table report to home's bridge (`plugin::bind_visited`)
    /// until the seats are left.
    hooked: bool,
    /// 已加载区块的外接矩形（第一次问到时算）。
    /// Bounding rectangle of the loaded chunks (worked out on first use).
    bounds: OnceCell<Option<(ChunkPos, ChunkPos)>>,
}

impl Seat<'_> {
    fn region(&self) -> Option<&Region> {
        self.slot.parked().map(|island| &island.region)
    }

    fn region_mut(&mut self) -> Option<&mut Region> {
        self.slot.parked_mut().map(|island| &mut island.region)
    }

    fn bounds(&self) -> Option<(ChunkPos, ChunkPos)> {
        *self.bounds.get_or_init(|| {
            self.region()?
                .chunks
                .loaded_unordered()
                .fold(None, |bounds, pos| {
                    let (lo, hi) = bounds.unwrap_or((pos, pos));
                    Some((
                        ChunkPos::new(lo.x.min(pos.x), lo.z.min(pos.z)),
                        ChunkPos::new(hi.x.max(pos.x), hi.z.max(pos.z)),
                    ))
                })
        })
    }

    /// 这个岛在 `lo` 到 `hi`（含）之间有没有已加载的区块。
    /// Whether this island has a loaded chunk between `lo` and `hi` (inclusive).
    fn reaches(&self, lo: ChunkPos, hi: ChunkPos) -> bool {
        let Some((low, high)) = self.bounds() else {
            return false;
        };
        let (x0, x1) = (lo.x.max(low.x), hi.x.min(high.x));
        let (z0, z1) = (lo.z.max(low.z), hi.z.min(high.z));
        if x0 > x1 || z0 > z1 {
            return false;
        }
        let count = (i64::from(x1) - i64::from(x0) + 1) * (i64::from(z1) - i64::from(z0) + 1);
        if count > MAX_BOX_CHUNKS {
            return true;
        }
        let chunks = &self.region().expect("有外接矩形的岛还在座位上").chunks;
        (x0..=x1).any(|x| (z0..=z1).any(|z| chunks.is_loaded(ChunkPos::new(x, z))))
    }
}

/// 命令做完以后各维度要还的东西。 / What each dimension gives back after the command.
pub(super) struct Left {
    home: RegionId,
    lent: Gathered,
    joined: Unified,
}

/// 一条命令动过哪些岛。 / Which islands a command acted on.
pub(crate) struct Visited {
    /// 按编号升序；发起人的岛和别的维度的家总在里面。
    /// By ascending id; the sender's island and the other dimensions' homes always count.
    pub(crate) islands: Vec<RegionId>,
    /// 拼进家的岛有几个。 / How many islands were joined into home.
    pub(crate) joined: usize,
    /// 拼了多久、拆了多久（没拼时是还玩家的时间）。
    /// How long joining and dividing took (returning players when nothing was joined).
    pub(crate) joining: Duration,
    pub(crate) dividing: Duration,
    /// 说不清要碰哪些岛，全部拼了起来。
    /// The command's reach was unknown and every island was joined.
    pub(crate) everything: bool,
}

impl<'a> Seats<'a> {
    fn new(
        slots: &'a mut BTreeMap<RegionId, IslandSlot>,
        homes: &[RegionId],
        lent: Vec<Gathered>,
        shift: bool,
    ) -> Self {
        // 借出的名单和座位一样按岛编号升序。 / The lent lists are by ascending id like the seats.
        let mut lent = lent.into_iter().flat_map(|gathered| gathered.0).peekable();
        let seats: Vec<Seat<'a>> = slots
            .iter_mut()
            .map(|(&id, slot)| Seat {
                id,
                slot,
                lent: lent
                    .next_if(|(from, _)| *from == id)
                    .map(|(_, views)| views)
                    .unwrap_or_default(),
                joined: None,
                visited: homes.contains(&id),
                hooked: false,
                bounds: OnceCell::new(),
            })
            .collect();
        assert!(lent.next().is_none(), "借出玩家的岛都有座位");
        let mut dims = [None; DimId::COUNT];
        for &id in homes {
            let dim = dim_of(id);
            let first = seats.partition_point(|seat| dim_of(seat.id) < dim);
            let end = seats.partition_point(|seat| dim_of(seat.id) <= dim);
            let home = first
                + seats[first..end]
                    .iter()
                    .position(|seat| seat.id == id)
                    .expect("家在表里");
            dims[dim.index()] = Some(DimSeats {
                first,
                end,
                home,
                worn: home,
            });
        }
        Self {
            seats,
            dims,
            located: RefCell::default(),
            shift,
            joining: Duration::ZERO,
            everything: false,
        }
    }

    pub(crate) fn has(&self, dim: DimId) -> bool {
        self.dims[dim.index()].is_some()
    }

    /// 这个维度戴着帽子的那个岛：命令眼里「这个维度的那一份」，玩家都在这里。
    ///
    /// The island of this dimension wearing the hat: the command's share of the dimension,
    /// where every player is.
    pub(crate) fn worn(&self, dim: DimId) -> Option<&Region> {
        self.seats[self.dims[dim.index()]?.worn].region()
    }

    pub(crate) fn worn_mut(&mut self, dim: DimId) -> Option<&mut Region> {
        self.seats[self.dims[dim.index()]?.worn].region_mut()
    }

    /// 两个维度各自戴着帽子的岛，同时可写。
    /// The hat-wearing islands of two dimensions, writable at once.
    pub(crate) fn worn_pair_mut(
        &mut self,
        a: DimId,
        b: DimId,
    ) -> (Option<&mut Region>, Option<&mut Region>) {
        let at = |dim: DimId| self.dims[dim.index()].map(|seats| seats.worn);
        let (Some(first), Some(second)) = (at(a), at(b)) else {
            return if at(a).is_some() {
                (self.worn_mut(a), None)
            } else {
                (None, self.worn_mut(b))
            };
        };
        let (low, high) = (first.min(second), first.max(second));
        let (head, tail) = self.seats.split_at_mut(high);
        let (low, high) = (head[low].region_mut(), tail[0].region_mut());
        if first < second {
            (low, high)
        } else {
            (high, low)
        }
    }

    fn range(&self, dim: DimId) -> std::ops::Range<usize> {
        self.dims[dim.index()].map_or(0..0, |seats| seats.first..seats.end)
    }

    /// 这个维度还各自坐着的岛（拼进家的算在家里），带上座位号。
    /// The islands of this dimension still on their own seats, with the seat numbers.
    pub(crate) fn grounds(&self, dim: DimId) -> impl Iterator<Item = (usize, &Region)> {
        let range = self.range(dim);
        let missed = broken(BorrowBreak::MissSelector)
            .then(|| range.clone().rev().find(|&at| self.populated(at)))
            .flatten();
        range
            .filter(move |&at| missed != Some(at))
            .filter_map(|at| Some((at, self.seats[at].region()?)))
    }

    fn populated(&self, at: usize) -> bool {
        let region = self.seats[at].region();
        region.is_some_and(|region| region.entities.iter_public().next().is_some())
    }

    /// 记下选择器在哪个座位找到了这个实体。
    /// Remember at which seat a selector found this entity.
    pub(crate) fn note(&self, uid: i32, at: usize) {
        self.located.borrow_mut().insert(uid, at);
    }

    /// 拿着这个实体的座位。 / The seat holding this entity.
    pub(crate) fn find(&self, uid: i32) -> Option<usize> {
        let holds = |at: usize| {
            self.seats[at]
                .region()
                .is_some_and(|region| region.entities.public_at(uid).is_some())
        };
        if let Some(&at) = self.located.borrow().get(&uid)
            && holds(at)
        {
            return Some(at);
        }
        let worn = self.dims.iter().flatten().map(|seats| seats.worn);
        let at = worn.chain(0..self.seats.len()).find(|&at| holds(at))?;
        self.note(uid, at);
        Some(at)
    }

    pub(crate) fn region_at(&self, at: usize) -> &Region {
        self.seats[at].region().expect("找到的座位上有岛")
    }

    pub(crate) fn dim_at(&self, at: usize) -> DimId {
        dim_of(self.seats[at].id)
    }

    /// 已加载这个区块的座位。 / The seat with this chunk loaded.
    pub(crate) fn of_chunk(&self, dim: DimId, pos: ChunkPos) -> Option<usize> {
        let worn = self.dims[dim.index()]?.worn;
        let holds = |at: usize| {
            self.seats[at]
                .region()
                .is_some_and(|region| region.chunks.is_loaded(pos))
        };
        if holds(worn) {
            return Some(worn);
        }
        self.range(dim).find(|&at| {
            self.seats[at].bounds().is_some_and(|(lo, hi)| {
                (lo.x..=hi.x).contains(&pos.x) && (lo.z..=hi.z).contains(&pos.z)
            }) && holds(at)
        })
    }

    /// 这个区块所在的座位：加载了它的；没有就是加载了它旁边一个区块的（最多一个，岛和岛的已
    /// 加载区块至少差 3）。
    ///
    /// The seat this chunk belongs to: the one with it loaded, or else the one with a
    /// neighbouring chunk loaded (at most one, loaded chunks of two islands being at least 3
    /// apart).
    pub(crate) fn under(&self, dim: DimId, pos: ChunkPos) -> Option<usize> {
        self.of_chunk(dim, pos).or_else(|| {
            let lo = ChunkPos::new(pos.x.saturating_sub(1), pos.z.saturating_sub(1));
            let hi = ChunkPos::new(pos.x.saturating_add(1), pos.z.saturating_add(1));
            self.range(dim).find(|&at| self.seats[at].reaches(lo, hi))
        })
    }

    /// 玩家记在哪个座位上：借他出来的那个，不是借来的就是家（拼进家的岛也算家）。
    /// The seat a player is counted on: the one that lent them, else home (which islands joined
    /// into it are part of).
    pub(crate) fn owner_of(&self, dim: DimId, id: PlayerId) -> Option<usize> {
        let home = self.dims[dim.index()]?.home;
        let lender = self.range(dim).find(|&at| self.seats[at].lent.holds(id));
        Some(lender.unwrap_or(home))
    }

    /// 把一个座位加进 `out`（不重复）。 / Add a seat to `out` once.
    pub(crate) fn add(&self, at: usize, out: &mut Vec<usize>) {
        debug_assert!(at < self.seats.len(), "座位号从这里来");
        if !out.contains(&at) {
            out.push(at);
        }
    }

    /// 方块盒（向外扩 [`MARGIN`]）碰得到的座位，加进 `out`。
    /// Add the seats a block box reaches (grown by [`MARGIN`]) to `out`.
    pub(crate) fn around(&self, dim: DimId, from: BlockPos, to: BlockPos, out: &mut Vec<usize>) {
        let (a, b) = (from.chunk(), to.chunk());
        // 一个点落在哪个岛的已加载区块里，外扩就碰不到别的岛（岛和岛的已加载区块至少差 3）。
        // A point on an island's loaded chunk never reaches another island: loaded chunks of
        // two islands are at least 3 apart.
        if a == b
            && let Some(at) = self.of_chunk(dim, a)
        {
            self.add(at, out);
            return;
        }
        let lo = ChunkPos::new(
            a.x.min(b.x).saturating_sub(MARGIN),
            a.z.min(b.z).saturating_sub(MARGIN),
        );
        let hi = ChunkPos::new(
            a.x.max(b.x).saturating_add(MARGIN),
            a.z.max(b.z).saturating_add(MARGIN),
        );
        for at in self.range(dim) {
            if self.seats[at].reaches(lo, hi) {
                self.add(at, out);
            }
        }
    }

    /// 一个实体待在 `pos` 时要的座位，加进 `out`：加载了那个区块的岛。哪个岛都没加载时实体归家
    /// （和全部岛拼成一个再拆开时一样），紧挨着的岛也算上，读它旁边的方块会读到那里。
    ///
    /// Add the seats needed for an entity to be at `pos` to `out`: the island with that chunk
    /// loaded. Where no island has it loaded the entity belongs to home (as when every island is
    /// joined and split again), plus an island right beside it, whose blocks its neighbours are.
    pub(crate) fn place(&self, dim: DimId, pos: BlockPos, out: &mut Vec<usize>) {
        if let Some(at) = self.of_chunk(dim, pos.chunk()) {
            self.add(at, out);
        } else if let Some(here) = self.dims[dim.index()] {
            self.add(here.home, out);
            self.around(dim, pos, pos, out);
        }
    }

    /// 这条命令新生成的实体里，落在它那块地没加载的区块里、照 [`Self::place`] 该归别处的那些
    /// 牵涉到的座位（空的就是没有）。
    ///
    /// The seats involved with entities this command spawned into chunks their ground has not
    /// loaded and which belong elsewhere by [`Self::place`]; empty when there are none.
    pub(crate) fn strays(&self, dim: DimId) -> Vec<usize> {
        let mut out = Vec::new();
        let Some(here) = self.dims[dim.index()] else {
            return out;
        };
        for at in self.range(dim) {
            let seat = &self.seats[at];
            let Some(region) = seat.region().filter(|_| seat.visited) else {
                continue;
            };
            for uid in region.entities.new_entities() {
                let Some(entity) = region.entities.public_at(uid) else {
                    continue;
                };
                let chunk = entity.chunk_position();
                if region.chunks.is_loaded(chunk) {
                    continue;
                }
                let owner = self.of_chunk(dim, chunk);
                if at != here.home || owner.is_some() {
                    for seat in [Some(here.home), Some(at), owner].into_iter().flatten() {
                        self.add(seat, &mut out);
                    }
                }
            }
        }
        out
    }

    /// 全部还坐着的岛，三个维度都算。 / Every island still seated, in all three dimensions.
    pub(crate) fn regions_mut(&mut self) -> impl Iterator<Item = &mut Region> {
        self.seats.iter_mut().filter_map(Seat::region_mut)
    }

    /// 命令动过手的岛（拼进家的算在家里）。
    /// The islands the command acted on (one joined into home counts as home).
    pub(crate) fn visited_mut(&mut self, dim: DimId) -> impl Iterator<Item = &mut Region> {
        let range = self.range(dim);
        self.seats[range]
            .iter_mut()
            .filter(|seat| seat.visited)
            .filter_map(Seat::region_mut)
    }

    /// 把帽子戴到 `at` 上。总是先回家再过去：没戴帽子的岛各自留着自己那一份，家里放着戴
    /// 帽子的岛原来的那一份，换一圈都回得来。
    ///
    /// Put the hat on `at`, always by way of home: every bare island keeps its own set and
    /// home holds the set of the island wearing the hat, so everything finds its way back.
    pub(crate) fn wear(&mut self, at: usize) {
        let dim = self.dim_at(at);
        let joined = self.seats[at].joined.is_some();
        let seats = self.dims[dim.index()].as_mut().expect("座位的维度在表里");
        let (home, worn) = (seats.home, seats.worn);
        // 拼进家的岛就是家。 / An island joined into home is home.
        let at = if joined { home } else { at };
        if worn == at {
            return;
        }
        seats.worn = at;
        for other in [worn, at] {
            if other != home {
                let [home, other] = self
                    .seats
                    .get_disjoint_mut([home, other])
                    .expect("两个不同的座位");
                home.region_mut()
                    .expect("家不会拼到别处")
                    .swap_hat(other.region_mut().expect("要戴帽子的岛坐在自己的座位上"));
            }
        }
        self.seats[at].visited = true;
        if at != home && !self.seats[at].hooked {
            self.hook(home, at);
        }
    }

    /// 装了插件时，把刚戴上帽子的 `at` 的钩子接到家的桥上，事件仍算 `at` 自己的岛的。
    /// With plugins, connect the hooks of `at`, which just put the hat on, to home's bridge;
    /// events still belong to `at`'s own island.
    fn hook(&mut self, home: usize, at: usize) {
        let own = self.seats[home].region().and_then(|region| {
            // 帽子换走以后，家里放着的是 `at` 自己的那一份。
            // With the hat gone, home holds the set of `at`.
            Some(region.plugins.as_ref()?.bridge.clone())
        });
        let Some(own) = own.filter(|_| !broken(BorrowBreak::MissHooks)) else {
            return;
        };
        let seat = &mut self.seats[at];
        crate::plugin::bind_visited(seat.region_mut().expect("戴着帽子的岛坐着"), own);
        seat.hooked = true;
    }

    pub(crate) fn go_home(&mut self, dim: DimId) {
        if let Some(seats) = self.dims[dim.index()] {
            self.wear(seats.home);
        }
    }

    /// `seats` 里有没有还没和家在一起的岛。
    /// Whether any of `seats` is not yet with home.
    pub(crate) fn apart(&self, dim: DimId, seats: &[usize]) -> bool {
        self.dims[dim.index()].is_some_and(|here| {
            seats
                .iter()
                .any(|&at| at != here.home && self.seats[at].joined.is_none())
        })
    }

    /// 接下来要把全部岛拼起来（见 [`Visited::everything`]）。
    /// Everything is about to be joined (see [`Visited::everything`]).
    pub(crate) fn mark_everything(&mut self) {
        self.everything = true;
    }

    pub(crate) fn all_of(&self, dim: DimId) -> Vec<usize> {
        self.grounds(dim).map(|(at, _)| at).collect()
    }

    /// 把这几个岛拼进家。帽子要在家、信箱关着、没有在收集投递。先把它借出来的玩家还给它，
    /// 再照 [`Islands::unify_subset`] 的步骤并进来。
    ///
    /// Join these islands into home, with the hat home, the mailbox closed and no deliveries
    /// being collected. Each island first gets its lent players back, then joins the way
    /// [`Islands::unify_subset`] does it.
    pub(crate) fn join(&mut self, dim: DimId, seats: &[usize]) {
        let Some(here) = self.dims[dim.index()] else {
            return;
        };
        debug_assert_eq!(here.worn, here.home, "拼岛之前帽子要回家");
        let began = Instant::now();
        for &at in seats {
            if at == here.home || self.seats[at].joined.is_some() {
                continue;
            }
            let [home, seat] = self
                .seats
                .get_disjoint_mut([here.home, at])
                .expect("两个不同的座位");
            let joined = home.region_mut().expect("家不会拼到别处");
            let lent = std::mem::take(&mut seat.lent);
            if !lent.is_empty() {
                let tables = joined.return_players(lent);
                seat.region_mut()
                    .expect("还没拼的岛坐在自己的座位上")
                    .take_back_players(tables, self.shift);
            }
            seat.joined = absorb_slot(joined, seat.slot).map(Box::new);
            seat.visited = true;
            if seat.joined.is_some() {
                seat.bounds = OnceCell::from(None);
                home.bounds = OnceCell::new();
            }
        }
        self.located.get_mut().clear();
        let owners = plugin_owners(
            self.seats[here.first..here.end]
                .iter()
                .filter_map(|seat| seat.joined.as_deref()),
        );
        if let Some(region) = self.seats[here.home].region_mut() {
            bind_joined(region, owners);
        }
        self.joining += began.elapsed();
    }

    /// 帽子回家，列出各维度要还的东西。 / Bring the hats home and list what to give back.
    fn leave(mut self) -> (Vec<Left>, Visited) {
        for dim in DimId::ALL {
            self.go_home(dim);
        }
        for seat in self.seats.iter_mut().filter(|seat| seat.hooked) {
            // 拼进家的岛拆回去时会重新接上自己的桥。
            // An island joined into home gets its own bridge back when it is split off.
            if let Some(region) = seat.region_mut() {
                crate::plugin::bind_entities(region);
            }
        }
        let visited = Visited {
            islands: self
                .seats
                .iter()
                .filter(|seat| seat.visited)
                .map(|seat| seat.id)
                .collect(),
            joined: self
                .seats
                .iter()
                .filter(|seat| seat.joined.is_some())
                .count(),
            joining: self.joining,
            dividing: Duration::ZERO,
            everything: self.everything,
        };
        let mut left: Vec<Left> = self
            .dims
            .iter()
            .flatten()
            .map(|seats| Left {
                home: self.seats[seats.home].id,
                lent: Gathered(Vec::new()),
                joined: Unified(Vec::new()),
            })
            .collect();
        for seat in self.seats {
            let Some(dim) = left
                .iter_mut()
                .find(|left| dim_of(left.home) == dim_of(seat.id))
            else {
                continue;
            };
            if let Some(joined) = seat.joined {
                dim.joined.0.push(*joined);
            } else if !seat.lent.is_empty() {
                dim.lent.0.push((seat.id, seat.lent));
            }
        }
        (left, visited)
    }
}

impl Islands {
    /// 主控执行一条命令时，每个维度的家：发起人的维度是 `into`，别的维度取编号最小的停放着的
    /// 岛。按编号升序。
    ///
    /// Each dimension's home while the master runs a command: `into` for the sender's
    /// dimension, the lowest parked island elsewhere. By ascending id.
    pub(super) fn command_homes(&self, into: RegionId) -> Vec<RegionId> {
        let dim = dim_of(into);
        let mut homes = vec![into];
        for other in DimId::ALL.into_iter().filter(|&other| other != dim) {
            homes.extend(
                self.slots
                    .range(super::ids_of(other))
                    .find(|(_, slot)| slot.is_home())
                    .map(|(&id, _)| id),
            );
        }
        homes.sort_unstable();
        homes
    }

    /// 在坐着的全部岛上执行 `work`，做完各归各位（见模块说明）。全部岛都要停放着。
    ///
    /// Run `work` on every seated island and put everything back (see the module docs).
    /// Every island must be parked.
    pub(crate) fn with_seats<R>(
        &mut self,
        into: RegionId,
        work: impl FnOnce(&mut CommandWorld<'_>) -> R,
    ) -> (R, Visited) {
        assert!(self.all_parked(), "要看全部岛的命令等全部岛停放");
        #[cfg(test)]
        let _broken = super::Broken::enter(self.borrow_break);
        let homes = self.command_homes(into);
        #[cfg_attr(not(test), allow(unused_mut))]
        let mut lend = !broken(BorrowBreak::MissPlayers);
        #[cfg(test)]
        {
            lend &= !self.lend_nothing;
        }
        let lent = if lend {
            homes.iter().map(|&home| self.gather_dim(home)).collect()
        } else {
            Vec::new()
        };
        let shift = self.lend_shift();
        let (out, left, mut visited) = {
            let seats = Seats::new(&mut self.slots, &homes, lent, shift);
            let mut world = CommandWorld::seated(seats, dim_of(into));
            let out = work(&mut world);
            let (left, visited) = world.leave_seats().leave();
            (out, left, visited)
        };
        let dividing = Instant::now();
        for dim in left {
            self.scatter(dim.home, dim.lent);
            self.divide(dim.home, dim.joined);
        }
        visited.dividing = dividing.elapsed();
        #[cfg(test)]
        {
            self.unified += usize::from(visited.joined > 0);
        }
        (out, visited)
    }
}
