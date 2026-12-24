//! 命令看到的世界：三个维度各一份 `Region`，解引用到当前维度（多维度设计稿第 10 节）。
//!
//! 命令的动作拿 `&mut CommandWorld`。绝大多数命令只碰当前维度，它们往下传 `region` 的地方
//! 靠自动解引用照旧编译；真正要看别的维度的（选择器、`/execute` 的链、`/tp`、`/clone`、
//! 反馈）显式用 [`CommandWorld::region_mut`] / [`CommandWorld::with_dim`]。
//!
//! 岛上和只有一个岛时只有一份（[`CommandWorld::single`]）；主控执行命令时每个维度各借一份
//! （这个维度涉及的岛拼成的），玩家借到各自维度的那份里。没有岛的维度一个区块都没加载：
//! 换到那里时用一份空的 `Region` 兜底，和官方在未加载的区块上执行一样，写进去的东西随这份
//! 空 `Region` 一起丢掉。
//!
//! 要看全部岛的命令（[`CommandWorld::seated`]）先不拼岛：一个维度的那一份是戴着帽子的岛
//! （玩家、随机源、全局快照都在上面），别的岛坐在旁边（[`crate::island::Seats`]）。只看不动的用
//! [`Dims::grounds`]、[`Dims::holder`]、[`Dims::ground`]；要在一个实体、一个位置、
//! 一个盒那里动手，先用 [`CommandWorld::region_of`]、[`CommandWorld::region_around`]、
//! [`CommandWorld::stand_at`]、[`CommandWorld::stand_on`] 站过去。
//!
//! The world a command sees: one `Region` per dimension, dereferencing to the current
//! one (dimension design section 10). Command actions take `&mut CommandWorld`; most
//! only touch the current dimension and keep compiling through auto-deref, while the few
//! that look elsewhere (selectors, the `/execute` chain, `/tp`, `/clone`, feedback) use
//! [`CommandWorld::region_mut`] / [`CommandWorld::with_dim`] explicitly. On an island, or
//! with a single island, there is one region ([`CommandWorld::single`]); the master lends
//! one per dimension with every player in their own dimension's share. A dimension with
//! no island has nothing loaded: switching there uses a blank `Region`, like running on
//! unloaded chunks in vanilla, and whatever is written into it is dropped with it.
//!
//! A command that must see every island ([`CommandWorld::seated`]) joins none up front: a
//! dimension's share is the island wearing the hat (players, random sources and the global
//! snapshot are on it) and the others sit beside it ([`crate::island::Seats`]). Looking uses
//! [`Dims::grounds`], [`Dims::holder`] and [`Dims::ground`]; to act on an entity, a
//! position or a box, first stand there with [`CommandWorld::region_of`],
//! [`CommandWorld::region_around`], [`CommandWorld::stand_at`] or [`CommandWorld::stand_on`].

use std::{
    collections::{BTreeMap, BTreeSet},
    ops::{Deref, DerefMut},
};

use mc_bamboo_blocks::block_hooks::Blame;
use mc_bamboo_core::{BlockPos, DimId, Vec3};
use mc_bamboo_protocol::text::Component;

use crate::{
    command::select::Target,
    inbound::PlayerId,
    island::{self, BorrowBreak, Seats},
    links::FanOut,
    region::Region,
};

/// 一个维度的那一份。
///
/// One dimension's share.
enum Slot<'a> {
    /// 借来的岛（或拼好的几个岛）。
    ///
    /// A borrowed island (or several joined).
    Lent(&'a mut Region),
    /// 这个维度的岛都坐着（[`CommandWorld::seats`]）：戴着帽子的那个就是这一份。
    ///
    /// The dimension's islands are seated ([`CommandWorld::seats`]); the one wearing the hat
    /// is this share.
    Seated,
    /// 这个维度没有岛：命令换过来时临时建的空 `Region`。
    ///
    /// The dimension has no island: a blank `Region` made when a command switched here.
    Blank(Box<Region>),
    Absent,
}

fn share<'r>(
    slots: &'r [Slot<'_>; DimId::COUNT],
    seats: Option<&'r Seats<'_>>,
    dim: DimId,
) -> Option<&'r Region> {
    match &slots[dim.index()] {
        Slot::Lent(region) => Some(region),
        Slot::Seated => seats.and_then(|seats| seats.worn(dim)),
        Slot::Blank(region) => Some(region),
        Slot::Absent => None,
    }
}

/// 命令看到的三个维度（见模块说明）。
///
/// The three dimensions a command sees (see the module docs).
pub(crate) struct CommandWorld<'a> {
    slots: [Slot<'a>; DimId::COUNT],
    /// 全部岛都借来、谁也没拼时有（见模块说明）。
    ///
    /// Present when every island is lent and none joined (see the module docs).
    seats: Option<Box<Seats<'a>>>,
    current: DimId,
    /// 借进来、却不在自己维度那一份里的玩家真正所在的维度：只拼了一份、全部玩家都借进来时
    /// （只碰玩家的命令），以及合池期间（[`Self::pooled`]）。限定世界的选择器按它筛。
    ///
    /// The real dimension of players lent into a share that is not their own: when a single
    /// share holds every player (player-only commands) and while pooled
    /// ([`Self::pooled`]). World-limited selectors filter by it.
    foreign: BTreeMap<PlayerId, DimId>,
    /// 主控在收集给别的维度、不在主控手里的岛的投递时有（见 `World::on_master_world`）。
    ///
    /// Present while the master collects deliveries for other dimensions and for islands
    /// away from it (see `World::on_master_world`).
    collect: Option<Collect>,
}

/// 收集中的投递。
///
/// Deliveries being collected.
struct Collect {
    /// 不在主控手里的岛上的玩家。
    ///
    /// Players on islands away from the master.
    away: BTreeSet<PlayerId>,
    /// 从各份取出来、还没交给别的维度的投递，带上取自哪个维度。
    ///
    /// Deliveries taken out of each share and not yet handed to the other dimensions,
    /// with the dimension they came from.
    pending: Vec<(DimId, Vec<FanOut>)>,
    /// 合池期间收集的投递：所有玩家都在场，只交给不在主控手里的岛。
    ///
    /// Deliveries collected while pooled: every player was present, so they only go to
    /// the islands away from the master.
    away_only: Vec<FanOut>,
}

impl<'a> CommandWorld<'a> {
    /// 只有一份 `Region`：岛上执行、只有一个岛、测试。当前维度就是它的维度。
    ///
    /// A single `Region`: on an island, with one island, in tests. The current dimension
    /// is its own.
    pub(crate) fn single(region: &'a mut Region) -> Self {
        let current = region.dim;
        let mut slots = [Slot::Absent, Slot::Absent, Slot::Absent];
        slots[current.index()] = Slot::Lent(region);
        Self {
            slots,
            seats: None,
            current,
            foreign: BTreeMap::new(),
            collect: None,
        }
    }

