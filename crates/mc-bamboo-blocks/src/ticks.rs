//! 计划刻队列，对应官方的 `LevelTicks`。方块和流体各有一条，`ServerLevel.tick` 先跑方块的，再跑流体的。
//!
//! 队列的粒度是「单元」：一个单元一棵按（到期时间、优先级、顺序号、位置）
//! 排好的队列，单元合并时两棵队列并起来，拆分时按区块集合拆开。现在整张
//! region 是一个单元，所以还是一棵全局队列；`split_off` / `absorb` 给下一步
//! 的单元并行用。region 级另外记每个区块还有几条待执行的刻，既能便宜地回答
//! 「这个区块忙不忙」，也让按区块取放能跳过空区块。
//!
//! 计划刻不按每区块单独存一份队列：实测把 100 万条刻分成 16 / 1024 / 4096
//! 个区块各一棵队列，排入加执行的中位数比一棵全局队列慢 19%–99%（见
//! `docs/multi-region-tick-design.md` 4.8）。有刻的区块一定是忙区块，而单元
//! 是半稳定的，所以按单元存已经够并行，热路径不必多付一层哈希。

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque},
    fmt,
    hash::{BuildHasherDefault, Hash, Hasher},
};

use mc_bamboo_core::{BlockPos, ChunkPos};

/// `ServerLevel.tick` 给每条队列的上限：一刻最多跑这么多个，剩下的留到下一刻。
const MAX_TICKS_PER_TICK: usize = 65_536;

/// 单元编号占顺序号的高 24 位；一个单元内的顺序号不会用到这么多位。
/// 见 [`BlockTicks::split_off`] 和设计稿 4.7。
const UNIT_SHIFT: u32 = 40;

/// 坐标的便宜哈希：计数表就在排刻热路径上，SipHash 太贵。录制层按区块段记的表和
/// 方块实体按格子记的表也用它。
#[derive(Default)]
pub(crate) struct ChunkHasher(u64);

impl Hasher for ChunkHasher {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.0 = (self.0 ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3);
        }
    }

    fn write_usize(&mut self, value: usize) {
        self.write_i32(value as i32);
    }

    fn write_i32(&mut self, value: i32) {
        let mixed = (value as u32 as u64)
            .wrapping_mul(0x9e37_79b9_7f4a_7c15)
            .rotate_left(29);
        self.0 = (self.0 ^ mixed).wrapping_mul(0xff51_afd7_ed55_8ccd);
        self.0 ^= self.0 >> 33;
    }
}

/// 一条队列里的（位置，种类）集合。
type TickSet<T> = HashSet<(BlockPos, T), BuildHasherDefault<ChunkHasher>>;

type ChunkMarks = HashMap<ChunkPos, ChunkMark, BuildHasherDefault<ChunkHasher>>;

/// 一个区块的标记：存盘脏位 + 最近一次排入计划刻的时刻。
///
/// 原来的 `dirty` 是 `BTreeSet<ChunkPos>`，每次排刻插一次；现在一次哈希查表
/// 同时更新这两样，顺手得到「最近排过刻的区块」，给下一步的忙区块划分用。
#[derive(Debug, Clone, Copy, Default)]
struct ChunkMark {
    /// 最近一次排刻的时刻，存成 `时刻 ^ i64::MIN`；0 表示没排过（对应时刻 `i64::MIN`，
    /// 永远用不到）。紧凑地省掉 `Option` 的额外 8 字节，零初始化就是「没排过」。
    /// 原来存「时刻 + 1」，岛的时钟平移到 −1 时会和哨兵撞上；异或编码对任何能出现的
    /// 时刻都不撞，按无符号比较还保持时刻的先后。
    ///
    /// The last scheduling instant stored as `instant ^ i64::MIN`; 0 means none
    /// (instant `i64::MIN`, never used). Zero-initialised means "never". The old
    /// "instant + 1" encoding collided with the sentinel at −1 once island
    /// clocks can shift; this one never does and keeps the order as unsigned.
    last_scheduled_key: i64,
    dirty: bool,
}

impl ChunkMark {
    fn last_scheduled(self) -> Option<i64> {
        (self.last_scheduled_key != 0).then_some(self.last_scheduled_key ^ i64::MIN)
    }

    fn set_scheduled(&mut self, now: i64) -> bool {
        let key = now ^ i64::MIN;
        debug_assert!(key != 0);
        let changed = self.last_scheduled_key != key;
        self.last_scheduled_key = key;
        changed
    }

    /// 按无符号比较取较晚的那一次；「没排过」的 0 最小。
    fn later_key(a: i64, b: i64) -> i64 {
        (a as u64).max(b as u64) as i64
    }
}

/// 忙区块的迟滞刻度，见 `docs/multi-region-tick-design.md` 4.1。
const QUIET_TICKS: i64 = 100;

/// 按区块记存盘脏位和最近排刻时刻，外加本刻第一次排刻的区块清单。
#[derive(Debug, Clone, Default)]
struct ChunkActivity {
    marks: ChunkMarks,
    /// 本刻从「不是本刻」变成「本刻」的区块，每区块每刻最多一条。
    touched: Vec<ChunkPos>,
}

impl ChunkActivity {
    /// 排一条刻：标脏、记时刻、必要时 push 到 touched。
    fn schedule(&mut self, chunk: ChunkPos, now: i64, last_chunk: &mut Option<ChunkPos>) {
        if *last_chunk == Some(chunk)
            && let Some(mark) = self.marks.get_mut(&chunk)
        {
            mark.dirty = true;
            if mark.set_scheduled(now) {
                self.touched.push(chunk);
            }
            return;
        }
        *last_chunk = Some(chunk);
        let mark = self.marks.entry(chunk).or_default();
        mark.dirty = true;
        if mark.set_scheduled(now) {
            self.touched.push(chunk);
        }
    }

    fn dirty_contains(&self, chunk: ChunkPos) -> bool {
        self.marks.get(&chunk).is_some_and(|mark| mark.dirty)
    }

    fn last_scheduled(&self, chunk: ChunkPos) -> Option<i64> {
        self.marks.get(&chunk)?.last_scheduled()
    }

    /// 取走脏集合，按区块坐标升序（原来 `BTreeSet` 的顺序）返回，并清脏位。
    fn take_dirty(&mut self) -> BTreeSet<ChunkPos> {
        let mut out = BTreeSet::new();
        for (&chunk, mark) in &mut self.marks {
            if mark.dirty {
                mark.dirty = false;
                out.insert(chunk);
            }
        }
        out
    }

    /// 回收没有脏位、且最近 `quiet_ticks` 刻内没排过刻的标记，表不无限长。
    fn prune(&mut self, now: i64) {
        self.marks.retain(|_, mark| {
            mark.dirty
                || mark
                    .last_scheduled()
                    .is_some_and(|at| at.saturating_add(QUIET_TICKS) >= now)
        });
    }

    fn split_off(&mut self, chunks: &BTreeSet<ChunkPos>) -> Self {
        let mut marks = ChunkMarks::default();
        for &chunk in chunks {
            if let Some(mark) = self.marks.remove(&chunk) {
                marks.insert(chunk, mark);
            }
        }
        self.touched.retain(|chunk| !chunks.contains(chunk));
        let touched = chunks
            .iter()
            .copied()
            .filter(|chunk| marks.contains_key(chunk))
            .collect();
        Self { marks, touched }
    }

    /// 岛拆分：标记按区块搬，本刻清单按原来的先后分成两份（[`Self::split_off`] 给新
    /// 单元的是「有标记的区块」，岛要的是原来那份清单的子序列）。
    fn split_off_island(&mut self, chunks: &BTreeSet<ChunkPos>) -> Self {
        let mut marks = ChunkMarks::default();
        for &chunk in chunks {
            if let Some(mark) = self.marks.remove(&chunk) {
                marks.insert(chunk, mark);
            }
        }
        let (touched, kept) = std::mem::take(&mut self.touched)
            .into_iter()
            .partition(|chunk| chunks.contains(chunk));
        self.touched = kept;
        Self { marks, touched }
    }

    fn absorb(&mut self, other: Self) {
        for (chunk, mark) in other.marks {
            let entry = self.marks.entry(chunk).or_default();
            entry.dirty |= mark.dirty;
            entry.last_scheduled_key =
                ChunkMark::later_key(entry.last_scheduled_key, mark.last_scheduled_key);
        }
        self.touched.extend(other.touched);
    }

    /// 最近排刻时刻整体平移；没排过的哨兵不动。
    fn rebase(&mut self, delta: i64) {
        for mark in self.marks.values_mut() {
            if let Some(at) = mark.last_scheduled() {
                mark.last_scheduled_key = at.saturating_add(delta) ^ i64::MIN;
            }
        }
    }
}

/// 一张表正在 tick 中途，或者有待放回的方块实体，现在不能整块搬走。
///
/// 只有 [`BlockTicks::take_chunk`] 和 `BlockEntities::take_chunk` 会返回它；
/// 调用方等到 tick 边界再试。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Busy;

impl fmt::Display for Busy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the table is in the middle of a tick and cannot move a chunk")
    }
}

impl std::error::Error for Busy {}

/// 官方 `TickPriority`，值越小越先执行。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TickPriority {
    ExtremelyHigh = -3,
    VeryHigh = -2,
    High = -1,
    Normal = 0,
    Low = 1,
    VeryLow = 2,
    ExtremelyLow = 3,
}

/// 队列的排序键，`ScheduledTick.DRAIN_ORDER` 加上最后一项决胜键。
///
/// 子序号是 `i64`：官方是 `long`，`LevelChunkTicks.unpack` 给从磁盘装入的刻分配负数，
/// 让它们排在之后新排的、同一（时刻，优先级）的刻前面。运行时排的刻仍从 0 递增。
///
/// 位置是 Bamboo 自己定的决胜规则。不同区块装入的刻可能拿到完全相同的
/// （时刻，优先级，子序号）；官方 `LevelTicks.CONTAINER_DRAIN_ORDER` 只比到子序号，
/// 这种先后不确定。这里按位置定死，让顺序可重现。方块和流体各有自己的队列，
/// 同一条队列里不需要再区分种类。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct TickOrder {
    trigger_tick: i64,
    priority: TickPriority,
    sub_tick_order: i64,
    pos: BlockPos,
}

/// 排队的一个方块的刻。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScheduledTick {
    pub pos: BlockPos,
    /// 方块的注册表 ID。到期时这一格换成了别的方块，这个刻就不执行。
    pub block: usize,
    pub trigger_tick: i64,
    pub priority: TickPriority,
}

/// 排队的一个流体的刻。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScheduledFluidTick {
    pub pos: BlockPos,
    /// 流体的注册表 ID，源头和流动的水是两种。到期时这一格的流体不是这一种，这个刻就不执行。
    pub fluid: i32,
    pub trigger_tick: i64,
    pub priority: TickPriority,
}

/// 区块能不能 tick 的判断，由调用方从 [`crate::Level::chunk_ticks_blocks`] 传进来。
type ChunkTickCheck<'a> = dyn Fn(ChunkPos) -> bool + 'a;

/// 一条队列，`T` 是方块或者流体的注册表 ID。
#[derive(Debug, Clone)]
struct TickQueue<T> {
    queue: BTreeMap<TickOrder, (BlockPos, T)>,
    /// 同一格同一种排队时只留第一个，`LevelChunkTicks.ticksPerPosition`。
    /// 搁置的刻也留在里面：官方 `sortContainersToTick` 不放行时条目仍在区块容器里。
    scheduled: TickSet<T>,
    /// 这一刻已经取出、还没有执行的计划刻。
    running: VecDeque<(TickOrder, T)>,
    /// 这一刻已经执行过的计划刻（官方 `alreadyRunThisTick`）。只有 `/clone` 要看，而计划刻
    /// 跑到一半时只有命令方块能执行命令，所以这一刻有命令方块到期时才记
    /// （[`BlockTicks::remember_ran`]）。
    ///
    /// The ticks already run this tick (vanilla `alreadyRunThisTick`). Only `/clone` reads
    /// them, and only a command block can run a command halfway through the scheduled ticks,
    /// so they are kept only when one is due this tick ([`BlockTicks::remember_ran`]).
    ran: Option<Vec<(TickOrder, T)>>,
    /// `running` 里有哪些，`willTickThisTick` 看的就是它（官方 `toRunThisTickSet`）。中继器、
    /// 比较器和火把每次被通知都要问，同一刻到期几千条时逐条找会按平方变贵。
    ///
    /// The members of `running`, which `willTickThisTick` asks about (vanilla
    /// `toRunThisTickSet`). Every notified repeater, comparator and torch asks, so scanning
    /// the list grows quadratically once thousands are due in one tick.
    running_set: TickSet<T>,
    /// 到期时所在区块不能 tick 的刻，按区块分组，每条都留着完整的排序键。
    ///
    /// 恢复时整组放回 `queue`，和别的刻按（时刻，优先级，子序号，位置）合在一起执行；
    /// 恢复这一步只扫「有搁置刻的区块数」，不扫搁置的刻数。
    deferred: BTreeMap<ChunkPos, Vec<(TickOrder, BlockPos, T)>>,
}

impl<T> Default for TickQueue<T> {
    fn default() -> Self {
        Self {
            queue: BTreeMap::new(),
            scheduled: TickSet::default(),
            running: VecDeque::new(),
            running_set: TickSet::default(),
            ran: None,
            deferred: BTreeMap::new(),
        }
    }
}

impl<T: Copy + Eq + Hash> TickQueue<T> {
    fn schedule(&mut self, pos: BlockPos, kind: T, order: TickOrder) -> bool {
        if !self.scheduled.insert((pos, kind)) {
            return false;
        }
        self.queue.insert(order, (pos, kind));
        true
    }

    /// 拆出 `chunks` 这些区块的刻，两边各自保留原来的完整排序键。
    /// 只在拆合（tick 边界）走，所以可以整批重建两棵有序队列；排刻热路径一点不变。
    /// 成员查询换成便宜哈希集合（原来每问一次要比十几次）。
    ///
    /// Split off the ticks of `chunks`, keeping each side's original ordering
    /// keys. Only used at tick boundaries by splits and merges, so both trees
    /// can be rebuilt in bulk; the scheduling hot path is unchanged. Membership
    /// uses a cheap hash set instead of the ordered set's dozen comparisons.
    fn split_off(&mut self, chunks: &BTreeSet<ChunkPos>) -> Self {
        if chunks.is_empty() {
            return Self::default();
        }
        let mut out = Self::default();
        // 搬走的少：原树就地删，成员查询直接问有序集合（建散列集合反而比省下的多）。
        // 搬走的多：成员查询换便宜哈希，两边都按升序整批建树，比逐条删 / 逐条插便宜。
        // 两种做法得到的表相同。
        // Few move: delete in place with ordered-set membership (building a
        // hash set would cost more than it saves). Many move: cheap hash
        // membership and bulk tree rebuild, cheaper than one-by-one deletes
        // and inserts. Same result either way.
        if chunks.len().saturating_mul(8) < self.queue.len() {
            let mut taken: Vec<(TickOrder, BlockPos, T)> = Vec::new();
            self.queue.retain(|&order, &mut (pos, kind)| {
                if chunks.contains(&pos.chunk()) {
                    taken.push((order, pos, kind));
                    false
                } else {
                    true
                }
            });
            for (order, pos, kind) in taken {
                self.scheduled.remove(&(pos, kind));
                out.scheduled.insert((pos, kind));
                out.queue.insert(order, (pos, kind));
            }
        } else {
            let moving: HashSet<ChunkPos, BuildHasherDefault<ChunkHasher>> =
                chunks.iter().copied().collect();
            let (mut kept, mut taken) = (Vec::new(), Vec::new());
            for (order, (pos, kind)) in std::mem::take(&mut self.queue) {
                if moving.contains(&pos.chunk()) {
                    taken.push((order, (pos, kind)));
                } else {
                    kept.push((order, (pos, kind)));
                }
            }
            // 输入按排序键升序，整批建树比逐条 insert 便宜。
            // Inputs are in ascending key order; bulk tree construction is
            // cheaper than inserting one by one.
            self.queue = kept.into_iter().collect();
            out.queue = taken.iter().copied().collect();
            for &(_order, (pos, kind)) in &taken {
                self.scheduled.remove(&(pos, kind));
                out.scheduled.insert((pos, kind));
            }
        }
        for chunk in chunks {
            if let Some(entries) = self.deferred.remove(chunk) {
                for &(_order, pos, kind) in &entries {
                    self.scheduled.remove(&(pos, kind));
                    out.scheduled.insert((pos, kind));
                }
                out.deferred.insert(*chunk, entries);
            }
        }
        out
    }

