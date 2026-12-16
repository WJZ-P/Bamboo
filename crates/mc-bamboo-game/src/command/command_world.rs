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
//! The world a command sees: one `Region` per dimension, dereferencing to the current
//! one (dimension design section 10). Command actions take `&mut CommandWorld`; most
//! only touch the current dimension and keep compiling through auto-deref, while the few
//! that look elsewhere (selectors, the `/execute` chain, `/tp`, `/clone`, feedback) use
//! [`CommandWorld::region_mut`] / [`CommandWorld::with_dim`] explicitly. On an island, or
//! with a single island, there is one region ([`CommandWorld::single`]); the master lends
//! one per dimension with every player in their own dimension's share. A dimension with
//! no island has nothing loaded: switching there uses a blank `Region`, like running on
//! unloaded chunks in vanilla, and whatever is written into it is dropped with it.

use std::{
    collections::{BTreeMap, BTreeSet},
    ops::{Deref, DerefMut},
};

use mc_bamboo_core::DimId;

use crate::{command::select::Target, inbound::PlayerId, links::FanOut, region::Region};

/// 一个维度的那一份。
///
/// One dimension's share.
enum Slot<'a> {
    /// 借来的岛（或拼好的几个岛）。
    ///
    /// A borrowed island (or several joined).
    Lent(&'a mut Region),
    /// 这个维度没有岛：命令换过来时临时建的空 `Region`。
    ///
    /// The dimension has no island: a blank `Region` made when a command switched here.
    Blank(Box<Region>),
    Absent,
}

impl Slot<'_> {
    fn get(&self) -> Option<&Region> {
        match self {
            Self::Lent(region) => Some(region),
            Self::Blank(region) => Some(region),
            Self::Absent => None,
        }
    }

    fn get_mut(&mut self) -> Option<&mut Region> {
        match self {
            Self::Lent(region) => Some(region),
            Self::Blank(region) => Some(region),
            Self::Absent => None,
        }
    }
}