    /// 同 [`Self::single`]，但借进来的玩家里有别的维度的：`foreign` 是他们真正所在的维度。
    ///
    /// Like [`Self::single`], with players of other dimensions lent in: `foreign` holds
    /// their real dimensions.
    pub(crate) fn single_with_foreign(
        region: &'a mut Region,
        foreign: BTreeMap<PlayerId, DimId>,
    ) -> Self {
        let mut world = Self::single(region);
        world.foreign = foreign;
        world
    }

    /// 主控借来的几份，每个维度至多一份；`current` 那一份一定要有。
    ///
    /// The shares the master lent, at most one per dimension; `current` must be present.
    pub(crate) fn lent(regions: impl IntoIterator<Item = &'a mut Region>, current: DimId) -> Self {
        let mut slots = [Slot::Absent, Slot::Absent, Slot::Absent];
        for region in regions {
            let index = region.dim.index();
            debug_assert!(
                matches!(slots[index], Slot::Absent),
                "一个维度只借一份 Region"
            );
            slots[index] = Slot::Lent(region);
        }
        assert!(
            !matches!(slots[current.index()], Slot::Absent),
            "当前维度一定借到了"
        );
        Self {
            slots,
            seats: None,
            current,
            foreign: BTreeMap::new(),
            collect: None,
        }
    }

    /// 主控借来的全部岛，谁也没拼（见模块说明）。
    ///
    /// Every island the master lent, none joined (see the module docs).
    pub(crate) fn seated(seats: Seats<'a>, current: DimId) -> Self {
        let slot = |dim| {
            if seats.has(dim) {
                Slot::Seated
            } else {
                Slot::Absent
            }
        };
        let slots = DimId::ALL.map(slot);
        assert!(seats.has(current), "当前维度一定借到了");
        Self {
            slots,
            seats: Some(Box::new(seats)),
            current,
            foreign: BTreeMap::new(),
            collect: None,
        }
    }