    /// 并回另一份队列。`TickOrder` 全局唯一，直接按序插回主队列。
    ///
    /// 小的一份逐条插进大的（`BTreeMap::append` 会把两边重建成一棵树，开销和两边的总数
    /// 成正比）；两份差不多大时整体归并。两种做法得到同一张表。
    ///
    /// The smaller queue is inserted entry by entry into the larger
    /// (`BTreeMap::append` rebuilds one tree from both, proportional to the
    /// total); similar sizes are merged in bulk. Both give the same table.
    fn absorb(&mut self, mut other: Self) {
        let expected = self.queue.len() + other.queue.len();
        if other.queue.len() > self.queue.len() {
            std::mem::swap(&mut self.queue, &mut other.queue);
        }
        if other.queue.len().saturating_mul(16) < self.queue.len() {
            for (order, entry) in std::mem::take(&mut other.queue) {
                self.queue.insert(order, entry);
            }
        } else {
            self.queue.append(&mut other.queue);
        }
        debug_assert_eq!(self.queue.len(), expected, "两份队列的排序键撞了");
        if other.scheduled.len() > self.scheduled.len() {
            std::mem::swap(&mut self.scheduled, &mut other.scheduled);
        }
        for (pos, kind) in other.scheduled {
            self.scheduled.insert((pos, kind));
        }
        for (chunk, mut entries) in other.deferred {
            self.deferred.entry(chunk).or_default().append(&mut entries);
        }
        // 在途清单按 tick 边界的前提一定为空，但保险起见并到末尾。
        self.running.append(&mut other.running);
        self.running_set.extend(other.running_set);
    }

    /// 全部到期时刻平移 `delta`。所有键同加一个数，排序不变，所以主队列按原顺序
    /// 重新装一遍即可；搁置表的排序键一起平移。只在 tick 边界调用（`running` 为空）。
    ///
    /// Shift every trigger instant by `delta`. All keys move together, so the
    /// order is unchanged; deferred keys move too. Tick boundary only.
    fn rebase(&mut self, delta: i64) {
        debug_assert!(self.running.is_empty());
        let shift = |mut order: TickOrder| {
            order.trigger_tick = order.trigger_tick.saturating_add(delta);
            order
        };
        self.queue = std::mem::take(&mut self.queue)
            .into_iter()
            .map(|(order, entry)| (shift(order), entry))
            .collect();
        for entries in self.deferred.values_mut() {
            for (order, _, _) in entries.iter_mut() {
                *order = shift(*order);
            }
        }
    }

    /// 丢掉 `inside` 里排着的刻，在途的也算，每丢一条报一次位置。
    /// Drop the ticks inside `inside`, those already due this tick included, reporting each.
    fn clear(&mut self, inside: &dyn Fn(BlockPos) -> bool, dropped: &mut dyn FnMut(BlockPos)) {
        let scheduled = &mut self.scheduled;
        self.queue.retain(|_, &mut (pos, kind)| {
            let gone = inside(pos);
            if gone {
                scheduled.remove(&(pos, kind));
                dropped(pos);
            }
            !gone
        });
        self.deferred.retain(|_, entries| {
            entries.retain(|&(_, pos, kind)| {
                let gone = inside(pos);
                if gone {
                    scheduled.remove(&(pos, kind));
                    dropped(pos);
                }
                !gone
            });
            !entries.is_empty()
        });
        let due = &mut self.running_set;
        self.running.retain(|&(order, kind)| {
            let pos = order.pos;
            let gone = inside(pos);
            if gone {
                due.remove(&(pos, kind));
                dropped(pos);
            }
            !gone
        });
    }

    fn has_scheduled(&self, pos: BlockPos, kind: T) -> bool {
        self.scheduled.contains(&(pos, kind))
    }

    fn will_tick_this_tick(&self, pos: BlockPos, kind: T) -> bool {
        self.running_set.contains(&(pos, kind))
    }

    /// 全部排着的刻，按执行顺序：主队列和搁置表里都算，按完整排序键归并。
    ///
    /// 搁置表为空（默认情况）时直接返回主队列的迭代器，不做任何额外工作；
    /// 非空时只把少数搁置条目排好，和主队列做两路归并。
    fn pending(&self) -> impl Iterator<Item = (&TickOrder, BlockPos, T)> {
        let main = self
            .queue
            .iter()
            .map(|(order, &(pos, kind))| (order, pos, kind));
        if self.deferred.is_empty() {
            return Either::Main(main);
        }
        let mut deferred: Vec<_> = self
            .deferred
            .values()
            .flatten()
            .map(|(order, pos, kind)| (order, *pos, *kind))
            .collect();
        deferred.sort_unstable_by_key(|(order, _, _)| **order);
        Either::Merged(merge_pending(main, deferred.into_iter()))
    }

    /// 到 `now` 为止到期的条数。搁置的都已经到期，按区块加起来，不排序：视距比模拟距离大时
    /// 会有几万条刻搁在不能 tick 的区块里。
    ///
    /// How many ticks are due by `now`. Deferred ones are all due and are summed per chunk
    /// without sorting: a view distance beyond the simulation distance leaves tens of
    /// thousands waiting in chunks that do not tick.
    fn due_count(&self, now: i64) -> usize {
        let main = self.queue.keys();
        self.deferred.values().map(Vec::len).sum::<usize>()
            + main.take_while(|order| order.trigger_tick <= now).count()
    }

    /// `LevelTicks.sortContainersToTick` 加 `collectTicks`：把到期的计划刻取出来等着执行，
    /// 之后排的要等下一刻。不能 tick 的区块里到期的刻整组搁置，保留原来的排序键。
    ///
    /// `can_tick` 由调用方从 [`crate::Level::chunk_ticks_blocks`] 传进来：搁置表里的
    /// 每个区块问一次，主队列里每条到期的刻问一次。没到期的刻一条都不碰，
    /// 排刻路径一行都不改。
    fn collect_due(&mut self, now: i64, can_tick: &ChunkTickCheck<'_>) {
        // 先把现在能 tick 的搁置区块整组放回主队列。开销和「有搁置刻的区块数」成正比。
        if !self.deferred.is_empty() {
            let ready: Vec<ChunkPos> = self
                .deferred
                .keys()
                .copied()
                .filter(|&chunk| can_tick(chunk))
                .collect();
            for chunk in ready {
                let entries = self
                    .deferred
                    .remove(&chunk)
                    .expect("key came from the deferred map");
                for (order, pos, kind) in entries {
                    self.queue.insert(order, (pos, kind));
                }
            }
        }

        while self.running.len() < MAX_TICKS_PER_TICK
            && let Some(entry) = self.queue.first_entry()
            && entry.key().trigger_tick <= now
        {
            let order = *entry.key();
            let (pos, kind) = entry.remove();
            if can_tick(pos.chunk()) {
                self.scheduled.remove(&(pos, kind));
                self.running.push_back((order, kind));
                self.running_set.insert((pos, kind));
            } else {
                // 条目只移一次：从此不再经过主队列，直到区块恢复。
                self.deferred
                    .entry(pos.chunk())
                    .or_default()
                    .push((order, pos, kind));
            }
        }
    }

    fn next_due(&mut self) -> Option<(BlockPos, T)> {
        let (order, kind) = self.running.pop_front()?;
        let next = (order.pos, kind);
        self.running_set.remove(&next);
        if let Some(ran) = &mut self.ran {
            ran.push((order, kind));
        }
        Some(next)
    }

    /// 盒子里的计划刻，官方 `copyAreaFrom` 收集的先后：跑过的、正要跑的、排着的。
    ///
    /// The ticks inside a box in the order vanilla `copyAreaFrom` gathers them: already run,
    /// about to run, queued.
    fn in_area(&self, min: BlockPos, max: BlockPos) -> Vec<(TickOrder, T)> {
        let deferred = self.deferred.values().flatten();
        self.ran
            .iter()
            .flatten()
            .chain(&self.running)
            .map(|&(order, kind)| (order, kind))
            .chain(self.queue.iter().map(|(&order, &(_, kind))| (order, kind)))
            .chain(deferred.map(|&(order, _, kind)| (order, kind)))
            .filter(|(order, _)| {
                let pos = order.pos;
                (min.x..=max.x).contains(&pos.x)
                    && (min.y..=max.y).contains(&pos.y)
                    && (min.z..=max.z).contains(&pos.z)
            })
            .collect()
    }
}

/// `pending()` 的两种返回形状：搁置表为空时是主队列的迭代器，否则是两路归并。
enum Either<A, B> {
    Main(A),
    Merged(B),
}

impl<I, A, B> Iterator for Either<A, B>
where
    A: Iterator<Item = I>,
    B: Iterator<Item = I>,
{
    type Item = I;

    fn next(&mut self) -> Option<I> {
        match self {
            Self::Main(iter) => iter.next(),
            Self::Merged(iter) => iter.next(),
        }
    }
}