/// 命令看到的三个维度（见模块说明）。
///
/// The three dimensions a command sees (see the module docs).
pub(crate) struct CommandWorld<'a> {
    slots: [Slot<'a>; DimId::COUNT],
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
            current,
            foreign: BTreeMap::new(),
            collect: None,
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
        matches!(self.slots[dim.index()], Slot::Lent(_))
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
        self.slots[dim.index()].get_mut()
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
                for region in self.slots.iter().filter_map(Slot::get) {
                    absent.extend(region.players.keys().copied());
                }
                blank.links.begin_fan_out(absent);
            }
            self.slots[dim.index()] = Slot::Blank(Box::new(blank));
        }
        self.slots[dim.index()].get_mut().expect("上面刚补上")
    }

    /// 两个维度的那两份同时可写（`/clone from … to …`）：同一个维度时第二个是 `None`。两个
    /// 维度都要先有一份（[`Self::region_or_blank`]）。
    ///
    /// Two dimensions' shares writable at once (`/clone from … to …`); the second is
    /// `None` for the same dimension. Both need a share first ([`Self::region_or_blank`]).
    pub(crate) fn pair_mut(&mut self, a: DimId, b: DimId) -> (&mut Region, Option<&mut Region>) {
        if a == b {
            return (self.slots[a.index()].get_mut().expect("先补上了"), None);
        }
        let (low, high) = (a.index().min(b.index()), a.index().max(b.index()));
        let (head, tail) = self.slots.split_at_mut(high);
        let first = head[low].get_mut().expect("先补上了");
        let second = tail[0].get_mut().expect("先补上了");
        if a.index() < b.index() {
            (first, Some(second))
        } else {
            (second, Some(first))
        }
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
        let Some(source) = self.slots[from.index()].get() else {
            return;
        };
        let scoreboard = std::sync::Arc::clone(&source.global.scoreboard);
        let storage = source.global.command_storage.clone();
        let rules = std::sync::Arc::clone(&source.global.rules);
        if let Some(target) = self.slots[to.index()].get_mut() {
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
        std::iter::once(self.current)
            .chain(DimId::ALL)
            .find(|&dim| {
                self.slots[dim.index()]
                    .get()
                    .is_some_and(|region| holds(region, target))
            })
    }

    /// 拿着这个目标的那一份；哪一份都没有时是当前那份（调用方照旧在当前维度里找不到它）。
    ///
    /// The share holding this target; the current share when none does (the caller then
    /// fails to find it there, as before).
    pub(crate) fn region_of(&mut self, target: Target) -> &mut Region {
        let dim = if broken(DimBreak::NoRoute) {
            self.current
        } else {
            self.holder_dim(target).unwrap_or(self.current)
        };
        self.slots[dim.index()].get_mut().expect("刚找到")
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
            for (index, slot) in self.slots.iter_mut().enumerate() {
                if index == from.index() {
                    continue;
                }
                if let Some(region) = slot.get_mut() {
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
        let shares: Vec<BTreeSet<PlayerId>> = self
            .slots
            .iter()
            .map(|slot| {
                slot.get()
                    .map(|region| region.players.keys().copied().collect())
                    .unwrap_or_default()
            })
            .collect();
        for (index, slot) in self.slots.iter_mut().enumerate() {
            if let Some(region) = slot.get_mut() {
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
        let Some(collect) = &mut self.collect else {
            return;
        };
        for dim in DimId::ALL {
            if let Some(region) = self.slots[dim.index()].get_mut() {
                let items = region.links.end_fan_out();
                if !items.is_empty() {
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
                    && self.slots[dim.index()]
                        .get()
                        .is_some_and(|region| !region.players.is_empty())
            })
            .collect();
        if others.is_empty() || broken(DimBreak::NoPool) {
            return work(self);
        }
        // 先把各份收集到的投递取出来：合池以后谁在场变了。
        // Take what each share collected first: who is present changes while pooled.
        self.stop_fan_out();
        let mut moved = Vec::new();
        for dim in others {
            let (tables, ids) = {
                let region = self.slots[dim.index()].get_mut().expect("上面查过");
                let ids: BTreeSet<PlayerId> = region.players.keys().copied().collect();
                (region.lend_players(&ids), ids)
            };
            self.foreign.extend(ids.iter().map(|&id| (id, dim)));
            let here = self.slots[current.index()]
                .get_mut()
                .expect("当前维度一定有一份");
            let views = here.take_players(tables, true);
            moved.push((dim, ids, views));
        }
        if let Some(collect) = &self.collect {
            let away = collect.away.clone();
            let here = self.slots[current.index()]
                .get_mut()
                .expect("当前维度一定有一份");
            here.links.begin_fan_out(away);
        }
        let out = work(self);
        if let Some(collect) = &mut self.collect {
            // 当前那一份收集到的只给不在主控手里的岛（别的维度的玩家这时都在场）；合池期间
            // 新建的空的那几份照常交给别的份。
            // What the current share collected only goes to islands away from the master
            // (the other dimensions' players were present); blank shares made while pooled
            // hand theirs to the other shares as usual.
            for dim in DimId::ALL {
                if let Some(region) = self.slots[dim.index()].get_mut() {
                    let items = region.links.end_fan_out();
                    if dim == current {
                        collect.away_only.extend(items);
                    } else if !items.is_empty() {
                        collect.pending.push((dim, items));
                    }
                }
            }
        }
        for (dim, ids, views) in moved {
            let tables = self.slots[current.index()]
                .get_mut()
                .expect("当前维度一定有一份")
                .return_players(views);
            for id in &ids {
                self.foreign.remove(id);
            }
            self.slots[dim.index()]
                .get_mut()
                .expect("借出去的那一份还在")
                .take_back_players(tables, true);
        }
        self.start_fan_out();
        out
    }

    /// 一份空的 `Region`：维度是 `dim`，规则、计分板这些全局快照照当前那份抄。
    ///
    /// A blank `Region` of dimension `dim` with the global snapshot (rules, scoreboard,
    /// ...) copied from the current share.
    fn blank_like_current(&self, dim: DimId) -> Region {
        let like = self.slots[self.current.index()]
            .get()
            .expect("当前维度一定有一份");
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
        for (index, slot) in self.slots.iter_mut().enumerate() {
            if !matches!(slot, Slot::Blank(_)) {
                continue;
            }
            let Slot::Blank(blank) = std::mem::replace(slot, Slot::Absent) else {
                continue;
            };
            let empty = blank.players.is_empty()
                && blank.entities.is_empty()
                && blank.chunks.loaded_count().unwrap_or(0) == 0
                && blank.block_changes.changed.is_empty();
            if empty {
                BLANKS.with(|cache| cache.borrow_mut()[index] = Some(blank));
            }
        }
    }
}

impl Deref for CommandWorld<'_> {
    type Target = Region;

    fn deref(&self) -> &Region {
        self.slots[self.current.index()]
            .get()
            .expect("当前维度一定有一份")
    }
}

impl DerefMut for CommandWorld<'_> {
    fn deref_mut(&mut self) -> &mut Region {
        self.slots[self.current.index()]
            .get_mut()
            .expect("当前维度一定有一份")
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
    /// 的顺序）。
    ///
    /// Every dimension's share, overworld → nether → end (the order of official
    /// `MinecraftServer.getAllLevels()`).
    fn shares(&self) -> impl Iterator<Item = &Region>;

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
        self.slots.iter().filter_map(Slot::get)
    }

    fn holder_mut(&mut self, target: Target) -> &mut Region {
        self.region_of(target)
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
        .flat_map(|&target| crate::scoreboard::holder_names(world.holder(target), &[target]))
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