    /// 做完了，把座位交还给主控（[`crate::island::Islands::with_seats`]）。
    ///
    /// Done: hand the seats back to the master ([`crate::island::Islands::with_seats`]).
    pub(crate) fn leave_seats(&mut self) -> Seats<'a> {
        for slot in &mut self.slots {
            if matches!(slot, Slot::Seated) {
                *slot = Slot::Absent;
            }
        }
        *self.seats.take().expect("坐着的世界才交还座位")
    }

    fn share(&self, dim: DimId) -> Option<&Region> {
        share(&self.slots, self.seats.as_deref(), dim)
    }

    /// `work` 里写的方块都算 `who` 改的，不管写在哪个岛、哪个维度：账各岛一本，换到别的岛上动手时
    /// 不会跟着走。没装插件时没有账。
    ///
    /// Blocks written within `work` are `who`'s doing on whichever island and in whichever
    /// dimension: every island keeps its own record and it does not follow the command to another
    /// island. Without plugins there is no record.
    pub(crate) fn done_by<T>(&mut self, who: Blame, work: impl FnOnce(&mut Self) -> T) -> T {
        if self.here().plugins.is_none() {
            return work(self);
        }
        self.blame_everywhere(who);
        let out = work(self);
        self.blame_everywhere(Blame::default());
        out
    }

    fn blame_everywhere(&mut self, who: Blame) {
        for region in self.seats.iter_mut().flat_map(|seats| seats.regions_mut()) {
            region.block_changes.blame(who);
        }
        for slot in &mut self.slots {
            if let Slot::Lent(region) = slot {
                region.block_changes.blame(who);
            }
        }
    }

    /// 当前维度（官方 `CommandSourceStack.getLevel()`）。
    ///
    /// The current dimension (official `CommandSourceStack.getLevel()`).
    pub(crate) fn current(&self) -> DimId {
        self.current
    }

    /// 这个维度有没有借到 `Region`（空的兜底不算）。
    ///
    /// Whether this dimension has a lent `Region` (a blank stand-in does not count).
    pub(crate) fn has(&self, dim: DimId) -> bool {
        matches!(self.slots[dim.index()], Slot::Lent(_) | Slot::Seated)
    }

    /// 借到的维度，按 主世界 → 下界 → 末地（官方 `MinecraftServer.getAllLevels()` 的顺序）。
    ///
    /// The lent dimensions, overworld → nether → end (the order of official
    /// `MinecraftServer.getAllLevels()`).
    pub(crate) fn dims(&self) -> impl Iterator<Item = DimId> + '_ {
        DimId::ALL.into_iter().filter(|&dim| self.has(dim))
    }

    /// 某个维度的那一份（空的兜底也算）。
    ///
    /// One dimension's share (a blank stand-in counts).
    pub(crate) fn region_mut(&mut self, dim: DimId) -> Option<&mut Region> {
        match &mut self.slots[dim.index()] {
            Slot::Lent(region) => Some(region),
            Slot::Seated => self.seats.as_mut()?.worn_mut(dim),
            Slot::Blank(region) => Some(region),
            Slot::Absent => None,
        }
    }

    /// 某个维度的那一份；没有就照当前那份建一份空的（见模块说明）。
    ///
    /// One dimension's share, making a blank one like the current share when there is
    /// none (see the module docs).
    pub(crate) fn region_or_blank(&mut self, dim: DimId) -> &mut Region {
        if matches!(self.slots[dim.index()], Slot::Absent) {
            let mut blank = self.blank_like_current(dim);
            if let Some(collect) = &self.collect {
                // 空的这一份没有玩家：别的维度的玩家、不在主控手里的岛上的玩家都不在场。
                // The blank share holds no player: everyone else is absent from it.
                let mut absent = collect.away.clone();
                for region in self.shares() {
                    absent.extend(region.players.keys().copied());
                }
                blank.links.begin_fan_out(absent);
            }
            self.slots[dim.index()] = Slot::Blank(Box::new(blank));
        }
        self.region_mut(dim).expect("上面刚补上")
    }

    /// 两个维度的那两份同时可写（`/clone from … to …`）：同一个维度时第二个是 `None`。两个
    /// 维度都要先有一份（[`Self::region_or_blank`]）。
    ///
    /// Two dimensions' shares writable at once (`/clone from … to …`); the second is
    /// `None` for the same dimension. Both need a share first ([`Self::region_or_blank`]).
    pub(crate) fn pair_mut(&mut self, a: DimId, b: DimId) -> (&mut Region, Option<&mut Region>) {
        if a == b {
            return (self.region_mut(a).expect("先补上了"), None);
        }
        let (mut first, mut second) = match &mut self.seats {
            Some(seats) => seats.worn_pair_mut(a, b),
            None => (None, None),
        };
        for (index, slot) in self.slots.iter_mut().enumerate() {
            let region = match slot {
                Slot::Lent(region) => &mut **region,
                Slot::Blank(region) => &mut **region,
                Slot::Seated | Slot::Absent => continue,
            };
            if index == a.index() {
                first = Some(region);
            } else if index == b.index() {
                second = Some(region);
            }
        }
        (first.expect("先补上了"), Some(second.expect("先补上了")))
    }

    /// 在维度 `dim` 里执行 `work`（官方 `CommandSourceStack.withLevel`），做完换回来。
    ///
    /// Run `work` in dimension `dim` (official `CommandSourceStack.withLevel`) and
    /// switch back afterwards.
    pub(crate) fn with_dim<T>(&mut self, dim: DimId, work: impl FnOnce(&mut Self) -> T) -> T {
        if dim == self.current || broken(DimBreak::NoSwitch) {
            return work(self);
        }
        self.region_or_blank(dim);
        self.share_snapshot(self.current, dim);
        let before = std::mem::replace(&mut self.current, dim);
        let out = work(self);
        self.share_snapshot(dim, before);
        self.current = before;
        out
    }

    /// 换维度时把全局快照里命令会改的几份（计分板、命令存储、游戏规则，都是写时复制的
    /// 引用）从 `from` 那一份抄给 `to` 那一份：同一条命令里前面的写，换到别的维度以后也读得到。
    /// 快照里按维度投影的部分（世界边界、生成配置）不动。
    ///
    /// On a switch, copy the snapshot parts commands change (scoreboard, command storage,
    /// game rules; all copy-on-write references) from `from`'s share to `to`'s, so earlier
    /// writes of the same command stay visible in the other dimension. The per-dimension
    /// parts of the snapshot (world border, generation config) stay.
    fn share_snapshot(&mut self, from: DimId, to: DimId) {
        let Some(source) = self.share(from) else {
            return;
        };
        let scoreboard = std::sync::Arc::clone(&source.global.scoreboard);
        let storage = source.global.command_storage.clone();
        let rules = std::sync::Arc::clone(&source.global.rules);
        if let Some(target) = self.region_mut(to) {
            target
                .entities
                .track_score_removals(scoreboard.tracks_removals());
            target.global.scoreboard = scoreboard;
            target.global.command_storage = storage;
            target.global.rules = rules;
        }
    }

    /// 这个目标（玩家或实体）真正所在的维度：借到别的维度那一份里的玩家按他自己的维度算。
    ///
    /// The dimension this target (player or entity) is really in: a player lent into
    /// another dimension's share counts in their own dimension.
    pub(crate) fn dim_of(&self, target: Target) -> Option<DimId> {
        if let Target::Player(id) = target
            && let Some(&dim) = self.foreign.get(&id)
        {
            return Some(dim);
        }
        self.holder_dim(target)
    }

    /// 拿着这个目标的那一份的维度；先看当前维度。
    ///
    /// The dimension of the share holding this target, the current one first.
    fn holder_dim(&self, target: Target) -> Option<DimId> {
        if let (Some(seats), Target::World(uid)) = (&self.seats, target)
            && let Some(at) = seats.find(uid)
        {
            return Some(seats.dim_at(at));
        }
        std::iter::once(self.current)
            .chain(DimId::ALL)
            .find(|&dim| self.share(dim).is_some_and(|region| holds(region, target)))
    }

    /// 拿着这个目标的那一份；哪一份都没有时是当前那份（调用方照旧在当前维度里找不到它）。
    /// 坐着的时候，实体在哪个岛上就先站到那个岛上；玩家一直跟着帽子，要他脚下的地用
    /// [`Self::region_around`]。
    ///
    /// The share holding this target; the current share when none does (the caller then
    /// fails to find it there, as before). When seated this first stands on the island the
    /// entity is on; players always travel with the hat, and [`Self::region_around`] gives the
    /// ground under them.
    pub(crate) fn region_of(&mut self, target: Target) -> &mut Region {
        let dim = if broken(DimBreak::NoRoute) {
            self.current
        } else {
            if let (Some(seats), Target::World(uid)) = (&self.seats, target)
                && let Some(at) = seats.find(uid)
                && !island::broken(BorrowBreak::MissEffect)
            {
                self.stand(seats.dim_at(at), &[at]);
            }
            self.holder_dim(target).unwrap_or(self.current)
        };
        self.region_mut(dim).expect("刚找到")
    }

    /// 同 [`Self::region_of`]，并且站到他脚下的地上：玩家死亡、掉东西、读脚下的方块要的是他
    /// 所在的岛。他站的地方哪个岛都没加载时在家（和全部岛拼成一个时一样，那里什么都没有）。
    ///
    /// Like [`Self::region_of`], standing on the ground under the target: a player dying,
    /// dropping things or reading the block below needs the island they are on. Where no
    /// island has loaded their position this is home (as when every island is joined, nothing
    /// is there).
    pub(crate) fn region_around(&mut self, target: Target) -> &mut Region {
        if self.seats.is_some() {
            let dim = self.dim_of(target).unwrap_or(self.current);
            self.stand_among(dim, &[target], &[]);
        }
        self.region_of(target)
    }

    /// 拿着这个实体的地的号码（[`Dims::grounds`] 的那个），给 [`Self::stand_ground`] 用。
    /// The number of the ground holding this entity (the one in [`Dims::grounds`]), for
    /// [`Self::stand_ground`].
    pub(crate) fn ground_of(&self, target: Target) -> usize {
        match (&self.seats, target) {
            (Some(seats), Target::World(uid)) => seats.find(uid).unwrap_or(0),
            _ => 0,
        }
    }

    /// 站到维度 `dim` 的这块地上（[`Self::ground_of`] 给的号码）。
    /// Stand on this ground of dimension `dim` (a number from [`Self::ground_of`]).
    pub(crate) fn stand_ground(&mut self, dim: DimId, ground: usize) -> Option<&mut Region> {
        self.stand(dim, &[ground]);
        self.region_mut(dim)
    }

    /// 把目标挪到 `to` 之前站好（`/tp`、`/data` 改 `Pos`）：落点在它自己那块地里就站那里，
    /// 落到别处就把两边拼起来，由拆岛时按落点决定它归谁。返回拿着它的那一份。
    ///
    /// Stand before moving a target to `to` (`/tp`, `/data` changing `Pos`): on its own ground
    /// when it stays there; otherwise both sides are joined and the split decides by the
    /// landing chunk whose it is. Returns the share holding it.
    pub(crate) fn stand_to_move(&mut self, target: Target, to: Vec3) -> &mut Region {
        if let (Some(seats), Target::World(uid)) = (&self.seats, target)
            && let Some(at) = seats.find(uid)
        {
            let (dim, pos) = (seats.dim_at(at), BlockPos::containing(to));
            let mut found = vec![at];
            if !seats.region_at(at).chunks.is_loaded(pos.chunk())
                && !island::broken(BorrowBreak::MissDestination)
            {
                seats.place(dim, pos, &mut found);
            }
            self.stand(dim, &found);
        }
        let region = self.region_of(target);
        await_ground(region, target, to);
        region
    }

    /// 站到一个新实体要待的位置上（`/summon`、掉落物）：哪个岛加载了那里就站到哪个岛，都没
    /// 加载就在家。
    ///
    /// Stand where a new entity will be (`/summon`, drops): on the island with that spot loaded,
    /// home when none has it.
    pub(crate) fn stand_to_place(&mut self, dim: DimId, pos: BlockPos) {
        if let Some(seats) = &self.seats {
            let mut found = Vec::new();
            seats.place(dim, pos, &mut found);
            self.stand(dim, &found);
        }
    }

    /// 命令做完以后：新生成的实体有落在自己那块地外面的，把牵涉到的岛拼起来，由拆岛时按位置
    /// 分（和全部岛拼成一个时一样）；哪个岛都没加载那里的记下来，等那个区块在哪个岛上再交
    /// 过去。平常一个都没有。
    ///
    /// Once the command is done: when an entity it spawned ended up off its ground, join the
    /// islands involved so the split sorts it by position (as when every island is joined);
    /// where no island is loaded, note it for whichever island gets that chunk later. Normally
    /// there is none.
    pub(crate) fn gather_strays(&mut self) {
        for dim in DimId::ALL {
            let found = match &self.seats {
                Some(seats) if !island::broken(BorrowBreak::MissStrays) => seats.strays(dim),
                _ => Vec::new(),
            };
            if !found.is_empty() {
                self.stand(dim, &found);
            }
            match &mut self.seats {
                Some(seats) => seats.visited_mut(dim).for_each(note_strays),
                None => self.region_mut(dim).into_iter().for_each(note_strays),
            }
        }
    }

    /// 一件事同时要维度 `dim` 里这些目标（他们自己和脚下的地）和这些方块盒时，站到它们所在的
    /// 岛上：都在一个岛就把帽子换过去，分在几个岛就拼起来，哪个岛都不沾就回家。别的维度里的
    /// 目标不管。没坐着时什么都不做。
    ///
    /// Stand where one action needs all of these targets of dimension `dim` (themselves and
    /// the ground under them) and these block boxes: a single island gets the hat, several are
    /// joined, none means home. Targets in other dimensions are ignored. Does nothing unless
    /// seated.
    pub(crate) fn stand_among(
        &mut self,
        dim: DimId,
        targets: &[Target],
        boxes: &[(BlockPos, BlockPos)],
    ) {
        if let Some(found) = self.among(dim, targets, boxes) {
            self.stand(dim, &found);
        }
    }

    /// 同 [`Self::stand_among`]，目标之间要连上骑乘关系：玩家记在哪个岛上，那个岛也要。刚被传送
    /// 过来的人脚下是这里，做完却还给原来的岛，载具就留在了别处。
    ///
    /// Like [`Self::stand_among`] for targets about to ride one another: the island a player is
    /// counted on is needed too. Someone teleported here a moment ago stands here but goes back
    /// to their old island afterwards, leaving the vehicle elsewhere.
    pub(crate) fn stand_to_ride(&mut self, dim: DimId, targets: &[Target]) {
        let Some(mut found) = self.among(dim, targets, &[]) else {
            return;
        };
        if let Some(seats) = &self.seats
            && !island::broken(BorrowBreak::MissCandidatePlayer)
        {
            for &target in targets {
                if let Target::Player(id) = target
                    && self.dim_of(target) == Some(dim)
                    && let Some(at) = seats.owner_of(dim, id)
                {
                    seats.add(at, &mut found);
                }
            }
        }
        self.stand(dim, &found);
    }

    /// [`Self::stand_among`] 要的座位；没坐着时是 `None`。
    /// The seats [`Self::stand_among`] needs; `None` unless seated.
    fn among(
        &self,
        dim: DimId,
        targets: &[Target],
        boxes: &[(BlockPos, BlockPos)],
    ) -> Option<Vec<usize>> {
        let seats = self.seats.as_ref()?;
        let mut found = Vec::new();
        for &target in targets {
            if self.dim_of(target) != Some(dim) {
                continue;
            }
            let mut on = |uid| {
                let at = seats.find(uid)?;
                seats.add(at, &mut found);
                let public = seats.region_at(at).entities.public_at(uid)?;
                Some(public.position)
            };
            let position = match target {
                Target::Player(_) if island::broken(BorrowBreak::MissCandidatePlayer) => None,
                // 骑着的东西也要：下车、死亡都会动它。
                // What they ride counts too: dismounting and dying act on it.
                Target::Player(id) => self
                    .shares()
                    .find_map(|region| region.players.get(&id))
                    .map(|player| {
                        player.riding.vehicle.map(&mut on);
                        player.position()
                    }),
                Target::World(uid) => on(uid),
            };
            if let Some(position) = position {
                seats.place(dim, BlockPos::containing(position), &mut found);
            }
        }
        if !island::broken(BorrowBreak::MissIsland) {
            for &(from, to) in boxes {
                seats.around(dim, from, to, &mut found);
            }
        }
        Some(found)
    }

    /// 站到方块盒 `from`–`to` 碰得到的岛上（盒外扩两个区块，见 [`Seats::around`]）：一个岛就把
    /// 帽子换过去，几个岛就把它们拼起来，一个都没有就回家。没坐着时什么都不做。
    ///
    /// Stand on the islands the block box `from`–`to` reaches (grown by two chunks, see
    /// [`Seats::around`]): one island gets the hat, several are joined, none means home. Does
    /// nothing unless seated.
    pub(crate) fn stand_on(&mut self, dim: DimId, from: BlockPos, to: BlockPos) {
        self.stand_among(dim, &[], &[(from, to)]);
    }

    /// 站到一个位置上，见 [`Self::stand_on`]。
    ///
    /// Stand at a position; see [`Self::stand_on`].
    pub(crate) fn stand_at(&mut self, dim: DimId, pos: BlockPos) {
        self.stand_on(dim, pos, pos);
    }

    /// 站到这几个座位上。 / Stand on these seats.
    fn stand(&mut self, dim: DimId, seats: &[usize]) {
        let Some(all) = &mut self.seats else {
            return;
        };
        match seats {
            [] => all.go_home(dim),
            &[one] => all.wear(one),
            many => {
                all.go_home(dim);
                if all.apart(dim, many) {
                    self.join(dim, many);
                }
            }
        }
    }

    /// 把这几个岛拼进家。收集投递和信箱都要先停下来：链路在岛之间搬不能开着它们。
    ///
    /// Join these islands into home. Collecting and the mailbox pause meanwhile: links cannot
    /// move between islands with either open.
    fn join(&mut self, dim: DimId, seats: &[usize]) {
        let paused = self.pause_mailboxes();
        self.stop_fan_out();
        if let Some(all) = &mut self.seats {
            all.join(dim, seats);
        }
        self.start_fan_out();
        self.resume_mailboxes(paused);
    }

    /// 搬链路、停下收集之前关上各份的信箱（[`crate::links::Links::pause_mailbox`]），投进去的先
    /// 写掉，里面的投递还来得及收集。预演的那一段不能写，留着。
    ///
    /// Close every share's mailbox ([`crate::links::Links::pause_mailbox`]) before links move or
    /// collecting stops: what was posted is written first, and deliveries among it are still
    /// collected. A preview's packets must not be written and stay.
    fn pause_mailboxes(&mut self) -> Vec<(DimId, usize)> {
        let mut paused = Vec::new();
        for dim in DimId::ALL {
            if let Some(region) = self.region_mut(dim)
                && !region.links.muted()
            {
                paused.push((dim, region.links.pause_mailbox()));
            }
        }
        paused
    }

    /// 见 [`Self::pause_mailboxes`]。 / See [`Self::pause_mailboxes`].
    fn resume_mailboxes(&mut self, paused: Vec<(DimId, usize)>) {
        for (dim, depth) in paused {
            if let Some(region) = self.region_mut(dim) {
                region.links.resume_mailbox(depth);
            }
        }
    }

    /// 把全部岛都拼起来：说不清要碰哪些岛的命令用，之后和整个世界一个岛时完全一样。
    ///
    /// Join every island, for commands whose reach is unknown; from here on it is exactly one
    /// island.
    pub(crate) fn join_everything(&mut self) {
        for dim in DimId::ALL {
            let Some(all) = &mut self.seats else {
                return;
            };
            all.mark_everything();
            let seats = all.all_of(dim);
            all.go_home(dim);
            if all.apart(dim, &seats) {
                self.join(dim, &seats);
            }
        }
    }

    /// 帽子回家：只碰玩家和全局状态的命令在发起人的岛上做。
    ///
    /// Bring the hats home: commands that only touch players and global state run on the
    /// sender's island.
    pub(crate) fn go_home(&mut self) {
        if let Some(all) = &mut self.seats {
            for dim in DimId::ALL {
                all.go_home(dim);
            }
        }
    }

    /// 谁也没拼、帽子在换来换去的那种世界（[`Self::seated`]）。
    ///
    /// Whether this is the kind of world where nothing is joined and the hat moves
    /// ([`Self::seated`]).
    pub(crate) fn is_seated(&self) -> bool {
        self.seats.is_some()
    }

    /// 开始收集投递（主控上、维度不止一份时）：每一份都把别的份里的玩家和 `away`（不在主控
    /// 手里的岛上的玩家）当成不在场。
    ///
    /// Start collecting deliveries (on the master, with more than one share): every share
    /// treats the players of the other shares and `away` (players on islands away from
    /// the master) as absent.
    pub(crate) fn begin_collecting(&mut self, away: BTreeSet<PlayerId>) {
        self.collect = Some(Collect {
            away,
            pending: Vec::new(),
            away_only: Vec::new(),
        });
        self.start_fan_out();
    }

    /// 结束收集：每一份收集到的投递交给别的每一份当场执行；返回全部投递，给不在主控手里
    /// 的岛照抄。
    ///
    /// Stop collecting: each share's deliveries run at once on every other share; returns
    /// all of them for the islands away from the master.
    pub(crate) fn finish_collecting(&mut self) -> Vec<FanOut> {
        self.stop_fan_out();
        let Some(collect) = self.collect.take() else {
            return Vec::new();
        };
        for (from, items) in &collect.pending {
            for dim in DimId::ALL {
                if dim == *from {
                    continue;
                }
                if let Some(region) = self.region_mut(dim) {
                    for item in items {
                        deliver(region, item);
                    }
                }
            }
        }
        collect
            .pending
            .into_iter()
            .flat_map(|(_, items)| items)
            .chain(collect.away_only)
            .collect()
    }

    /// 每一份开始收集（见 [`Self::begin_collecting`]）。
    ///
    /// Every share starts collecting (see [`Self::begin_collecting`]).
    fn start_fan_out(&mut self) {
        let Some(collect) = &self.collect else {
            return;
        };
        let away = collect.away.clone();
        let shares = DimId::ALL.map(|dim| -> BTreeSet<PlayerId> {
            self.share(dim)
                .map(|region| region.players.keys().copied().collect())
                .unwrap_or_default()
        });
        for (index, dim) in DimId::ALL.into_iter().enumerate() {
            if let Some(region) = self.region_mut(dim) {
                let mut absent = away.clone();
                for (other, players) in shares.iter().enumerate() {
                    if other != index {
                        absent.extend(players.iter().copied());
                    }
                }
                region.links.begin_fan_out(absent);
            }
        }
    }

    /// 每一份停止收集，收到的投递记下来，等 [`Self::finish_collecting`] 交给别的份。
    ///
    /// Every share stops collecting; the deliveries are kept for
    /// [`Self::finish_collecting`] to hand to the other shares.
    fn stop_fan_out(&mut self) {
        if self.collect.is_none() {
            return;
        }
        for dim in DimId::ALL {
            if let Some(region) = self.region_mut(dim) {
                let items = region.links.end_fan_out();
                if !items.is_empty()
                    && let Some(collect) = &mut self.collect
                {
                    collect.pending.push((dim, items));
                }
            }
        }
    }

    /// 合池（只碰玩家的命令，`class::CommandScope::Players`）：执行 `work` 期间把别的维度那几
    /// 份里的玩家整套借进当前那一份，做完还回去。这些命令只看玩家身上的状态和链路，和以前
    /// 所有玩家都在一个岛上时一样；限定世界的选择器按 `foreign` 只认当前维度的玩家。只有一份
    /// 时什么都不做。
    ///
    /// Pool (player-only commands, `class::CommandScope::Players`): while `work` runs, the
    /// players of the other dimensions' shares are lent whole into the current share and
    /// given back afterwards. These commands only touch players' own state and links, as
    /// when every player was on one island; world-limited selectors keep only the current
    /// dimension's players through `foreign`. A no-op with a single share.
    pub(crate) fn pooled<T>(&mut self, work: impl FnOnce(&mut Self) -> T) -> T {
        let current = self.current;
        let others: Vec<DimId> = DimId::ALL
            .into_iter()
            .filter(|&dim| {
                dim != current
                    && self
                        .share(dim)
                        .is_some_and(|region| !region.players.is_empty())
            })
            .collect();
        if others.is_empty() || broken(DimBreak::NoPool) {
            return work(self);
        }
        let paused = self.pause_mailboxes();
        // 先把各份收集到的投递取出来：合池以后谁在场变了。
        // Take what each share collected first: who is present changes while pooled.
        self.stop_fan_out();
        let mut moved = Vec::new();
        for dim in others {
            let (tables, ids) = {
                let region = self.region_mut(dim).expect("上面查过");
                let ids: BTreeSet<PlayerId> = region.players.keys().copied().collect();
                (region.lend_players(&ids), ids)
            };
            self.foreign.extend(ids.iter().map(|&id| (id, dim)));
            let here = self.region_mut(current).expect("当前维度一定有一份");
            let views = here.take_players(tables, true);
            moved.push((dim, ids, views));
        }
        if let Some(collect) = &self.collect {
            let away = collect.away.clone();
            let here = self.region_mut(current).expect("当前维度一定有一份");
            here.links.begin_fan_out(away);
        }
        let out = work(self);
        self.go_home();
        if self.collect.is_some() {
            // 当前那一份收集到的只给不在主控手里的岛（别的维度的玩家这时都在场）；合池期间
            // 新建的空的那几份照常交给别的份。
            // What the current share collected only goes to islands away from the master
            // (the other dimensions' players were present); blank shares made while pooled
            // hand theirs to the other shares as usual.
            for dim in DimId::ALL {
                let Some(region) = self.region_mut(dim) else {
                    continue;
                };
                let items = region.links.end_fan_out();
                let collect = self.collect.as_mut().expect("上面查过");
                if dim == current {
                    collect.away_only.extend(items);
                } else if !items.is_empty() {
                    collect.pending.push((dim, items));
                }
            }
        }
        for (dim, ids, views) in moved {
            let tables = self
                .region_mut(current)
                .expect("当前维度一定有一份")
                .return_players(views);
            for id in &ids {
                self.foreign.remove(id);
            }
            self.region_mut(dim)
                .expect("借出去的那一份还在")
                .take_back_players(tables, true);
        }
        self.start_fan_out();
        self.resume_mailboxes(paused);
        out
    }

    /// 一份空的 `Region`：维度是 `dim`，规则、计分板这些全局快照照当前那份抄。
    ///
    /// A blank `Region` of dimension `dim` with the global snapshot (rules, scoreboard,
    /// ...) copied from the current share.
    fn blank_like_current(&self, dim: DimId) -> Region {
        let like: &Region = self;
        // 建一份空的 `Region` 要生成、编码模板区块，按毫秒算；岛上每刻跑的函数里
        // `execute in <没有岛的维度>` 每次都建太贵，用完的那一份留在这条线程上下次接着用
        // （见 `Drop`），只换上这次的全局快照、时钟和实体编号分配器。
        // Building a blank `Region` generates and encodes template chunks, in the
        // millisecond range; for `execute in <a dimension without islands>` inside a
        // function run every tick that is too costly, so the used one stays on this thread
        // for next time (see `Drop`), refreshed with this command's global snapshot, clock
        // and entity-id allocator.
        if let Some(mut blank) = BLANKS.with(|cache| cache.borrow_mut()[dim.index()].take()) {
            blank.global = like.global.clone();
            blank.broadcast_console_to_ops = like.broadcast_console_to_ops;
            blank.clock_millis = like.clock_millis;
            blank.tick = like.tick;
            blank.block_ticks.set_time(like.tick.game_time());
            blank.entities =
                mc_bamboo_blocks::entity::Entities::with_ids(like.entities.ids_handle().clone());
            blank.entities.set_dimension(dim);
            return *blank;
        }
        let mut blank = like.blank_like();
        crate::island::relabel_dimension(&mut blank, dim);
        blank
    }
}