/// 两个都按排序键排好的迭代器归并，键相同的时候主队列在前（和主队列里的顺序一致）。
fn merge_pending<'a, T: Copy + 'a>(
    mut main: impl Iterator<Item = (&'a TickOrder, BlockPos, T)> + 'a,
    mut deferred: impl Iterator<Item = (&'a TickOrder, BlockPos, T)> + 'a,
) -> impl Iterator<Item = (&'a TickOrder, BlockPos, T)> + 'a {
    let mut left = main.next();
    let mut right = deferred.next();
    std::iter::from_fn(move || match (left, right) {
        (Some(a), Some(b)) => {
            if *a.0 <= *b.0 {
                left = main.next();
                Some(a)
            } else {
                right = deferred.next();
                Some(b)
            }
        }
        (Some(a), None) => {
            left = main.next();
            Some(a)
        }
        (None, Some(b)) => {
            right = deferred.next();
            Some(b)
        }
        (None, None) => None,
    })
}

/// [`BlockTicks::rebase_parts`] 选哪几样平移。正式路径只用 [`Self::ALL`]。
///
/// Which parts [`BlockTicks::rebase_parts`] shifts; production uses [`Self::ALL`].
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RebaseParts {
    pub clock: bool,
    pub queues: bool,
    pub pistons: bool,
    pub activity: bool,
}

impl RebaseParts {
    pub const ALL: Self = Self {
        clock: true,
        queues: true,
        pistons: true,
        activity: true,
    };
}

/// 全部排队的计划刻：方块一条队列，流体一条队列。
///
/// 每张队列另有一张「搁置表」：到期时所在区块不能 tick 的刻按区块收起来，
/// 保留原来的完整排序键；区块恢复时整组放回主队列，和别的刻合在一起执行。
#[derive(Debug, Clone, Default)]
pub struct BlockTicks {
    /// 现在的 `gameTime`，由 [`run_scheduled_ticks`](crate::run_scheduled_ticks) 更新。
    now: i64,
    /// `Level.nextSubTickCount`，两条队列共用。
    next_order: u64,
    blocks: TickQueue<usize>,
    fluids: TickQueue<i32>,
    /// `PistonMovingBlockEntity.lastTicked` 的相对量：位置 → 最后一次 tick 的 gameTime。
    /// 官方不存这个字段，读盘回来是 0；这里空表等价于「本刻还没 tick 过」。
    ticked_entities: HashMap<BlockPos, i64>,
    /// 每个区块的存盘脏位和最近排刻时刻，外加本刻活动过的区块清单。
    activity: ChunkActivity,
    /// 最近一次排刻落在哪个区块。机器排刻几乎总是连续落在同一个区块，
    /// 命中时连标记表都不用查。
    last_chunk: Option<ChunkPos>,
    /// 单元编号，见 [`Self::split_off`]。region 这一份恒为 0。
    unit: u64,
}

impl BlockTicks {
    pub fn new() -> Self {
        Self::default()
    }

    /// 记下一次方块实体 tick，供活塞的 `lastTicked == gameTime` 比较用。
    pub fn note_block_entity_tick(&mut self, pos: BlockPos) {
        self.ticked_entities.insert(pos, self.now);
    }

    /// 这一格的方块实体本刻是不是已经 tick 过。等价于官方
    /// `level.getGameTime() == moving.getLastTicked()`，但不含绝对时刻，
    /// 所以周期性活塞门的状态能重复、能进缓存键。
    pub fn entity_ticked_this_tick(&self, pos: BlockPos) -> bool {
        self.ticked_entities.get(&pos).copied() == Some(self.now)
    }

    /// 排入一条刻：标脏、记最近排刻时刻，本刻第一次排刻的区块进 touched。
    fn mark_scheduled(&mut self, chunk: ChunkPos) {
        self.activity
            .schedule(chunk, self.now, &mut self.last_chunk);
    }

    /// 存盘判定用：这个区块的计划刻增删过没有。
    pub fn dirty_contains(&self, chunk: ChunkPos) -> bool {
        self.activity.dirty_contains(chunk)
    }

    /// 取走「计划刻增删过」的区块集合，由游戏层并进存档脏集合。
    pub fn take_dirty(&mut self) -> BTreeSet<ChunkPos> {
        let out = self.activity.take_dirty();
        self.activity.prune(self.now);
        out
    }

    /// 本刻新排过计划刻的区块，给下一步的忙区块划分增量更新用。
    pub fn drain_touched_chunks(&mut self) -> Vec<ChunkPos> {
        std::mem::take(&mut self.activity.touched)
    }

    /// 划分开关关着时也要每刻清掉本刻清单，否则它会一直增长。
    /// `ChunkPos` 是 `Copy`，`clear` 只改长度，不遍历元素。
    pub fn clear_touched_chunks(&mut self) {
        self.activity.touched.clear();
    }

    /// 只读地看本刻活动过的区块，不清空。
    pub fn touched_chunks(&self) -> &[ChunkPos] {
        &self.activity.touched
    }

    /// 这个区块最近一次排入计划刻的时刻；`None` 表示没记过。
    pub fn last_scheduled(&self, chunk: ChunkPos) -> Option<i64> {
        self.activity.last_scheduled(chunk)
    }

    /// 现在能不能按区块搬计划刻：两条队列里都没有取出、还没跑完的刻。
    ///
    /// [`Self::take_chunks`] 和 [`Self::take_chunk`] 的前提，可以在动手之前只读地问一声，
    /// 好让一次要搬几张表的调用方先检查全部前提。
    pub fn ready_to_move_chunks(&self) -> bool {
        self.blocks.running.is_empty() && self.fluids.running.is_empty()
    }

    /// 现在的 `gameTime`。
    pub const fn now(&self) -> i64 {
        self.now
    }

    /// 把时钟拨到 `now`，不取出也不运行任何计划刻。
    ///
    /// 官方的假世界直接从一个游戏时间开始，没有先跑一刻；重放动作之前也只要把时钟对上。
    pub fn set_time(&mut self, now: i64) {
        self.now = now;
    }

    fn order(&mut self, pos: BlockPos, delay: i32, priority: TickPriority) -> TickOrder {
        let order = TickOrder {
            trigger_tick: self.now.saturating_add(i64::from(delay)),
            priority,
            sub_tick_order: ((self.unit << UNIT_SHIFT) | self.next_order) as i64,
            pos,
        };
        self.next_order += 1;
        order
    }

    /// 给方块排一个刻。这一格这个方块已经排着时什么也不做。
    pub fn schedule(&mut self, pos: BlockPos, block: usize, delay: i32, priority: TickPriority) {
        if self.blocks.has_scheduled(pos, block) {
            return;
        }
        let order = self.order(pos, delay, priority);
        self.blocks.schedule(pos, block, order);
        self.mark_scheduled(pos.chunk());
    }

    /// 给流体排一个刻，`fluid` 是流体的注册表 ID。这一格这种流体已经排着时什么也不做。
    pub fn schedule_fluid(
        &mut self,
        pos: BlockPos,
        fluid: i32,
        delay: i32,
        priority: TickPriority,
    ) {
        if self.fluids.has_scheduled(pos, fluid) {
            return;
        }
        let order = self.order(pos, delay, priority);
        self.fluids.schedule(pos, fluid, order);
        self.mark_scheduled(pos.chunk());
    }

    /// 丢掉 `inside` 里排着的方块刻和流体刻，返回丢了几条。要从头到尾看一遍队列。
    /// Drop scheduled block and fluid ticks inside `inside` and return how many; scans the queues.
    pub fn clear(&mut self, inside: impl Fn(BlockPos) -> bool) -> usize {
        let marks = &mut self.activity.marks;
        let mut count = 0;
        let mut dropped = |pos: BlockPos| {
            count += 1;
            marks.entry(pos.chunk()).or_default().dirty = true;
        };
        self.blocks.clear(&inside, &mut dropped);
        self.fluids.clear(&inside, &mut dropped);
        count
    }

    /// 排着的刻有几条。 / How many ticks are scheduled.
    pub fn scheduled_len(&self) -> usize {
        self.blocks.scheduled.len() + self.fluids.scheduled.len()
    }

    /// 这一格这种流体是不是已经排着一条流体刻。
    pub fn has_scheduled_fluid(&self, pos: BlockPos, fluid: i32) -> bool {
        self.fluids.has_scheduled(pos, fluid)
    }

    /// `getBlockTicks().hasScheduledTick`。
    pub fn has_scheduled_tick(&self, pos: BlockPos, block: usize) -> bool {
        self.blocks.has_scheduled(pos, block)
    }

    /// `getBlockTicks().willTickThisTick`：已经到期、这一刻还没轮到的计划刻。
    pub fn will_tick_this_tick(&self, pos: BlockPos, block: usize) -> bool {
        self.blocks.will_tick_this_tick(pos, block)
    }

    /// 全部排队的方块计划刻，按执行顺序，搁置的也算。oracle 用它比较结果。
    pub fn pending(&self) -> impl Iterator<Item = ScheduledTick> {
        self.blocks
            .pending()
            .map(|(order, pos, block)| ScheduledTick {
                pos,
                block,
                trigger_tick: order.trigger_tick,
                priority: order.priority,
            })
    }

    /// 全部排队的流体计划刻，按执行顺序，搁置的也算。
    pub fn pending_fluids(&self) -> impl Iterator<Item = ScheduledFluidTick> {
        self.fluids
            .pending()
            .map(|(order, pos, fluid)| ScheduledFluidTick {
                pos,
                fluid,
                trigger_tick: order.trigger_tick,
                priority: order.priority,
            })
    }

    /// 到 `now` 为止到期的方块和流体计划刻条数，搁置的也算。
    ///
    /// How many block and fluid ticks are due by `now`, deferred ones included.
    pub fn due_count(&self, now: i64) -> usize {
        self.blocks.due_count(now) + self.fluids.due_count(now)
    }

    /// 把这一刻到期的方块计划刻取出来，同时把时钟拨到 `now`。
    ///
    /// `can_tick` 是调用方从 [`crate::Level::chunk_ticks_blocks`] 拿来的判断。
    pub(crate) fn collect_due(&mut self, now: i64, can_tick: &ChunkTickCheck<'_>) {
        // 时钟往前走了：上一刻的「本刻 tick 过」再也不会等于现在的时刻，全部丢掉。
        // 记录留到这里才清，是因为玩家的包在拨时钟之前处理，那时还要看上一刻的记录。
        //
        // The clock moved on: last tick's "ticked this tick" records can never match again.
        // They are kept until here because player packets are handled before the clock
        // advances and still read them.
        if now != self.now {
            self.ticked_entities.clear();
        }
        self.now = now;
        self.blocks.collect_due(now, can_tick);
    }

    /// 下一个要执行的方块计划刻。
    pub(crate) fn next_due(&mut self) -> Option<(BlockPos, usize)> {
        self.blocks.next_due()
    }

    /// 这一刻已经取出、还没跑的方块计划刻里，有没有一条的方块 ID 让 `matches` 为真。
    ///
    /// Whether any block tick taken out for this tick and not yet run has a block id for
    /// which `matches` holds.
    pub(crate) fn due_blocks_any(&self, matches: impl Fn(usize) -> bool) -> bool {
        self.blocks.running.iter().any(|&(_, block)| matches(block))
    }

    /// 从现在起记下跑过的方块计划刻，到 [`Self::forget_ran`] 为止。
    ///
    /// Remember the block ticks run from now on, until [`Self::forget_ran`].
    pub(crate) fn remember_ran(&mut self) {
        self.blocks.ran.get_or_insert_default();
    }

    /// 这一刻的方块计划刻跑完了（官方 `cleanupAfterTick`）。
    ///
    /// This tick's block ticks are done (vanilla `cleanupAfterTick`).
    pub(crate) fn forget_ran(&mut self) {
        self.blocks.ran = None;
    }

    /// 抄出 `min` 到 `max`（两端都算）的方块计划刻，交给 [`Self::paste_area`]。扫一遍队列。
    ///
    /// Copy the block ticks from `min` to `max` inclusive for [`Self::paste_area`]. Scans the
    /// queue once.
    pub fn copy_area(&self, min: BlockPos, max: BlockPos) -> AreaTicks {
        AreaTicks(self.blocks.in_area(min, max))
    }

    /// 官方 `LevelTicks.copyAreaFrom` 排入的那一半：每条挪 `offset`，到期时刻和优先级照旧，
    /// 目标那一格同一种方块已经排着就不排。`shift` 是两边时钟的差，同一张表是 0。
    ///
    /// 顺序号重新取，彼此的先后和源头相同，都排在已有的后面。官方从源头最大的那个号接着往上
    /// 编，不推进世界的计数，会和别处的撞号（撞了先后不定）；这里的号不能撞，见 [`TickOrder`]。
    ///
    /// The scheduling half of vanilla `LevelTicks.copyAreaFrom`: each tick moves by `offset` with
    /// its trigger time and priority kept, and is skipped where the same block is already
    /// scheduled at the target. `shift` is the difference between the two clocks, 0 within one
    /// table.
    ///
    /// Order numbers are taken anew: the copies keep their order among themselves and follow
    /// what is there. Vanilla numbers on from the source's highest without advancing the
    /// level's counter, so its numbers may repeat (leaving the order open); here they must
    /// not, see [`TickOrder`].
    pub fn paste_area(&mut self, ticks: AreaTicks, offset: BlockPos, shift: i64) {
        // 同一格同一种方块有两条（这一刻跑过又重新排上）时先收集到的那条算数。
        // Where one cell has two of the same block (run this tick and scheduled again), the one
        // gathered first counts.
        let mut seen = TickSet::default();
        let mut fresh: Vec<(TickOrder, usize)> = ticks
            .0
            .into_iter()
            .map(|(mut order, block)| {
                order.pos = order.pos.offset(offset.x, offset.y, offset.z);
                order.trigger_tick = order.trigger_tick.saturating_add(shift);
                (order, block)
            })
            .filter(|&(order, block)| {
                !self.blocks.has_scheduled(order.pos, block) && seen.insert((order.pos, block))
            })
            .collect();
        fresh.sort_by_key(|(order, _)| (order.sub_tick_order, order.pos));
        for (copied, block) in fresh {
            let order = TickOrder {
                trigger_tick: copied.trigger_tick,
                ..self.order(copied.pos, 0, copied.priority)
            };
            self.blocks.schedule(copied.pos, block, order);
            self.mark_scheduled(copied.pos.chunk());
        }
    }

    /// 方块的刻都跑完以后，取出这一刻到期的流体计划刻。
    pub(crate) fn collect_due_fluids(&mut self, can_tick: &ChunkTickCheck<'_>) {
        self.fluids.collect_due(self.now, can_tick);
    }

    /// 下一个要执行的流体计划刻。
    pub(crate) fn next_fluid_due(&mut self) -> Option<(BlockPos, i32)> {
        self.fluids.next_due()
    }

    /// 把一批区块里所有排着的计划刻装进盒子搬走。只在 tick 边界调用。
    ///
    /// 每条队列只扫一遍：开销和队列长度成正比，和要取多少个区块无关。
    /// **这里刻意不维护按区块的索引**：微基准里，每排一条刻多一次哈希和一次
    /// Vec push 会让「排完再跑完一百万条刻」从 350 ms 变 440 ms、滚动场景从
    /// 164 ms 变 226 ms，而排刻是红石和流体每刻都在做的热路径，取出区块只在
    /// 卸载和 region 拆合时发生。调用方要把一整刻要卸载的区块攒成一批，
    /// 每刻最多调一次 [`Self::take_chunks`]。
    ///
    /// 返回的 map 只含有排着刻的区块；`chunks` 里没有刻的区块不给键，也不给空盒子。
    /// 这一刻已经取出、还没跑完的清单不为空时返回 [`Err`]，因为那些刻已经不在队列里，
    /// 没法跟着区块走。别的区块的刻原地不动。
    pub fn take_chunks(
        &mut self,
        chunks: &BTreeSet<ChunkPos>,
    ) -> Result<BTreeMap<ChunkPos, ChunkTicks>, Busy> {
        if !self.ready_to_move_chunks() {
            return Err(Busy);
        }
        let blocks = self.blocks.take_chunks(chunks, self.now);
        let fluids = self.fluids.take_chunks(chunks, self.now);
        for &chunk in chunks {
            self.activity.marks.remove(&chunk);
        }
        self.activity
            .touched
            .retain(|chunk| !chunks.contains(chunk));
        self.last_chunk = None;
        let mut boxes: BTreeMap<ChunkPos, ChunkTicks> = blocks
            .into_iter()
            .map(|(chunk, blocks)| {
                (
                    chunk,
                    ChunkTicks {
                        blocks,
                        fluids: Vec::new(),
                    },
                )
            })
            .collect();
        for (chunk, fluids) in fluids {
            boxes
                .entry(chunk)
                .or_insert_with(|| ChunkTicks {
                    blocks: Vec::new(),
                    fluids: Vec::new(),
                })
                .fluids = fluids;
        }
        Ok(boxes)
    }

    /// 把 `chunk` 里所有排着的计划刻装进盒子搬走。只在 tick 边界调用。
    ///
    /// 见 [`Self::take_chunks`]：这也是一次全队列扫描，一次要搬多个区块时用批量接口。
    pub fn take_chunk(&mut self, chunk: ChunkPos) -> Result<ChunkTicks, Busy> {
        let chunks = [chunk].into_iter().collect();
        let mut boxes = self.take_chunks(&chunks)?;
        Ok(boxes.remove(&chunk).unwrap_or_else(|| ChunkTicks {
            blocks: Vec::new(),
            fluids: Vec::new(),
        }))
    }

    /// 只读快照：内容和 [`Self::take_chunks`] 相同，原表分毫不动，也不复制整张表。给已
    /// 加载区块的只读存档编码用（补 11）。和它一样是一次全队列扫描，一次要拍多个区块时
    /// 一起传进来。没有刻的区块不给键；tick 中途（有在途刻）时返回 `None`，调用方稍后
    /// 重试。
    ///
    /// Read-only snapshot with the contents of [`Self::take_chunks`], leaving
    /// the table untouched and without copying it. Used by the loaded-chunk
    /// read-only encoder (item 11). One scan of the whole queue like the other,
    /// so pass every chunk wanted at once. Chunks without ticks get no key;
    /// `None` mid-tick (there are running ticks), the caller retries later.
    pub fn snapshot_chunks(
        &self,
        chunks: &BTreeSet<ChunkPos>,
    ) -> Option<BTreeMap<ChunkPos, ChunkTicks>> {
        if !self.ready_to_move_chunks() {
            return None;
        }
        let mut boxes: BTreeMap<ChunkPos, ChunkTicks> = BTreeMap::new();
        self.blocks.copy_chunks(chunks, self.now, |chunk, tick| {
            boxes.entry(chunk).or_default().blocks.push(tick);
        });
        self.fluids.copy_chunks(chunks, self.now, |chunk, tick| {
            boxes.entry(chunk).or_default().fluids.push(tick);
        });
        Some(boxes)
    }

    /// 把盒子里的计划刻放回表里。只在 tick 边界调用。
    ///
    /// 调用方保证表里已经没有 `chunk` 的条目。到期时刻按这张表的 `now` 加上盒子里存的
    /// 相对延迟算出，所以从另一张时钟不同的表搬过来也能保持原来的剩余时间。
    pub fn insert_chunk(&mut self, ticks: ChunkTicks) {
        // 调用方保证表里已经没有这个区块的条目；盒子本身只装一个区块。
        debug_assert!(
            ticks
                .blocks
                .first()
                .map(|first| first.pos.chunk())
                .is_none_or(|chunk| {
                    ticks.blocks.iter().all(|tick| tick.pos.chunk() == chunk)
                        && ticks.fluids.iter().all(|tick| tick.pos.chunk() == chunk)
                })
        );
        self.blocks.insert_chunk(ticks.blocks, self.now);
        self.fluids.insert_chunk(ticks.fluids, self.now);
    }

    /// 岛合并前把这张表的全部绝对时刻平移 `delta`（`吸收方.now − 被吸收方.now`）：
    /// 时钟 `now`、两条队列和搁置表里每条刻的到期时刻、移动活塞的 `lastTicked`、
    /// 每个区块最近一次排刻的时刻。平移之后再跑，等于时钟本来就差 `delta` 时跑。
    /// 只在 tick 边界调用。
    ///
    /// Shift every absolute instant by `delta` (`absorber.now − absorbed.now`)
    /// before an island merge: the clock, every trigger instant in both queues
    /// and the deferred tables, moving pistons' `lastTicked`, and each chunk's
    /// last scheduling instant. Running after the shift equals running on a
    /// clock that was always `delta` apart. Tick boundary only.
    pub fn rebase(&mut self, delta: i64) {
        self.rebase_parts(delta, RebaseParts::ALL);
    }

    /// 只给改坏确认用：按 `parts` 只平移其中几样，测试据此确认漏掉任何一样都会被抓到。
    ///
    /// Break-it checks only: shift just the selected parts.
    #[doc(hidden)]
    pub fn rebase_parts(&mut self, delta: i64, parts: RebaseParts) {
        debug_assert!(self.ready_to_move_chunks());
        if parts.clock {
            self.now = self.now.saturating_add(delta);
        }
        if parts.queues {
            self.blocks.rebase(delta);
            self.fluids.rebase(delta);
        }
        if parts.pistons {
            for at in self.ticked_entities.values_mut() {
                *at = at.saturating_add(delta);
            }
        }
        if parts.activity {
            self.activity.rebase(delta);
        }
    }

    /// 拆出 `chunks` 这些区块的刻，造出另一个单元的计划刻队列。
    ///
    /// 两边各自的队列顺序都等于原全局顺序在该组区块上的子序列；`now` 两边相同。
    /// `unit` 是调用方给新单元分配的编号，进顺序号的高位，保证拆出去的那份
    /// 以后排新刻时不会和别的单元撞号（设计稿 4.7）。原表的单元编号不变。
    pub fn split_off(&mut self, chunks: &BTreeSet<ChunkPos>, unit: u64) -> Self {
        debug_assert!(self.ready_to_move_chunks());
        assert_ne!(unit, self.unit, "单元编号不能和原表相同");
        let blocks = self.blocks.split_off(chunks);
        let fluids = self.fluids.split_off(chunks);
        let mut ticked = HashMap::new();
        self.ticked_entities.retain(|pos, &mut at| {
            if chunks.contains(&pos.chunk()) {
                ticked.insert(*pos, at);
                false
            } else {
                true
            }
        });
        let activity = self.activity.split_off(chunks);
        self.last_chunk = None;
        Self {
            now: self.now,
            next_order: 0,
            blocks,
            fluids,
            ticked_entities: ticked,
            activity,
            last_chunk: None,
            unit,
        }
    }

    /// 岛拆分（岛的实施计划 3.3）：拆出 `chunks` 的刻，两边都保留原来的完整排序键。
    ///
    /// 和 [`Self::split_off`] 不同，新岛**不占新的单元编号**：单元编号和顺序号计数都
    /// 照抄原表，两边从同一个值接着往上数。同一个位置的刻只会由当时拥有它的那个岛排，
    /// 而拥有它的岛的计数总是不小于这个位置用过的任何顺序号（拆时照抄，合时取较大值），
    /// 所以（时刻、优先级、顺序号、位置）合并后仍然唯一；每个岛自己的刻按排入先后
    /// 执行，和从没拆过时在这一组区块上的先后相同。岛编号不进高位，就不会有 24 位
    /// 用完、或者编号复用后撞号的问题。
    ///
    /// Island split (island plan 3.3): both sides keep the full sort keys. Unlike
    /// [`Self::split_off`] the new island takes **no new unit number**: unit and
    /// order counter are copied and both sides count on from the same value.
    /// A position is only ever scheduled by the island owning it, whose counter
    /// is never below any order used at that position, so keys stay unique
    /// after a merge and each island runs its ticks in scheduling order.
    pub fn split_off_island(&mut self, chunks: &BTreeSet<ChunkPos>) -> Self {
        debug_assert!(self.ready_to_move_chunks());
        let blocks = self.blocks.split_off(chunks);
        let fluids = self.fluids.split_off(chunks);
        let mut ticked = HashMap::new();
        self.ticked_entities.retain(|pos, &mut at| {
            if chunks.contains(&pos.chunk()) {
                ticked.insert(*pos, at);
                false
            } else {
                true
            }
        });
        let activity = self.activity.split_off_island(chunks);
        self.last_chunk = None;
        Self {
            now: self.now,
            next_order: self.next_order,
            blocks,
            fluids,
            ticked_entities: ticked,
            activity,
            last_chunk: None,
            unit: self.unit,
        }
    }

    /// 把一个单元的队列并回来，结果等于「从没拆过」的状态。
    ///
    /// `TickOrder` 全局唯一，直接归并两条有序队列；`now` 取两者较大的那个，
    /// 顺序号计数取两者较大的那个（单元编号在高位，不会互相覆盖）。
    pub fn absorb(&mut self, other: Self) {
        debug_assert!(self.ready_to_move_chunks() && other.ready_to_move_chunks());
        self.now = self.now.max(other.now);
        self.next_order = self.next_order.max(other.next_order);
        self.blocks.absorb(other.blocks);
        self.fluids.absorb(other.fluids);
        self.ticked_entities.extend(other.ticked_entities);
        self.activity.absorb(other.activity);
        self.last_chunk = None;
    }
}

/// [`BlockTicks::copy_area`] 抄出来的方块计划刻。
///
/// The block ticks [`BlockTicks::copy_area`] copied.
#[derive(Debug, Clone)]
pub struct AreaTicks(Vec<(TickOrder, usize)>);

/// 一个区块的全部计划刻，方块和流体各一条，按各自原来的执行顺序排。
///
/// 每条都存相对延迟而不是绝对到期时刻：region 合并拆分、区块存盘和加载时
/// 两边的模拟时间不一定相同（见 `docs/world-model-design.md` 6.3 节）。
#[derive(Debug, Clone, Default)]
pub struct ChunkTicks {
    blocks: Vec<SavedTick<usize>>,
    fluids: Vec<SavedTick<i32>>,
}

/// 官方 `SavedTick`：位置、种类、优先级和相对延迟。
#[derive(Debug, Clone, Copy)]
struct SavedTick<T> {
    pos: BlockPos,
    kind: T,
    priority: TickPriority,
    delay: i64,
}

impl ChunkTicks {
    /// 空盒子，供存档解码时逐条填入。
    pub fn empty() -> Self {
        Self {
            blocks: Vec::new(),
            fluids: Vec::new(),
        }
    }

    /// 把 `later` 接在后面，同一格同一种已经有的不再加，官方 `ProtoChunkTicks.schedule`
    /// 就是这样去重的。
    ///
    /// Append `later`, skipping positions that already hold a tick of the same kind, the way
    /// vanilla's `ProtoChunkTicks.schedule` deduplicates.
    pub fn append(&mut self, later: Self) {
        fn join<T: Copy + Eq + Hash>(into: &mut Vec<SavedTick<T>>, later: Vec<SavedTick<T>>) {
            let seen: std::collections::HashSet<_> =
                into.iter().map(|tick| (tick.pos, tick.kind)).collect();
            into.extend(
                later
                    .into_iter()
                    .filter(|tick| !seen.contains(&(tick.pos, tick.kind))),
            );
        }
        join(&mut self.blocks, later.blocks);
        join(&mut self.fluids, later.fluids);
    }

    /// 盒子里的方块刻，按执行顺序。存档编码和读回后用。
    pub fn block_ticks(&self) -> impl Iterator<Item = (BlockPos, usize, TickPriority, i64)> + '_ {
        self.blocks
            .iter()
            .map(|tick| (tick.pos, tick.kind, tick.priority, tick.delay))
    }

    /// 盒子里的流体刻，按执行顺序。
    pub fn fluid_ticks(&self) -> impl Iterator<Item = (BlockPos, i32, TickPriority, i64)> + '_ {
        self.fluids
            .iter()
            .map(|tick| (tick.pos, tick.kind, tick.priority, tick.delay))
    }

    /// 按官方 `LevelChunkTicks.unpack` 的顺序追加一条方块刻。
    pub fn push_block(&mut self, entry: crate::archive::ticks::SavedEntry) {
        if let crate::archive::ticks::SavedEntry::Block {
            pos,
            block,
            priority,
            delay,
        } = entry
        {
            self.blocks.push(SavedTick {
                pos,
                kind: block,
                priority,
                delay,
            });
        }
    }

    /// 按官方 `LevelChunkTicks.unpack` 的顺序追加一条流体刻。
    pub fn push_fluid(&mut self, entry: crate::archive::ticks::SavedEntry) {
        if let crate::archive::ticks::SavedEntry::Fluid {
            pos,
            fluid,
            priority,
            delay,
        } = entry
        {
            self.fluids.push(SavedTick {
                pos,
                kind: fluid,
                priority,
                delay,
            });
        }
    }
}

impl<T: Copy + Eq + Hash> TickQueue<T> {
    /// 扫一遍队列，按区块把要搬走的刻分组。每个盒子里的条目天然是执行顺序。
    ///
    /// 搁置表里这个区块的刻也一起装盒：它们的到期时刻已经过去，相对延迟是负数或 0，
    /// 排在这个区块其它刻前面，彼此仍按原来的排序键。
    fn take_chunks(
        &mut self,
        chunks: &BTreeSet<ChunkPos>,
        now: i64,
    ) -> BTreeMap<ChunkPos, Vec<SavedTick<T>>> {
        if chunks.is_empty() {
            return BTreeMap::new();
        }
        let mut boxes: BTreeMap<ChunkPos, Vec<SavedTick<T>>> = BTreeMap::new();
        // 先放搁置的刻，按完整排序键排好；它们全都已经到期，延迟不会大于 0。
        for chunk in chunks {
            let Some(entries) = self.deferred.remove(chunk) else {
                continue;
            };
            let mut entries = entries;
            entries.sort_unstable_by_key(|(order, _, _)| *order);
            for (order, pos, kind) in entries {
                self.scheduled.remove(&(pos, kind));
                boxes.entry(*chunk).or_default().push(SavedTick {
                    pos,
                    kind,
                    priority: order.priority,
                    delay: order.trigger_tick.saturating_sub(now),
                });
            }
        }
        let mut taken: Vec<(ChunkPos, TickOrder, BlockPos, T)> = Vec::new();
        // `extract_if` 在 Rust 1.96 之前不稳定，用 retain 一次扫描完成删除和分组。
        self.queue.retain(|&order, &mut (pos, kind)| {
            let chunk = pos.chunk();
            if !chunks.contains(&chunk) {
                return true;
            }
            taken.push((chunk, order, pos, kind));
            false
        });
        for (chunk, order, pos, kind) in taken {
            self.scheduled.remove(&(pos, kind));
            boxes.entry(chunk).or_default().push(SavedTick {
                pos,
                kind,
                priority: order.priority,
                delay: order.trigger_tick.saturating_sub(now),
            });
        }
        boxes
    }

    /// 按 [`Self::take_chunks`] 装盒的顺序把 `chunks` 里的刻逐条复制给 `emit`，队列不动。
    /// Copy the ticks of `chunks` to `emit` in the order [`Self::take_chunks`]
    /// boxes them, leaving the queue alone.
    fn copy_chunks(
        &self,
        chunks: &BTreeSet<ChunkPos>,
        now: i64,
        mut emit: impl FnMut(ChunkPos, SavedTick<T>),
    ) {
        let saved = |order: TickOrder, pos, kind| SavedTick {
            pos,
            kind,
            priority: order.priority,
            delay: order.trigger_tick.saturating_sub(now),
        };
        for (&chunk, entries) in &self.deferred {
            if !chunks.contains(&chunk) {
                continue;
            }
            let mut entries: Vec<&(TickOrder, BlockPos, T)> = entries.iter().collect();
            entries.sort_unstable_by_key(|(order, _, _)| *order);
            for &&(order, pos, kind) in &entries {
                emit(chunk, saved(order, pos, kind));
            }
        }
        for (&order, &(pos, kind)) in &self.queue {
            let chunk = pos.chunk();
            if chunks.contains(&chunk) {
                emit(chunk, saved(order, pos, kind));
            }
        }
    }

    /// `LevelChunkTicks.unpack`：子序号从 `-条目数` 开始递增的负数。
    /// 盒子里的条目按（到期时刻，优先级，子序号）排好，只有（时刻，优先级）相同的
    /// 两条刻才会比到子序号，所以按这个顺序重新分配递增编号和官方按子序号存等价。
    fn insert_chunk(&mut self, saved: Vec<SavedTick<T>>, now: i64) {
        let first = -(saved.len() as i64);
        for (sub_tick_order, entry) in (first..).zip(saved) {
            let order = TickOrder {
                trigger_tick: now.saturating_add(entry.delay),
                priority: entry.priority,
                sub_tick_order,
                pos: entry.pos,
            };
            debug_assert!(order.sub_tick_order < 0);
            self.schedule(entry.pos, entry.kind, order);
        }
    }
}

/// 三个盒子都要求 `Send + Debug`：区块束会被 move 到别的线程（4.4 节）。
const _: fn() = || {
    fn assert_send_debug<T: Send + fmt::Debug>() {}
    assert_send_debug::<ChunkTicks>();
};

#[cfg(test)]
mod tests {
    use std::{
        cell::Cell,
        collections::{HashMap, HashSet},
    };

    use super::*;

    const POS: BlockPos = BlockPos::new(1, 2, 3);
    const OTHER: BlockPos = BlockPos::new(4, 5, 6);

    /// 默认行为：所有区块都能 tick。
    fn all_chunks_tick(_: ChunkPos) -> bool {
        true
    }

    /// 一组可变的「现在哪些区块冻结」，用来给两次 collect 之间换状态。
    struct FrozenMask(Cell<u32>);

    impl FrozenMask {
        fn new(mask: u32) -> Self {
            Self(Cell::new(mask))
        }

        fn set(&self, mask: u32) {
            self.0.set(mask);
        }

        fn mask(&self) -> u32 {
            self.0.get()
        }

        fn check(&self) -> impl Fn(ChunkPos) -> bool + '_ {
            |chunk| (self.0.get() & (1_u32 << chunk.x.rem_euclid(32) as u32)) == 0
        }
    }

    /// 清掉一片里的刻，在途的、冻结攒着的都算，外面的不动，清完还能再排。
    /// Clearing a box drops waiting, due and frozen ticks in it, leaves the rest, and the cells can
    /// be scheduled again.
    #[test]
    fn clearing_a_box_forgets_its_ticks_only() {
        let far = BlockPos::new(40, 5, 6);
        let mut ticks = BlockTicks::default();
        for pos in [POS, OTHER, far] {
            ticks.schedule(pos, 7, 1, TickPriority::Normal);
            ticks.schedule(pos, 8, 5, TickPriority::Normal);
        }
        // 远处那块冻着，它的刻到期了也攒着。 / The far chunk is frozen, so its due tick is held.
        ticks.collect_due(1, &|chunk: ChunkPos| chunk.x == 0);
        assert_eq!(ticks.clear(|pos| pos == POS || pos == far), 4);
        assert_eq!(
            std::iter::from_fn(|| ticks.next_due()).collect::<Vec<_>>(),
            [(OTHER, 7)]
        );
        ticks.schedule(POS, 8, 3, TickPriority::Normal);
        assert_eq!(drain(&mut ticks, 6), [(POS, 8), (OTHER, 8)]);
        assert_eq!(ticks.scheduled_len(), 0);
    }

    fn drain(ticks: &mut BlockTicks, now: i64) -> Vec<(BlockPos, usize)> {
        ticks.collect_due(now, &all_chunks_tick);
        std::iter::from_fn(|| ticks.next_due()).collect()
    }

    fn drain_fluids(ticks: &mut BlockTicks, now: i64) -> Vec<(BlockPos, i32)> {
        ticks.collect_due(now, &all_chunks_tick);
        ticks.collect_due_fluids(&all_chunks_tick);
        std::iter::from_fn(|| ticks.next_fluid_due()).collect()
    }

    /// 「这一格的方块实体本刻 tick 过」只在当刻有用。飞行器每一刻都在新的位置上留下记录，
    /// 时钟往前走了以后这些记录必须清掉，不然表会一直长。
    ///
    /// "This cell's block entity ticked this tick" only matters within that tick. A flying
    /// machine leaves a record at a new position every tick; once the clock moves on they must
    /// go, or the table grows without bound.
    #[test]
    fn records_of_block_entity_ticks_do_not_outlive_their_tick() {
        let mut ticks = BlockTicks::new();
        for now in 1..=1_000 {
            drain(&mut ticks, now);
            let pos = BlockPos::new(now as i32, 64, 0);
            ticks.note_block_entity_tick(pos);
            assert!(ticks.entity_ticked_this_tick(pos));
        }
        // 最后一刻的记录要留到下一刻开始：玩家的包在时钟往前拨之前处理。
        // The last tick's record stays until the next tick starts: player packets are handled
        // before the clock advances.
        assert!(ticks.entity_ticked_this_tick(BlockPos::new(1_000, 64, 0)));
        assert_eq!(ticks.ticked_entities.len(), 1);
    }

    #[test]
    fn ticks_run_when_they_are_due() {
        let mut ticks = BlockTicks::new();
        ticks.schedule(POS, 7, 2, TickPriority::Normal);
        assert!(ticks.has_scheduled_tick(POS, 7));
        assert_eq!(drain(&mut ticks, 1), []);
        assert_eq!(drain(&mut ticks, 2), [(POS, 7)]);
        assert!(!ticks.has_scheduled_tick(POS, 7));
    }

    #[test]
    fn the_same_block_is_only_queued_once() {
        let mut ticks = BlockTicks::new();
        ticks.schedule(POS, 7, 5, TickPriority::Normal);
        ticks.schedule(POS, 7, 1, TickPriority::Normal);
        ticks.schedule(POS, 8, 5, TickPriority::Normal);
        assert_eq!(ticks.pending().count(), 2);
        // 第二次排队被丢弃，到期时间还是第一次的。
        assert_eq!(drain(&mut ticks, 1), []);
    }

    #[test]
    fn order_is_time_then_priority_then_arrival() {
        let mut ticks = BlockTicks::new();
        ticks.schedule(POS, 1, 2, TickPriority::Normal);
        ticks.schedule(POS, 2, 1, TickPriority::Low);
        ticks.schedule(POS, 3, 1, TickPriority::High);
        ticks.schedule(OTHER, 3, 1, TickPriority::High);
        assert_eq!(
            drain(&mut ticks, 2),
            [(POS, 3), (OTHER, 3), (POS, 2), (POS, 1)]
        );
    }

    #[test]
    fn collected_ticks_are_visible_until_they_run() {
        let mut ticks = BlockTicks::new();
        ticks.schedule(POS, 1, 1, TickPriority::Normal);
        ticks.schedule(OTHER, 1, 1, TickPriority::Normal);
        ticks.collect_due(1, &all_chunks_tick);
        assert_eq!(ticks.next_due(), Some((POS, 1)));
        assert!(!ticks.will_tick_this_tick(POS, 1));
        assert!(ticks.will_tick_this_tick(OTHER, 1));
    }

    #[test]
    fn ticks_scheduled_while_running_wait_for_the_next_collection() {
        let mut ticks = BlockTicks::new();
        ticks.schedule(POS, 1, 1, TickPriority::Normal);
        ticks.collect_due(1, &all_chunks_tick);
        assert_eq!(ticks.next_due(), Some((POS, 1)));
        // 执行时再排一个 0 延迟的刻，它不属于这一刻的这一批。
        ticks.schedule(POS, 1, 0, TickPriority::Normal);
        assert_eq!(ticks.next_due(), None);
        assert_eq!(drain(&mut ticks, 2), [(POS, 1)]);
    }

    #[test]
    fn fluids_have_their_own_queue() {
        let mut ticks = BlockTicks::new();
        ticks.schedule(POS, 2, 5, TickPriority::Normal);
        ticks.schedule_fluid(POS, 2, 5, TickPriority::Normal);
        ticks.schedule_fluid(POS, 2, 1, TickPriority::Normal);
        ticks.schedule_fluid(POS, 1, 5, TickPriority::Normal);
        assert_eq!(ticks.pending().count(), 1);
        assert_eq!(ticks.pending_fluids().count(), 2);
        assert_eq!(drain_fluids(&mut ticks, 4), []);
        assert_eq!(drain_fluids(&mut ticks, 5), [(POS, 2), (POS, 1)]);
        // 方块的那一个还在自己的队列里等着。
        assert_eq!(ticks.next_due(), Some((POS, 2)));
        assert_eq!(ticks.pending_fluids().count(), 0);
    }

    #[test]
    fn one_tick_runs_at_most_the_official_number_of_ticks() {
        let mut ticks = BlockTicks::new();
        let count = MAX_TICKS_PER_TICK + 3;
        for x in 0..count {
            let pos = BlockPos::new(x as i32, 0, 0);
            ticks.schedule_fluid(pos, 1, 1, TickPriority::Normal);
        }
        assert_eq!(drain_fluids(&mut ticks, 1).len(), MAX_TICKS_PER_TICK);
        assert_eq!(drain_fluids(&mut ticks, 2).len(), 3);
    }

    /// 两个不同区块的位置。`POS` / `OTHER` 都在 0 号区块。
    const CHUNK_A: ChunkPos = ChunkPos::new(0, 0);
    const AWAY: BlockPos = BlockPos::new(20, 2, 3);
    const AWAY_2: BlockPos = BlockPos::new(21, 2, 3);
    const AWAY_3: BlockPos = BlockPos::new(22, 2, 3);

    /// 一个区块里所有待跑的刻，把流体也一起按各自的时刻收进来。
    fn all_due(ticks: &mut BlockTicks, now: i64) -> Vec<(BlockPos, i64)> {
        let mut out = Vec::new();
        ticks.collect_due(now, &all_chunks_tick);
        while let Some((pos, block)) = ticks.next_due() {
            out.push((pos, block as i64));
        }
        ticks.collect_due_fluids(&all_chunks_tick);
        while let Some((pos, fluid)) = ticks.next_fluid_due() {
            out.push((pos, i64::from(fluid)));
        }
        out
    }

    fn block_keys(ticks: &BlockTicks) -> Vec<ScheduledTick> {
        ticks.pending().collect()
    }

    fn fluid_keys(ticks: &BlockTicks) -> Vec<ScheduledFluidTick> {
        ticks.pending_fluids().collect()
    }

    #[test]
    fn taking_a_chunk_leaves_no_trace_and_keeps_other_chunks() {
        let mut ticks = BlockTicks::new();
        ticks.schedule(POS, 7, 3, TickPriority::High);
        ticks.schedule(OTHER, 8, 3, TickPriority::Low);
        ticks.schedule_fluid(POS, 2, 4, TickPriority::Normal);
        ticks.schedule(AWAY, 9, 3, TickPriority::High);
        ticks.schedule_fluid(AWAY, 3, 4, TickPriority::Normal);

        let boxed = ticks.take_chunk(CHUNK_A).unwrap();
        assert!(!ticks.has_scheduled_tick(POS, 7));
        assert!(!ticks.has_scheduled_tick(OTHER, 8));
        assert!(!ticks.will_tick_this_tick(POS, 7));
        assert!(ticks.has_scheduled_tick(AWAY, 9));
        assert_eq!(ticks.pending().count(), 1);
        assert_eq!(ticks.pending_fluids().count(), 1);
        assert!(format!("{boxed:?}").contains("ChunkTicks"));

        // 别的区块的到期时刻、优先级、种类都没变。
        assert_eq!(block_keys(&ticks)[0].trigger_tick, 3);
        assert_eq!(fluid_keys(&ticks)[0].trigger_tick, 4);
        assert_eq!(all_due(&mut ticks, 9), [(AWAY, 9), (AWAY, 3)]);

        // 取出的盒子放进新表，两条队列的条目和相对延迟都在。
        ticks.insert_chunk(boxed);
        assert!(ticks.has_scheduled_tick(POS, 7));
        assert!(ticks.has_scheduled_tick(OTHER, 8));
        assert_eq!(ticks.pending().count(), 2);
        assert_eq!(ticks.pending_fluids().count(), 1);
    }

    #[test]
    fn taking_and_putting_back_keeps_the_same_due_ticks() {
        let mut untouched = BlockTicks::new();
        let mut moved = BlockTicks::new();
        let entries = [
            (POS, 1, 2, TickPriority::High),
            (OTHER, 2, 2, TickPriority::High),
            (POS, 3, 5, TickPriority::Normal),
            (AWAY, 4, 2, TickPriority::High),
            (AWAY_2, 5, 2, TickPriority::Normal),
        ];
        for &(pos, block, delay, priority) in &entries {
            untouched.schedule(pos, block, delay, priority);
            moved.schedule(pos, block, delay, priority);
        }
        untouched.schedule_fluid(POS, 1, 2, TickPriority::Normal);
        moved.schedule_fluid(POS, 1, 2, TickPriority::Normal);
        untouched.schedule_fluid(AWAY, 2, 2, TickPriority::Normal);
        moved.schedule_fluid(AWAY, 2, 2, TickPriority::Normal);

        let boxed = moved.take_chunk(CHUNK_A).unwrap();
        assert!(moved.take_chunk(CHUNK_A).unwrap().blocks.is_empty());
        moved.insert_chunk(boxed);

        // 取出立刻原样放回：每一刻到期的刻和没搬过完全一样。
        for now in 0..8 {
            assert_eq!(all_due(&mut untouched, now), all_due(&mut moved, now));
        }
        assert_eq!(block_keys(&untouched), block_keys(&moved));
        assert_eq!(fluid_keys(&untouched), fluid_keys(&moved));
    }

    #[test]
    fn inserted_ticks_go_before_later_scheduled_ticks_of_the_same_time_and_priority() {
        let mut moved = BlockTicks::new();
        moved.schedule(POS, 1, 3, TickPriority::Normal);
        moved.schedule(OTHER, 2, 3, TickPriority::Normal);
        let boxed = moved.take_chunk(CHUNK_A).unwrap();

        // 同一（时刻，优先级）的刻在搬走之后才排：放入的要排在它前面。
        let mut target = BlockTicks::new();
        target.schedule(AWAY_3, 3, 3, TickPriority::Normal);
        target.insert_chunk(boxed);
        assert_eq!(
            target.pending().map(|tick| tick.pos).collect::<Vec<_>>(),
            [POS, OTHER, AWAY_3]
        );
    }

    #[test]
    fn a_boxes_relative_delay_survives_a_different_clock() {
        let mut source = BlockTicks::new();
        source.set_time(100);
        source.schedule(POS, 7, 5, TickPriority::Normal);
        source.schedule_fluid(OTHER, 2, 6, TickPriority::High);
        let boxed = source.take_chunk(CHUNK_A).unwrap();
        assert_eq!(boxed.blocks[0].delay, 5);
        assert_eq!(boxed.fluids[0].delay, 6);

        // 目标表的时钟晚 900 刻，剩余延迟仍是 5 / 6。
        let mut target = BlockTicks::new();
        target.set_time(1000);
        target.insert_chunk(boxed);
        let blocks = block_keys(&target);
        let fluids = fluid_keys(&target);
        assert_eq!(blocks[0].trigger_tick, 1005);
        assert_eq!(fluids[0].trigger_tick, 1006);
        assert_eq!(all_due(&mut target, 1004), []);
        assert_eq!(all_due(&mut target, 1006), [(POS, 7), (OTHER, 2)]);
    }

    #[test]
    fn take_chunks_boxes_several_chunks_in_one_scan() {
        let mut ticks = BlockTicks::new();
        ticks.schedule(POS, 1, 2, TickPriority::High);
        ticks.schedule(OTHER, 2, 2, TickPriority::Normal);
        ticks.schedule(AWAY, 3, 2, TickPriority::Low);
        ticks.schedule(AWAY_2, 4, 2, TickPriority::Low);
        ticks.schedule_fluid(POS, 5, 2, TickPriority::Normal);
        ticks.schedule_fluid(AWAY, 6, 2, TickPriority::Normal);
        let wanted: BTreeSet<ChunkPos> = [CHUNK_A, ChunkPos::new(1, 0), ChunkPos::new(9, 9)]
            .into_iter()
            .collect();

        let mut boxes = ticks.take_chunks(&wanted).unwrap();
        // 没有刻的区块不给键，也不给空盒子。
        assert_eq!(boxes.len(), 2);
        assert!(boxes.contains_key(&CHUNK_A));
        assert!(boxes.contains_key(&ChunkPos::new(1, 0)));
        assert_eq!(boxes.remove(&CHUNK_A).unwrap().blocks.len(), 2);
        let away = boxes.remove(&ChunkPos::new(1, 0)).unwrap();
        assert_eq!(away.blocks.len(), 2);
        assert_eq!(away.fluids.len(), 1);

        // 队列里什么都没剩下，别的区块的条目也一起被搬走了。
        assert_eq!(ticks.pending().count(), 0);
        assert_eq!(ticks.pending_fluids().count(), 0);
        assert!(!ticks.has_scheduled_tick(POS, 1));
        assert!(!ticks.has_scheduled_tick(AWAY, 3));

        // 空集合一次扫描都不做。
        assert!(ticks.take_chunks(&BTreeSet::new()).unwrap().is_empty());
    }

    /// 只读快照和在克隆上搬走的内容、顺序都一样（搁置的刻也在），原表不动；tick 中途不给。
    ///
    /// The read-only snapshot equals taking from a clone, contents and order
    /// (deferred ticks included), and leaves the table alone; none mid-tick.
    #[test]
    fn snapshot_chunks_equals_taking_from_a_clone() {
        let mut ticks = BlockTicks::new();
        ticks.schedule(POS, 1, 9, TickPriority::Low);
        ticks.schedule(OTHER, 2, 2, TickPriority::Normal);
        ticks.schedule(POS, 3, 2, TickPriority::High);
        ticks.schedule(AWAY, 3, 2, TickPriority::Low);
        ticks.schedule_fluid(POS, 5, 2, TickPriority::Normal);
        ticks.schedule_fluid(AWAY, 6, 7, TickPriority::Normal);
        for (trigger_tick, kind) in [(-1, 8), (-5, 7)] {
            let order = TickOrder {
                trigger_tick,
                priority: TickPriority::Normal,
                sub_tick_order: 0,
                pos: POS,
            };
            ticks
                .blocks
                .deferred
                .entry(CHUNK_A)
                .or_default()
                .push((order, POS, kind));
        }
        let wanted: BTreeSet<ChunkPos> = [CHUNK_A, ChunkPos::new(1, 0), ChunkPos::new(9, 9)]
            .into_iter()
            .collect();
        let before = format!("{ticks:?}");
        let copied = ticks.snapshot_chunks(&wanted).unwrap();
        assert_eq!(format!("{ticks:?}"), before);
        assert_eq!(copied.len(), 2);
        assert_eq!(copied[&CHUNK_A].blocks[0].kind, 7, "搁置的刻排在最前");
        let taken = ticks.clone().take_chunks(&wanted).unwrap();
        assert_eq!(format!("{copied:?}"), format!("{taken:?}"));

        ticks.schedule(POS, 1, 0, TickPriority::Normal);
        ticks.collect_due(ticks.now(), &all_chunks_tick);
        assert!(ticks.snapshot_chunks(&wanted).is_none());
    }

    /// 抄一块范围：挪过去、时刻和优先级照旧、彼此的先后不变，已经排着的留着原来那条，
    /// 范围外的和流体的不动。
    ///
    /// Copying a box: moved over with trigger time, priority and mutual order kept; what is
    /// already scheduled stays, and ticks outside the box and fluid ticks are left alone.
    #[test]
    fn copying_an_area_keeps_time_priority_and_order() {
        let at = |x: i32| BlockPos::new(x, 5, 0);
        let mut ticks = BlockTicks::new();
        ticks.schedule(at(1), 7, 4, TickPriority::Normal);
        ticks.schedule(at(0), 7, 4, TickPriority::Normal);
        ticks.schedule(at(2), 7, 4, TickPriority::High);
        ticks.schedule(at(2), 8, 2, TickPriority::Normal);
        ticks.schedule(at(3), 7, 1, TickPriority::Normal);
        ticks.schedule(BlockPos::new(1, 6, 0), 7, 1, TickPriority::Normal);
        ticks.schedule_fluid(at(1), 1, 1, TickPriority::Normal);
        // 目标那格已经有同一种方块的刻：留着它的 9 刻。
        // The target already has a tick for the same block: its 9 ticks stay.
        ticks.schedule(at(12), 7, 9, TickPriority::Low);
        let copied = ticks.copy_area(at(0), at(2));
        ticks.paste_area(copied.clone(), BlockPos::new(10, 0, 0), 0);
        let found: Vec<_> = ticks
            .pending()
            .filter(|tick| tick.pos.x >= 10)
            .map(|tick| (tick.pos.x, tick.block, tick.trigger_tick))
            .collect();
        assert_eq!(found, [(12, 8, 2), (11, 7, 4), (10, 7, 4), (12, 7, 9)]);
        assert_eq!(ticks.pending_fluids().count(), 1);
        assert!(ticks.dirty_contains(at(10).chunk()));

        // 抄到另一张表，时钟差 100。
        // Into another table whose clock is 100 ahead.
        let mut other = BlockTicks::new();
        other.set_time(100);
        other.paste_area(copied, BlockPos::new(0, 0, 0), 100);
        assert_eq!(drain(&mut other, 102), [(at(2), 8)]);
        assert_eq!(drain(&mut other, 104), [(at(2), 7), (at(1), 7), (at(0), 7)]);
        assert_eq!(other.pending().count(), 0);
    }

    /// 源和目标重叠：先抄齐再排，新排的不会再被抄一遍。
    ///
    /// Overlapping source and target: everything is gathered first, so nothing just scheduled
    /// is copied again.
    #[test]
    fn copying_onto_an_overlapping_area_moves_each_tick_once() {
        let at = |x: i32| BlockPos::new(x, 5, 0);
        let mut ticks = BlockTicks::new();
        for x in 0..3 {
            ticks.schedule(at(x), 7 + x as usize, 1 + x, TickPriority::Normal);
        }
        let copied = ticks.copy_area(at(0), at(2));
        ticks.paste_area(copied, BlockPos::new(1, 0, 0), 0);
        let mut found: Vec<_> = ticks
            .pending()
            .map(|tick| (tick.pos.x, tick.block, tick.trigger_tick))
            .collect();
        found.sort_unstable();
        assert_eq!(
            found,
            [
                (0, 7, 1),
                (1, 7, 1),
                (1, 8, 2),
                (2, 8, 2),
                (2, 9, 3),
                (3, 9, 3)
            ]
        );
    }

    /// 跑到一半时抄：跑过的、正要跑的、搁置的都算；跑过又重新排上的，先跑过的那条算数。
    /// 不记跑过的刻时、这一刻跑完以后都没有那些。
    ///
    /// Copying halfway through a tick: ticks already run, about to run and held back all count,
    /// and of one run and scheduled again the one already run counts. Without remembering, or
    /// once the tick is over, those are gone.
    #[test]
    fn copying_halfway_through_a_tick_takes_what_ran() {
        let at = |x: i32| BlockPos::new(x, 5, 0);
        let start = |remember: bool| {
            let gate = FrozenMask::new(1 << 2);
            let mut ticks = BlockTicks::new();
            for x in [0, 1, 40] {
                ticks.schedule(at(x), 7, 1, TickPriority::Normal);
            }
            ticks.collect_due(1, &gate.check());
            if remember {
                ticks.remember_ran();
            }
            assert_eq!(ticks.next_due(), Some((at(0), 7)));
            ticks.schedule(at(0), 7, 5, TickPriority::Normal);
            ticks
        };
        let copies = |ticks: &mut BlockTicks| {
            let copied = ticks.copy_area(at(0), at(40));
            ticks.paste_area(copied, BlockPos::new(0, 0, 3), 0);
            let mut found: Vec<_> = ticks
                .pending()
                .filter(|tick| tick.pos.z == 3)
                .map(|tick| (tick.pos.x, tick.trigger_tick))
                .collect();
            found.sort_unstable();
            found
        };
        assert_eq!(copies(&mut start(true)), [(0, 1), (1, 1), (40, 1)]);
        assert_eq!(copies(&mut start(false)), [(0, 6), (1, 1), (40, 1)]);
        let mut over = start(true);
        over.forget_ran();
        assert_eq!(copies(&mut over), [(0, 6), (1, 1), (40, 1)]);
    }

    /// 只读查询和 `take_chunks` 用的是同一个前提，tick 中途问一次就能整批不动。
    #[test]
    fn the_ready_query_tracks_due_ticks_running() {
        let mut ticks = BlockTicks::new();
        ticks.schedule(POS, 1, 1, TickPriority::Normal);
        ticks.schedule_fluid(POS, 1, 1, TickPriority::Normal);
        assert!(ticks.ready_to_move_chunks());

        ticks.collect_due(1, &all_chunks_tick);
        assert!(!ticks.ready_to_move_chunks());
        assert!(ticks.next_due().is_some());
        assert!(ticks.ready_to_move_chunks());

        ticks.collect_due(1, &all_chunks_tick);
        ticks.collect_due_fluids(&all_chunks_tick);
        assert!(!ticks.ready_to_move_chunks());
        assert!(ticks.next_fluid_due().is_some());
        assert!(ticks.ready_to_move_chunks());

        let boxed = ticks.take_chunk(CHUNK_A).unwrap();
        ticks.insert_chunk(boxed);
        assert!(ticks.ready_to_move_chunks());
    }

    /// 每执行一条，`willTickThisTick` 都只认还没轮到的那些；这一刻里重新排的要等下一刻。
    ///
    /// After each executed tick `willTickThisTick` knows exactly the ones still to run; a tick
    /// scheduled again meanwhile waits for the next round.
    #[test]
    fn will_tick_this_tick_tracks_what_is_left_to_run() {
        let mut ticks = BlockTicks::new();
        let cells: Vec<(BlockPos, usize)> = (0..300)
            .map(|at| {
                (
                    BlockPos::new(at % 17 - 8, 64, at / 17 - 8),
                    1 + at as usize % 3,
                )
            })
            .collect();
        for &(pos, block) in &cells {
            ticks.schedule(pos, block, 1, TickPriority::Normal);
            assert!(!ticks.will_tick_this_tick(pos, block));
        }
        ticks.collect_due(1, &all_chunks_tick);
        for done in 0..cells.len() {
            let ran = ticks.next_due().unwrap();
            assert_eq!(ran, cells[done]);
            ticks.schedule(ran.0, ran.1, 1, TickPriority::Normal);
            for (at, &(pos, block)) in cells.iter().enumerate() {
                assert_eq!(ticks.will_tick_this_tick(pos, block), at > done);
                assert!(!ticks.will_tick_this_tick(pos, block + 3));
            }
        }
        assert_eq!(ticks.next_due(), None);
        ticks.collect_due(2, &all_chunks_tick);
        assert!(
            cells
                .iter()
                .all(|&(pos, block)| ticks.will_tick_this_tick(pos, block))
        );
    }

    #[test]
    fn take_chunks_is_busy_while_due_ticks_are_running() {
        let mut ticks = BlockTicks::new();
        ticks.schedule(POS, 1, 1, TickPriority::Normal);
        ticks.collect_due(1, &all_chunks_tick);
        assert!(matches!(
            ticks.take_chunks(&[CHUNK_A].into_iter().collect()),
            Err(Busy)
        ));
    }

    #[test]
    fn an_empty_box_round_trips() {
        let mut ticks = BlockTicks::new();
        let empty = ticks.take_chunk(CHUNK_A).unwrap();
        ticks.insert_chunk(empty);
        assert_eq!(ticks.pending().count(), 0);
        assert_eq!(ticks.pending_fluids().count(), 0);
        assert_eq!(drain(&mut ticks, 1), []);
    }

    #[test]
    fn taking_a_chunk_is_busy_while_due_ticks_are_running() {
        let mut ticks = BlockTicks::new();
        ticks.schedule(POS, 1, 1, TickPriority::Normal);
        ticks.schedule(AWAY, 1, 1, TickPriority::Normal);
        ticks.collect_due(1, &all_chunks_tick);
        assert!(matches!(ticks.take_chunk(CHUNK_A), Err(Busy)));
        // 跑完这一批之后就能搬了。
        assert!(ticks.next_due().is_some());
        assert!(ticks.next_due().is_some());
        assert!(ticks.take_chunk(CHUNK_A).is_ok());

        let mut ticks = BlockTicks::new();
        ticks.schedule_fluid(POS, 1, 1, TickPriority::Normal);
        ticks.collect_due(1, &all_chunks_tick);
        ticks.collect_due_fluids(&all_chunks_tick);
        assert!(matches!(ticks.take_chunk(CHUNK_A), Err(Busy)));
        assert_eq!(ticks.next_fluid_due(), Some((POS, 1)));
        assert!(ticks.take_chunk(CHUNK_A).is_ok());
    }

    /// `collect_due` 的便捷包装：判断直接来自这一刻的冻结位图。
    fn drain_blocks(
        ticks: &mut BlockTicks,
        now: i64,
        frozen: &FrozenMask,
    ) -> Vec<(BlockPos, usize)> {
        ticks.collect_due(now, &frozen.check());
        std::iter::from_fn(|| ticks.next_due()).collect()
    }

    fn drain_all_fluids(ticks: &mut BlockTicks, frozen: &FrozenMask) -> Vec<(BlockPos, i32)> {
        ticks.collect_due_fluids(&frozen.check());
        std::iter::from_fn(|| ticks.next_fluid_due()).collect()
    }

    /// 冻结期间到期的刻不执行、不丢、不改到期时刻；恢复后按原来的排序键
    /// 和别的区块的刻合在一起执行，到期时刻早的先执行。
    #[test]
    fn frozen_chunks_defer_due_ticks_and_merge_them_back_in_order() {
        let frozen = FrozenMask::new(1 << 0);
        let mut ticks = BlockTicks::new();
        // 区块 A 冻结，B 能 tick。A 有 1 / 2 刻到期的刻，B 有 2 / 3 刻到期的刻。
        ticks.schedule(POS, 10, 1, TickPriority::Normal);
        ticks.schedule(OTHER, 11, 2, TickPriority::Normal);
        ticks.schedule(AWAY, 20, 2, TickPriority::High);
        ticks.schedule(AWAY_2, 21, 3, TickPriority::Normal);
        assert_eq!(drain_blocks(&mut ticks, 1, &frozen), []);
        assert_eq!(drain_blocks(&mut ticks, 2, &frozen), [(AWAY, 20)]);
        assert_eq!(drain_blocks(&mut ticks, 3, &frozen), [(AWAY_2, 21)]);
        // 搁置的刻仍然排着：has_scheduled_tick 为真，重复排刻被去重，
        // will_tick_this_tick 为假，pending 里还看得见、到期时刻不变。
        assert!(ticks.has_scheduled_tick(POS, 10));
        assert!(ticks.has_scheduled_tick(OTHER, 11));
        assert!(!ticks.will_tick_this_tick(POS, 10));
        assert!(!ticks.will_tick_this_tick(OTHER, 11));
        ticks.schedule(POS, 10, 1, TickPriority::ExtremelyHigh);
        assert_eq!(ticks.pending().count(), 2);
        assert_eq!(
            ticks
                .pending()
                .map(|tick| tick.trigger_tick)
                .collect::<Vec<_>>(),
            [1, 2]
        );

        // 恢复的那一刻，A 里 1 / 2 刻到期的两条和 B 里同一刻到期的一条合在一起，
        // 按（到期时刻，优先级，子序号）执行：旧的 1 刻先跑。
        ticks.schedule(AWAY_3, 30, 0, TickPriority::ExtremelyLow);
        frozen.set(0);
        assert_eq!(
            drain_blocks(&mut ticks, 3, &frozen),
            [(POS, 10), (OTHER, 11), (AWAY_3, 30)]
        );
        assert_eq!(ticks.pending().count(), 0);
    }

    /// 搁置表和主队列混在一起时，`pending()` 仍按（时刻，优先级，子序号）输出，
    /// 且是惰性的：只取开头几条不会碰后面的条目。
    #[test]
    fn pending_merges_deferred_and_main_queues_in_sort_order() {
        let frozen = FrozenMask::new(1 << 0);
        let mut ticks = BlockTicks::new();
        // 冻结区块 A 的 1 / 3 刻，区块 B 的 2 / 4 刻；分别有到期和未到期的。
        ticks.schedule(POS, 1, 1, TickPriority::Normal);
        ticks.schedule(OTHER, 2, 3, TickPriority::Normal);
        ticks.schedule(AWAY, 3, 2, TickPriority::Normal);
        ticks.schedule(AWAY_2, 4, 4, TickPriority::Normal);
        assert_eq!(drain_blocks(&mut ticks, 2, &frozen), [(AWAY, 3)]);
        // A 里的 1 到期被搁置、3 还在主队列；B 里的 4 也在主队列。
        let keys: Vec<_> = ticks
            .pending()
            .map(|tick| (tick.trigger_tick, tick.pos))
            .collect();
        assert_eq!(keys, [(1, POS), (3, OTHER), (4, AWAY_2)]);
        // 只取第一条也不用把整条队列排一遍。
        assert_eq!(
            ticks.pending().next().map(|tick| tick.trigger_tick),
            Some(1)
        );
    }

    /// 冻结期间新排的刻到期后也被搁置；流体有自己那张搁置表。
    #[test]
    fn ticks_scheduled_while_frozen_are_deferred_when_they_become_due() {
        let frozen = FrozenMask::new(1 << 0);
        let mut ticks = BlockTicks::new();
        ticks.schedule(POS, 1, 1, TickPriority::Normal);
        assert_eq!(drain_blocks(&mut ticks, 1, &frozen), []);
        // 冻结期间排的新刻进主队列，到期时才被搁置。
        ticks.schedule(OTHER, 2, 1, TickPriority::High);
        ticks.schedule_fluid(POS, 3, 1, TickPriority::Normal);
        ticks.schedule_fluid(AWAY, 4, 1, TickPriority::Normal);
        assert_eq!(drain_blocks(&mut ticks, 2, &frozen), []);
        assert_eq!(drain_all_fluids(&mut ticks, &frozen), [(AWAY, 4)]);
        assert_eq!(ticks.pending().count(), 2);
        assert_eq!(ticks.pending_fluids().count(), 1);
        assert!(ticks.has_scheduled_tick(OTHER, 2));

        frozen.set(0);
        assert_eq!(drain_blocks(&mut ticks, 2, &frozen), [(POS, 1), (OTHER, 2)]);
        assert_eq!(drain_all_fluids(&mut ticks, &frozen), [(POS, 3)]);
        assert_eq!(ticks.pending().count(), 0);
        assert_eq!(ticks.pending_fluids().count(), 0);
    }

    /// 装盒把搁置的刻一起带走：相对延迟是负数或 0，排在这个区块其它刻前面，
    /// 彼此的相对顺序保持；放回后到期时如果区块又冻结，会再次被搁置。
    #[test]
    fn deferred_ticks_survive_the_chunk_box_and_keep_their_order() {
        let frozen = FrozenMask::new(1 << 0);
        let mut ticks = BlockTicks::new();
        ticks.schedule(POS, 1, 1, TickPriority::Normal);
        ticks.schedule(OTHER, 2, 2, TickPriority::Normal);
        ticks.schedule_fluid(POS, 3, 1, TickPriority::Normal);
        // 1 刻到期时区块 A 冻结，POS 的方块刻/流体刻都被搁置；OTHER 还没到期。
        assert_eq!(drain_blocks(&mut ticks, 1, &frozen), []);
        assert_eq!(drain_all_fluids(&mut ticks, &frozen), []);
        assert!(!ticks.will_tick_this_tick(POS, 1));
        // 搁置的两条已经到期，OTHER 下一刻才到期。
        // The two deferred ones are due, OTHER only at the next tick.
        assert_eq!(ticks.due_count(1), 2);
        assert_eq!(ticks.due_count(2), 3);

        let boxed = ticks.take_chunk(CHUNK_A).unwrap();
        assert!(!ticks.has_scheduled_tick(POS, 1));
        assert_eq!(ticks.pending().count(), 0);
        assert_eq!(ticks.pending_fluids().count(), 0);
        // 盒子里四条刻：两条搁置的（延迟 0）在前，两条还没到期的（延迟 1）在后。
        assert_eq!(boxed.blocks.len(), 2);
        assert_eq!(boxed.fluids.len(), 1);
        assert_eq!(boxed.blocks[0].pos, POS);
        assert_eq!(boxed.blocks[0].delay, 0);
        assert_eq!(boxed.blocks[1].pos, OTHER);
        assert_eq!(boxed.blocks[1].delay, 1);

        // 放回时全部进主队列；区块还冻结，到期的两条再次被搁置。
        ticks.insert_chunk(boxed);
        assert_eq!(ticks.pending().count(), 2);
        assert_eq!(ticks.pending_fluids().count(), 1);
        assert_eq!(drain_blocks(&mut ticks, 2, &frozen), []);
        assert_eq!(drain_all_fluids(&mut ticks, &frozen), []);
        assert_eq!(ticks.pending().count(), 2);
        frozen.set(0);
        assert_eq!(drain_blocks(&mut ticks, 2, &frozen), [(POS, 1), (OTHER, 2)]);
        assert_eq!(drain_all_fluids(&mut ticks, &frozen), [(POS, 3)]);
    }

    /// 固定种子的 xorshift，随机测不用引入依赖。
    struct Rng(u64);

    impl Rng {
        fn new(seed: u64) -> Self {
            Self(seed)
        }

        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
    }

    fn random_priority(value: u64) -> TickPriority {
        match value % 7 {
            0 => TickPriority::ExtremelyHigh,
            1 => TickPriority::VeryHigh,
            2 => TickPriority::High,
            3 => TickPriority::Normal,
            4 => TickPriority::Low,
            5 => TickPriority::VeryLow,
            _ => TickPriority::ExtremelyLow,
        }
    }

    /// 一条随机排的刻，位置由下标唯一确定，保证每条都真的排上。
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    struct Entry {
        pos: BlockPos,
        kind: i64,
        delay: i32,
        priority: TickPriority,
        fluid: bool,
    }

    fn random_entries(rng: &mut Rng, count: usize) -> Vec<Entry> {
        (0..count)
            .map(|index| {
                let value = rng.next();
                // 下标本身保证位置唯一，4 个区块轮流用。
                let pos = BlockPos::new(
                    ((index as i32 % 4) * 16) + (index as i32 / 4 % 16),
                    (index / 64) as i32,
                    (index / 1024) as i32,
                );
                let fluid = index % 3 == 0;
                Entry {
                    pos,
                    kind: (1 + index % 5) as i64,
                    delay: (value >> 14 & 15) as i32,
                    priority: random_priority(value >> 18),
                    fluid,
                }
            })
            .collect()
    }

    fn schedule_entries(ticks: &mut BlockTicks, entries: &[Entry]) {
        for entry in entries {
            if entry.fluid {
                ticks.schedule_fluid(entry.pos, entry.kind as i32, entry.delay, entry.priority);
            } else {
                ticks.schedule(entry.pos, entry.kind as usize, entry.delay, entry.priority);
            }
        }
    }

    /// 岛拆分的两条路径（搬走的少 → 就地删；搬走的多 → 两边整批建树）结果逐条相同。
    /// 改坏确认：把 `split_off` 里 `moving.contains` 换成「恒假」，两种规模下拆出去的
    /// 那份都是空的、原表还留着要搬走的刻，断言会报出来。
    ///
    /// The two paths of an island split (few move: delete in place; many move:
    /// bulk rebuild) give identical results. Break-it check: making
    /// `moving.contains` always false leaves the outgoing part empty and the
    /// moved ticks behind, which the assertions catch at both sizes.
    #[test]
    fn island_split_rebuilds_both_sides_identically_at_either_size() {
        let entries = random_entries(&mut Rng::new(0x5eed_1234), 4000);
        // 位置按 (index % 4) 落在 4 个区块里，另外两条在别的区块。
        // Positions fall in four chunks by (index % 4), plus two elsewhere.
        for moved in [2_i32, 3] {
            let wanted: BTreeSet<ChunkPos> = (0..moved).map(|x| ChunkPos::new(x, 0)).collect();
            let mut reference = BlockTicks::new();
            schedule_entries(&mut reference, &entries);
            let mut split = BlockTicks::new();
            schedule_entries(&mut split, &entries);
            let child = split.split_off_island(&wanted);
            let expected_moved: Vec<_> = reference
                .pending()
                .filter(|tick| wanted.contains(&tick.pos.chunk()))
                .map(|tick| (tick.pos, tick.block, tick.trigger_tick, tick.priority))
                .collect();
            let expected_kept: Vec<_> = reference
                .pending()
                .filter(|tick| !wanted.contains(&tick.pos.chunk()))
                .map(|tick| (tick.pos, tick.block, tick.trigger_tick, tick.priority))
                .collect();
            let got_moved: Vec<_> = child
                .pending()
                .map(|tick| (tick.pos, tick.block, tick.trigger_tick, tick.priority))
                .collect();
            let got_kept: Vec<_> = split
                .pending()
                .map(|tick| (tick.pos, tick.block, tick.trigger_tick, tick.priority))
                .collect();
            assert_eq!(got_moved, expected_moved, "搬走 {moved} 个区块：拆出去的刻");
            assert_eq!(got_kept, expected_kept, "搬走 {moved} 个区块：留下的刻");
            // 合回来也逐条等于「从没拆过」。
            // Absorbing back is identical to never having split.
            split.absorb(child);
            let restored: Vec<_> = split
                .pending()
                .map(|tick| (tick.pos, tick.block, tick.trigger_tick, tick.priority))
                .collect();
            let all: Vec<_> = reference
                .pending()
                .map(|tick| (tick.pos, tick.block, tick.trigger_tick, tick.priority))
                .collect();
            assert_eq!(restored, all, "搬走 {moved} 个区块：合回来");
        }
    }

    /// 排刻会记「本刻活动过的区块」和「最近一次排刻时刻」；执行侧零新增操作。
    #[test]
    fn touched_chunks_and_last_scheduled_track_scheduling_only() {
        let mut ticks = BlockTicks::new();
        assert!(ticks.drain_touched_chunks().is_empty());
        assert_eq!(ticks.last_scheduled(CHUNK_A), None);
        ticks.set_time(7);
        ticks.schedule(POS, 1, 2, TickPriority::Normal);
        // 同一个区块连排两条：touched 里只出现一次。
        ticks.schedule_fluid(OTHER, 2, 2, TickPriority::Normal);
        ticks.schedule(AWAY, 3, 2, TickPriority::Normal);
        let mut touched = ticks.drain_touched_chunks();
        touched.sort_unstable();
        assert_eq!(touched, [CHUNK_A, AWAY.chunk()]);
        assert_eq!(ticks.last_scheduled(CHUNK_A), Some(7));
        assert_eq!(ticks.last_scheduled(AWAY.chunk()), Some(7));
        assert_eq!(ticks.last_scheduled(ChunkPos::new(7, 7)), None);

        // 执行和冻结都不改 last_scheduled，也不往 touched 里加东西。
        assert_eq!(drain(&mut ticks, 9), [(POS, 1), (AWAY, 3)]);
        assert_eq!(ticks.last_scheduled(CHUNK_A), Some(7));
        assert!(ticks.drain_touched_chunks().is_empty());

        // 下一刻同一个区块又排刻：重新进 touched，时刻推进。
        ticks.set_time(8);
        ticks.schedule(POS, 1, 1, TickPriority::Normal);
        assert_eq!(ticks.drain_touched_chunks(), [CHUNK_A]);
        assert_eq!(ticks.last_scheduled(CHUNK_A), Some(8));
    }

    /// 存盘脏位与原来 BTreeSet 的行为一致：排刻标脏、取走后清空、顺序升序。
    #[test]
    fn dirty_marks_keep_the_archive_behaviour() {
        let mut ticks = BlockTicks::new();
        ticks.schedule(POS, 1, 2, TickPriority::Normal);
        ticks.schedule(AWAY, 3, 2, TickPriority::Normal);
        assert!(ticks.dirty_contains(CHUNK_A));
        assert!(ticks.dirty_contains(AWAY.chunk()));
        assert_eq!(
            ticks.take_dirty(),
            [CHUNK_A, AWAY.chunk()].into_iter().collect()
        );
        assert!(!ticks.dirty_contains(CHUNK_A));
        assert!(ticks.take_dirty().is_empty());
    }

    /// 区块卸载时丢掉标记，表不无限长；很久没活动的标记在取脏时回收。
    #[test]
    fn marks_are_pruned_and_move_with_the_chunk_box() {
        let mut ticks = BlockTicks::new();
        ticks.set_time(10);
        ticks.schedule(POS, 1, 2, TickPriority::Normal);
        assert_eq!(ticks.drain_touched_chunks(), [CHUNK_A]);
        let wanted: BTreeSet<ChunkPos> = [CHUNK_A].into_iter().collect();
        let mut boxed = ticks.take_chunks(&wanted).unwrap();
        assert_eq!(ticks.last_scheduled(CHUNK_A), None);
        ticks.insert_chunk(boxed.remove(&CHUNK_A).unwrap());
        // 放回的盒子不重新标脏（等价原来的 insert_chunk 不碰 dirty）。
        assert!(!ticks.dirty_contains(CHUNK_A));

        ticks.schedule(AWAY, 3, 2, TickPriority::Normal);
        assert!(ticks.take_dirty().contains(&AWAY.chunk()));
        ticks.set_time(10 + QUIET_TICKS + 1);
        assert!(ticks.take_dirty().is_empty());
        assert_eq!(ticks.last_scheduled(AWAY.chunk()), None);
    }

    /// 计数为 0 的区块整盒取放不会碰别的区块的刻。
    #[test]
    fn empty_chunks_skip_the_queue_scan() {
        let mut ticks = BlockTicks::new();
        ticks.schedule(AWAY, 1, 3, TickPriority::Normal);
        let wanted: BTreeSet<ChunkPos> = [CHUNK_A, ChunkPos::new(9, 9)].into_iter().collect();
        assert!(ticks.take_chunks(&wanted).unwrap().is_empty());
        assert_eq!(block_keys(&ticks)[0].pos, AWAY);
        assert_eq!(drain(&mut ticks, 3), [(AWAY, 1)]);
    }

    /// 拆成两个单元再并回来，结果和从没拆过逐条相同；两边的队列顺序都等于
    /// 原全局顺序在该组区块上的子序列。
    #[test]
    fn island_split_keeps_each_side_in_scheduling_order_and_merges_without_collisions() {
        let a = |x: i32| BlockPos::new(x, 64, 0);
        let b = |x: i32| BlockPos::new(32 + x, 64, 0);
        let mut control = BlockTicks::new();
        let mut split = BlockTicks::new();
        // 两组交错地排，同一时刻、同一优先级，只靠顺序号分先后。
        for x in 0..4 {
            for table in [&mut control, &mut split] {
                table.schedule(a(x), 1, 2, TickPriority::Normal);
                table.schedule(b(x), 1, 2, TickPriority::Normal);
            }
        }
        let wanted: BTreeSet<ChunkPos> = [ChunkPos::new(2, 0)].into_iter().collect();
        let mut island = split.split_off_island(&wanted);
        assert_eq!(island.unit, split.unit, "岛不占新的单元编号");
        assert_eq!(island.next_order, split.next_order);
        // 拆开以后两边各自在同一格排新刻（种类不同），合回来不撞键。
        for table in [&mut control, &mut split] {
            table.schedule(a(0), 2, 1, TickPriority::Normal);
        }
        control.schedule(b(0), 2, 1, TickPriority::Normal);
        island.schedule(b(0), 2, 1, TickPriority::Normal);
        let side = |ticks: &BlockTicks, chunk: i32| -> Vec<(BlockPos, usize, i64)> {
            ticks
                .pending()
                .filter(|tick| tick.pos.chunk().x == chunk)
                .map(|tick| (tick.pos, tick.block, tick.trigger_tick))
                .collect()
        };
        // 每一边的执行顺序都是对照在这一组区块上的子序列。
        assert_eq!(side(&split, 0), side(&control, 0));
        assert_eq!(side(&island, 2), side(&control, 2));
        split.absorb(island);
        assert_eq!(split.pending().count(), control.pending().count());
        assert_eq!(side(&split, 0), side(&control, 0));
        assert_eq!(side(&split, 2), side(&control, 2));
    }

    #[test]
    fn split_off_and_absorb_keep_the_global_order() {
        const COUNT: usize = 2000;
        let entries = random_entries(&mut Rng::new(0x51ed_270b_c1f4_a83d), COUNT);
        let mut reference = BlockTicks::new();
        let mut split = BlockTicks::new();
        schedule_entries(&mut reference, &entries);
        schedule_entries(&mut split, &entries);

        let wanted: BTreeSet<ChunkPos> = (0..2).map(|x| ChunkPos::new(x, 0)).collect();
        let mut unit = split.split_off(&wanted, 1);
        // 拆出去的那份只剩这两个区块；原表只剩另外两个。
        let unit_keys: Vec<_> = unit.pending().map(|tick| tick.pos).collect();
        assert!(!unit_keys.is_empty());
        assert!(unit_keys.iter().all(|pos| wanted.contains(&pos.chunk())));
        assert!(
            split
                .pending()
                .all(|tick| !wanted.contains(&tick.pos.chunk()))
        );

        // 各自跑到全部到期，把两份执行序列按完整排序键归并后和参照比。
        let mut left = Vec::new();
        let mut right = Vec::new();
        for now in 0..18 {
            for (pos, kind) in {
                split.collect_due(now, &all_chunks_tick);
                std::iter::from_fn(|| split.next_due()).collect::<Vec<_>>()
            } {
                left.push((pos, kind as i64));
            }
            for (pos, kind) in {
                unit.collect_due(now, &all_chunks_tick);
                std::iter::from_fn(|| unit.next_due()).collect::<Vec<_>>()
            } {
                right.push((pos, kind as i64));
            }
        }
        let expected: Vec<_> = (0..18)
            .flat_map(|now| {
                reference.collect_due(now, &all_chunks_tick);
                std::iter::from_fn(|| reference.next_due())
                    .map(|(pos, kind)| (pos, kind as i64))
                    .collect::<Vec<_>>()
            })
            .collect();
        // 每一刻里，原表的序列恰好是两份单元序列按（时刻、优先级、顺序号）交错的结果；
        // 用「按位置去重后的集合 + 每条刻的到期时刻」比较，避免依赖交错顺序。
        assert_eq!(left.len() + right.len(), expected.len());
        let mut a = left
            .iter()
            .map(|(pos, kind)| (*pos, *kind))
            .collect::<Vec<_>>();
        let mut b = expected
            .iter()
            .map(|(pos, kind)| (*pos, *kind))
            .collect::<Vec<_>>();
        a.extend(right.iter().map(|(pos, kind)| (*pos, *kind)));
        a.sort_unstable_by_key(|(pos, _)| *pos);
        b.sort_unstable_by_key(|(pos, _)| *pos);
        assert_eq!(a, b, "拆开跑完的刻集合和参照逐条相同");

        // 原样合并：pending 的顺序等于从没拆过的全局顺序。
        let mut unused = BlockTicks::new();
        schedule_entries(&mut unused, &entries);
        let mut merged = BlockTicks::new();
        schedule_entries(&mut merged, &entries);
        let unit = merged.split_off(&wanted, 1);
        merged.absorb(unit);
        assert_eq!(block_keys(&merged), block_keys(&unused));
        assert_eq!(fluid_keys(&merged), fluid_keys(&unused));
        assert_eq!(
            unused.take_chunk(CHUNK_A).unwrap().blocks.len(),
            merged.take_chunk(CHUNK_A).unwrap().blocks.len()
        );
    }

    /// 随机排一批刻，随机取出放回若干区块，再把所有刻跑完。
    /// 性质：每条刻恰好跑一次，到期时刻不变；同一个区块内部的相对顺序不变；
    /// 和别的区块的刻之间只允许「放入的排在同（时刻，优先级）的刻前面」这一种差别。
    #[test]
    fn random_take_and_insert_keeps_every_tick_once_in_order() {
        const COUNT: usize = 3000;
        let entries = random_entries(&mut Rng::new(0x9e37_79b9_7f4a_7c15), COUNT);
        let mut untouched = BlockTicks::new();
        let mut moved = BlockTicks::new();
        schedule_entries(&mut untouched, &entries);
        schedule_entries(&mut moved, &entries);

        let mut rng = Rng::new(0x2545_f491_4f6c_dd1d);
        let mut moved_chunks = HashSet::new();
        for _ in 0..12 {
            let chunk = ChunkPos::new((rng.next() & 3) as i32, 0);
            let boxed = moved.take_chunk(chunk).unwrap();
            moved.insert_chunk(boxed);
            moved_chunks.insert(chunk);
        }

        assert_eq!(block_keys(&moved).len(), block_keys(&untouched).len());
        assert_eq!(fluid_keys(&moved).len(), fluid_keys(&untouched).len());

        // 逐刻跑到全部到期：两条队列都取干净。
        let mut left = Vec::new();
        let mut right = Vec::new();
        for now in 0..18 {
            left.extend(all_due(&mut untouched, now));
            right.extend(all_due(&mut moved, now));
        }
        assert_eq!(left.len(), COUNT);
        assert_eq!(right.len(), COUNT);

        // 每条刻按位置、种类、到期时刻对得上（位置唯一，没有同格查重的干扰）。
        let mut left_by_pos: HashMap<BlockPos, i64> = HashMap::new();
        let mut right_by_pos: HashMap<BlockPos, i64> = HashMap::new();
        for &(pos, kind) in &left {
            assert!(left_by_pos.insert(pos, kind).is_none());
        }
        for &(pos, kind) in &right {
            assert!(right_by_pos.insert(pos, kind).is_none());
        }
        assert_eq!(left_by_pos, right_by_pos);

        // 同一个被搬过的区块内部，相对顺序不变。
        for &chunk in &moved_chunks {
            let in_chunk = |run: &[(BlockPos, i64)]| {
                run.iter()
                    .filter(|&&(pos, _)| pos.chunk() == chunk)
                    .copied()
                    .collect::<Vec<_>>()
            };
            assert_eq!(
                in_chunk(&left),
                in_chunk(&right),
                "区块 {chunk:?} 的内部顺序"
            );
        }

        // 没被搬过的区块，和所有其它区块一起在整条执行序列里的相对顺序不变。
        let untouched_chunks = |run: &[(BlockPos, i64)]| {
            run.iter()
                .filter(|&&(pos, _)| !moved_chunks.contains(&pos.chunk()))
                .copied()
                .collect::<Vec<_>>()
        };
        assert_eq!(untouched_chunks(&left), untouched_chunks(&right));

        // 剩下的差别只可能在同（时刻，优先级）的刻之间：按（时刻，优先级）给每条刻
        // 编号后，没搬过的序列和搬过的序列里这个编号序列必须完全相同。
        let by_entry: HashMap<BlockPos, &Entry> = entries.iter().map(|e| (e.pos, e)).collect();
        let key_sequence = |run: &[(BlockPos, i64)]| {
            run.iter()
                .map(|&(pos, _)| {
                    let entry = by_entry[&pos];
                    (entry.delay, entry.priority, entry.fluid)
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(key_sequence(&left), key_sequence(&right));
    }

    /// 朴素的参照实现：每个区块一条按排序键排好的队列，每刻对能 tick 的区块
    /// 取出到期的刻，全局按排序键归并。方块和流体各跑一遍。
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    struct RefTick {
        order: TickOrder,
        pos: BlockPos,
        kind: i64,
    }

    /// 一条队列的参照状态：按区块分好，每条留完整排序键。
    #[derive(Default)]
    struct RefQueue {
        by_chunk: BTreeMap<ChunkPos, Vec<RefTick>>,
    }

    impl RefQueue {
        fn schedule(&mut self, tick: RefTick) {
            self.by_chunk
                .entry(tick.pos.chunk())
                .or_default()
                .push(tick);
        }

        fn due(&mut self, now: i64, frozen: u32, out: &mut Vec<RefTick>) {
            for (&chunk, queue) in &mut self.by_chunk {
                // 冻结位图按 x 的位取，和 `Frozen::check` 的判定一致。
                if frozen & (1_u32 << chunk.x as u32) != 0 {
                    continue;
                }
                let mut rest = Vec::with_capacity(queue.len());
                for &tick in queue.iter() {
                    if tick.order.trigger_tick <= now {
                        out.push(tick);
                    } else {
                        rest.push(tick);
                    }
                }
                *queue = rest;
            }
            for queue in self.by_chunk.values_mut() {
                queue.sort_unstable_by_key(|tick| tick.order);
            }
        }

        fn is_empty(&self) -> bool {
            self.by_chunk.values().all(Vec::is_empty)
        }
    }

    /// 随机冻结 / 恢复四个区块、随机排刻、随机推进时间，逐刻和 [`BlockTicks`]
    /// 比较方块和流体的执行序列。种子固定，几秒内跑完。
    #[test]
    fn random_freeze_and_thaw_matches_a_naive_per_chunk_reference() {
        const CHUNKS: i32 = 4;
        const STEPS: usize = 900;
        let mut rng = Rng::new(0x51ed_270b_c1f4_a83d);
        let mut ticks = BlockTicks::new();
        let mut reference = [RefQueue::default(), RefQueue::default()];
        let frozen = FrozenMask::new(0);
        let mut now = 0_i64;

        for step in 0..STEPS {
            // 随机冻结或恢复一个区块；四个区块的冻结位落在低四位。
            let changed = (rng.next() % CHUNKS as u64) as i32;
            let bit = 1_u32 << changed;
            let mask = frozen.mask();
            frozen.set(if rng.next() & 1 == 0 {
                mask | bit
            } else {
                mask & !bit
            });
            // 每次都把时钟拨到 now 再排刻，这样代码里的 scheduled/参照里的 order 一致。
            ticks.set_time(now);

            // 每刻随机排若干条刻，位置由 (step, index) 唯一确定，避免同格查重。
            // y 限制在 0..16，x/z 都是非负的，所以 chunk.x 不会是负数。
            let count = (rng.next() % 4) as usize;
            for index in 0..count {
                let value = rng.next();
                let chunk = (value % CHUNKS as u64) as i32;
                let local = (step as i32 * 5 + index as i32) % 16;
                let pos = BlockPos::new(chunk * 16 + local, (step % 16) as i32, (step / 16) as i32);
                let fluid = value >> 3 & 1 == 1;
                let delay = (value >> 4 & 7) as i32;
                let priority = random_priority(value >> 8);
                let kind = (1 + (value >> 12 & 3)) as i64;
                let queue = usize::from(fluid);
                let before = ticks.next_order;
                if fluid {
                    ticks.schedule_fluid(pos, kind as i32, delay, priority);
                } else {
                    ticks.schedule(pos, kind as usize, delay, priority);
                }
                // 同格同种排队被去重时 `next_order` 不动，参照也别收这一条。
                if ticks.next_order != before {
                    let order = TickOrder {
                        trigger_tick: now.saturating_add(i64::from(delay)),
                        priority,
                        sub_tick_order: before as i64,
                        pos,
                    };
                    reference[queue].schedule(RefTick { order, pos, kind });
                }
            }

            // 参照：两条队列各自按 (时刻, 优先级, 子序号, 位置) 归并。
            let mask = frozen.mask();
            let mut expected = [Vec::new(), Vec::new()];
            reference[0].due(now, mask, &mut expected[0]);
            reference[1].due(now, mask, &mut expected[1]);
            expected[0].sort_unstable_by_key(|tick| tick.order);
            expected[1].sort_unstable_by_key(|tick| tick.order);

            // 被测：方块刻、流体刻各收一次，判断是同一份冻结位图。
            ticks.collect_due(now, &frozen.check());
            let mut ran_blocks = Vec::new();
            while let Some((pos, kind)) = ticks.next_due() {
                ran_blocks.push((pos, kind as i64));
            }
            ticks.collect_due_fluids(&frozen.check());
            let mut ran_fluids = Vec::new();
            while let Some((pos, kind)) = ticks.next_fluid_due() {
                ran_fluids.push((pos, i64::from(kind)));
            }

            let expected_blocks: Vec<_> = expected[0]
                .iter()
                .map(|tick| (tick.pos, tick.kind))
                .collect();
            let expected_fluids: Vec<_> = expected[1]
                .iter()
                .map(|tick| (tick.pos, tick.kind))
                .collect();
            assert_eq!(
                ran_blocks, expected_blocks,
                "第 {step} 刻的方块刻，now={now}"
            );
            assert_eq!(
                ran_fluids, expected_fluids,
                "第 {step} 刻的流体刻，now={now}"
            );
            now += (rng.next() % 3) as i64;
        }

        // 最后放开全部区块，跑到所有刻都执行完，两边一个不剩。
        frozen.set(0);
        let mut final_blocks = Vec::new();
        let mut final_fluids = Vec::new();
        for _ in 0..12 {
            let mut expected = [Vec::new(), Vec::new()];
            reference[0].due(now, 0, &mut expected[0]);
            reference[1].due(now, 0, &mut expected[1]);
            final_blocks.extend(expected[0].iter().map(|tick| (tick.pos, tick.kind)));
            final_fluids.extend(expected[1].iter().map(|tick| (tick.pos, tick.kind)));
            ticks.collect_due(now, &frozen.check());
            while ticks.next_due().is_some() {}
            ticks.collect_due_fluids(&frozen.check());
            while ticks.next_fluid_due().is_some() {}
            now += 1;
        }
        assert!(reference.iter().all(RefQueue::is_empty));
        assert_eq!(ticks.pending().count(), 0);
        assert_eq!(ticks.pending_fluids().count(), 0);
        assert!(!final_blocks.is_empty() && !final_fluids.is_empty());
    }

    /// 粗基准，用 `cargo test --release -p mc-bamboo-blocks ticks_bench -- --ignored --nocapture` 跑。
    /// 排满再跑完，以及每刻排一批跑一批；输入固定，改动前后对比耗时。
    #[test]
    #[ignore]
    fn ticks_bench() {
        use std::{
            hint::black_box,
            time::{Duration, Instant},
        };

        const TOTAL: usize = 1_000_000;
        const PER_TICK: usize = 1000;
        const TICKS: i64 = 1000;

        /// 固定种子的 xorshift，避免给这个 crate 加依赖。
        struct Rng(u64);

        impl Rng {
            fn next(&mut self) -> u64 {
                self.0 ^= self.0 << 13;
                self.0 ^= self.0 >> 7;
                self.0 ^= self.0 << 17;
                self.0
            }
        }

        fn priority(value: u64) -> TickPriority {
            match value % 7 {
                0 => TickPriority::ExtremelyHigh,
                1 => TickPriority::VeryHigh,
                2 => TickPriority::High,
                3 => TickPriority::Normal,
                4 => TickPriority::Low,
                5 => TickPriority::VeryLow,
                _ => TickPriority::ExtremelyLow,
            }
        }

        fn schedule(ticks: &mut BlockTicks, rng: &mut Rng, first: usize, count: usize) {
            for index in first..first + count {
                let value = rng.next();
                let pos = BlockPos::new(
                    (value & 0xffff) as i32 - 32768,
                    (value >> 16 & 0xff) as i32,
                    (value >> 24 & 0xffff) as i32 - 32768,
                );
                ticks.schedule(
                    pos,
                    (value >> 40 & 0xff) as usize,
                    (index % 17) as i32,
                    priority(value >> 48),
                );
            }
        }

        fn run_due(ticks: &mut BlockTicks, now: i64) -> usize {
            ticks.collect_due(now, &all_chunks_tick);
            let mut ran = 0;
            while let Some((pos, block)) = ticks.next_due() {
                black_box((pos, block));
                ran += 1;
            }
            ran
        }

        fn measure(mut run: impl FnMut() -> usize) -> (Duration, usize) {
            let warmup = run();
            let mut best = Duration::MAX;
            let mut count = 0;
            for _ in 0..5 {
                let started = Instant::now();
                count = run();
                best = best.min(started.elapsed());
            }
            assert_eq!(warmup, count);
            (best, count)
        }

        let (batch_time, batch_count) = measure(|| {
            let mut ticks = BlockTicks::new();
            let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
            schedule(&mut ticks, &mut rng, 0, TOTAL);
            let mut ran = 0;
            for now in 0..17 {
                ran += run_due(&mut ticks, now);
            }
            assert_eq!(ran, TOTAL, "每条刻都应该恰好跑一次");
            ran
        });

        let (rolling_time, rolling_count) = measure(|| {
            let mut ticks = BlockTicks::new();
            let mut rng = Rng(0x2545_f491_4f6c_dd1d);
            let mut ran = 0;
            for now in 0..TICKS {
                schedule(&mut ticks, &mut rng, (now as usize) * PER_TICK, PER_TICK);
                ran += run_due(&mut ticks, now);
            }
            for now in TICKS..TICKS + 17 {
                ran += run_due(&mut ticks, now);
            }
            assert_eq!(ran, TOTAL, "每条刻都应该恰好跑一次");
            ran
        });

        println!(
            "batch:   {batch_count} ticks, best of 5: {:.3} ms ({:.0} ns/tick)",
            batch_time.as_secs_f64() * 1000.0,
            batch_time.as_nanos() as f64 / batch_count as f64
        );
        println!(
            "rolling: {rolling_count} ticks, best of 5: {:.3} ms ({:.0} ns/tick)",
            rolling_time.as_secs_f64() * 1000.0,
            rolling_time.as_nanos() as f64 / rolling_count as f64
        );

        /// 刻按 `chunks` 个区块分布，位置由下标唯一确定，避免同格查重吞掉条目。
        /// `chunks` 是 1<<n 时，cx / cz 各取低 n/2 位。
        fn shaped(
            side: i32,
            count: usize,
            rng: &mut Rng,
        ) -> Vec<(BlockPos, usize, i32, TickPriority)> {
            let mut out = Vec::with_capacity(count);
            let mut seen = std::collections::HashSet::new();
            for index in 0..count {
                let value = rng.next();
                let i = index as i32;
                let (cx, cz) = (i % side, (i / side) % side);
                // 每个区块里的第 slot 条刻，展开成 (x, y, z) 保证位置唯一。
                let slot = (i / (side * side)) as u64;
                let pos = BlockPos::new(
                    cx * 16 + (slot & 15) as i32,
                    (slot >> 8) as i32,
                    cz * 16 + ((slot >> 4) & 15) as i32,
                );
                assert!(seen.insert((pos, 0_usize)), "形状里有重复位置");
                out.push((
                    pos,
                    1 + (slot % 251) as usize,
                    (index % 17) as i32,
                    priority(value >> 48),
                ));
            }
            out
        }

        /// 一种形状的 batch / rolling 耗时，五轮取最小值。
        fn shaped_run(label: &str, side: i32, count: usize, seed: u64) {
            let per_tick = (count / 1000).max(1);
            let measure = |rolling: bool| -> Duration {
                let mut best = Duration::MAX;
                for _ in 0..5 {
                    let mut ticks = BlockTicks::new();
                    let mut rng = Rng(seed);
                    let entries = shaped(side, count, &mut rng);
                    let started = Instant::now();
                    let mut ran = 0;
                    if rolling {
                        for now in 0..1000_i64 {
                            for &(pos, kind, delay, prio) in
                                &entries[(now as usize) * per_tick..(now as usize + 1) * per_tick]
                            {
                                ticks.schedule(pos, kind, delay, prio);
                            }
                            ran += run_due(&mut ticks, now);
                        }
                        // 最后几刻排的刻还没到期，多跑几刻收干净。
                        for now in 1000_i64..1017 {
                            ran += run_due(&mut ticks, now);
                        }
                    } else {
                        for &(pos, kind, delay, prio) in &entries {
                            ticks.schedule(pos, kind, delay, prio);
                        }
                        for now in 0..17 {
                            ran += run_due(&mut ticks, now);
                        }
                    }
                    best = best.min(started.elapsed());
                    assert_eq!(ran, count, "每条刻都应该恰好跑一次");
                }
                best
            };
            let batch = measure(false);
            let rolling = measure(true);
            println!(
                "{label}: batch {:.0} ns/tick, rolling {:.0} ns/tick",
                batch.as_nanos() as f64 / count as f64,
                rolling.as_nanos() as f64 / count as f64
            );
        }

        // 真实世界的形状：计划刻集中在少数有机器或流体的区块。
        // 单点形状（原 batch / rolling）保留为诊断项，不是硬指标。
        shaped_run("dense 16 chunks", 4, TOTAL, 0x9e37_79b9_7f4a_7c15);
        shaped_run("medium 1024 chunks", 32, TOTAL, 0x2545_f491_4f6c_dd1d);
        shaped_run("sparse 4096 chunks", 64, 100_000, 0x6a09_e667_f3bc_c909);

        /// 队列里有 `count` 条刻时，一次取出 16 个区块的耗时。
        fn take_16(count: usize) -> Duration {
            let chunks: BTreeSet<ChunkPos> = (0..16)
                .map(|index| ChunkPos::new(index % 4, index / 4))
                .collect();
            let mut best = Duration::MAX;
            for _ in 0..5 {
                let mut ticks = BlockTicks::new();
                let mut rng = Rng(0x6a09_e667_f3bc_c909);
                // 位置由下标唯一确定，均匀落在 4×4 个区块里，避免同格查重吞掉条目。
                for index in 0..count {
                    let value = rng.next();
                    let index = index as i32;
                    let pos = BlockPos::new(index & 63, (index >> 12) & 255, (index >> 6) & 63);
                    ticks.schedule(
                        pos,
                        (value >> 40 & 0xff) as usize,
                        20,
                        priority(value >> 48),
                    );
                }
                let started = Instant::now();
                let boxes = black_box(ticks.take_chunks(&chunks).unwrap());
                best = best.min(started.elapsed());
                assert_eq!(boxes.len(), 16);
            }
            best
        }

        let take_100k = take_16(100_000);
        let take_1m = take_16(1_000_000);
        println!(
            "take_chunks 16 chunks, queue 100k: {:.3} ms",
            take_100k.as_secs_f64() * 1000.0
        );
        println!(
            "take_chunks 16 chunks, queue   1M: {:.3} ms",
            take_1m.as_secs_f64() * 1000.0
        );
    }

    /// 平移测试的一份随机脚本：在 `base` 起的时钟上跑 `STEPS` 刻；`shift` 给出时，
    /// 第 `mid` 刻跑完后按 `parts` 平移 `delta`，之后的时钟都加上 `delta`。每刻的
    /// 观测一律换成「相对当刻时钟」的量，所以「平移后再跑」和「时钟本来就差
    /// `delta` 时跑」应该逐条相同。
    ///
    /// 每刻：刻开头先看活塞的 `lastTicked`（这时时钟还停在上一刻，平移的边界
    /// 就在这里），再取出到期的方块刻和流体刻（随机冻结一些区块，到期的刻进搁置表）、
    /// 记几次活塞 tick、随机排几条新刻，最后读全部排着的刻、每个区块最近排刻的时刻、
    /// 本刻活动清单，隔几刻取一次脏集合（会按时钟修剪活动表）。
    ///
    /// One random script for the rebase test, observed relative to the clock
    /// at every step so that "shift then run" must equal "run on a clock that
    /// was always `delta` apart".
    fn rebase_script(seed: u64, base: i64, shift: Option<(i64, i64, RebaseParts)>) -> Vec<String> {
        const STEPS: i64 = 160;
        const PISTONS: [BlockPos; 4] = [
            BlockPos::new(1, 64, 1),
            BlockPos::new(17, 64, 2),
            BlockPos::new(33, 64, 3),
            BlockPos::new(49, 64, 4),
        ];
        let chunks: Vec<ChunkPos> = (0..4).map(|x| ChunkPos::new(x, 0)).collect();
        let mut rng = Rng::new(seed | 1);
        let mut ticks = BlockTicks::new();
        let frozen = FrozenMask::new(0);
        let mut offset = 0;
        ticks.set_time(base);
        let mut out = Vec::new();
        for step in 1..=STEPS {
            let now = base + offset + step;
            let ticked: Vec<bool> = PISTONS
                .iter()
                .map(|&pos| ticks.entity_ticked_this_tick(pos))
                .collect();
            out.push(format!("{step} pistons-before {ticked:?}"));
            if rng.next().is_multiple_of(6) {
                frozen.set((rng.next() % 16) as u32);
            }
            ticks.collect_due(now, &frozen.check());
            let blocks: Vec<_> = std::iter::from_fn(|| ticks.next_due()).collect();
            ticks.collect_due_fluids(&frozen.check());
            let fluids: Vec<_> = std::iter::from_fn(|| ticks.next_fluid_due()).collect();
            out.push(format!("{step} due {blocks:?} {fluids:?}"));
            for _ in 0..rng.next() % 3 {
                let pos = PISTONS[(rng.next() % 4) as usize];
                ticks.note_block_entity_tick(pos);
            }
            let ticked: Vec<bool> = PISTONS
                .iter()
                .map(|&pos| ticks.entity_ticked_this_tick(pos))
                .collect();
            out.push(format!("{step} pistons-after {ticked:?}"));
            for _ in 0..rng.next() % 4 {
                let pos = BlockPos::new(
                    (rng.next() % 64) as i32,
                    (rng.next() % 4) as i32,
                    (rng.next() % 8) as i32,
                );
                let delay = (rng.next() % 12) as i32;
                let priority = random_priority(rng.next());
                if rng.next().is_multiple_of(3) {
                    ticks.schedule_fluid(pos, 1 + (rng.next() % 2) as i32, delay, priority);
                } else {
                    ticks.schedule(pos, 1 + (rng.next() % 3) as usize, delay, priority);
                }
            }
            let pending: Vec<_> = ticks
                .pending()
                .map(|tick| (tick.trigger_tick - now, tick.priority, tick.pos, tick.block))
                .collect();
            let fluids: Vec<_> = ticks
                .pending_fluids()
                .map(|tick| (tick.trigger_tick - now, tick.priority, tick.pos, tick.fluid))
                .collect();
            out.push(format!("{step} pending {pending:?} {fluids:?}"));
            let recent: Vec<Option<i64>> = chunks
                .iter()
                .map(|&chunk| ticks.last_scheduled(chunk).map(|at| at - now))
                .collect();
            out.push(format!("{step} recent {recent:?}"));
            out.push(format!("{step} touched {:?}", ticks.drain_touched_chunks()));
            if step % 5 == 0 {
                out.push(format!("{step} dirty {:?}", ticks.take_dirty()));
                let kept: Vec<bool> = chunks
                    .iter()
                    .map(|&chunk| ticks.activity.marks.contains_key(&chunk))
                    .collect();
                out.push(format!("{step} kept {kept:?}"));
            }
            if let Some((mid, delta, parts)) = shift
                && step == mid
            {
                ticks.rebase_parts(delta, parts);
                offset = delta;
            }
        }
        out
    }

    /// 计划刻一类的平移：随机脚本里「第 80 刻后平移 d 再跑」和「时钟本来就差 d」
    /// 逐刻观测相同；d 有正有负，起点也有负数（时刻可以平移到 0 以下）。
    ///
    /// Scheduled ticks: shifting by d mid-run equals a clock that was always d
    /// apart, for positive and negative d and negative bases.
    #[test]
    fn rebasing_block_ticks_equals_a_clock_that_was_always_apart() {
        for seed in 1..=40_u64 {
            let mut rng = Rng::new(seed * 7919);
            let base = (rng.next() % 4000) as i64 - 2000;
            let delta = (rng.next() % 6000) as i64 - 3000;
            let shifted = rebase_script(seed, base, Some((80, delta, RebaseParts::ALL)));
            let apart = rebase_script(seed, base + delta, None);
            assert_eq!(shifted, apart, "seed {seed} base {base} delta {delta}");
        }
    }

    /// 改坏确认：漏平移时钟、队列、活塞 `lastTicked`、最近排刻时刻里任何一样，
    /// 上面的比较都要报出来。
    ///
    /// Break-it check: leaving out any one part must be caught.
    #[test]
    fn leaving_out_any_part_of_the_block_tick_rebase_is_caught() {
        let all = RebaseParts::ALL;
        let broken = [
            (
                "clock",
                RebaseParts {
                    clock: false,
                    ..all
                },
            ),
            (
                "queues",
                RebaseParts {
                    queues: false,
                    ..all
                },
            ),
            (
                "pistons",
                RebaseParts {
                    pistons: false,
                    ..all
                },
            ),
            (
                "activity",
                RebaseParts {
                    activity: false,
                    ..all
                },
            ),
        ];
        for (name, parts) in broken {
            let caught = (1..=40_u64).any(|seed| {
                let mut rng = Rng::new(seed * 7919);
                let base = (rng.next() % 4000) as i64 - 2000;
                let delta = (rng.next() % 6000) as i64 - 3000;
                rebase_script(seed, base, Some((80, delta, parts)))
                    != rebase_script(seed, base + delta, None)
            });
            assert!(caught, "leaving out {name} went unnoticed");
        }
    }
}