thread_local! {
    /// 用过、还是空着的那几份空 `Region`，下标是维度（见 [`CommandWorld::region_or_blank`]）。
    ///
    /// Blank `Region`s used before and still empty, indexed by dimension (see
    /// [`CommandWorld::region_or_blank`]).
    static BLANKS: std::cell::RefCell<[Option<Box<Region>>; DimId::COUNT]> =
        const { std::cell::RefCell::new([None, None, None]) };
}

impl Drop for CommandWorld<'_> {
    /// 空的那一份还空着（命令没往里放实体、没加载区块）就留给下一条命令。
    ///
    /// A blank share that is still empty (the command put no entity there and loaded no
    /// chunk) is kept for the next command.
    fn drop(&mut self) {
        let mut said = Vec::new();
        for (index, slot) in self.slots.iter_mut().enumerate() {
            if !matches!(slot, Slot::Blank(_)) {
                continue;
            }
            let Slot::Blank(mut blank) = std::mem::replace(slot, Slot::Absent) else {
                continue;
            };
            said.append(&mut blank.links.take_for_others());
            let empty = blank.players.is_empty()
                && blank.entities.is_empty()
                && blank.chunks.loaded_count().unwrap_or(0) == 0
                && blank.block_changes.changed.is_empty();
            if empty {
                BLANKS.with(|cache| cache.borrow_mut()[index] = Some(blank));
            }
        }
        // 在空的那一份里说给全服听的，由真正的岛带回去。
        // What was said to the whole server from a blank share goes back with a real island.
        if !said.is_empty()
            && let Some(region) = self.region_mut(self.current)
        {
            region.links.keep_for_others(said);
        }
    }
}

impl Deref for CommandWorld<'_> {
    type Target = Region;

    fn deref(&self) -> &Region {
        self.share(self.current).expect("当前维度一定有一份")
    }
}

impl DerefMut for CommandWorld<'_> {
    fn deref_mut(&mut self) -> &mut Region {
        self.region_mut(self.current).expect("当前维度一定有一份")
    }
}

impl AsMut<Region> for CommandWorld<'_> {
    fn as_mut(&mut self) -> &mut Region {
        self
    }
}

impl AsMut<Region> for Region {
    fn as_mut(&mut self) -> &mut Region {
        self
    }
}

/// 要把实体挪到 `to`、那里在拿着它的这块地上没加载时记下来：等那个区块在哪个岛上，主控就把它
/// 交过去（[`Region::entity_data_moves`]）。
///
/// Note an entity about to move to `to` when the ground holding it has not loaded that spot, so
/// the master hands it to whichever island has the chunk ([`Region::entity_data_moves`]).
fn await_ground(region: &mut Region, target: Target, to: Vec3) {
    if let Target::World(uid) = target
        && !region.chunks.is_loaded(BlockPos::containing(to).chunk())
    {
        region.entity_data_moves.insert(uid);
    }
}

/// 同 [`await_ground`]，看刚生成的实体。 / [`await_ground`] for the entities just spawned.
fn note_strays(region: &mut Region) {
    let off = |uid: &i32| {
        let entity = region.entities.public_at(*uid);
        entity.is_some_and(|entity| !region.chunks.is_loaded(entity.chunk_position()))
    };
    let strays: Vec<i32> = region.entities.new_entities().filter(off).collect();
    region.entity_data_moves.extend(strays);
}

/// 这一份里有没有这个目标。
///
/// Whether this share holds the target.
pub(crate) fn holds(region: &Region, target: Target) -> bool {
    match target {
        Target::Player(id) => region.players.contains_key(&id),
        Target::World(uid) => region.entities.public_at(uid).is_some(),
    }
}

/// 选择器、反馈、权限这些要看别的维度的地方用的视图：岛上是一份 `Region`，主控上是
/// [`CommandWorld`]。函数按它写成泛型，岛上和主控上走同一份代码。
///
/// The view used where other dimensions matter (selectors, feedback, permissions): a
/// single `Region` on an island, a [`CommandWorld`] on the master. Functions are generic
/// over it so both run the same code.
pub(crate) trait Dims {
    /// 当前维度那一份。
    ///
    /// The current dimension's share.
    fn here(&self) -> &Region;

    /// 当前维度那一份。
    ///
    /// The current dimension's share.
    fn here_mut(&mut self) -> &mut Region;

    /// 当前维度。
    ///
    /// The current dimension.
    fn here_dim(&self) -> DimId {
        self.here().dim
    }

    /// 每个维度的那一份，按 主世界 → 下界 → 末地（官方 `MinecraftServer.getAllLevels()`
    /// 的顺序）。玩家都在这里；实体要用 [`Self::grounds`] 看全。
    ///
    /// Every dimension's share, overworld → nether → end (the order of official
    /// `MinecraftServer.getAllLevels()`). Every player is here; entities need
    /// [`Self::grounds`] to be seen in full.
    fn shares(&self) -> impl Iterator<Item = &Region>;

    /// 一个维度里的每块地和它的号码：平常只有那一份；主控让全部岛坐着时（见模块说明）每个岛
    /// 一块，按岛编号升序，同一块地里的实体编号不会出现在别的地里。
    ///
    /// Every ground of a dimension with its number: normally just the share; one per island,
    /// by ascending island id, when the master seats every island (see the module docs). An
    /// entity is on exactly one of them.
    fn grounds(&self, dim: DimId) -> impl Iterator<Item = (usize, &Region)> {
        self.shares()
            .filter(move |region| region.dim == dim)
            .map(|region| (0, region))
    }

    /// 从维度 `dim` 里看出去的世界，见 [`Sight`]。
    /// The world seen from dimension `dim`; see [`Sight`].
    fn sight(&self, dim: DimId) -> Sight<'_>
    where
        Self: Sized,
    {
        Sight {
            hat: self
                .shares()
                .find(|region| region.dim == dim)
                .unwrap_or(self.here()),
            dim,
            grounds: self,
        }
    }

    /// 全部维度的每块地。 / Every ground of every dimension.
    fn all_grounds(&self) -> impl Iterator<Item = &Region> {
        DimId::ALL
            .into_iter()
            .flat_map(|dim| self.grounds(dim).map(|(_, region)| region))
    }

    /// 维度 `dim` 里方块盒 `from`–`to` 附近的地。 / The grounds near a block box of `dim`.
    fn grounds_near(&self, dim: DimId, from: BlockPos, to: BlockPos) -> Vec<&Region> {
        let _ = (from, to);
        self.grounds(dim).map(|(_, region)| region).collect()
    }

    /// 维度 `dim` 里那一格所在的地，只看不动：平常就是那个维度的那一份；全部岛坐着时是加载了
    /// 那一格的岛，那一格没加载时是紧挨着它的岛（读它旁边一格会读到那里），都没有就是那一份。
    /// 要在那里动手用 [`Self::ground_mut`]。
    ///
    /// The ground under that block of dimension `dim`, to look at only: normally the
    /// dimension's share. With every island seated it is the island with the block loaded, or
    /// the one right beside an unloaded block (reading its neighbour reads that island), or
    /// else the share. [`Self::ground_mut`] is for acting there.
    fn ground(&self, dim: DimId, pos: BlockPos) -> &Region;

    /// 站到当前维度那一格所在的地上动手（见 [`CommandWorld::stand_on`]）。
    ///
    /// Stand on the ground under that block of the current dimension to act there (see
    /// [`CommandWorld::stand_on`]).
    fn ground_mut(&mut self, pos: BlockPos) -> &mut Region {
        let _ = pos;
        self.here_mut()
    }

    /// 记下实体在几号地上，下次找它直接去那里。
    ///
    /// Remember which ground an entity is on, to look there first next time.
    fn note(&self, uid: i32, ground: usize) {
        let _ = (uid, ground);
    }

    /// 拿着这个目标的那一份，先看当前维度；都没有时是当前那份。
    ///
    /// The share holding this target, the current one first; the current share when
    /// none does.
    fn holder(&self, target: Target) -> &Region {
        let here = self.here();
        if holds(here, target) {
            return here;
        }
        self.shares()
            .find(|region| holds(region, target))
            .unwrap_or(here)
    }

    /// 拿着这个目标的那一份（可写）。
    ///
    /// The share holding this target, writable.
    fn holder_mut(&mut self, target: Target) -> &mut Region;

    /// 同 [`Self::holder_mut`]，接下来要把它挪到 `to`（见 [`CommandWorld::stand_to_move`]）。
    ///
    /// Like [`Self::holder_mut`], about to move it to `to` (see
    /// [`CommandWorld::stand_to_move`]).
    fn holder_to_move(&mut self, target: Target, to: Vec3) -> &mut Region {
        let region = self.holder_mut(target);
        await_ground(region, target, to);
        region
    }

    /// 玩家真正所在的维度：借到别的维度那一份里的（[`CommandWorld::pooled`]、只碰玩家的命令
    /// 全部借进一份时）按他自己的维度算。
    ///
    /// The dimension a player is really in: one lent into another dimension's share
    /// ([`CommandWorld::pooled`], or a player-only command lending everyone into one
    /// share) counts in their own dimension.
    fn player_dim(&self, id: PlayerId) -> DimId {
        self.holder(Target::Player(id)).dim
    }
}

/// [`Dims`] 里找地的那部分，做成 trait 对象给谓词求值用（见 [`Sight`]）。
///
/// The part of [`Dims`] that finds a ground, as a trait object for predicate evaluation (see
/// [`Sight`]).
pub(crate) trait Grounds {
    /// 见 [`Dims::ground`]。 / See [`Dims::ground`].
    fn under(&self, dim: DimId, pos: BlockPos) -> &Region;

    /// 见 [`Dims::holder`]。 / See [`Dims::holder`].
    fn holding(&self, target: Target) -> &Region;

    /// 维度 `dim` 里用这个 UUID 登记的实体。 / The entity of `dim` registered under this UUID.
    fn registered(&self, dim: DimId, uuid: &[u8; 16]) -> Option<i32>;

    /// 见 [`Dims::grounds_near`]。 / See [`Dims::grounds_near`].
    fn near(&self, dim: DimId, from: BlockPos, to: BlockPos) -> Vec<&Region>;

    /// 和 `hat` 同一个维度的别的地上的实体。
    /// The entities on the other grounds of `hat`'s dimension.
    fn elsewhere(&self, hat: &Region) -> Vec<&mc_bamboo_blocks::entity::Entities>;

    /// 以一名玩家为来源和接收者解析一段文本（`text::resolve`）。
    /// Resolve a text with one player as source and receiver (`text::resolve`).
    fn resolve_text(&self, id: PlayerId, text: &mc_bamboo_nbt::Tag) -> Component;
}

impl<W: Dims> Grounds for W {
    fn under(&self, dim: DimId, pos: BlockPos) -> &Region {
        self.ground(dim, pos)
    }

    fn holding(&self, target: Target) -> &Region {
        self.holder(target)
    }

    fn registered(&self, dim: DimId, uuid: &[u8; 16]) -> Option<i32> {
        self.grounds(dim)
            .find_map(|(_, region)| region.entities.registered_uid(uuid))
    }

    fn near(&self, dim: DimId, from: BlockPos, to: BlockPos) -> Vec<&Region> {
        self.grounds_near(dim, from, to)
    }

    fn elsewhere(&self, hat: &Region) -> Vec<&mc_bamboo_blocks::entity::Entities> {
        self.grounds(hat.dim)
            .filter(|(_, region)| !std::ptr::eq(*region, hat))
            .map(|(_, region)| &region.entities)
            .collect()
    }

    fn resolve_text(&self, id: PlayerId, text: &mc_bamboo_nbt::Tag) -> Component {
        // 来源就是这名玩家自己，和正在执行的命令把来源换成了谁无关。
        // The source is the player themself, whoever the running command put in charge.
        let source = super::source::original(self, id);
        super::source::with_override(id, source, || {
            super::text::resolve(&self.here().global.scoreboard, self, id, id, text, 0)
        })
    }
}

/// 谓词、数字提供器、物品修饰器求值时眼里的世界：玩家、计分板、天气、随机源这些跟着命令走，在
/// `hat` 那一份上；方块按位置、实体按编号从 `grounds` 找。平常都是同一份 `Region`；主控让全部岛
/// 坐着时，实体可能在没戴帽子的岛上。
///
/// The world as predicates, number providers and item modifiers see it: players, the
/// scoreboard, the weather and the random source follow the command and are on `hat`; blocks
/// are found in `grounds` by position and entities by id. Normally all of it is one `Region`;
/// with every island seated an entity may be on an island without the hat.
#[derive(Clone, Copy)]
pub(crate) struct Sight<'a> {
    pub(crate) hat: &'a Region,
    /// 求值所在的维度（官方 `LootParams.getLevel()`）。
    /// The dimension evaluated in (official `LootParams.getLevel()`).
    pub(crate) dim: DimId,
    pub(crate) grounds: &'a dyn Grounds,
}

impl<'a> Sight<'a> {
    pub(crate) fn under(self, pos: BlockPos) -> &'a Region {
        self.grounds.under(self.dim, pos)
    }
}

impl<'a> From<&'a Region> for Sight<'a> {
    fn from(region: &'a Region) -> Self {
        region.sight(region.dim)
    }
}

impl Dims for Region {
    fn here(&self) -> &Region {
        self
    }

    fn here_mut(&mut self) -> &mut Region {
        self
    }

    fn shares(&self) -> impl Iterator<Item = &Region> {
        std::iter::once(self)
    }

    fn holder_mut(&mut self, _target: Target) -> &mut Region {
        self
    }

    fn ground(&self, _dim: DimId, _pos: BlockPos) -> &Region {
        self
    }
}

impl Dims for CommandWorld<'_> {
    fn here(&self) -> &Region {
        self
    }

    fn here_mut(&mut self) -> &mut Region {
        self
    }

    fn here_dim(&self) -> DimId {
        self.current
    }

    fn shares(&self) -> impl Iterator<Item = &Region> {
        DimId::ALL.into_iter().filter_map(|dim| self.share(dim))
    }

    fn grounds(&self, dim: DimId) -> impl Iterator<Item = (usize, &Region)> {
        let seated = matches!(self.slots[dim.index()], Slot::Seated);
        let seats = self.seats.as_deref().filter(|_| seated);
        let share = self.share(dim).filter(|_| !seated);
        seats
            .into_iter()
            .flat_map(move |seats| seats.grounds(dim))
            .chain(share.map(|region| (0, region)))
    }

    fn ground(&self, dim: DimId, pos: BlockPos) -> &Region {
        self.seats
            .as_deref()
            .and_then(|seats| Some(seats.region_at(seats.under(dim, pos.chunk())?)))
            .or_else(|| self.share(dim))
            .unwrap_or(self)
    }

    fn ground_mut(&mut self, pos: BlockPos) -> &mut Region {
        self.stand_at(self.current, pos);
        self
    }

    fn grounds_near(&self, dim: DimId, from: BlockPos, to: BlockPos) -> Vec<&Region> {
        let Some(seats) = &self.seats else {
            return self.share(dim).into_iter().collect();
        };
        let mut near = Vec::new();
        seats.around(dim, from, to, &mut near);
        near.into_iter().map(|at| seats.region_at(at)).collect()
    }

    fn note(&self, uid: i32, ground: usize) {
        if let Some(seats) = &self.seats {
            seats.note(uid, ground);
        }
    }

    fn holder(&self, target: Target) -> &Region {
        let here = self.here();
        if holds(here, target) {
            return here;
        }
        if let (Some(seats), Target::World(uid)) = (&self.seats, target)
            && let Some(at) = seats.find(uid)
        {
            return seats.region_at(at);
        }
        self.shares()
            .find(|region| holds(region, target))
            .unwrap_or(here)
    }

    fn holder_mut(&mut self, target: Target) -> &mut Region {
        self.region_of(target)
    }

    fn holder_to_move(&mut self, target: Target, to: Vec3) -> &mut Region {
        self.stand_to_move(target, to)
    }

    fn player_dim(&self, id: PlayerId) -> DimId {
        match self.foreign.get(&id) {
            Some(&dim) => dim,
            None => self.holder(Target::Player(id)).dim,
        }
    }
}

/// 在一份 `Region` 上做一条别的维度那一份收集到的投递。
///
/// Run one delivery another dimension's share collected on this `Region`.
fn deliver(region: &mut Region, item: &FanOut) {
    match item {
        FanOut::Run(task) => task(region),
        other => region.links.apply_fan_out(other),
    }
}

/// 一组目标的记分板名字，各按拿着它的那一份读（`scoreboard::holder_names` 的跨维度版）。
///
/// The scoreboard names of some targets, each read from the share holding it (the
/// cross-dimension form of `scoreboard::holder_names`).
pub(crate) fn holder_names(world: &impl Dims, targets: &[Target]) -> Vec<String> {
    targets
        .iter()
        .filter_map(|&target| super::select::picked::holder_name(world, target))
        .collect()
}

/// 测试专用：故意弄坏一处跨维度的做法，确认测试抓得到（改坏确认）。
///
/// Test-only: break one cross-dimension behaviour on purpose so the tests can show they
/// catch it.
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DimBreak {
    /// `with_dim` 不换维度。
    NoSwitch,
    /// 目标不按它所在的维度找那一份。
    NoRoute,
    /// 只碰玩家的命令不合池。
    NoPool,
    /// 选择器只看当前维度。
    SelectorHereOnly,
    /// 给不在这一份里的来源的反馈不交给别的维度。
    NoFeedbackRoute,
    /// `/forceload` 一律记在主世界。
    ForceloadOverworld,
    /// `/clone` 不管 `from` / `to` 的维度。
    CloneSameDim,
    /// `/time` 没写时钟时一律用主世界的时钟。
    TimeOverworldClock,
}

#[cfg(test)]
thread_local! {
    pub(crate) static DIM_BREAK: std::cell::Cell<Option<DimBreak>> =
        const { std::cell::Cell::new(None) };
}

/// 这一处有没有被故意弄坏（测试专用；正式构建恒为假）。
///
/// Whether this behaviour is broken on purpose (test-only; always false in release).
#[inline]
pub(crate) fn broken(which: DimBreak) -> bool {
    #[cfg(test)]
    {
        DIM_BREAK.with(|cell| cell.get() == Some(which))
    }
    #[cfg(not(test))]
    {
        let _ = which;
        false
    }
}

/// 正式构建里用不到的改坏开关的占位（只有名字，`broken` 恒为假）。
///
/// The release-build stand-in for the break switches (names only; `broken` is always
/// false).
#[cfg(not(test))]
#[derive(Clone, Copy)]
#[allow(dead_code, reason = "改坏开关只在测试里打开")]
pub(crate) enum DimBreak {
    NoSwitch,
    NoRoute,
    NoPool,
    SelectorHereOnly,
    NoFeedbackRoute,
    ForceloadOverworld,
    CloneSameDim,
    TimeOverworldClock,
}
