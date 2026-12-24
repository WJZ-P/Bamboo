//! 录制一次触发读到的状态和产生的效果，供离线算缓存命中率。
//!
//! [`Recording`] 包住一个 `&mut dyn Level`，自己实现 [`Level`] 和 [`LevelSideState`]：
//! 每个方法先转发给里面的世界，再把这次读（位置、类别、值）或写记进当前触发。
//! 方块逻辑里不经过 `Level` 的事件由 [`Level::observe`] 补进来，见 [`Observation`]。
//!
//! 录制只记不改：转发的返回值、调用顺序和副作用都和原来一样。驱动循环在触发边界
//! 调 `observe`，于是每条记录的范围就是「一次触发加它引起的全部连锁更新」。
//!
//! Records what a trigger reads and produces, for offline cache-hit-rate analysis.
//! [`Recording`] wraps a `&mut dyn Level` and implements [`Level`] and
//! [`LevelSideState`], forwarding every method and logging the read (position,
//! category, value) or write. Events that bypass `Level` arrive via
//! [`Level::observe`]. Recording never changes behaviour.

use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    hash::{BuildHasherDefault, Hash, Hasher},
    time::Instant,
};

use mc_bamboo_core::{BlockPos, ChunkPos, LightLayer, sign::SignContent};
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::item::ItemStack;

use crate::{
    BlockState, Container, HopperEntity, Level, LevelRandom,
    behaviour::machines::{
        BrewingStandEntity, CampfireEntity, FurnaceEntity, PistonMoving, ShulkerBoxEntity,
    },
    block_entity::{BlockEntity, BlockEvent},
    cache::{GuardRead, ReadMethod, guard::trigger_pos},
    cache::{ReplayEffect, RuntimeRecord, SectionKey},
    entity::{Entity, EntityPublic, EntityState, EntityStore, EntityUid},
    gamerules::BlockGameRules,
    level::{
        Effect, EquipTarget, LecternFacts, LevelEntities, LevelSideState, Observation, Trigger,
    },
    shape::Aabb,
    ticks::TickPriority,
    weather::{BlockWeather, PrecipitationFacts},
};

/// 一次读：位置（世界级的量没有位置）、读的是哪一类值、值的哈希。
///
/// 精确键用全部读项；段哈希键只用位置，值取整段内容哈希。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Read {
    pub pos: Option<BlockPos>,
    pub kind: u8,
    pub value: u64,
}

/// 一次写，按触发里的先后顺序排好。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Write {
    Block {
        pos: BlockPos,
        state: BlockState,
        flags: u32,
        applied: bool,
    },
    Redstone {
        pos: Option<BlockPos>,
        kind: u8,
        value: u64,
    },
    BlockEvent {
        event: BlockEvent,
        popped: Option<BlockEvent>,
    },
    BlockEntity {
        pos: BlockPos,
        kind: u8,
        value: u64,
    },
    Container {
        pos: BlockPos,
        kind: u8,
        value: u64,
    },
    Sign {
        pos: BlockPos,
        value: u64,
        applied: bool,
    },
    TickScheduled {
        pos: BlockPos,
        kind: i64,
        fluid: bool,
        delay: i32,
        priority: TickPriority,
    },
    Effect(u64),
    Ticker(u8),
}

impl Write {
    /// 这次写落在哪一格；没有位置的写返回 `None`。
    pub const fn pos(self) -> Option<BlockPos> {
        match self {
            Self::Block { pos, .. }
            | Self::Redstone { pos: Some(pos), .. }
            | Self::BlockEvent {
                event: BlockEvent { pos, .. },
                ..
            }
            | Self::BlockEntity { pos, .. }
            | Self::Container { pos, .. }
            | Self::Sign { pos, .. }
            | Self::TickScheduled { pos, .. } => Some(pos),
            Self::Effect(_) | Self::Ticker(_) | Self::Redstone { pos: None, .. } => None,
        }
    }
}

/// 不能缓存的原因。一次触发可能同时占好几个。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Uncacheable {
    MapData,
    Random,
    Entities,
    Time,
}

/// 按区块段记的表：读写热路径上每次都查，用便宜的区块哈希，不用 SipHash。遍历顺序不影响
/// 结果（取出来的段都排序后再用）。
///
/// Tables keyed by chunk section, looked up on every recorded read; they use
/// the cheap chunk hash. Iteration order does not matter (results are sorted).
type SectionMap<V> = HashMap<ChunkSection, V, BuildHasherDefault<crate::ticks::ChunkHasher>>;

/// 一个 16³ 的区块段。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ChunkSection {
    pub chunk: ChunkPos,
    pub section_y: i32,
}

impl ChunkSection {
    pub const fn of(pos: BlockPos) -> Self {
        Self {
            chunk: pos.chunk(),
            section_y: pos.y >> 4,
        }
    }
}

/// 一次触发的完整记录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    /// 记录发生在第几刻，只用于输出，不进键。
    pub tick: i64,
    pub trigger: Trigger,
    pub reads: Vec<Read>,
    pub writes: Vec<Write>,
    pub uncacheable: Vec<Uncacheable>,
    /// 触发开始时，读集合涉及各段的整段内容哈希，按段排序。
    pub sections: Vec<(ChunkSection, u128)>,
    /// 这次触发本身花了多少纳秒（含录制开销）。
    pub nanos: u64,
}

impl Record {
    /// 精确键：触发本身 + 读到的全部（位置，类别，值），按读的先后顺序。
    ///
    /// 顺序进键是刻意的：读集合相同但顺序不同说明执行路径不同。
    pub fn exact_key(&self, strict_time: bool) -> u128 {
        let mut hasher = StableHasher::new();
        self.trigger.hash(&mut hasher);
        for read in &self.reads {
            if strict_time || (read.kind != K_TIME && read.kind != K_ENTITY_TIME) {
                read.hash(&mut hasher);
            }
        }
        hasher.finish128()
    }

    /// 纯段哈希键（设计稿 9.3 第一版）：触发本身 + 读集合涉及的各段的整段方块状态哈希，
    /// 再加那些「不在方块状态里」的读项的精确（位置，类别，值）。
    ///
    /// 方块状态类读项（`K_BLOCK`）只进段哈希；红石记忆、方块实体内容、容器内容、
    /// 计划刻查询、亮度、告示牌等仍按精确值进键。段内容全相同则读到的方块状态一定
    /// 相同，所以它天然不粗于精确键，不必把整份精确读集合塞进去。
    pub fn pure_section_key(&self, strict_time: bool) -> u128 {
        let mut hasher = StableHasher::new();
        self.trigger.hash(&mut hasher);
        for (section, hash) in &self.sections {
            section.hash(&mut hasher);
            hash.hash(&mut hasher);
        }
        for read in &self.reads {
            if (strict_time || read.kind != K_TIME && read.kind != K_ENTITY_TIME)
                && read.kind != K_BLOCK
            {
                read.hash(&mut hasher);
            }
        }
        hasher.finish128()
    }

    /// 纯段哈希键里要存的键部分：每段的 (段坐标, 128 位哈希) 加非方块状态读项。
    pub fn pure_section_key_bytes(&self) -> usize {
        let extra = self
            .reads
            .iter()
            .filter(|read| read.kind != K_BLOCK)
            .count()
            * std::mem::size_of::<Read>();
        self.sections.len() * std::mem::size_of::<(ChunkSection, u128)>() + extra
    }

    /// 混合段哈希键：精确读集合 + 各段的整段状态哈希。留作对照。
    pub fn section_key(&self, strict_time: bool) -> u128 {
        let mut hasher = StableHasher::new();
        self.trigger.hash(&mut hasher);
        for read in &self.reads {
            if strict_time || (read.kind != K_TIME && read.kind != K_ENTITY_TIME) {
                read.hash(&mut hasher);
            }
        }
        for (section, hash) in &self.sections {
            section.hash(&mut hasher);
            hash.hash(&mut hasher);
        }
        hasher.finish128()
    }

    /// 效果：写序列加不可缓存标记。命中要求它和记录时完全相同。
    pub fn effect_key(&self) -> u128 {
        let mut hasher = StableHasher::new();
        self.writes.hash(&mut hasher);
        self.uncacheable.hash(&mut hasher);
        hasher.finish128()
    }

    /// 读集合里去重后的位置数。
    pub fn read_positions(&self) -> usize {
        self.reads
            .iter()
            .filter_map(|read| read.pos)
            .collect::<HashSet<_>>()
            .len()
    }

    /// 写集合里去重后的位置数。
    pub fn write_positions(&self) -> usize {
        self.writes
            .iter()
            .filter_map(|write| write.pos())
            .collect::<HashSet<_>>()
            .len()
    }

    /// 这条记录自身占的内存估算（字节）。
    pub fn memory_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.reads.len() * std::mem::size_of::<Read>()
            + self.writes.len() * std::mem::size_of::<Write>()
            + self.uncacheable.len() * std::mem::size_of::<Uncacheable>()
            + self.sections.len() * std::mem::size_of::<(ChunkSection, u128)>()
    }

    /// 这次触发能不能进缓存（严格口径 / 乐观口径）。
    pub fn cacheable(&self, strict_time: bool) -> bool {
        if strict_time {
            self.uncacheable.is_empty()
        } else {
            !self.uncacheable.contains(&Uncacheable::Random)
                && !self.uncacheable.contains(&Uncacheable::Entities)
                && !self.uncacheable.contains(&Uncacheable::MapData)
        }
    }
}

/// 录制用的 `Level` 包装。
///
/// 用 [`Self::new`] 借一个 `&mut dyn Level`，用 [`Self::take_records`] 取出记录。
/// 录制状态放在 `RefCell` 里，因为 [`Level::observe`] 的接收者是 `&self`。
pub struct Recording<'a> {
    level: &'a mut dyn Level,
    inner: RefCell<Inner>,
    /// 记账模式放在 `Cell` 里：`Off` 时每次转发只是一次非原子的加载和比较，
    /// 不用借 `RefCell`，这是「不缓存的触发点常驻开销接近 0」的关键。
    mode: Cell<crate::level::RecordMode>,
    /// `Count` 模式下的读写项数同样只是一次 `Cell` 加法。
    counted: Cell<u64>,
    /// 正在分发的游戏事件层数。分发期间记账暂停（`mode` 置 `Off`），
    /// 最外层分发结束时按 `dispatch_mode` 恢复，见 [`Observation::GameEvent`]。
    dispatch_depth: Cell<u32>,
    /// 最外层游戏事件开始分发前的记账模式。
    dispatch_mode: Cell<crate::level::RecordMode>,
    navigation_mode: Cell<crate::level::RecordMode>,
    /// 越界统计开着没有，和 `World::new` 一样构造时问一次：每次转发读写只剩一次布尔判断，
    /// 不再多一次虚调用。
    ///
    /// Whether the out-of-unit statistics are on, asked once like `World::new`,
    /// so each forwarded read or write tests a bool instead of a virtual call.
    partition_enabled: bool,
    /// 运行时只需要重放记录。实验程序仍通过 new 保留逐项读写。
    /// The cache needs replay records only. Experiments keep the full trace via new.
    runtime_only: bool,
}

struct Inner {
    records: Vec<Record>,
    current: Option<Frame>,
    /// 驱动循环在两次触发边界之间做的读写，归到下一次触发。
    pending_reads: Vec<Read>,
    pending_writes: Vec<Write>,
    pending_uncacheable: Vec<Uncacheable>,
    /// 驱动循环在两次触发边界之间做的运行时守卫读项，归到下一次触发。
    pending_runtime_reads: Vec<GuardRead>,
    /// 边界外的运行时读项里有没有守卫阶段无法重算的（比如 `next_ticker`）。
    pending_rejected: bool,
    /// 每段现在的内容哈希，写方块时增量更新（设计稿 9.3 的做法）。
    section_hashes: SectionMap<u128>,
    runtime: Vec<RuntimeRecord>,
    /// 两次触发边界之间发生过写，下一次触发的运行时记录作废。
    boundary_writes: bool,
    tick: i64,
}

struct Frame {
    record: Record,
    runtime: RuntimeFrame,
    started: Instant,
    /// 触发开始时各段的哈希快照。
    section_start: SectionMap<u128>,
    last_section: Option<ChunkSection>,
    // The section guard covers all of these reads, including repeated wire probes.
    compact_block_reads: u64,
}

/// 一次触发的运行时录制，和实验的 `Record` 并行产出。
#[derive(Debug, Default)]
struct RuntimeFrame {
    trigger: Option<Trigger>,
    trigger_state: u32,
    tick: i64,
    reads: Vec<GuardRead>,
    effects: Vec<ReplayEffect>,
    uncacheable: Vec<Uncacheable>,
    boundary_writes: bool,
    /// 录制到了白名单以外的读或写，整条运行时记录作废。
    rejected: bool,
    /// 这一帧里「必须被守卫覆盖」的实验读项数；每记一条守卫读项加一，
    /// 结束时和实验读项数核对，漏一个读就整条作废。
    guarded_reads: usize,
    /// 这一帧有没有 `Observation::PistonPitch`：只有它伴随的 `seed: None`
    /// 音效才允许重放，别把别的音效当成活塞音效放过。
    piston_pitch_seen: bool,
}

impl<'a> Recording<'a> {
    /// 包住一个世界。`tick` 由驱动方在每个世界刻开头更新，只用来给记录标时刻。
    pub fn new(level: &'a mut dyn Level) -> Self {
        let partition_enabled = level.observe_partition_enabled();
        Self {
            level,
            inner: RefCell::new(Inner {
                records: Vec::new(),
                current: None,
                pending_reads: Vec::new(),
                pending_writes: Vec::new(),
                pending_uncacheable: Vec::new(),
                pending_runtime_reads: Vec::new(),
                pending_rejected: false,
                section_hashes: SectionMap::default(),
                runtime: Vec::new(),
                boundary_writes: false,
                tick: 0,
            }),
            mode: Cell::new(crate::level::RecordMode::Full),
            counted: Cell::new(0),
            dispatch_depth: Cell::new(0),
            dispatch_mode: Cell::new(crate::level::RecordMode::Off),
            navigation_mode: Cell::new(crate::level::RecordMode::Off),
            partition_enabled,
            runtime_only: false,
        }
    }

    /// 缓存驱动不消费实验明细。每次触发仍检查同一组段哈希、附加守卫和效果。
    /// Skip experimental traces without weakening any replay guard.
    pub(crate) fn for_cache(level: &'a mut dyn Level) -> Self {
        Self {
            runtime_only: true,
            ..Self::new(level)
        }
    }

    /// 把时钟拨到 `tick`，丢掉上一刻遗留的边界读写。
    ///
    /// 边界外的写会留在 `boundary_writes` 里，让下一次触发的运行时记录作废
    /// （设计稿 §4.2）：实验的 `Record` 仍然把它归到下一次触发，历史数字不变。
    pub fn set_tick(&self, tick: i64) {
        let mut inner = self.inner.borrow_mut();
        inner.tick = tick;
        inner.pending_reads.clear();
        inner.pending_writes.clear();
        inner.pending_uncacheable.clear();
        inner.pending_runtime_reads.clear();
        inner.pending_rejected = false;
        inner.boundary_writes = false;
    }

    /// 按 [`crate::level::RecordMode`] 切换。计数由 `take_counted_reads` 单独取走。
    pub fn set_record_mode(&self, mode: crate::level::RecordMode) {
        self.mode.set(mode);
    }

    /// 取走目前为止的全部记录，清空。
    pub fn take_records(&self) -> Vec<Record> {
        std::mem::take(&mut self.inner.borrow_mut().records)
    }

    /// 取走运行时记录（带真实值的守卫读项和效果），实验的 `Record` 不受影响。
    pub fn take_runtime_records(&self) -> Vec<RuntimeRecord> {
        std::mem::take(&mut self.inner.borrow_mut().runtime)
    }

    /// 实验录制层的一读或一写：`Count` 模式只累加一个计数器，于是计数和
    /// `RuntimeRecord::work()` 的读项数 + 写项数一一对应。`Off` 时只加载一次 `Cell`。
    fn accounting(&self) -> bool {
        match self.mode.get() {
            crate::level::RecordMode::Full => true,
            crate::level::RecordMode::Count => {
                self.counted.set(self.counted.get().saturating_add(1));
                false
            }
            crate::level::RecordMode::Off => false,
        }
    }

    /// 运行时记录专用：不重复计数（它和实验的读/写是同一次底层操作）。
    fn full_only(&self) -> bool {
        self.mode.get() == crate::level::RecordMode::Full
    }

    /// 记一条「必须与某个实验读项一一对应」的守卫读项。
    fn guarded_read(&self, method: ReadMethod, pos: Option<BlockPos>, value: impl Hash) {
        if !self.full_only() {
            return;
        }
        let guard = GuardRead::new(method, pos, value);
        let mut inner = self.inner.borrow_mut();
        match inner.current.as_mut() {
            Some(frame) => {
                frame.runtime.reads.push(guard);
                frame.runtime.guarded_reads = frame.runtime.guarded_reads.saturating_add(1);
            }
            None => inner.pending_runtime_reads.push(guard),
        }
    }

    /// 一次运行时读。白名单之外的读也记下来，让记录被判为不可缓存。
    fn runtime_read(&self, method: ReadMethod, pos: Option<BlockPos>, value: impl Hash) {
        if !self.full_only() {
            return;
        }
        let mut inner = self.inner.borrow_mut();
        let guard = GuardRead::new(method, pos, value);
        match inner.current.as_mut() {
            Some(frame) => frame.runtime.reads.push(guard),
            None => inner.pending_runtime_reads.push(guard),
        }
    }

    /// 一次运行时效果。白名单之外的写用 `reject_runtime` 作废整条记录。
    fn runtime_effect(&self, effect: ReplayEffect) {
        if !self.full_only() {
            return;
        }
        let mut inner = self.inner.borrow_mut();
        if let Some(frame) = inner.current.as_mut() {
            frame.runtime.effects.push(effect);
        }
    }

    fn reject_runtime(&self) {
        if !self.full_only() {
            return;
        }
        let mut inner = self.inner.borrow_mut();
        match inner.current.as_mut() {
            Some(frame) => frame.runtime.rejected = true,
            None => inner.pending_rejected = true,
        }
    }

    /// 一次游戏事件开始分发：最外层的事件记成可重放的效果，然后暂停记账。
    ///
    /// 分发读的是监听者登记表、区块加载与否、监听者的方块实体和挡振动的方块，写的是监听者。
    /// 这些都不是触发的输入：重放时照样在效果序列的同一位置、按当时的监听者重新分发，
    /// 和解释执行一样。要是把它们记进来，`chunk_is_loaded` 不在白名单里，整条记录作废，
    /// 刚插进去的移动活塞也会被当成守卫读项，活塞触发就再也命中不了。
    /// 投递出去的那次（内层可能还有监听者自己发的事件）由 [`Self::end_game_event`] 作废。
    fn begin_game_event(
        &self,
        event: crate::game_event::GameEvent,
        source: mc_bamboo_core::Vec3,
        context: crate::game_event::dispatch::EventContext,
    ) {
        let depth = self.dispatch_depth.get();
        if depth == 0 {
            if self.full_only() {
                match crate::cache::GameEventEffect::record(event, source, context) {
                    Some(effect) => self.runtime_effect(ReplayEffect::GameEvent(effect)),
                    // 来源实体的潜行、旁观、减振要从实体表现查，不在键里。
                    None => self.reject_runtime(),
                }
            }
            self.dispatch_mode.set(self.mode.get());
            self.mode.set(crate::level::RecordMode::Off);
        }
        self.dispatch_depth.set(depth.saturating_add(1));
    }

    /// 一次游戏事件分发完：最外层结束时恢复记账；投递出去过就作废这次触发。
    fn end_game_event(&self, delivered: bool) {
        let depth = self.dispatch_depth.get().saturating_sub(1);
        self.dispatch_depth.set(depth);
        if depth == 0 {
            self.mode.set(self.dispatch_mode.get());
            if delivered {
                self.reject_runtime();
            }
        }
    }

    /// 借回里面的世界，供实验程序读状态。录制器还活着时不要用它跑方块逻辑。
    pub fn level(&mut self) -> &mut dyn Level {
        self.level
    }

    /// 一次读进读集合。
    fn read(&self, pos: Option<BlockPos>, kind: u8, value: impl Hash) {
        if let Some(pos) = pos
            && self.partition_enabled
        {
            self.level
                .observe(Observation::ChunkAccess { pos, write: false });
        }
        if !self.accounting() {
            return;
        }
        // 方块状态由段哈希覆盖。运行时只计工作量并记下第一次读各段时的哈希。
        // The first read pins the section guard for this trigger. Subsequent
        // reads contribute to work, but need no per-cell hash or trace entry.
        if self.runtime_only
            && kind == K_BLOCK
            && let Some(pos) = pos
        {
            let section = ChunkSection::of(pos);
            let mut inner = self.inner.borrow_mut();
            if let Some(frame) = inner.current.as_mut() {
                frame.compact_block_reads += 1;
                if frame.last_section == Some(section) {
                    return;
                }
                frame.last_section = Some(section);
                if frame.section_start.contains_key(&section) {
                    return;
                }
                drop(inner);
                self.ensure_section(section);
                let mut inner = self.inner.borrow_mut();
                let hash = inner.section_hashes[&section];
                inner
                    .current
                    .as_mut()
                    .expect("recording a trigger")
                    .section_start
                    .insert(section, hash);
                return;
            }
            // A read outside a trigger is carried to the next frame below.
        }
        if !crate::cache::supported_kind(kind) {
            self.reject_runtime();
        }
        let value = stable_hash(&value);
        let section = pos.map(ChunkSection::of);
        if let Some(section) = section {
            self.ensure_section(section);
        }
        let entry = Read { pos, kind, value };
        let hash =
            section.and_then(|section| self.inner.borrow().section_hashes.get(&section).copied());
        let mut inner = self.inner.borrow_mut();
        match inner.current.as_mut() {
            Some(frame) => {
                if let Some((section, hash)) = section.zip(hash)
                    && !frame.section_start.contains_key(&section)
                {
                    frame.section_start.insert(section, hash);
                }
                frame.record.reads.push(entry);
            }
            None => inner.pending_reads.push(entry),
        }
    }

    /// ticker 驱动临时拿放实体的读：实验的 `Record` 照旧记两笔（历史数字不变），
    /// 但运行时不产生守卫项，见设计稿 §3.1「内部递增 id、驱动临时拿放实体不进键」。
    fn read_entity_driver(&self, pos: BlockPos, entity: Option<&dyn BlockEntity>, tag: u8) {
        let now = self.inner.borrow().tick;
        let facts = entity.map(entity_facts);
        let time = entity
            .map(|entity| entity_time_facts(entity, now))
            .unwrap_or(0);
        self.read(Some(pos), K_BLOCK_ENTITY, (tag, facts));
        self.read(Some(pos), K_ENTITY_TIME, time);
    }

    /// 一次方块实体读：内容哈希 + 时间派生部分各记一笔。
    fn read_entity(&self, pos: BlockPos, entity: Option<&dyn BlockEntity>, tag: u8) {
        let now = self.inner.borrow().tick;
        let facts = entity.map(entity_facts);
        let time = entity
            .map(|entity| entity_time_facts(entity, now))
            .unwrap_or(0);
        self.read(Some(pos), K_BLOCK_ENTITY, (tag, facts));
        self.read(Some(pos), K_ENTITY_TIME, time);
        self.guarded_read(
            ReadMethod::BlockEntity(pos, tag, 2),
            Some(pos),
            (tag, facts),
        );
        self.guarded_read(ReadMethod::EntityTime(pos), Some(pos), time);
    }

    /// 一次写进效果。
    fn write(&self, entry: Write) {
        if let Some(pos) = entry.pos()
            && self.partition_enabled
        {
            self.level
                .observe(Observation::ChunkAccess { pos, write: true });
        }
        if !self.accounting() {
            return;
        }
        // 白名单之外的写让这条运行时记录作废。
        if !crate::cache::supported_write(entry) {
            self.reject_runtime();
        }
        let mut inner = self.inner.borrow_mut();
        match inner.current.as_mut() {
            Some(frame) => frame.record.writes.push(entry),
            None => {
                inner.boundary_writes = true;
                inner.pending_writes.push(entry);
            }
        }
    }

    fn redstone_write(&self, pos: Option<BlockPos>, kind: u8, value: impl Hash) {
        if let Some(pos) = pos
            && self.partition_enabled
        {
            self.level
                .observe(Observation::ChunkAccess { pos, write: true });
        }
        let value = stable_hash(&value);
        // 只有这几个子标签有按值还原的效果；其余子标签出现时整条记录作废。
        match (pos, kind) {
            (Some(pos), 0) | (Some(pos), 6) => {
                if kind == 6 {
                    self.runtime_effect(ReplayEffect::ForgetBlockEntityMemory { pos });
                }
            }
            (Some(_), _) => self.reject_runtime(),
            (None, _) => self.reject_runtime(),
        }
        self.write(Write::Redstone { pos, kind, value });
    }

    /// 实体窄接口上的任意一次调用都算「碰了实体」。
    fn note_entities(&self, which: u8) {
        let _ = which;
        self.uncacheable(Uncacheable::Entities);
    }

    /// 游戏层世界事实的一次读，见 [`K_LEVEL_FACT`]。
    ///
    /// One read of a game-layer world fact; see [`K_LEVEL_FACT`].
    fn fact(&self, pos: Option<BlockPos>, which: u8, value: impl Hash) {
        self.read(pos, K_LEVEL_FACT, (which, value));
    }

    /// 对游戏层世界状态的一次写：缓存重放不了，这条运行时记录作废。
    ///
    /// One write to game-layer world state: cache replay cannot redo it, so the runtime
    /// record is dropped.
    fn fact_write(&self, pos: BlockPos, which: u8, value: impl Hash) {
        self.reject_runtime();
        self.write(Write::BlockEntity {
            pos,
            kind: K_LEVEL_FACT,
            value: stable_hash(&(which, value)),
        });
    }

    /// 跟时刻有关的一次读（天色、时钟、作息）：和 [`Observation::TimeRead`] 一样标 `Time`。
    ///
    /// One clock-dependent read (sky darkness, clock, schedules), marked `Time` like
    /// [`Observation::TimeRead`].
    fn time(&self, which: u8, value: impl Hash) {
        self.uncacheable(Uncacheable::Time);
        self.read(None, K_TIME, (which, value));
    }

    /// 标一个不能缓存的原因，同一次触发里只记一次。
    fn uncacheable(&self, reason: Uncacheable) {
        if !self.accounting() {
            return;
        }
        let mut inner = self.inner.borrow_mut();
        match inner.current.as_mut() {
            Some(frame) => {
                if !frame.record.uncacheable.contains(&reason) {
                    frame.record.uncacheable.push(reason);
                }
                if !frame.runtime.uncacheable.contains(&reason) {
                    frame.runtime.uncacheable.push(reason);
                }
            }
            None => {
                if !inner.pending_uncacheable.contains(&reason) {
                    inner.pending_uncacheable.push(reason);
                }
            }
        }
    }

    /// 把世界时间换成相对量：所有带绝对时刻的记录值都写成「和当前刻的差」。
    fn relative_time(&self, when: i64) -> i64 {
        when.saturating_sub(self.inner.borrow().tick)
    }

    /// 段内容哈希没算过时扫一遍这 16³ 格。只在第一次碰到这一段时发生。
    fn ensure_section(&self, section: ChunkSection) {
        let mut inner = self.inner.borrow_mut();
        if inner.section_hashes.contains_key(&section) {
            return;
        }
        // 存储层维护好的整段哈希；没有实现 `section_hash` 的假世界退回逐格扫描。
        let hash = self
            .level
            .section_hash(section.chunk, section.section_y)
            .unwrap_or_else(|| {
                let mut hash = 0_u128;
                for y in section.section_y * 16..section.section_y * 16 + 16 {
                    for z in section.chunk.z * 16..section.chunk.z * 16 + 16 {
                        for x in section.chunk.x * 16..section.chunk.x * 16 + 16 {
                            let pos = BlockPos::new(x, y, z);
                            hash ^= cell_hash(pos, self.level.block_state(pos));
                        }
                    }
                }
                hash
            });
        inner.section_hashes.insert(section, hash);
    }

    /// 写方块时把旧值和新值从段哈希里异或掉/加进来，不用重扫整段。
    fn note_block_write(&self, pos: BlockPos, old: BlockState, new: BlockState) {
        let section = ChunkSection::of(pos);
        // Only a hash captured before the write needs the delta. Initializing
        // from the level here would apply it twice and restore the old value.
        if let Some(hash) = self.inner.borrow_mut().section_hashes.get_mut(&section) {
            *hash ^= cell_hash(pos, old) ^ cell_hash(pos, new);
        }
    }
}

// 读/写的类别编号。键里带上它：同一位置不同种类的值不能混。
const K_BLOCK: u8 = 1;
const K_BRIGHTNESS: u8 = 2;
const K_SIGN: u8 = 3;
const K_NOTE_SOUND: u8 = 4;
const K_BLOCK_ENTITY: u8 = 5;
const K_BLOCK_EVENT: u8 = 7;
const K_REDSTONE: u8 = 6;
const K_UNOBSTRUCTED: u8 = 8;
const K_MIN_Y: u8 = 9;
const K_MAX_Y: u8 = 10;
const K_RANDOM: u8 = 11;
const K_SECTION_TICKING: u8 = 12;
const K_PLAYER_NEAR: u8 = 13;
const K_GAME_RULES: u8 = 14;
const K_WEATHER: u8 = 15;
const K_SKY: u8 = 16;
const K_HEIGHTMAP: u8 = 17;
const K_PRECIPITATION: u8 = 18;
const K_CONTAINER: u8 = 19;
const K_OWN_COUNTS: u8 = 20;
const K_CONTAINER_SIGNAL: u8 = 21;
const K_CONTAINER_POSITIONS: u8 = 22;
const K_HOPPER: u8 = 23;
const K_SLOTS: u8 = 24;
const K_DROPS: u8 = 25;
const K_LOOT_UNPACK: u8 = 26;
const K_TARGETS: u8 = 27;
const K_EQUIP: u8 = 28;
const K_TICK_QUERY: u8 = 29;
const K_ENTITIES: u8 = 30;
/// 读世界时间这一项。乐观口径把它从键里去掉。
pub const K_TIME: u8 = 31;
/// 方块实体内容里由绝对游戏时刻换算出来的那部分（漏斗 `tickedGameTime`、
/// 移动活塞 `lastTicked`）。乐观口径也把它从键里去掉。
pub const K_ENTITY_TIME: u8 = 33;
const K_TICKER: u8 = 32;
/// 方块逻辑读世界边界（床、活塞、桶、龙蛋）时的那一次读。
///
/// The read made when block logic consults the world border (beds, pistons, buckets,
/// dragon eggs).
const K_WORLD_BORDER: u8 = 34;
/// 比较器隔墙读取物品展示框模拟输出的那一次读。
///
/// The read made when a comparator queries an item frame behind a solid block.
const K_ITEM_FRAME_SIGNAL: u8 = 35;
/// 读写命令方块实体的红石相关字段。它们在游戏层的表里，缓存的写回放不了，
/// 不在白名单里，碰到的触发不进运行时缓存。
///
/// A read or write of a command block entity's redstone fields. They live in the game
/// layer's table and cache replay cannot write them, so the kind is not whitelisted and
/// a trigger touching them is never cached.
const K_COMMAND_BLOCK: u8 = 36;
/// 群系查询（`getBiome` / `getNoiseBiomeAtPosition`）。不在缓存白名单里：读了群系的
/// 触发不进运行时缓存。
///
/// A biome query (`getBiome` / `getNoiseBiomeAtPosition`). Not on the cache whitelist:
/// triggers that read biomes stay out of the runtime cache.
const K_BIOME: u8 = 37;
/// 游戏层的其他世界事实（难度、POI、海平面、区块加载、计分板队伍……）和对它们的写。
/// 守卫重算不了，不在缓存白名单里：碰到的触发不进运行时缓存。值里第一项区分方法。
///
/// Other game-layer world facts (difficulty, POI, sea level, chunk loading, scoreboard
/// teams, ...) and writes to them. Guards cannot recompute them, so the kind is not
/// whitelisted and a trigger touching them stays out of the runtime cache. The first item
/// of the value tells the methods apart.
const K_LEVEL_FACT: u8 = 38;

/// 精确键和效果键用的 128 位哈希，算法固定，跨进程可比。
struct StableHasher {
    lo: u64,
    hi: u64,
}

impl StableHasher {
    const fn new() -> Self {
        Self {
            lo: 0x243f_6a88_85a3_08d3,
            hi: 0x1319_8a2e_0370_7344,
        }
    }

    fn finish128(self) -> u128 {
        u128::from(self.lo) | u128::from(self.hi) << 64
    }
}

impl Hasher for StableHasher {
    fn finish(&self) -> u64 {
        self.lo
    }

    fn write(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.lo ^= u64::from(byte);
            self.lo = self.lo.wrapping_mul(0x100_0000_01b3);
            self.hi = self.hi.rotate_left(7) ^ self.lo;
        }
    }
}

pub fn stable_hash(value: &impl Hash) -> u64 {
    let mut hasher = StableHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

fn cell_hash(pos: BlockPos, state: BlockState) -> u128 {
    mc_bamboo_core::section_hash::cell_hash(
        pos.x.rem_euclid(16) as usize,
        pos.y.rem_euclid(16) as usize,
        pos.z.rem_euclid(16) as usize,
        state.0,
    )
}

fn hash_effect(effect: &Effect) -> u64 {
    let mut hasher = StableHasher::new();
    let tag = match effect {
        Effect::Destroyed { .. } => 1_u8,
        Effect::TorchBurnout { .. } => 2,
        Effect::FilledBucket { .. } => 3,
        Effect::EmptiedBucket { .. } => 4,
        Effect::BoneMealUsed { .. } => 5,
        Effect::SignChanged { .. } => 6,
        Effect::SignWaxed { .. } => 7,
        Effect::OpenSignEditor { .. } => 8,
        Effect::SignClickCommands { .. } => 74,
        Effect::Sound { .. } => 9,
        Effect::EntitySound(_) => 73,
        Effect::LevelEvent { .. } => 10,
        Effect::GlobalLevelEvent { .. } => 39,
        Effect::NoteBlockPlayed { .. } => 11,
        Effect::BlockEvent { .. } => 12,
        Effect::ComposterFill { .. } => 13,
        Effect::PageTurned { .. } => 14,
        Effect::DispenserEquipped { .. } => 15,
        Effect::CampfireChanged { .. } => 16,
        Effect::SpawnerDisabled => 87,
        Effect::Overlay { .. } => 17,
        Effect::OverlayText(_) => 86,
        Effect::OpenCommandBlock { .. } => 18,
        Effect::RidingEvents(_) => 66,
        Effect::StartedRiding { .. } => 70,
        Effect::TransferPlayerRide { .. } => 71,
        Effect::PassengerFall { .. } => 67,
        Effect::UpdateSleepingPlayerList => 63,
        Effect::StructureBlockPlaced { .. } => 64,
        Effect::StructureBlockSignal { .. } => 65,
        Effect::TestBlockLog { .. } => 75,
        Effect::HurtPlayer { .. } => 20,
        Effect::HurtPlayerBetween { .. } => 68,
        Effect::SleepInBed { .. } => 19,
        Effect::IgnitePlayer { .. } => 21,
        Effect::LightningFirePlayer { .. } => 77,
        Effect::PlayerEffect { .. } => 22,
        Effect::AxolotlSupport { .. } => 72,
        Effect::HealPlayer { .. } => 23,
        Effect::DestroyProgress { .. } => 24,
        Effect::BredAnimals { .. } => 25,
        Effect::SummonedEntity { .. } => 26,
        Effect::CrafterCrafted { .. } => 27,
        Effect::KilledByArrow { .. } => 28,
        Effect::EnderPearlTeleport { .. } => 29,
        Effect::GuardianElderEffect { .. } => 30,
        Effect::LocateDolphinTreasure { .. } => 89,
        Effect::VibrationParticle { .. } => 31,
        Effect::TrailParticle { .. } => 69,
        Effect::Explode { .. } => 32,
        Effect::PlayerShoulder { .. } => 33,
        Effect::TrialSpawnerTransformBadOmen { .. } => 34,
        Effect::RaiderDied { .. } => 35,
        Effect::RaidSetLeader { .. } => 36,
        Effect::Particles { .. } => 37,
        Effect::OptionParticles { .. } => 84,
        Effect::InlineSound { .. } => 85,
        Effect::BlockParticles { .. } => 60,
        Effect::Snowflake(_) => 78,
        Effect::Firework { .. } => 38,
        Effect::SpearDismountPlayer { .. } => 61,
        Effect::BoatBubbleEvent { .. } => 80,
        Effect::ConstructBeacon { .. } => 40,
        Effect::ConduitChanged { .. } => 41,
        Effect::ShelfChanged { .. } => 79,
        Effect::RunMinecartCommand(_) => 42,
        Effect::EntityEvent { .. } => 43,
        Effect::EndTracking(_) => 90,
        Effect::TakeItemEntity { .. } => 81,
        Effect::PushPlayerUp { .. } => 44,
        Effect::KillScore { .. } => 45,
        Effect::FallingBlockLanded { .. } => 76,
        Effect::FallingBlockData { .. } => 46,
        Effect::AwardCustomStat { .. } => 47,
        Effect::ExtinguishPlayer { .. } => 48,
        Effect::TargetBlockHit { .. } => 49,
        Effect::RespawnAnchorSetSpawn { .. } => 50,
        Effect::NetherPortalTransit { .. } => 51,
        Effect::EndCrystalDestroyed { .. } => 52,
        Effect::EnderDragonKilled { .. } => 53,
        Effect::EnderDragonUpdated { .. } => 54,
        Effect::DragonRespawnTry => 59,
        Effect::EndPortalTransit { .. } => 58,
        Effect::EndGatewayTransit { .. } => 82,
        Effect::Advancement { .. } => 83,
        Effect::ResolveThrownPickup { .. } => 62,
    };
    tag.hash(&mut hasher);
    match *effect {
        Effect::EndTracking(uid) => uid.hash(&mut hasher),
        Effect::FallingBlockLanded { entity, pos, state } => {
            entity.hash(&mut hasher);
            pos.hash(&mut hasher);
            state.0.hash(&mut hasher);
        }
        Effect::RidingEvents(ref batch) => {
            format!("{batch:?}").hash(&mut hasher);
        }
        Effect::PassengerFall {
            target,
            distance,
            multiplier,
            kind,
        } => {
            target.hash(&mut hasher);
            distance.to_bits().hash(&mut hasher);
            multiplier.to_bits().hash(&mut hasher);
            kind.hash(&mut hasher);
        }
        Effect::PlayerShoulder { player, ref tag } => {
            player.hash(&mut hasher);
            format!("{tag:?}").hash(&mut hasher);
        }
        Effect::FallingBlockData { pos, ref data } => {
            pos.hash(&mut hasher);
            format!("{data:?}").hash(&mut hasher);
        }
        Effect::Destroyed {
            pos,
            state,
            except_initiator,
        } => {
            pos.hash(&mut hasher);
            state.0.hash(&mut hasher);
            except_initiator.hash(&mut hasher);
        }
        Effect::TorchBurnout { pos }
        | Effect::BoneMealUsed { pos }
        | Effect::SignChanged { pos }
        | Effect::SignWaxed { pos }
        | Effect::PageTurned { pos }
        | Effect::CampfireChanged { pos }
        | Effect::ConduitChanged { pos }
        | Effect::ShelfChanged { pos }
        | Effect::OpenCommandBlock { pos }
        | Effect::StructureBlockPlaced { pos }
        | Effect::TestBlockLog { pos } => pos.hash(&mut hasher),
        Effect::StructureBlockSignal { pos, powered } => {
            pos.hash(&mut hasher);
            powered.hash(&mut hasher);
        }
        Effect::FilledBucket { item, hand } => {
            item.hash(&mut hasher);
            (hand as u8).hash(&mut hasher);
        }
        Effect::EmptiedBucket { hand } => (hand as u8).hash(&mut hasher),
        Effect::OpenSignEditor { pos, slot } => {
            pos.hash(&mut hasher);
            (slot as u8).hash(&mut hasher);
        }
        Effect::EntitySound(e) => {
            e.entity.hash(&mut hasher);
            e.origin.x.to_bits().hash(&mut hasher);
            e.origin.y.to_bits().hash(&mut hasher);
            e.origin.z.to_bits().hash(&mut hasher);
            e.sound.hash(&mut hasher);
            e.source.id().hash(&mut hasher);
            e.volume.to_bits().hash(&mut hasher);
            e.pitch.to_bits().hash(&mut hasher);
            e.except.hash(&mut hasher);
        }
        Effect::SignClickCommands {
            pos,
            slot,
            filtering,
        } => {
            pos.hash(&mut hasher);
            (slot as u8).hash(&mut hasher);
            filtering.hash(&mut hasher);
        }
        Effect::Sound {
            sound,
            source,
            x,
            y,
            z,
            volume,
            pitch,
            except_initiator,
            seed,
        } => {
            sound.hash(&mut hasher);
            source.id().hash(&mut hasher);
            x.to_bits().hash(&mut hasher);
            y.to_bits().hash(&mut hasher);
            z.to_bits().hash(&mut hasher);
            volume.to_bits().hash(&mut hasher);
            pitch.to_bits().hash(&mut hasher);
            except_initiator.hash(&mut hasher);
            seed.hash(&mut hasher);
        }
        Effect::LevelEvent {
            event,
            pos,
            data,
            except_initiator,
        } => {
            event.hash(&mut hasher);
            pos.hash(&mut hasher);
            data.hash(&mut hasher);
            except_initiator.hash(&mut hasher);
        }
        Effect::GlobalLevelEvent { event, pos, data } => {
            event.hash(&mut hasher);
            pos.hash(&mut hasher);
            data.hash(&mut hasher);
        }
        Effect::NoteBlockPlayed {
            pos,
            instrument,
            note,
            pitch,
            seed,
            custom,
        } => {
            pos.hash(&mut hasher);
            instrument.name().hash(&mut hasher);
            note.hash(&mut hasher);
            pitch.to_bits().hash(&mut hasher);
            seed.hash(&mut hasher);
            custom.hash(&mut hasher);
        }
        Effect::BlockEvent {
            pos,
            block,
            param_a,
            param_b,
        } => {
            pos.hash(&mut hasher);
            block.hash(&mut hasher);
            param_a.hash(&mut hasher);
            param_b.hash(&mut hasher);
        }
        Effect::ComposterFill { pos, success } => {
            pos.hash(&mut hasher);
            success.hash(&mut hasher);
        }
        Effect::DispenserEquipped {
            entity_id,
            menu_slot,
        } => {
            entity_id.hash(&mut hasher);
            menu_slot.hash(&mut hasher);
        }
        Effect::UpdateSleepingPlayerList => {}
        Effect::HurtPlayer {
            target,
            source,
            amount,
        } => {
            target.hash(&mut hasher);
            std::hash::Hash::hash(&source.kind, &mut hasher);
            amount.to_bits().hash(&mut hasher);
        }
        Effect::HurtPlayerBetween {
            target,
            source,
            min,
            max,
        } => {
            target.hash(&mut hasher);
            std::hash::Hash::hash(&source.kind, &mut hasher);
            min.to_bits().hash(&mut hasher);
            max.to_bits().hash(&mut hasher);
        }
        Effect::LightningFirePlayer { target, bolt } => (target, bolt).hash(&mut hasher),
        Effect::IgnitePlayer { target, ticks } => {
            target.hash(&mut hasher);
            ticks.hash(&mut hasher);
        }
        Effect::PlayerEffect {
            target,
            effect,
            duration,
            amplifier,
            ambient,
            visible,
            show_icon,
            source,
        } => {
            target.hash(&mut hasher);
            effect.hash(&mut hasher);
            duration.hash(&mut hasher);
            amplifier.hash(&mut hasher);
            ambient.hash(&mut hasher);
            visible.hash(&mut hasher);
            show_icon.hash(&mut hasher);
            source.hash(&mut hasher);
        }
        Effect::AxolotlSupport { player, axolotl } => {
            player.hash(&mut hasher);
            axolotl.hash(&mut hasher);
        }
        Effect::HealPlayer { target, amount } => {
            target.hash(&mut hasher);
            amount.to_bits().hash(&mut hasher);
        }
        Effect::AwardCustomStat {
            player,
            stat,
            amount,
        } => {
            player.hash(&mut hasher);
            stat.hash(&mut hasher);
            amount.hash(&mut hasher);
        }
        Effect::ExtinguishPlayer { target } => target.hash(&mut hasher),
        Effect::TargetBlockHit {
            player,
            projectile,
            position,
            signal,
        } => {
            player.hash(&mut hasher);
            projectile.hash(&mut hasher);
            position.x.to_bits().hash(&mut hasher);
            position.y.to_bits().hash(&mut hasher);
            position.z.to_bits().hash(&mut hasher);
            signal.hash(&mut hasher);
        }
        Effect::GuardianElderEffect { target, silent } => {
            target.hash(&mut hasher);
            silent.hash(&mut hasher);
        }
        Effect::LocateDolphinTreasure { dolphin, origin } => {
            dolphin.hash(&mut hasher);
            origin.hash(&mut hasher);
        }
        Effect::TrialSpawnerTransformBadOmen { player, duration } => {
            player.hash(&mut hasher);
            duration.hash(&mut hasher);
        }
        Effect::RaiderDied {
            uid,
            position,
            killer,
        } => {
            uid.hash(&mut hasher);
            position.x.to_bits().hash(&mut hasher);
            position.y.to_bits().hash(&mut hasher);
            position.z.to_bits().hash(&mut hasher);
            killer.hash(&mut hasher);
        }
        Effect::KillScore {
            credit,
            blow,
            victim,
            victim_uuid,
            victim_position,
            ..
        } => {
            credit.hash(&mut hasher);
            blow.hash(&mut hasher);
            victim.hash(&mut hasher);
            victim_uuid.hash(&mut hasher);
            victim_position.x.to_bits().hash(&mut hasher);
            victim_position.y.to_bits().hash(&mut hasher);
            victim_position.z.to_bits().hash(&mut hasher);
        }
        Effect::RaidSetLeader { id, wave, leader } => {
            id.hash(&mut hasher);
            wave.hash(&mut hasher);
            leader.hash(&mut hasher);
        }
        Effect::DestroyProgress {
            breaker,
            pos,
            progress,
        } => {
            breaker.hash(&mut hasher);
            pos.hash(&mut hasher);
            progress.hash(&mut hasher);
        }
        Effect::BredAnimals {
            father,
            mother,
            child,
            lover,
            position,
        } => {
            father.hash(&mut hasher);
            mother.hash(&mut hasher);
            child.hash(&mut hasher);
            lover.hash(&mut hasher);
            position.x.to_bits().hash(&mut hasher);
            position.y.to_bits().hash(&mut hasher);
            position.z.to_bits().hash(&mut hasher);
        }
        Effect::SummonedEntity {
            entity,
            position,
            radius,
        } => {
            entity.hash(&mut hasher);
            position.x.to_bits().hash(&mut hasher);
            position.y.to_bits().hash(&mut hasher);
            position.z.to_bits().hash(&mut hasher);
            radius.to_bits().hash(&mut hasher);
        }
        Effect::CrafterCrafted {
            ref recipe,
            ref ingredients,
            position,
        } => {
            recipe.hash(&mut hasher);
            hash_slots(ingredients).hash(&mut hasher);
            position.x.to_bits().hash(&mut hasher);
            position.y.to_bits().hash(&mut hasher);
            position.z.to_bits().hash(&mut hasher);
        }
        Effect::ConstructBeacon { target, levels } => {
            target.hash(&mut hasher);
            levels.hash(&mut hasher);
        }
        Effect::KilledByArrow {
            shooter,
            victims,
            weapon,
        } => {
            shooter.hash(&mut hasher);
            victims.iter().for_each(|victim| victim.hash(&mut hasher));
            weapon.hash(&mut hasher);
        }
        Effect::EnderPearlTeleport { target, position } => {
            target.hash(&mut hasher);
            position.x.to_bits().hash(&mut hasher);
            position.y.to_bits().hash(&mut hasher);
            position.z.to_bits().hash(&mut hasher);
        }
        Effect::SpearDismountPlayer { target } => target.hash(&mut hasher),
        Effect::PushPlayerUp { target, distance } => {
            target.hash(&mut hasher);
            distance.to_bits().hash(&mut hasher);
        }
        Effect::OverlayText(ref text) => text.hash(&mut hasher),
        Effect::SpawnerDisabled => {}
        Effect::Overlay { key, first, second } => {
            key.hash(&mut hasher);
            first.hash(&mut hasher);
            second.hash(&mut hasher);
        }
        Effect::SleepInBed {
            pos,
            set_spawn,
            problem,
        } => {
            pos.hash(&mut hasher);
            set_spawn.hash(&mut hasher);
            core::mem::discriminant(&problem).hash(&mut hasher);
        }
        Effect::RespawnAnchorSetSpawn { pos } => pos.hash(&mut hasher),
        Effect::VibrationParticle {
            pos,
            x,
            y,
            z,
            travel,
        } => {
            pos.hash(&mut hasher);
            x.to_bits().hash(&mut hasher);
            y.to_bits().hash(&mut hasher);
            z.to_bits().hash(&mut hasher);
            travel.hash(&mut hasher);
        }
        Effect::TrailParticle {
            position,
            forced,
            target,
            color,
            duration,
        } => {
            for value in [
                position.x, position.y, position.z, target.x, target.y, target.z,
            ] {
                value.to_bits().hash(&mut hasher);
            }
            color.hash(&mut hasher);
            duration.hash(&mut hasher);
            if forced {
                forced.hash(&mut hasher);
            }
        }
        Effect::Explode {
            center,
            radius,
            block_count,
            ref hit_players,
            is_small,
            play_sound,
            source_type,
            style,
        } => {
            source_type.hash(&mut hasher);
            style.hash(&mut hasher);
            center.x.to_bits().hash(&mut hasher);
            center.y.to_bits().hash(&mut hasher);
            center.z.to_bits().hash(&mut hasher);
            radius.to_bits().hash(&mut hasher);
            block_count.hash(&mut hasher);
            for (uid, knock) in hit_players {
                uid.hash(&mut hasher);
                knock.x.to_bits().hash(&mut hasher);
                knock.y.to_bits().hash(&mut hasher);
                knock.z.to_bits().hash(&mut hasher);
            }
            is_small.hash(&mut hasher);
            play_sound.hash(&mut hasher);
        }
        Effect::OptionParticles {
            ref options,
            position,
            offset,
            speed,
            count,
        } => {
            options.hash(&mut hasher);
            position.x.to_bits().hash(&mut hasher);
            position.y.to_bits().hash(&mut hasher);
            position.z.to_bits().hash(&mut hasher);
            offset.x.to_bits().hash(&mut hasher);
            offset.y.to_bits().hash(&mut hasher);
            offset.z.to_bits().hash(&mut hasher);
            speed.to_bits().hash(&mut hasher);
            count.hash(&mut hasher);
        }
        Effect::InlineSound {
            except_initiator,
            ref id,
            range,
            source,
            position,
            volume,
            pitch,
        } => {
            if except_initiator {
                except_initiator.hash(&mut hasher);
            }
            id.hash(&mut hasher);
            range.map(f32::to_bits).hash(&mut hasher);
            source.id().hash(&mut hasher);
            position.x.to_bits().hash(&mut hasher);
            position.y.to_bits().hash(&mut hasher);
            position.z.to_bits().hash(&mut hasher);
            volume.to_bits().hash(&mut hasher);
            pitch.to_bits().hash(&mut hasher);
        }
        Effect::Particles {
            particle,
            position,
            offset,
            speed,
            count,
        } => {
            particle.hash(&mut hasher);
            position.x.to_bits().hash(&mut hasher);
            position.y.to_bits().hash(&mut hasher);
            position.z.to_bits().hash(&mut hasher);
            offset.x.to_bits().hash(&mut hasher);
            offset.y.to_bits().hash(&mut hasher);
            offset.z.to_bits().hash(&mut hasher);
            speed.to_bits().hash(&mut hasher);
            count.hash(&mut hasher);
        }
        Effect::Snowflake(flake) => {
            flake.position.x.to_bits().hash(&mut hasher);
            flake.position.y.to_bits().hash(&mut hasher);
            flake.position.z.to_bits().hash(&mut hasher);
            flake.x_speed.to_bits().hash(&mut hasher);
            flake.z_speed.to_bits().hash(&mut hasher);
        }
        Effect::BlockParticles {
            particle,
            state,
            position,
            offset,
            speed,
            count,
        } => {
            particle.hash(&mut hasher);
            state.0.hash(&mut hasher);
            position.x.to_bits().hash(&mut hasher);
            position.y.to_bits().hash(&mut hasher);
            position.z.to_bits().hash(&mut hasher);
            offset.x.to_bits().hash(&mut hasher);
            offset.y.to_bits().hash(&mut hasher);
            offset.z.to_bits().hash(&mut hasher);
            speed.to_bits().hash(&mut hasher);
            count.hash(&mut hasher);
        }
        Effect::Firework { position, ref item } => {
            position.x.to_bits().hash(&mut hasher);
            position.y.to_bits().hash(&mut hasher);
            position.z.to_bits().hash(&mut hasher);
            item.item.hash(&mut hasher);
            item.count.hash(&mut hasher);
            for (id, bytes) in &item.added {
                id.hash(&mut hasher);
                bytes.hash(&mut hasher);
            }
            item.removed.hash(&mut hasher);
        }
        Effect::EntityEvent { entity, event } => {
            entity.hash(&mut hasher);
            event.hash(&mut hasher);
        }
        Effect::TakeItemEntity {
            item,
            taker,
            amount,
        } => {
            item.hash(&mut hasher);
            taker.hash(&mut hasher);
            amount.hash(&mut hasher);
        }
        Effect::EndCrystalDestroyed {
            uid,
            uuid,
            pos,
            position,
            attacker,
        } => {
            uid.hash(&mut hasher);
            uuid.hash(&mut hasher);
            pos.hash(&mut hasher);
            position.x.to_bits().hash(&mut hasher);
            position.y.to_bits().hash(&mut hasher);
            position.z.to_bits().hash(&mut hasher);
            attacker.hash(&mut hasher);
        }
        Effect::EnderDragonKilled {
            uuid,
            progress,
            ref name,
        }
        | Effect::EnderDragonUpdated {
            uuid,
            progress,
            ref name,
        } => {
            uuid.hash(&mut hasher);
            progress.to_bits().hash(&mut hasher);
            format!("{name:?}").hash(&mut hasher);
        }
        Effect::NetherPortalTransit { entity, entry }
        | Effect::EndGatewayTransit { entity, entry } => {
            entity.hash(&mut hasher);
            entry.hash(&mut hasher);
        }
        Effect::EndPortalTransit { entity } => entity.hash(&mut hasher),
        Effect::StartedRiding { vehicle } => vehicle.hash(&mut hasher),
        Effect::TransferPlayerRide { player, from, to } => (player, from, to).hash(&mut hasher),
        Effect::ResolveThrownPickup {
            thrower,
            ref stack,
            entity,
        } => {
            thrower.hash(&mut hasher);
            hash_slots(std::slice::from_ref(stack)).hash(&mut hasher);
            entity.hash(&mut hasher);
        }
        Effect::Advancement { player, ref event } => {
            player.hash(&mut hasher);
            hash_advancement_event(event, &mut hasher);
        }
        Effect::DragonRespawnTry => {}
        Effect::RunMinecartCommand(activation) => {
            activation.entity.hash(&mut hasher);
            activation.position.x.to_bits().hash(&mut hasher);
            activation.position.y.to_bits().hash(&mut hasher);
            activation.position.z.to_bits().hash(&mut hasher);
            activation.yaw.to_bits().hash(&mut hasher);
            activation.game_time.hash(&mut hasher);
        }
        Effect::BoatBubbleEvent {
            entity,
            event,
            ref ejected,
        } => {
            entity.hash(&mut hasher);
            event.hash(&mut hasher);
            ejected.hash(&mut hasher);
        }
    }
    hasher.finish()
}

fn hash_advancement_event(event: &crate::level::AdvancementEvent, hasher: &mut StableHasher) {
    use crate::level::AdvancementEvent;
    match event {
        AdvancementEvent::LightningStrike {
            bolt,
            blocks_set_on_fire,
            bystanders,
        } => {
            0_u8.hash(hasher);
            bolt.x.to_bits().hash(hasher);
            bolt.y.to_bits().hash(hasher);
            bolt.z.to_bits().hash(hasher);
            blocks_set_on_fire.hash(hasher);
            bystanders.hash(hasher);
        }
        AdvancementEvent::ChanneledLightning { struck } => {
            1_u8.hash(hasher);
            struck.hash(hasher);
        }
        AdvancementEvent::KillMobNearSculkCatalyst { victim_type } => {
            2_u8.hash(hasher);
            victim_type.hash(hasher);
        }
        AdvancementEvent::AvoidVibration => 3_u8.hash(hasher),
        AdvancementEvent::AllayDropItemOnBlock { pos, stack } => {
            4_u8.hash(hasher);
            pos.hash(hasher);
            hash_slots(std::slice::from_ref(stack)).hash(hasher);
        }
        AdvancementEvent::PlayerHurtEntity { victim, hurt } => {
            5_u8.hash(hasher);
            victim.hash(hasher);
            hurt.blow.damage_type.hash(hasher);
            hurt.blow.direct_type.hash(hasher);
            hurt.blow.source_type.hash(hasher);
            hurt.blow.is_direct.hash(hasher);
            hurt.direct.hash(hasher);
            hurt.source.hash(hasher);
            hurt.dealt.to_bits().hash(hasher);
            hurt.taken.to_bits().hash(hasher);
            hurt.blocked.hash(hasher);
        }
        AdvancementEvent::ThrownItemPickedUpByEntity { stack, entity } => {
            6_u8.hash(hasher);
            hash_slots(std::slice::from_ref(stack)).hash(hasher);
            entity.hash(hasher);
        }
        AdvancementEvent::GenerateLoot { loot_table } => {
            7_u8.hash(hasher);
            loot_table.hash(hasher);
        }
    }
}

pub fn hash_slots(slots: &[ItemStack]) -> u64 {
    let mut hasher = StableHasher::new();
    slots.len().hash(&mut hasher);
    for stack in slots {
        stack.item.hash(&mut hasher);
        stack.count.hash(&mut hasher);
        for (id, bytes) in &stack.added {
            id.hash(&mut hasher);
            bytes.hash(&mut hasher);
        }
        stack.removed.hash(&mut hasher);
    }
    hasher.finish()
}

/// 缓存守卫重算用：和录制时同一个 `entity_facts` / `entity_time_facts` / `hash_slots`。
pub mod guard_facts {
    pub use super::{entity_facts, entity_time_facts, hash_slots};
}

/// 方块实体里由绝对游戏时刻决定的字段，单独记一笔读。
///
/// 严格口径把它留在键里；乐观口径（「把时间比较改成相对量」）把它去掉，
/// 否则活塞动画里 `lastTicked - now` 每刻都变，门明明周期性开合却永远不命中。
pub fn entity_time_facts(entity: &dyn BlockEntity, _now: i64) -> u64 {
    if let Some(hopper) = entity.as_any().downcast_ref::<HopperEntity>() {
        // 漏斗存的是相对量；`None` 是官方读盘后的初值 0。
        return stable_hash(&hopper.ticked_game_time_age());
    }
    // 移动活塞已不含绝对时刻，见 `PistonMoving::observed_facts`。
    0
}

fn hash_sign(content: &SignContent) -> u64 {
    let mut hasher = StableHasher::new();
    // 行是 NBT，按网络字节算。 / Lines are NBT; hash their network bytes.
    let mut bytes = Vec::new();
    for text in [&content.front, &content.back] {
        for filtered in [false, true] {
            for line in text.messages(filtered) {
                line.write_network(&mut bytes);
            }
        }
    }
    bytes.hash(&mut hasher);
    content.allow_op_features.hash(&mut hasher);
    (content.front.color as u8).hash(&mut hasher);
    (content.back.color as u8).hash(&mut hasher);
    content.front.glowing.hash(&mut hasher);
    content.back.glowing.hash(&mut hasher);
    content.waxed.hash(&mut hasher);
    content.editor.hash(&mut hasher);
    hasher.finish()
}

/// 方块实体里能观察到的状态。私有字段通过各类自己的公开取值函数拿，
/// 带绝对时刻的字段换成相对值，见 [`Recording::relative_time`]。
pub fn entity_facts(entity: &dyn BlockEntity) -> u64 {
    let mut hasher = StableHasher::new();
    std::any::type_name_of_val(entity).hash(&mut hasher);
    if let Some(furnace) = entity.as_any().downcast_ref::<FurnaceEntity>() {
        hash_slots(furnace.items()).hash(&mut hasher);
        furnace.data_values().hash(&mut hasher);
        furnace.recipe_facts().hash(&mut hasher);
    } else if let Some(stand) = entity.as_any().downcast_ref::<BrewingStandEntity>() {
        hash_slots(stand.items()).hash(&mut hasher);
        stand.data_values().hash(&mut hasher);
        stand.observed_facts().hash(&mut hasher);
    } else if let Some(campfire) = entity.as_any().downcast_ref::<CampfireEntity>() {
        hash_slots(campfire.items()).hash(&mut hasher);
        campfire.data_values().hash(&mut hasher);
        campfire.recipe_facts().hash(&mut hasher);
    } else if let Some(hopper) = entity.as_any().downcast_ref::<HopperEntity>() {
        hopper.cooldown_time().hash(&mut hasher);
    } else if let Some(shulker) = entity.as_any().downcast_ref::<ShulkerBoxEntity>() {
        shulker.open_count().hash(&mut hasher);
        (shulker.status() as u8).hash(&mut hasher);
        shulker.progress(1.0).to_bits().hash(&mut hasher);
        shulker.progress(0.0).to_bits().hash(&mut hasher);
    } else if let Some(piston) = entity.as_any().downcast_ref::<PistonMoving>() {
        piston.observed_facts().hash(&mut hasher);
    }
    hasher.finish()
}

impl LevelSideState for Recording<'_> {
    fn recipes(&self) -> &mc_bamboo_recipes::RecipeSource {
        self.level.recipes()
    }
    fn game_event_listeners(&self) -> Option<&crate::game_event::registry::GameEventListeners> {
        self.level.game_event_listeners()
    }

    fn game_event_listeners_mut(
        &mut self,
    ) -> Option<&mut crate::game_event::registry::GameEventListeners> {
        self.level.game_event_listeners_mut()
    }

    fn comparator_output(&self, pos: BlockPos) -> i32 {
        let value = self.level.comparator_output(pos);
        self.read(Some(pos), K_REDSTONE, (0_u8, value));
        self.guarded_read(ReadMethod::Comparator(pos), Some(pos), value);
        value
    }

    fn set_comparator_output(&mut self, pos: BlockPos, signal: i32) {
        self.redstone_write(Some(pos), 0, (0_u8, signal));
        self.runtime_effect(ReplayEffect::Comparator { pos, signal });
        self.level.set_comparator_output(pos, signal);
    }

    fn last_bookshelf_slot(&self, pos: BlockPos) -> Option<usize> {
        let value = self.level.last_bookshelf_slot(pos);
        self.read(Some(pos), K_REDSTONE, (1_u8, value));
        self.guarded_read(ReadMethod::Redstone(Some(pos), 1), Some(pos), (1_u8, value));
        value
    }

    fn set_last_bookshelf_slot(&mut self, pos: BlockPos, slot: usize) {
        self.redstone_write(Some(pos), 1, (1_u8, slot));
        self.level.set_last_bookshelf_slot(pos, slot);
    }

    fn is_jukebox_playing(&self, pos: BlockPos) -> bool {
        let value = self.level.is_jukebox_playing(pos);
        self.read(Some(pos), K_REDSTONE, (2_u8, value));
        self.guarded_read(ReadMethod::Redstone(Some(pos), 2), Some(pos), (2_u8, value));
        value
    }

    fn set_jukebox_playing(&mut self, pos: BlockPos, playing: bool) {
        self.redstone_write(Some(pos), 2, (2_u8, playing));
        self.level.set_jukebox_playing(pos, playing);
    }

    fn playing_jukeboxes(&self) -> Vec<(BlockPos, i64)> {
        let value = self.level.playing_jukeboxes();
        self.read(None, K_REDSTONE, (12_u8, &value));
        value
    }

    fn set_jukebox_ticks(&mut self, pos: BlockPos, ticks: i64) {
        self.redstone_write(Some(pos), 13, (13_u8, ticks));
        self.level.set_jukebox_ticks(pos, ticks);
    }

    fn is_test_block_powered(&self, pos: BlockPos) -> bool {
        let value = self.level.is_test_block_powered(pos);
        self.read(Some(pos), K_REDSTONE, (14_u8, value));
        self.guarded_read(
            ReadMethod::Redstone(Some(pos), 14),
            Some(pos),
            (14_u8, value),
        );
        value
    }

    fn set_test_block_powered(&mut self, pos: BlockPos, powered: bool) {
        self.redstone_write(Some(pos), 14, (14_u8, powered));
        self.level.set_test_block_powered(pos, powered);
    }

    fn is_test_block_triggered(&self, pos: BlockPos) -> bool {
        let value = self.level.is_test_block_triggered(pos);
        self.read(Some(pos), K_REDSTONE, (15_u8, value));
        self.guarded_read(
            ReadMethod::Redstone(Some(pos), 15),
            Some(pos),
            (15_u8, value),
        );
        value
    }

    fn set_test_block_triggered(&mut self, pos: BlockPos, triggered: bool) {
        self.redstone_write(Some(pos), 15, (15_u8, triggered));
        self.level.set_test_block_triggered(pos, triggered);
    }

    fn crafter_disabled(&self, pos: BlockPos) -> u16 {
        let value = self.level.crafter_disabled(pos);
        self.read(Some(pos), K_REDSTONE, (3_u8, value));
        self.guarded_read(ReadMethod::Redstone(Some(pos), 3), Some(pos), (3_u8, value));
        value
    }

    fn set_crafter_disabled(&mut self, pos: BlockPos, mask: u16) {
        self.redstone_write(Some(pos), 3, (3_u8, mask));
        self.level.set_crafter_disabled(pos, mask);
    }

    fn set_crafter_crafting(&mut self, pos: BlockPos, remaining: i32) {
        self.redstone_write(Some(pos), 4, (4_u8, remaining));
        self.level.set_crafter_crafting(pos, remaining);
    }

    fn crafter_crafting(&self) -> Vec<(BlockPos, i32)> {
        let value = self.level.crafter_crafting();
        self.read(None, K_REDSTONE, (5_u8, &value));
        value
    }

    fn crafter_crafting_at(&self, pos: BlockPos) -> i32 {
        let value = self.level.crafter_crafting_at(pos);
        self.read(Some(pos), K_REDSTONE, (7_u8, value));
        value
    }

    fn forget_block_entity_memory(&mut self, pos: BlockPos) {
        self.redstone_write(Some(pos), 6, 6_u8);
        self.level.forget_block_entity_memory(pos);
    }

    fn set_pending_lectern(&mut self, facts: LecternFacts) {
        let value = (facts.page, facts.page_count, facts.has_content);
        self.redstone_write(None, 7, (7_u8, value));
        self.level.set_pending_lectern(facts);
    }

    fn take_pending_lectern(&mut self) -> Option<LecternFacts> {
        let value = self.level.take_pending_lectern();
        self.read(
            None,
            K_REDSTONE,
            (8_u8, value.map(|f| (f.page, f.page_count, f.has_content))),
        );
        value
    }

    fn set_lectern(&mut self, pos: BlockPos, facts: LecternFacts) {
        let value = (facts.page, facts.page_count, facts.has_content);
        self.redstone_write(Some(pos), 8, (8_u8, value));
        self.level.set_lectern(pos, facts);
    }

    fn lectern(&self, pos: BlockPos) -> Option<LecternFacts> {
        let value = self.level.lectern(pos);
        self.read(
            Some(pos),
            K_REDSTONE,
            (9_u8, value.map(|f| (f.page, f.page_count, f.has_content))),
        );
        value
    }

    fn clear_lectern(&mut self, pos: BlockPos) {
        self.redstone_write(Some(pos), 9, 9_u8);
        self.level.clear_lectern(pos);
    }

    fn forget_torch_toggles_before(&mut self, when: i64) {
        self.redstone_write(None, 16, (16_u8, self.relative_time(when)));
        self.level.forget_torch_toggles_before(when);
    }

    fn record_torch_toggle(&mut self, pos: BlockPos, when: i64) {
        self.redstone_write(Some(pos), 10, (10_u8, self.relative_time(when)));
        self.level.record_torch_toggle(pos, when);
    }

    fn torch_toggle_count(&self, pos: BlockPos) -> usize {
        let value = self.level.torch_toggle_count(pos);
        self.read(Some(pos), K_REDSTONE, (11_u8, value));
        self.guarded_read(
            ReadMethod::Redstone(Some(pos), 11),
            Some(pos),
            (11_u8, value),
        );
        value
    }

    fn push_block_event(&mut self, event: BlockEvent) {
        self.write(Write::BlockEvent {
            event,
            popped: None,
        });
        self.runtime_effect(ReplayEffect::BlockEvent(event));
        self.level.push_block_event(event);
    }

    fn pop_block_event(&mut self) -> Option<BlockEvent> {
        // 驱动循环取事件是实现细节；取到的内容进读集合，不进效果。
        let value = self.level.pop_block_event();
        self.read(None, K_BLOCK_EVENT, value);
        value
    }

    fn reschedule_block_events(&mut self, events: Vec<BlockEvent>) {
        // 一轮结束后被推迟的事件按原顺序放回；录制器只转发，和 push 分开记。
        self.level.reschedule_block_events(events);
    }

    fn block_entity_dyn(&self, pos: BlockPos) -> Option<&dyn BlockEntity> {
        let value = self.level.block_entity_dyn(pos);
        self.read_entity(pos, value, 2_u8);
        value
    }

    fn block_entity_sleep_enabled(&self) -> bool {
        self.level.block_entity_sleep_enabled()
    }

    fn block_entity_sleep_from(&mut self, pos: BlockPos, now: i64) -> Option<i64> {
        self.level.block_entity_sleep_from(pos, now)
    }

    fn has_block_entity(&self, pos: BlockPos) -> bool {
        let value = self.level.has_block_entity(pos);
        self.read(Some(pos), K_BLOCK_ENTITY, (0_u8, value));
        self.guarded_read(ReadMethod::BlockEntity(pos, 0, 0), Some(pos), (0_u8, value));
        value
    }

    fn insert_block_entity(&mut self, entity: Box<dyn BlockEntity>) {
        let pos = entity.pos();
        let facts = entity_facts(entity.as_ref());
        // 读的是刚要写入的实体本身，是「果」不是「因」，不作守卫。
        self.read_entity_driver(pos, Some(entity.as_ref()), 6_u8);
        // 运行时只支持 `PistonMoving`：其余实体类型没有按值还原的路径，
        // 见到就作废整条记录，别只放宽白名单。
        if let Some(piston) = entity.as_any().downcast_ref::<PistonMoving>() {
            let (moved, direction, extending, source, progress, progress_o) =
                piston.observed_facts();
            self.runtime_effect(ReplayEffect::PistonMoving {
                pos,
                moved_state: BlockState(moved),
                direction,
                extending,
                source,
                progress,
                progress_o,
            });
        } else {
            self.reject_runtime();
        }
        self.write(Write::BlockEntity {
            pos,
            kind: 0,
            value: facts,
        });
        self.level.insert_block_entity(entity);
    }

    fn remove_block_entity(&mut self, pos: BlockPos) -> Option<Box<dyn BlockEntity>> {
        let value = self.level.remove_block_entity(pos);
        self.read_entity(pos, value.as_deref(), 7_u8);
        self.runtime_effect(ReplayEffect::RemoveBlockEntity { pos });
        self.write(Write::BlockEntity {
            pos,
            kind: 1,
            value: stable_hash(&value.as_ref().map(|entity| entity_facts(entity.as_ref()))),
        });
        value
    }

    fn take_block_entity_at(&mut self, pos: BlockPos) -> Option<(u64, Box<dyn BlockEntity>)> {
        // 驱动把实体临时拿出去不是「效果」，只是实现细节；记一笔读就够了。
        let value = self.level.take_block_entity_at(pos);
        // ticker 的内部 id 是递增的实现细节，不进读集合。
        let entity = value.as_ref().map(|(_, entity)| entity.as_ref());
        self.read_entity(pos, entity, 3_u8);
        value
    }

    fn take_block_entity(&mut self, pos: BlockPos, id: u64) -> Option<Box<dyn BlockEntity>> {
        let value = self.level.take_block_entity(pos, id);
        let _ = id;
        self.read_entity(pos, value.as_deref(), 4_u8);
        value
    }

    fn put_block_entity(&mut self, pos: BlockPos, id: u64, entity: Box<dyn BlockEntity>) {
        // 放回去也不是「效果」：实体改了什么由这次触发里别的读写记录。
        self.read_entity_driver(pos, Some(entity.as_ref()), 5_u8);
        self.level.put_block_entity(pos, id, entity);
    }

    fn is_block_entity_taken(&self, pos: BlockPos) -> bool {
        let value = self.level.is_block_entity_taken(pos);
        self.read(Some(pos), K_BLOCK_ENTITY, (1_u8, value));
        self.guarded_read(ReadMethod::BlockEntity(pos, 1, 1), Some(pos), (1_u8, value));
        value
    }

    fn wake_block_entity(&mut self, pos: BlockPos) {
        self.level.wake_block_entity(pos);
    }

    fn schedule_block_entity_wake(&mut self, pos: BlockPos, wake_at: Option<i64>) {
        self.level.schedule_block_entity_wake(pos, wake_at);
    }

    fn set_chunk_block_entity_ticking(&mut self, chunk: ChunkPos, ticks: bool) {
        self.level.set_chunk_block_entity_ticking(chunk, ticks);
    }

    fn sync_block_entity_border(&mut self, border: crate::BlockBox) {
        self.level.sync_block_entity_border(border);
    }

    fn notify_block_entity_cell(&mut self, pos: BlockPos) {
        self.level.notify_block_entity_cell(pos);
    }

    fn has_block_entity_watchers(&self, pos: BlockPos) -> bool {
        self.level.has_block_entity_watchers(pos)
    }

    fn has_any_block_entity_watchers(&self) -> bool {
        self.level.has_any_block_entity_watchers()
    }

    fn notify_block_entity_box(&mut self, area: crate::Aabb) {
        self.level.notify_block_entity_box(area);
    }

    fn take_block_entity_watched_sections(
        &mut self,
    ) -> Option<std::collections::HashSet<(i32, i32, i32)>> {
        self.level.take_block_entity_watched_sections()
    }

    fn begin_block_entity_tick(&mut self, now: i64) {
        self.level.begin_block_entity_tick(now);
    }

    fn next_block_entity_ticker(&mut self) -> Option<(BlockPos, u64)> {
        // 只记位置：ticker 的内部 id 递增，是实现细节，不进读集合。
        let value = self.level.next_block_entity_ticker();
        self.read(None, K_TICKER, value.map(|(pos, _)| pos));
        // 队列推进有副作用，守卫阶段不能重查；但这一条触发本身就是刚取出的 ticker，
        // 所以守卫只需确认「记录里的位置 == 当前触发的位置」，见 guard_value。
        if let Some((pos, _)) = value {
            self.guarded_read(ReadMethod::Ticker(0, pos), Some(pos), pos);
        }
        value
    }

    fn end_block_entity_tick(&mut self) {
        self.level.end_block_entity_tick();
    }

    fn block_event_queued(&self, event: BlockEvent) -> bool {
        // 去重存在性由 `Observation::BlockEventQueued` 记成守卫读，这里只转发。
        // The dedup existence is recorded as a guard read by
        // `Observation::BlockEventQueued`; just forward here.
        self.level.block_event_queued(event)
    }
}

/// 录制包装直接实现实体窄接口（不经过 `EntityTables`）：碰到实体就标记不可缓存，
/// 每个方法都原样转发，返回值和副作用不变。
impl LevelEntities for Recording<'_> {
    // 重放时按当时的路径重新通知，生物和寻路读到的地形不属于红石触发的输入。
    // Notify current paths on replay. Mobs and terrain read by the search are not trigger inputs.
    fn begin_navigation_update(&self, pos: BlockPos, old: BlockState, new: BlockState) -> bool {
        self.runtime_effect(ReplayEffect::Navigation { pos, old, new });
        if !self.level.entities_table().has_navigators() {
            return false;
        }
        self.navigation_mode
            .set(self.mode.replace(crate::level::RecordMode::Off));
        true
    }

    fn end_navigation_update(&self) {
        self.mode.set(self.navigation_mode.get());
    }

    fn entity_hooks(&self) -> &crate::entity::hooks::EntityHooks {
        self.level.entity_hooks()
    }

    fn pearl_event(&mut self, event: crate::entity::thrown_egg::PearlEvent) {
        self.level.pearl_event(event);
    }

    fn entity_count(&self) -> usize {
        self.note_entities(0);
        let value = self.level.entity_count();
        self.read(None, K_ENTITIES, (0_u8, value));
        value
    }

    fn entity_uids(&self) -> Vec<EntityUid> {
        self.note_entities(1);
        let value = self.level.entity_uids();
        self.read(None, K_ENTITIES, (1_u8, &value));
        value
    }

    fn entity(&self, uid: EntityUid) -> Option<Entity> {
        self.note_entities(2);
        let value = self.level.entity(uid);
        self.read(None, K_ENTITIES, (2_u8, uid, value.is_some()));
        value
    }

    fn entity_public(&self, uid: EntityUid) -> Option<EntityPublic> {
        self.note_entities(3);
        let value = self.level.entity_public(uid);
        self.read(None, K_ENTITIES, (3_u8, uid, value.is_some()));
        value
    }

    fn for_each_entity_in(&self, area: Aabb, visit: &mut dyn FnMut(&EntityPublic)) {
        self.note_entities(4);
        self.read(
            None,
            K_ENTITIES,
            (4_u8, area.min_x.to_bits(), area.max_z.to_bits()),
        );
        self.level.for_each_entity_in(area, visit);
    }

    fn for_each_entity_in_section_order(&self, area: Aabb, visit: &mut dyn FnMut(&EntityPublic)) {
        self.note_entities(4);
        self.read(
            None,
            K_ENTITIES,
            (4_u8, area.min_x.to_bits(), area.max_z.to_bits()),
        );
        self.level.for_each_entity_in_section_order(area, visit);
    }

    fn for_each_pushable_in(
        &self,
        area: Aabb,
        limit: usize,
        visit: &mut dyn FnMut(&EntityPublic) -> bool,
    ) {
        self.note_entities(4);
        self.read(
            None,
            K_ENTITIES,
            (4_u8, area.min_x.to_bits(), area.max_z.to_bits()),
        );
        self.level.for_each_pushable_in(area, limit, visit);
    }

    fn comparator_item_frame_signal(
        &self,
        facing: mc_bamboo_core::Direction,
        pos: BlockPos,
    ) -> Option<i32> {
        let value = self.level.comparator_item_frame_signal(facing, pos);
        self.read(Some(pos), K_ITEM_FRAME_SIGNAL, (facing as u8, value));
        self.guarded_read(ReadMethod::ItemFrameSignal(pos, facing), Some(pos), value);
        value
    }

    fn spawn_entity(&mut self, entity: Entity) -> EntityUid {
        self.spawn_entity_with_reason(entity, crate::entity::hooks::SpawnReason::Other)
    }

    fn spawn_entity_with_reason(
        &mut self,
        entity: Entity,
        reason: crate::entity::hooks::SpawnReason,
    ) -> EntityUid {
        self.note_entities(5);
        let uid = self.level.spawn_entity_with_reason(entity, reason);
        self.read(None, K_ENTITIES, (5_u8, uid));
        uid
    }

    fn prepare_entity(&mut self, entity: Entity) -> Entity {
        self.note_entities(5);
        let entity = self.level.prepare_entity(entity);
        self.read(None, K_ENTITIES, (5_u8, entity.id));
        entity
    }

    fn add_prepared_entity(&mut self, entity: Entity) -> EntityUid {
        self.add_prepared_entity_with_reason(entity, crate::entity::hooks::SpawnReason::Other)
    }

    fn add_prepared_entity_with_reason(
        &mut self,
        entity: Entity,
        reason: crate::entity::hooks::SpawnReason,
    ) -> EntityUid {
        self.note_entities(5);
        let uid = self.level.add_prepared_entity_with_reason(entity, reason);
        self.read(None, K_ENTITIES, (5_u8, uid));
        uid
    }

    fn loaded_anger_target(
        &self,
        uuid: &[u8; 16],
    ) -> Option<crate::entity::mob::neutral::LoadedTarget> {
        self.note_entities(0);
        let value = self.level.loaded_anger_target(uuid);
        self.read(None, K_ENTITIES, (uuid, value));
        value
    }

    fn has_mob_uuid(&self, uuid: &[u8; 16]) -> bool {
        self.note_entities(0);
        let value = self.level.has_mob_uuid(uuid);
        self.read(None, K_ENTITIES, (0_u8, value));
        value
    }

    /// 录制时一律走 [`Self::with_entity_mut`]，记下来的读和原来一样。
    /// While recording every push goes through [`Self::with_entity_mut`], so the recorded
    /// reads stay as they were.
    fn push_entity_in_place(
        &mut self,
        _uid: EntityUid,
        _push: Option<mc_bamboo_core::Vec3>,
        _hurt_sync: bool,
    ) -> bool {
        false
    }

    fn with_entity_mut(&mut self, uid: EntityUid, f: &mut dyn FnMut(&mut Entity)) -> bool {
        self.note_entities(6);
        let value = self.level.with_entity_mut(uid, f);
        self.read(None, K_ENTITIES, (6_u8, uid, value));
        value
    }

    fn discard_entity(&mut self, uid: EntityUid) -> bool {
        self.note_entities(7);
        let value = self.level.discard_entity(uid);
        self.write(Write::Effect(stable_hash(&(7_u8, uid, value))));
        value
    }

    fn remove_entity(&mut self, uid: EntityUid) {
        self.remove_entity_with_reason(uid, crate::entity::hooks::RemoveReason::Other);
    }

    fn remove_entity_with_reason(
        &mut self,
        uid: EntityUid,
        reason: crate::entity::hooks::RemoveReason,
    ) {
        self.note_entities(8);
        self.write(Write::Effect(stable_hash(&(8_u8, uid))));
        self.level.remove_entity_with_reason(uid, reason);
    }

    fn begin_entity_tick(&mut self) {
        self.level.begin_entity_tick();
    }

    fn end_entity_tick(&mut self) {
        self.level.end_entity_tick();
    }

    fn take_entity(&mut self, uid: EntityUid) -> Option<Entity> {
        self.note_entities(9);
        let value = self.level.take_entity(uid);
        self.read(None, K_ENTITIES, (9_u8, uid, value.is_some()));
        value
    }

    fn put_entity(&mut self, entity: Entity) {
        self.note_entities(10);
        self.level.put_entity(entity);
    }

    fn mark_entity_chunk_dirty(&mut self, chunk: ChunkPos) {
        self.level.mark_entity_chunk_dirty(chunk);
    }

    fn live_entities(&self) -> Vec<Entity> {
        self.note_entities(11);
        let value = self.level.live_entities();
        self.read(None, K_ENTITIES, (11_u8, value.len()));
        value
    }

    // 下面三个是给并行驱动用的整表入口。录制层不细分，碰了就算“碰了实体”。
    fn entities_table(&self) -> &EntityStore {
        self.note_entities(12);
        self.level.entities_table()
    }

    fn entities_table_mut(&mut self) -> &mut EntityStore {
        self.note_entities(13);
        self.level.entities_table_mut()
    }

    fn take_entity_wake_events(&mut self) -> Vec<crate::Aabb> {
        self.level.take_entity_wake_events()
    }

    fn set_entity_watched_sections(
        &mut self,
        sections: std::collections::HashSet<(i32, i32, i32)>,
    ) {
        self.level.set_entity_watched_sections(sections);
    }

    fn publish_entity_rows(
        &mut self,
        rows: &[usize],
        public: Vec<EntityPublic>,
        state: Vec<EntityState>,
    ) {
        self.note_entities(14);
        self.level.publish_entity_rows(rows, public, state);
    }

    fn publish_entities(&mut self, entities: &mut dyn Iterator<Item = (usize, Entity)>) {
        self.note_entities(14);
        self.level.publish_entities(entities);
    }

    fn with_entity_public(&self, uid: EntityUid, visit: &mut dyn FnMut(&EntityPublic)) -> bool {
        self.note_entities(3);
        let value = self.level.with_entity_public(uid, visit);
        self.read(None, K_ENTITIES, (3_u8, uid, value));
        value
    }

    fn with_tick_entity_public(
        &self,
        uid: EntityUid,
        row: Option<usize>,
        visit: &mut dyn FnMut(&EntityPublic),
    ) -> bool {
        self.note_entities(3);
        let value = self.level.with_tick_entity_public(uid, row, visit);
        self.read(None, K_ENTITIES, (3_u8, uid, value));
        value
    }

    fn for_each_entity_of_types_in(
        &self,
        area: Aabb,
        types: &[i32],
        visit: &mut dyn FnMut(&EntityPublic),
    ) {
        self.note_entities(4);
        self.read(
            None,
            K_ENTITIES,
            (4_u8, area.min_x.to_bits(), area.max_z.to_bits(), types),
        );
        self.level.for_each_entity_of_types_in(area, types, visit);
    }

    fn remove_computed_entity(&mut self, entity: &Entity) {
        self.note_entities(8);
        self.write(Write::Effect(stable_hash(&(8_u8, entity.id))));
        self.level.remove_computed_entity(entity);
    }

    fn keep_final_entity_events(&mut self, entity: &Entity) {
        self.note_entities(15);
        self.level.keep_final_entity_events(entity);
    }

    fn keep_departed_mob_events(&mut self, entity: &Entity) {
        self.note_entities(15);
        self.level.keep_departed_mob_events(entity);
    }

    fn begin_path_tick(&mut self) {
        self.note_entities(16);
        self.level.begin_path_tick();
    }

    fn take_path_requests(&mut self, now: i64) -> Vec<crate::entity::mob::pathfinding::Pending> {
        self.note_entities(16);
        self.level.take_path_requests(now)
    }

    fn take_pathfinding(&mut self) -> crate::entity::mob::pathfinding::PhaseState {
        self.note_entities(16);
        self.level.take_pathfinding()
    }

    fn put_pathfinding(&mut self, state: crate::entity::mob::pathfinding::PhaseState) {
        self.note_entities(16);
        self.level.put_pathfinding(state);
    }
}

impl Level for Recording<'_> {
    fn logs_writes(&self) -> bool {
        self.level.logs_writes()
    }

    fn blame(&mut self, blame: crate::block_hooks::Blame) -> crate::block_hooks::Blame {
        self.level.blame(blame)
    }

    fn player_footing(&self, uid: i32) -> (bool, Option<BlockPos>) {
        self.note_entities(50);
        self.level.player_footing(uid)
    }

    fn sting_player_now(&mut self, target: EntityUid) {
        self.note_entities(51);
        self.level.sting_player_now(target);
    }

    fn falling_portal_target(
        &self,
        kind: crate::portal_travel::PortalKind,
        passengers: &[i32],
    ) -> Option<mc_bamboo_core::DimId> {
        self.level.falling_portal_target(kind, passengers)
    }

    fn has_tracking_players(&self, uid: EntityUid) -> bool {
        self.level.has_tracking_players(uid)
    }

    fn on_tracking_end(&mut self, uid: EntityUid, effects: &mut Vec<Effect>) {
        self.level.on_tracking_end(uid, effects);
    }

    fn stick_arrow_in_player_now(&mut self, target: EntityUid) {
        self.note_entities(54);
        self.level.stick_arrow_in_player_now(target);
    }

    fn warden_attack_now(
        &mut self,
        uid: i32,
        at: mc_bamboo_core::Vec3,
        pitch: Option<f32>,
    ) -> bool {
        self.note_entities(52);
        self.level.warden_attack_now(uid, at, pitch)
    }

    fn set_parallel_melee_players(&mut self, enabled: bool) -> bool {
        self.note_entities(53);
        self.level.set_parallel_melee_players(enabled)
    }

    fn routes_pearl_impacts(&self) -> bool {
        self.level.routes_pearl_impacts()
    }
    fn locates_structures(&self) -> bool {
        self.level.locates_structures()
    }
    #[cfg(any(test, feature = "oracle-samples"))]
    fn records_game_events(&self) -> bool {
        self.level.records_game_events()
    }

    #[cfg(any(test, feature = "oracle-samples"))]
    fn record_game_event(
        &mut self,
        event: crate::game_event::GameEvent,
        source: mc_bamboo_core::Vec3,
        context: crate::game_event::dispatch::EventContext,
    ) {
        self.level.record_game_event(event, source, context);
    }

    fn push_players(&mut self) -> Option<&mut dyn crate::world::block_push::PushPlayers> {
        self.note_entities(32);
        self.level.push_players()
    }

    fn observe_partition_enabled(&self) -> bool {
        self.partition_enabled
    }

    fn max_chained_neighbor_updates(&self) -> i32 {
        self.level.max_chained_neighbor_updates()
    }

    fn block_state(&self, pos: BlockPos) -> BlockState {
        let value = self.level.block_state(pos);
        self.read(Some(pos), K_BLOCK, value.0);
        value
    }

    fn with_block_reader(&self, run: &mut dyn FnMut(crate::level::BlockReader<'_>)) {
        self.level.with_block_reader(&mut |read| {
            run(&|pos| {
                let state = read(pos);
                self.read(Some(pos), K_BLOCK, state.0);
                state
            });
        });
    }

    /// 录制时保留外圈：调色板判断不产生读记录，跳过的格子就进不了守卫。
    /// Keep the margin while recording: the palette check records no read, so
    /// a skipped cell would be missing from the guards.
    fn needs_collision_margin(&self, _min: BlockPos, _max: BlockPos) -> bool {
        true
    }

    fn write_block(&mut self, pos: BlockPos, state: BlockState, flags: u32) -> bool {
        let track = !self.runtime_only || self.full_only();
        let old = track.then(|| self.level.block_state(pos));
        let applied = self.level.write_block(pos, state, flags);
        if let Some(old) = old {
            self.note_block_write(pos, old, self.level.block_state(pos));
        } else if applied {
            // Replay and counting use the level's current section hash. Do
            // not read the same block twice just to maintain a second copy.
            self.inner
                .borrow_mut()
                .section_hashes
                .remove(&ChunkSection::of(pos));
        }
        self.write(Write::Block {
            pos,
            state,
            flags,
            applied,
        });
        self.runtime_effect(ReplayEffect::Block {
            pos,
            state,
            flags,
            applied,
        });
        applied
    }

    fn is_unobstructed(&self, boxes: &[Aabb]) -> bool {
        let value = self.level.is_unobstructed(boxes);
        let pos = boxes.first().map(|box_| {
            BlockPos::new(
                box_.min_x.floor() as i32,
                box_.min_y.floor() as i32,
                box_.min_z.floor() as i32,
            )
        });
        self.read(pos, K_UNOBSTRUCTED, (value, boxes.len()));
        value
    }

    fn min_y(&self) -> i32 {
        let value = self.level.min_y();
        self.read(None, K_MIN_Y, value);
        self.guarded_read(ReadMethod::MinY, None, value);
        value
    }

    fn max_y(&self) -> i32 {
        let value = self.level.max_y();
        self.read(None, K_MAX_Y, value);
        self.guarded_read(ReadMethod::MaxY, None, value);
        value
    }

    // 维度在岛的一生里不变，不算一次读。
    // The dimension never changes for an island, so it is not a recorded read.
    fn dimension(&self) -> &'static mc_bamboo_data::dimension::DimensionFacts {
        self.level.dimension()
    }

    fn random(&self) -> &LevelRandom {
        self.uncacheable(Uncacheable::Random);
        self.read(None, K_RANDOM, self.level.random().source().seed());
        self.level.random()
    }

    fn mob_spawn_random(&self) -> &dyn crate::random::RandomSource {
        self.uncacheable(Uncacheable::Random);
        self.read(None, K_RANDOM, self.level.random().source().seed());
        self.level.mob_spawn_random()
    }

    fn next_random_float(&self) -> f32 {
        // 活塞音高取数由 `Observation::PistonPitch` 记成可重放的效果。
        self.level.next_random_float()
    }

    fn section_hash(&self, chunk: ChunkPos, section_y: i32) -> Option<u128> {
        // 守卫读的是录制器自己维护的整段哈希：它按 `write_block` 增量更新，
        // 和存储层给的初始哈希一致。底层 `Level` 不一定实现 `section_hash`。
        self.inner
            .borrow()
            .section_hashes
            .get(&ChunkSection { chunk, section_y })
            .copied()
            .or_else(|| self.level.section_hash(chunk, section_y))
    }

    fn is_randomly_ticking_section(&self, chunk: ChunkPos, section_y: i32) -> bool {
        let value = self.level.is_randomly_ticking_section(chunk, section_y);
        self.read(None, K_SECTION_TICKING, (chunk, section_y, value));
        value
    }

    fn randomly_ticking_sections(&self, chunk: ChunkPos) -> u32 {
        // 整个区块的答案记成一条读取，不要退回默认实现逐段各记一条。
        let value = self.level.randomly_ticking_sections(chunk);
        self.read(None, K_SECTION_TICKING, (chunk, value));
        value
    }

    fn any_player_close_enough_to(&self, pos: BlockPos, max_distance: i32) -> bool {
        let value = self.level.any_player_close_enough_to(pos, max_distance);
        self.read(Some(pos), K_PLAYER_NEAR, (max_distance, value));
        value
    }

    fn any_player_close_enough_for_spawning(&self, pos: BlockPos) -> bool {
        let value = self.level.any_player_close_enough_for_spawning(pos);
        self.fact(Some(pos), 45, value);
        value
    }

    fn patrol_players(&self, visit: &mut dyn FnMut(u64, mc_bamboo_core::Vec3, bool)) {
        self.note_entities(5);
        self.level.patrol_players(visit);
    }

    /// 玩家名单算「碰了实体」：压力板、绊线的计划刻要数站在上面的玩家，不能缓存。
    ///
    /// The player list counts as touching entities: plate and tripwire ticks count the
    /// players standing on them, so such triggers are not cached.
    fn for_each_player(&self, visit: &mut dyn FnMut(&crate::entity::ctx::PlayerView)) {
        self.note_entities(5);
        self.level.for_each_player(visit);
    }

    fn player_view(&self, uid: crate::entity::EntityUid) -> Option<crate::entity::ctx::PlayerView> {
        self.note_entities(5);
        self.level.player_view(uid)
    }

    fn player_visibility_equipment(&self, uid: EntityUid) -> [Option<&ItemStack>; 8] {
        self.note_entities(5);
        self.level.player_visibility_equipment(uid)
    }

    fn player_hotbar(&self, uid: EntityUid) -> Option<[ItemStack; 9]> {
        self.note_entities(5);
        self.level.player_hotbar(uid)
    }

    fn brightness(&self, layer: LightLayer, pos: BlockPos) -> i32 {
        let value = self.level.brightness(layer, pos);
        self.read(Some(pos), K_BRIGHTNESS, (layer, value));
        value
    }

    fn sign(&self, pos: BlockPos) -> Option<SignContent> {
        let value = self.level.sign(pos);
        self.read(Some(pos), K_SIGN, value.as_ref().map(hash_sign));
        value
    }

    fn set_sign(&mut self, pos: BlockPos, content: SignContent) -> bool {
        let value = hash_sign(&content);
        let applied = self.level.set_sign(pos, content);
        self.write(Write::Sign {
            pos,
            value,
            applied,
        });
        applied
    }

    fn note_block_sound(&self, pos: BlockPos) -> Option<String> {
        let value = self.level.note_block_sound(pos);
        self.read(Some(pos), K_NOTE_SOUND, &value);
        value
    }

    fn chunk_ticks_blocks(&self, chunk: ChunkPos) -> bool {
        self.level.chunk_ticks_blocks(chunk)
    }

    fn chunk_ticks_entities(&self, chunk: ChunkPos) -> bool {
        self.level.chunk_ticks_entities(chunk)
    }

    fn chunk_has_entity_ticking_status(&self, chunk: ChunkPos) -> bool {
        self.level.chunk_has_entity_ticking_status(chunk)
    }

    fn runs_block_entity_tick(&self, pos: BlockPos) -> bool {
        let value = self.level.runs_block_entity_tick(pos);
        self.read(Some(pos), K_TICKER, (2_u8, value));
        self.guarded_read(ReadMethod::Ticker(1, pos), Some(pos), (2_u8, value));
        value
    }

    fn map_scale(&self, id: i32) -> Option<i8> {
        self.uncacheable(Uncacheable::MapData);
        self.level.map_scale(id)
    }

    fn process_crafted_map(&mut self, stack: &mut ItemStack) {
        self.uncacheable(Uncacheable::MapData);
        self.level.process_crafted_map(stack);
    }

    fn default_adventure_mode(&self) -> bool {
        let value = self.level.default_adventure_mode();
        self.fact(None, 47, value);
        value
    }

    fn projectile_matches_nbt(&self, pos: BlockPos, expected: &[(String, Tag)]) -> bool {
        let value = self.level.projectile_matches_nbt(pos, expected);
        self.fact(Some(pos), 48, value);
        value
    }

    fn block_game_rules(&self) -> BlockGameRules {
        let value = self.level.block_game_rules();
        self.read(
            None,
            K_GAME_RULES,
            (
                value.random_tick_speed,
                value.fire_spread_radius_around_player,
                value.tnt_explodes,
                value.block_drops,
                value.entity_drops,
                value.water_source_conversion,
                value.lava_source_conversion,
                value.spread_vines,
                value.max_block_modifications,
                value.max_snow_accumulation_height,
                value.spawn_mobs,
                value.spawn_monsters,
            ),
        );
        value
    }

    fn block_weather(&self) -> BlockWeather {
        let value = self.level.block_weather();
        self.read(
            None,
            K_WEATHER,
            (value.rain_level.to_bits(), value.thunder_level.to_bits()),
        );
        value
    }

    fn world_border(&self) -> crate::WorldBorder {
        let value = self.level.world_border();
        let facts = (
            value.min_x().to_bits(),
            value.max_x().to_bits(),
            value.min_z().to_bits(),
            value.max_z().to_bits(),
            value.size().to_bits(),
            value.lerp_time(),
            value.lerp_target().to_bits(),
            value.safe_zone().to_bits(),
            value.damage_per_block().to_bits(),
            value.warning_time(),
            value.warning_blocks(),
            value.absolute_max_size(),
        );
        self.read(None, K_WORLD_BORDER, facts);
        self.guarded_read(ReadMethod::WorldBorder, None, facts);
        value
    }

    fn can_see_sky(&self, pos: BlockPos) -> bool {
        let value = self.level.can_see_sky(pos);
        self.read(Some(pos), K_SKY, value);
        value
    }

    fn heightmap_y(&self, pos: BlockPos) -> i32 {
        let value = self.level.heightmap_y(pos);
        self.read(Some(pos), K_HEIGHTMAP, value);
        value
    }

    fn precipitation_facts(&self, pos: BlockPos) -> PrecipitationFacts {
        let value = self.level.precipitation_facts(pos);
        self.read(
            Some(pos),
            K_PRECIPITATION,
            (value.precipitation as u8, value.warm_enough_to_rain),
        );
        value
    }

    fn precipitation_facts_from(&self, biome_pos: BlockPos, pos: BlockPos) -> PrecipitationFacts {
        let value = self.level.precipitation_facts_from(biome_pos, pos);
        self.read(
            Some(pos),
            K_PRECIPITATION,
            (
                biome_pos,
                value.precipitation as u8,
                value.warm_enough_to_rain,
            ),
        );
        value
    }

    /// 逐份走自己的 [`Self::precipitation_facts_from`]，两次读都照常记下。
    /// Goes through this wrapper's own `precipitation_facts_from` twice, logging both.
    fn precipitation_facts_pair(
        &self,
        biome_pos: BlockPos,
        first: BlockPos,
        second: BlockPos,
    ) -> (PrecipitationFacts, PrecipitationFacts) {
        (
            self.precipitation_facts_from(biome_pos, first),
            self.precipitation_facts_from(biome_pos, second),
        )
    }

    fn biome_id(&self, pos: BlockPos) -> i32 {
        let value = self.level.biome_id(pos);
        self.read(Some(pos), K_BIOME, (0_u8, value));
        value
    }

    fn noise_biome_id(&self, pos: BlockPos) -> i32 {
        let value = self.level.noise_biome_id(pos);
        self.read(Some(pos), K_BIOME, (1_u8, value));
        value
    }

    fn known_container(&self, pos: BlockPos) -> bool {
        let value = self.level.known_container(pos);
        self.fact(Some(pos), 47, value);
        value
    }

    fn with_container(&mut self, pos: BlockPos, f: &mut dyn FnMut(&mut dyn Container)) -> bool {
        let before = self.level.slots_at(pos);
        let applied = self.level.with_container(pos, f);
        let after = self.level.slots_at(pos);
        self.read(Some(pos), K_CONTAINER, (hash_slots(&before), applied));
        self.reject_runtime(); // with_container 的 before/applied 守卫无法无副作用重算
        if applied {
            self.runtime_effect(ReplayEffect::ContainerSlots {
                pos,
                slots: after.clone(),
            });
        }
        self.write(Write::Container {
            pos,
            kind: 0,
            value: stable_hash(&(hash_slots(&after), applied)),
        });
        applied
    }

    fn own_container_counts(&self, pos: BlockPos) -> Vec<i32> {
        let value = self.level.own_container_counts(pos);
        self.read(Some(pos), K_OWN_COUNTS, &value);
        value
    }

    fn container_signal(&self, pos: BlockPos) -> i32 {
        let value = self.level.container_signal(pos);
        self.read(
            Some(pos),
            K_CONTAINER_SIGNAL,
            (value, hash_slots(&self.level.slots_at(pos))),
        );
        value
    }

    fn command_block(&self, pos: BlockPos) -> Option<crate::level::CommandBlockFlags> {
        let value = self.level.command_block(pos);
        self.read(
            Some(pos),
            K_COMMAND_BLOCK,
            value.map(|flags| {
                (
                    flags.powered,
                    flags.automatic,
                    flags.condition_met,
                    flags.success_count,
                )
            }),
        );
        value
    }

    fn set_command_block_powered(&mut self, pos: BlockPos, powered: bool) {
        self.reject_runtime();
        self.write(Write::BlockEntity {
            pos,
            kind: K_COMMAND_BLOCK,
            value: stable_hash(&(0_u8, powered)),
        });
        self.level.set_command_block_powered(pos, powered);
    }

    fn set_command_block_condition_met(&mut self, pos: BlockPos, met: bool) {
        self.reject_runtime();
        self.write(Write::BlockEntity {
            pos,
            kind: K_COMMAND_BLOCK,
            value: stable_hash(&(1_u8, met)),
        });
        self.level.set_command_block_condition_met(pos, met);
    }

    fn notify_storage_change(&mut self, pos: BlockPos) {
        // Record even if there are currently no listeners: one may be
        // asleep here on replay. Actual container queries below still guard.
        self.runtime_effect(ReplayEffect::NotifyStorage(pos));
        self.level.notify_storage_change(pos);
    }

    fn container_positions(&self, pos: BlockPos) -> Vec<BlockPos> {
        let value = self.level.container_positions(pos);
        self.read(Some(pos), K_CONTAINER_POSITIONS, &value);
        value
    }

    fn with_hopper(&mut self, pos: BlockPos, f: &mut dyn FnMut(&mut HopperEntity)) -> bool {
        let before = self.level.block_entity_dyn(pos).map(entity_facts);
        let applied = self.level.with_hopper(pos, f);
        let after = self.level.block_entity_dyn(pos).map(entity_facts);
        self.read(Some(pos), K_HOPPER, (before, applied));
        self.write(Write::BlockEntity {
            pos,
            kind: 5,
            value: stable_hash(&(after, applied)),
        });
        applied
    }

    fn with_slots(
        &mut self,
        pos: BlockPos,
        len: usize,
        f: &mut dyn FnMut(&mut [ItemStack]),
    ) -> bool {
        let before = self.level.slots_at(pos);
        let applied = self.level.with_slots(pos, len, f);
        let after = self.level.slots_at(pos);
        self.read(Some(pos), K_SLOTS, (len, hash_slots(&before), applied));
        self.guarded_read(
            ReadMethod::Slots(pos, 1, len, applied),
            Some(pos),
            (len, hash_slots(&before), applied),
        );
        if applied {
            self.runtime_effect(ReplayEffect::ContainerSlots {
                pos,
                slots: after.clone(),
            });
        }
        self.write(Write::Container {
            pos,
            kind: 1,
            value: stable_hash(&(hash_slots(&after), applied)),
        });
        applied
    }

    fn slots_at(&self, pos: BlockPos) -> Vec<ItemStack> {
        let value = self.level.slots_at(pos);
        self.read(Some(pos), K_SLOTS, (0_u8, hash_slots(&value)));
        self.guarded_read(
            ReadMethod::Slots(pos, 0, 0, true),
            Some(pos),
            (0_u8, hash_slots(&value)),
        );
        value
    }

    fn clear_container(&mut self, pos: BlockPos) {
        self.runtime_effect(ReplayEffect::ClearContainer { pos });
        self.write(Write::Container {
            pos,
            kind: 2,
            value: 0,
        });
        self.level.clear_container(pos);
    }

    fn take_lectern_book(&mut self, pos: BlockPos) -> Option<ItemStack> {
        // 掉出来的书重放不了，这条记录作废。
        // The dropped book cannot be replayed, so this record is void.
        self.reject_runtime();
        self.level.take_lectern_book(pos)
    }

    fn explosion_block_drops(
        &mut self,
        state: BlockState,
        pos: BlockPos,
        source_type: Option<i32>,
    ) -> Vec<ItemStack> {
        let value = self.level.explosion_block_drops(state, pos, source_type);
        self.read(Some(pos), K_DROPS, (0_u8, state.0, hash_slots(&value)));
        self.uncacheable(Uncacheable::Random);
        value
    }

    fn explosion_block_drops_decayed(
        &mut self,
        state: BlockState,
        pos: BlockPos,
        radius: f32,
        source_type: Option<i32>,
    ) -> Vec<ItemStack> {
        let value = self
            .level
            .explosion_block_drops_decayed(state, pos, radius, source_type);
        self.read(Some(pos), K_DROPS, (0_u8, state.0, hash_slots(&value)));
        self.uncacheable(Uncacheable::Random);
        value
    }

    fn compost_layers(&self, attempt: crate::level::CompostAttempt<'_>) -> Option<i32> {
        self.uncacheable(Uncacheable::Random);
        self.level.compost_layers(attempt)
    }

    fn workstation_fuel(
        &self,
        machine: &dyn crate::BlockEntity,
        items: &[ItemStack],
        fuel: &ItemStack,
        station: mc_bamboo_recipes::FuelStation,
    ) -> Option<(i32, f32)> {
        self.uncacheable(Uncacheable::Random);
        self.level.workstation_fuel(machine, items, fuel, station)
    }

    fn block_loot_drops(
        &mut self,
        state: BlockState,
        pos: BlockPos,
        breaker_type: Option<i32>,
    ) -> Vec<ItemStack> {
        let value = self.level.block_loot_drops(state, pos, breaker_type);
        self.read(Some(pos), K_DROPS, (1_u8, state.0, hash_slots(&value)));
        self.uncacheable(Uncacheable::Random);
        value
    }

    fn interact_loot(
        &mut self,
        pos: BlockPos,
        state: BlockState,
        table: &str,
        player: i32,
        tool: &ItemStack,
    ) -> Vec<ItemStack> {
        self.uncacheable(Uncacheable::Random);
        self.level.interact_loot(pos, state, table, player, tool)
    }

    fn block_interact_loot(
        &mut self,
        table: &str,
        state: BlockState,
        pos: BlockPos,
        interacting: Option<crate::entity::EntityUid>,
    ) -> Vec<ItemStack> {
        self.uncacheable(Uncacheable::Random);
        self.level
            .block_interact_loot(table, state, pos, interacting)
    }

    fn brush_loot(
        &mut self,
        pos: BlockPos,
        table: &str,
        seed: i64,
        player: i32,
        tool: &ItemStack,
    ) -> ItemStack {
        self.uncacheable(Uncacheable::Random);
        self.level.brush_loot(pos, table, seed, player, tool)
    }

    fn set_brush_update_tag(&mut self, pos: BlockPos, tag: &Tag) {
        self.reject_runtime();
        self.level.set_brush_update_tag(pos, tag);
    }

    fn unpack_loot_table(&mut self, pos: BlockPos) -> bool {
        // 实验 `Record` 的读项恒为 0（历史命中率数字不变）；运行时守卫另用
        // 只读的 `loot_table_pending` 重算「这一格还有没有待解包的表」。
        let pending = self.level.loot_table_pending(pos);
        self.read(Some(pos), K_LOOT_UNPACK, 0_u8);
        self.guarded_read(ReadMethod::LootUnpack(pos), Some(pos), pending);
        self.runtime_effect(ReplayEffect::UnpackLootTable { pos });
        self.level.unpack_loot_table(pos)
    }

    fn loot_table_pending(&self, pos: BlockPos) -> bool {
        self.level.loot_table_pending(pos)
    }

    fn creative_container_drop(&mut self, pos: BlockPos, item: i32) -> Option<ItemStack> {
        let value = self.level.creative_container_drop(pos, item);
        self.read(
            Some(pos),
            K_DROPS,
            (
                2_u8,
                item,
                value
                    .as_ref()
                    .map(|stack| hash_slots(std::slice::from_ref(stack))),
            ),
        );
        value
    }

    // 只看工具上的附魔，是纯函数；前面抽经验的那次 `random()` 已经记成不可缓存。
    // A pure function of the tool's enchantments; the `random()` that sampled the amount
    // has already marked the trigger uncacheable.
    fn process_block_experience(&mut self, tool: &ItemStack, amount: i32) -> i32 {
        self.level.process_block_experience(tool, amount)
    }

    fn dispenser_targets(&self) -> Vec<EquipTarget> {
        let value = self.level.dispenser_targets();
        self.read(None, K_TARGETS, value.len());
        self.uncacheable(Uncacheable::Entities);
        value
    }

    fn dispenser_targets_in(&self, bounds: Aabb) -> Vec<EquipTarget> {
        let targets = self.level.dispenser_targets_in(bounds);
        self.read(None, K_TARGETS, targets.len());
        self.uncacheable(Uncacheable::Entities);
        targets
    }

    fn set_dispenser_equipment(
        &mut self,
        entity_id: i32,
        component_slot: i32,
        stack: ItemStack,
    ) -> Option<u16> {
        let key = hash_slots(std::slice::from_ref(&stack));
        let value = self
            .level
            .set_dispenser_equipment(entity_id, component_slot, stack);
        self.read(None, K_EQUIP, (entity_id, component_slot, key, value));
        self.uncacheable(Uncacheable::Entities);
        value
    }

    fn runtime_records(&self) -> Vec<RuntimeRecord> {
        self.take_runtime_records()
    }

    fn take_counted_reads(&self) -> u64 {
        self.counted.replace(0)
    }

    fn observe(&self, event: Observation<'_>) {
        if let Observation::RecordMode(mode) = event {
            self.set_record_mode(mode);
            return;
        }
        // 越界统计的观察点必须穿透录制包装：划分统计默认不和红石缓存同开，
        // 但转发让两者同开时也不会漏记一类访问。
        if let Observation::ChunkAccess { pos, write } = event {
            self.level.observe(Observation::ChunkAccess { pos, write });
            return;
        }
        // 游戏事件在 `Count` 模式下也要暂停计数，所以在模式判断之前处理。
        match event {
            Observation::GameEvent {
                event,
                source,
                context,
            } => {
                self.begin_game_event(event, source, context);
                return;
            }
            Observation::GameEventDispatched { delivered } => {
                self.end_game_event(delivered);
                return;
            }
            _ => {}
        }
        // `Off` / `Count` 模式下连触发帧都不建：这是不缓存的触发点最贵的一块开销。
        if self.mode.get() != crate::level::RecordMode::Full {
            return;
        }
        match event {
            Observation::TriggerBegin(trigger) => {
                let mut inner = self.inner.borrow_mut();
                if let Some(frame) = inner.current.take() {
                    let (record, runtime) = finish_record(frame);
                    if !self.runtime_only {
                        inner.records.push(record);
                    }
                    inner.runtime.push(runtime);
                }
                let record = Record {
                    tick: inner.tick,
                    trigger,
                    reads: std::mem::take(&mut inner.pending_reads),
                    writes: std::mem::take(&mut inner.pending_writes),
                    uncacheable: std::mem::take(&mut inner.pending_uncacheable),
                    sections: Vec::new(),
                    nanos: 0,
                };
                // 驱动循环在两次边界之间读到的位置可能属于还没扫过的段。
                let sections: Vec<ChunkSection> = record
                    .reads
                    .iter()
                    .filter_map(|read| read.pos)
                    .map(ChunkSection::of)
                    .collect();
                inner.current = Some(Frame {
                    runtime: RuntimeFrame {
                        trigger: Some(trigger),
                        trigger_state: self.level.block_state(trigger_pos(trigger)).0,
                        tick: inner.tick,
                        boundary_writes: inner.boundary_writes,
                        ..RuntimeFrame::default()
                    },
                    record,
                    started: Instant::now(),
                    section_start: SectionMap::default(),
                    last_section: None,
                    compact_block_reads: 0,
                });
                // 驱动循环在边界外读到的守卫项归到这一次触发（和实验的 pending_reads 一样）。
                let pending = std::mem::take(&mut inner.pending_runtime_reads);
                let pending_rejected = std::mem::take(&mut inner.pending_rejected);
                if let Some(frame) = inner.current.as_mut() {
                    frame.runtime.reads.extend(pending);
                    frame.runtime.rejected |= pending_rejected;
                }
                drop(inner);
                for section in sections {
                    self.ensure_section(section);
                }
                // 只读触发开始时的段内容，后面新读到别的段也不改快照。快照只要这次读到的段，
                // 所以按读到的段逐个取，不用先复制整张表再筛（表里是录制以来碰过的所有段）。
                // Snapshot only the sections this trigger read, looked up one by one
                // instead of cloning the whole table (every section touched so far).
                let mut inner = self.inner.borrow_mut();
                let inner = &mut *inner;
                let frame = inner.current.as_mut().expect("刚放进来的触发");
                let mut section_start = SectionMap::default();
                for section in frame
                    .record
                    .reads
                    .iter()
                    .filter_map(|read| read.pos)
                    .map(ChunkSection::of)
                {
                    if let Some(&hash) = inner.section_hashes.get(&section) {
                        section_start.insert(section, hash);
                    }
                }
                frame.section_start = section_start;
            }
            Observation::TriggerEnd => {
                let mut inner = self.inner.borrow_mut();
                if let Some(frame) = inner.current.take() {
                    let (record, runtime) = finish_record(frame);
                    if !self.runtime_only {
                        inner.records.push(record);
                    }
                    inner.runtime.push(runtime);
                }
                inner.boundary_writes = false;
                inner.pending_runtime_reads.clear();
                inner.pending_rejected = false;
            }
            Observation::TimeRead => {
                self.uncacheable(Uncacheable::Time);
                self.read(None, K_TIME, 0_u8);
            }
            Observation::Effect(effect) => {
                // 方块事件成功的包是确定的，记成可重放的效果；其余对外效果
                // 不能重放，见到就把这条运行时记录作废。
                if let Effect::BlockEvent {
                    pos,
                    block,
                    param_a,
                    param_b,
                } = effect
                {
                    self.runtime_effect(ReplayEffect::BlockEventPacket {
                        pos: *pos,
                        block: *block,
                        param_a: *param_a,
                        param_b: *param_b,
                    });
                } else if !matches!(effect, Effect::Sound { seed: None, .. }) {
                    // 其余对外效果一律作废这条记录。
                    self.reject_runtime();
                } else if !self.full_only() {
                    // 守卫/重放阶段不记账，不该走到这里。
                } else {
                    // `seed: None` 的音效只有被 `PistonPitch` 记成可重放动作才安全。
                    let mut inner = self.inner.borrow_mut();
                    if let Some(frame) = inner.current.as_mut()
                        && !frame.runtime.piston_pitch_seen
                    {
                        frame.runtime.rejected = true;
                    }
                }
                // 活塞伸出/收回的音高和音符盒的 seed 由世界随机源决定，
                // 不是「状态」；效果里只留音效的种类和位置，避免同一键因
                // 随机数不同而被算成「效果不同」。触发本身已标为不可缓存。
                let value = match effect {
                    Effect::Sound {
                        sound,
                        source,
                        x,
                        y,
                        z,
                        volume,
                        except_initiator,
                        ..
                    } => stable_hash(&(
                        9_u8,
                        *sound,
                        source.id(),
                        x.to_bits(),
                        y.to_bits(),
                        z.to_bits(),
                        volume.to_bits(),
                        *except_initiator,
                    )),
                    Effect::NoteBlockPlayed { .. } => stable_hash(&11_u8),
                    _ => hash_effect(effect),
                };
                self.write(Write::Effect(value));
            }
            Observation::TickQuery {
                pos,
                kind,
                will_tick_this_tick,
                result,
            } => {
                self.read(Some(pos), K_TICK_QUERY, (kind, will_tick_this_tick, result));
                self.guarded_read(
                    ReadMethod::TickQuery(pos, kind, will_tick_this_tick),
                    Some(pos),
                    (kind, will_tick_this_tick, result),
                );
            }
            Observation::TickScheduled {
                pos,
                kind,
                fluid,
                delay,
                priority,
                existed,
            } => {
                // `existed` 为真的写入在重放时仍走原始入口，去重和内部序号自然发生；
                // 这里只把它记成守卫读项，不因此作废记录。
                self.runtime_read(ReadMethod::Dedup(kind, fluid), Some(pos), existed);
                if fluid {
                    if let Ok(fluid_id) = i32::try_from(kind) {
                        self.runtime_effect(ReplayEffect::ScheduledFluidTick {
                            pos,
                            fluid: fluid_id,
                            delay,
                        });
                    }
                } else if let Ok(block) = usize::try_from(kind) {
                    self.runtime_effect(ReplayEffect::ScheduledTick {
                        pos,
                        block,
                        delay,
                        priority,
                    });
                }
                self.write(Write::TickScheduled {
                    pos,
                    kind,
                    fluid,
                    delay,
                    priority,
                });
            }
            Observation::BlockEventQueued { event, existed } => {
                // 真正的 push 走 `LevelSideState::push_block_event`，这里只记去重存在性。
                self.runtime_read(ReadMethod::BlockEventDedup(event), Some(event.pos), existed);
            }
            Observation::PistonPitch {
                pos,
                sound,
                source,
                volume,
                scale,
                base,
                except_initiator,
            } => {
                // 实验的严格口径仍把「取随机数」标成不可缓存（历史数字不变）；
                // 运行时把这次取数记成可重放的动作，重放时照样从世界随机源取一个。
                let mut inner = self.inner.borrow_mut();
                if let Some(frame) = inner.current.as_mut() {
                    frame.runtime.piston_pitch_seen = true;
                    if !frame.record.uncacheable.contains(&Uncacheable::Random) {
                        frame.record.uncacheable.push(Uncacheable::Random);
                    }
                }
                drop(inner);
                self.runtime_effect(ReplayEffect::PistonSound {
                    pos,
                    sound,
                    source: source.id(),
                    volume: volume.to_bits(),
                    scale: scale.to_bits(),
                    base: base.to_bits(),
                    except_initiator,
                });
                self.write(Write::Effect(stable_hash(&(
                    9_u8,
                    sound,
                    source.id(),
                    volume.to_bits(),
                    scale.to_bits(),
                    base.to_bits(),
                    except_initiator,
                ))));
            }
            Observation::NoteBlockEntityTick { pos } => {
                self.runtime_effect(ReplayEffect::NoteBlockEntityTick { pos });
            }
            Observation::PistonTickState {
                pos,
                moved_state,
                direction,
                extending,
                source,
                progress,
                progress_o,
            } => {
                // 只供缓存重放用：实验的 `Record` 不加读写项，历史数字不变。
                self.runtime_effect(ReplayEffect::RestorePistonMoving {
                    pos,
                    moved_state: BlockState(moved_state),
                    direction,
                    extending,
                    source,
                    progress,
                    progress_o,
                });
            }
            Observation::RecordMode(_)
            | Observation::ChunkAccess { .. }
            | Observation::GameEvent { .. }
            | Observation::GameEventDispatched { .. } => {}
        }
    }

    // 下面这些方法在 `Level` 里有缺省实现，以前录制包装没覆盖，开着红石缓存时就落到
    // 缺省值上（试炼刷怪笼看不到玩家、难度恒为普通……）。现在逐个转发，读写按性质记账：
    // 玩家和实体相关的标「碰了实体」，取随机数的标 `Random`，跟时刻有关的标 `Time`，
    // 其余游戏层的世界事实记成 `K_LEVEL_FACT` 读写（不在缓存白名单里，碰到的触发不进
    // 运行时缓存）。`forwarding_tests` 检查三个 trait 的每个方法都在这里有覆盖。
    //
    // These methods have defaults in `Level` that the wrapper used to miss, so with the
    // redstone cache on they fell back to the defaults (trial spawners saw no players, the
    // difficulty was always normal, ...). Each is now forwarded and accounted by nature:
    // players and entities count as touching entities, random draws as `Random`, clock
    // reads as `Time`, and other game-layer world facts as `K_LEVEL_FACT` reads or writes
    // (not whitelisted, so such triggers stay out of the runtime cache).
    // `forwarding_tests` checks that every method of the three traits is overridden here.

    fn sea_level(&self) -> i32 {
        let value = self.level.sea_level();
        self.fact(None, 0, value);
        value
    }

    fn enchantment_providers(&self) -> Option<&dyn crate::enchantment::EnchantmentProviders> {
        self.level.enchantment_providers()
    }

    fn enchant_mob_spawn_equipment(&self, stack: &mut ItemStack, special: f32) {
        self.uncacheable(Uncacheable::Random);
        self.level.enchant_mob_spawn_equipment(stack, special);
    }

    fn enchant_mob_spawn_equipment_from(
        &self,
        stack: &mut ItemStack,
        special: f32,
        random: &dyn crate::random::RandomSource,
    ) {
        self.uncacheable(Uncacheable::Random);
        self.level
            .enchant_mob_spawn_equipment_from(stack, special, random);
    }

    fn break_tool_has_enchantment_tag(&self, tag: &str) -> bool {
        self.level.break_tool_has_enchantment_tag(tag)
    }

    fn beehives_near(&self, center: BlockPos, radius: i32) -> Vec<BlockPos> {
        let value = self.level.beehives_near(center, radius);
        self.fact(Some(center), 1, (radius, &value));
        value
    }

    fn statue_custom_name(&self, pos: BlockPos) -> Option<mc_bamboo_nbt::Tag> {
        let value = self.level.statue_custom_name(pos);
        self.fact(Some(pos), 2, value.is_some());
        value
    }

    fn set_statue_custom_name(&mut self, pos: BlockPos, name: Option<mc_bamboo_nbt::Tag>) {
        self.fact_write(pos, 2, name.is_some());
        self.level.set_statue_custom_name(pos, name);
    }

    #[cfg(feature = "oracle-samples")]
    fn explosion_break(&self) -> u8 {
        self.level.explosion_break()
    }

    fn spawn_protected(&self, player: EntityUid, pos: BlockPos) -> bool {
        self.note_entities(15);
        let value = self.level.spawn_protected(player, pos);
        self.fact(Some(pos), 3, (player, value));
        value
    }

    fn is_raining_at(&self, pos: BlockPos) -> bool {
        let value = self.level.is_raining_at(pos);
        self.fact(Some(pos), 4, value);
        value
    }

    fn world_surface_y(&self, pos: BlockPos) -> i32 {
        let value = self.level.world_surface_y(pos);
        self.fact(Some(pos), 5, value);
        value
    }

    fn lightning_rod_near(&self, center: BlockPos, radius: i32) -> Option<BlockPos> {
        let value = self.level.lightning_rod_near(center, radius);
        self.fact(Some(center), 6, (radius, value));
        value
    }

    fn chunk_is_loaded(&self, chunk: ChunkPos) -> bool {
        let value = self.level.chunk_is_loaded(chunk);
        self.fact(None, 7, (chunk, value));
        value
    }

    fn natural_spawn_table(
        &self,
        pos: BlockPos,
        category: mc_bamboo_data::spawning::MobCategory,
    ) -> &[mc_bamboo_data::spawning::MobSpawnerDef] {
        let value = self.level.natural_spawn_table(pos, category);
        self.fact(Some(pos), 8, (value.as_ptr() as usize, value.len()));
        value
    }

    fn natural_spawn_cost(
        &self,
        pos: BlockPos,
        entity_type: i32,
    ) -> Option<mc_bamboo_data::spawning::MobSpawnCostDef> {
        let cost = self.level.natural_spawn_cost(pos, entity_type);
        self.fact(
            Some(pos),
            48,
            (
                entity_type,
                cost.map(|entry| (entry.charge.to_bits(), entry.energy_budget.to_bits())),
            ),
        );
        cost
    }

    // 只取决于世界的配置，一刻之内不变，不记事实。
    // Depends only on the world's configuration, fixed within a tick, so no fact is kept.
    fn charges_natural_spawn_cost(&self, entity_type: i32) -> bool {
        self.level.charges_natural_spawn_cost(entity_type)
    }

    fn structure_spawn_override(
        &self,
        pos: BlockPos,
        category: mc_bamboo_data::spawning::MobCategory,
    ) -> Option<&[mc_bamboo_data::spawning::MobSpawnerDef]> {
        let value = self.level.structure_spawn_override(pos, category);
        self.fact(
            Some(pos),
            9,
            value.map(|table| (table.as_ptr() as usize, table.len())),
        );
        value
    }

    fn cats_spawn_as_black(&self, pos: BlockPos) -> bool {
        let value = self.level.cats_spawn_as_black(pos);
        self.fact(Some(pos), 46, value);
        value
    }

    fn structure_piece_at(&self, pos: BlockPos, structure: &str) -> bool {
        let value = self.level.structure_piece_at(pos, structure);
        self.fact(Some(pos), 47, (structure, value));
        value
    }

    fn can_pillager_patrol_spawn(&self, pos: BlockPos) -> bool {
        let value = self.level.can_pillager_patrol_spawn(pos);
        self.fact(Some(pos), 10, value);
        value
    }

    fn patrol_chunks_loaded(&self, center: BlockPos, margin: i32) -> bool {
        let value = self.level.patrol_chunks_loaded(center, margin);
        self.fact(Some(center), 11, (margin, value));
        value
    }

    fn container_open_count(&self, pos: BlockPos) -> i32 {
        let value = self.level.container_open_count(pos);
        self.fact(Some(pos), 12, value);
        value
    }

    fn container_locked(&self, pos: BlockPos) -> bool {
        let value = self.level.container_locked(pos);
        self.fact(Some(pos), 50, value);
        value
    }

    fn change_container_open_count(&mut self, pos: BlockPos, delta: i32) {
        self.fact_write(pos, 12, delta);
        self.level.change_container_open_count(pos, delta);
    }

    fn chest_positions_in(
        &self,
        center: BlockPos,
        horizontal: i32,
        vertical: i32,
    ) -> Vec<BlockPos> {
        let value = self.level.chest_positions_in(center, horizontal, vertical);
        self.fact(Some(center), 13, (horizontal, vertical, &value));
        value
    }

    fn mob_loot_drops(
        &mut self,
        loot: crate::entity::mob::MobDeathLoot,
        victim_entity: &crate::entity::Entity,
    ) -> Vec<ItemStack> {
        self.note_entities(16);
        self.uncacheable(Uncacheable::Random);
        self.level.mob_loot_drops(loot, victim_entity)
    }

    fn entity_loot_drops(
        &mut self,
        request: crate::entity::mob::EntityLootRequest,
    ) -> Vec<ItemStack> {
        self.note_entities(17);
        self.uncacheable(Uncacheable::Random);
        self.level.entity_loot_drops(request)
    }

    fn merchant_offers(
        &mut self,
        request: &crate::entity::mob::villager::MerchantOffersRequest,
    ) -> Option<Vec<mc_bamboo_protocol::merchant::MerchantOffer>> {
        self.note_entities(45);
        self.uncacheable(Uncacheable::Random);
        self.level.merchant_offers(request)
    }

    fn player_views(&self) -> Vec<crate::entity::ctx::PlayerView> {
        self.note_entities(18);
        self.level.player_views()
    }

    fn player_on_climbable(&self, player: &crate::entity::ctx::PlayerView) -> bool {
        let value = self.level.player_on_climbable(player);
        self.read(Some(BlockPos::containing(player.position)), K_BLOCK, value);
        value
    }

    fn player_in_water_or_rain(&self, player: &crate::entity::ctx::PlayerView) -> bool {
        self.note_entities(19);
        self.level.player_in_water_or_rain(player)
    }

    fn player_section_order(&self, uid: EntityUid) -> u64 {
        self.note_entities(20);
        self.level.player_section_order(uid)
    }

    fn player_is_op(&self, uid: EntityUid) -> bool {
        self.note_entities(20);
        self.level.player_is_op(uid)
    }

    fn player_sleeping(&self, uid: EntityUid) -> bool {
        self.note_entities(20);
        self.level.player_sleeping(uid)
    }

    fn player_sleep_timer(&self, uid: EntityUid) -> i32 {
        self.note_entities(20);
        self.level.player_sleep_timer(uid)
    }

    fn player_catalyst_experience(&self, uid: EntityUid) -> Option<i32> {
        self.note_entities(20);
        self.level.player_catalyst_experience(uid)
    }

    fn mark_player_experience_consumed(&mut self, uid: EntityUid) {
        self.note_entities(20);
        self.level.mark_player_experience_consumed(uid);
    }

    fn player_can_eat(&self, uid: EntityUid) -> bool {
        self.note_entities(20);
        self.level.player_can_eat(uid)
    }

    fn feed_player(&mut self, uid: EntityUid, nutrition: i32, saturation_modifier: f32) {
        self.note_entities(20);
        self.level.feed_player(uid, nutrition, saturation_modifier);
    }

    fn trial_spawner_players(
        &self,
        pos: BlockPos,
        range: f64,
    ) -> Vec<crate::level::TrialSpawnerPlayer> {
        self.note_entities(21);
        self.level.trial_spawner_players(pos, range)
    }

    fn equip_mob(
        &mut self,
        entity: &mut crate::entity::Entity,
        equipment: &mc_bamboo_nbt::Tag,
    ) -> Vec<ItemStack> {
        self.note_entities(22);
        self.uncacheable(Uncacheable::Random);
        self.level.equip_mob(entity, equipment)
    }

    fn trial_spawner_eject_reward(&mut self, pos: BlockPos, loot_table: &str) -> bool {
        self.uncacheable(Uncacheable::Random);
        let value = self.level.trial_spawner_eject_reward(pos, loot_table);
        self.fact_write(pos, 14, (loot_table, value));
        value
    }

    fn trial_spawner_reward_items(
        &mut self,
        pos: BlockPos,
        loot_table: &str,
    ) -> Option<Vec<ItemStack>> {
        self.uncacheable(Uncacheable::Random);
        self.level.trial_spawner_reward_items(pos, loot_table)
    }

    fn trial_spawner_dispensing(
        &mut self,
        pos: BlockPos,
        loot_table: &str,
    ) -> Vec<(ItemStack, i32)> {
        self.uncacheable(Uncacheable::Random);
        let value = self.level.trial_spawner_dispensing(pos, loot_table);
        self.fact_write(pos, 15, (loot_table, value.len()));
        value
    }

    fn trial_spawner_discard_mobs(&mut self, mobs: &[[u8; 16]]) {
        self.note_entities(23);
        self.level.trial_spawner_discard_mobs(mobs);
    }

    fn trial_spawner_mob_untracked(&self, uuid: [u8; 16], pos: BlockPos) -> bool {
        self.note_entities(24);
        self.level.trial_spawner_mob_untracked(uuid, pos)
    }

    fn trial_spawner_has_display_entity(&self) -> bool {
        let value = self.level.trial_spawner_has_display_entity();
        self.fact(None, 16, value);
        value
    }

    fn vault_players(&self, pos: BlockPos, range: f64) -> Vec<[u8; 16]> {
        self.note_entities(25);
        self.level.vault_players(pos, range)
    }

    fn vault_resolve_reward(
        &mut self,
        pos: BlockPos,
        player: [u8; 16],
        key: &ItemStack,
        loot_table: &str,
    ) -> Vec<ItemStack> {
        self.note_entities(26);
        self.uncacheable(Uncacheable::Random);
        self.level
            .vault_resolve_reward(pos, player, key, loot_table)
    }

    fn vault_random_display_item(&mut self, loot_table: &str, pos: BlockPos) -> ItemStack {
        self.uncacheable(Uncacheable::Random);
        let value = self.level.vault_random_display_item(loot_table, pos);
        self.fact_write(
            pos,
            17,
            (loot_table, hash_slots(std::slice::from_ref(&value))),
        );
        value
    }

    fn vault_consume_key(&mut self, player: [u8; 16], count: i32) {
        self.note_entities(27);
        self.level.vault_consume_key(player, count);
    }

    fn is_halloween(&self) -> bool {
        let value = self.level.is_halloween();
        self.time(18, value);
        value
    }

    fn set_player_last_hurt_mob(&mut self, uid: EntityUid, target: Option<EntityUid>) {
        self.note_entities(46);
        self.level.set_player_last_hurt_mob(uid, target);
    }

    fn player_mob_attack(
        &self,
        uid: EntityUid,
        source: &crate::entity::mob::DamageSource,
        victim: Option<&crate::enchantment::attack::Struck>,
    ) -> Option<crate::entity::mob::PlayerMobAttack> {
        self.note_entities(28);
        self.level.player_mob_attack(uid, source, victim)
    }

    fn player_weapon(&self, uid: EntityUid) -> Option<ItemStack> {
        self.note_entities(55);
        self.level.player_weapon(uid)
    }

    fn entity_team(&self, uuid: &[u8; 16]) -> Option<u32> {
        self.note_entities(29);
        self.level.entity_team(uuid)
    }

    fn team_collision_rule(&self, index: u32) -> i32 {
        let value = self.level.team_collision_rule(index);
        self.fact(None, 19, (index, value));
        value
    }

    fn team_collisions_restricted(&self) -> bool {
        let value = self.level.team_collisions_restricted();
        self.fact(None, 20, value);
        value
    }

    fn players_can_harm(&self, attacker: Option<u32>, target: Option<u32>) -> bool {
        let value = self.level.players_can_harm(attacker, target);
        self.fact(None, 21, (attacker, target, value));
        value
    }

    fn teams_allow_damage(&self, attacker: Option<u32>, target: Option<u32>) -> bool {
        let value = self.level.teams_allow_damage(attacker, target);
        self.fact(None, 22, (attacker, target, value));
        value
    }

    fn sky_darken(&self) -> i32 {
        let value = self.level.sky_darken();
        self.time(23, value);
        value
    }

    fn block_change_stamp(&self) -> u64 {
        // 只有实体的视线复用读它。
        // Only entity line-of-sight reuse reads it.
        self.note_entities(30);
        self.level.block_change_stamp()
    }

    fn is_bright_outside(&self) -> bool {
        let value = self.level.is_bright_outside();
        self.time(24, value);
        value
    }

    fn dimension_has_fixed_time(&self) -> bool {
        let value = self.level.dimension_has_fixed_time();
        self.fact(None, 25, value);
        value
    }

    fn bees_stay_in_hive(&self) -> bool {
        let value = self.level.bees_stay_in_hive();
        self.time(26, value);
        value
    }

    fn creaking_active(&self) -> bool {
        let value = self.level.creaking_active();
        self.time(27, value);
        value
    }

    fn eyeblossom_open(&self) -> Option<bool> {
        let value = self.level.eyeblossom_open();
        self.time(47, value);
        value
    }

    fn monsters_burn(&self) -> bool {
        let value = self.level.monsters_burn();
        self.time(28, value);
        value
    }

    fn villager_activity(&self) -> crate::entity::mob::brain::Activity {
        let value = self.level.villager_activity();
        self.time(29, value);
        value
    }

    fn baby_villager_activity(&self) -> crate::entity::mob::brain::Activity {
        let value = self.level.baby_villager_activity();
        self.time(30, value);
        value
    }

    fn snow_golem_melts(&self, pos: BlockPos) -> bool {
        let value = self.level.snow_golem_melts(pos);
        self.fact(Some(pos), 31, value);
        value
    }

    fn timelines(&self) -> crate::sky::Timelines {
        let value = self.level.timelines();
        self.time(50, value);
        value
    }

    fn fire_burnout_base(&self, pos: BlockPos) -> bool {
        let value = self.level.fire_burnout_base(pos);
        self.fact(Some(pos), 49, value);
        value
    }

    fn clock_ticks(&self) -> i64 {
        let value = self.level.clock_ticks();
        self.time(32, value);
        value
    }

    fn live_features(&self) -> Option<std::sync::Arc<dyn crate::features::FeaturePlacer>> {
        self.level.live_features()
    }

    fn world_seed(&self) -> i64 {
        let value = self.level.world_seed();
        self.fact(None, 33, value);
        value
    }

    fn inhabited_time(&self, chunk: ChunkPos) -> i64 {
        let value = self.level.inhabited_time(chunk);
        self.time(34, (chunk, value));
        value
    }

    fn poi_type_at(&self, pos: BlockPos) -> Option<u8> {
        let value = self.level.poi_type_at(pos);
        self.fact(Some(pos), 35, value);
        value
    }

    fn poi_count_in_range(&self, center: BlockPos, radius: i32, kind: u8, occupancy: u8) -> usize {
        let value = self
            .level
            .poi_count_in_range(center, radius, kind, occupancy);
        self.fact(Some(center), 36, (radius, kind, occupancy, value));
        value
    }

    fn poi_find_closest(
        &self,
        center: BlockPos,
        radius: i32,
        kind: u8,
        occupancy: u8,
        position_filter: &dyn Fn(BlockPos) -> bool,
    ) -> Option<BlockPos> {
        let value = self
            .level
            .poi_find_closest(center, radius, kind, occupancy, position_filter);
        self.fact(Some(center), 37, (radius, kind, occupancy, value));
        value
    }

    fn poi_in_range(
        &self,
        center: BlockPos,
        radius: i32,
        type_mask: u32,
        occupancy: u8,
    ) -> Vec<(u8, BlockPos)> {
        let value = self
            .level
            .poi_in_range(center, radius, type_mask, occupancy);
        self.fact(Some(center), 38, (radius, type_mask, occupancy, &value));
        value
    }

    fn poi_take(&mut self, pos: BlockPos, type_mask: u32) -> bool {
        let value = self.level.poi_take(pos, type_mask);
        self.fact_write(pos, 39, (type_mask, value));
        value
    }

    fn release_remembered_poi(&mut self, poi: crate::entity::mob::villager::RememberedPoi) {
        self.fact_write(poi.pos, 40, (poi.dimension, poi.mask));
        self.level.release_remembered_poi(poi);
    }

    fn poi_release(&mut self, pos: BlockPos) -> bool {
        let value = self.level.poi_release(pos);
        self.fact_write(pos, 40, value);
        value
    }

    fn poi_sections_to_village(&self, pos: BlockPos) -> i32 {
        let value = self.level.poi_sections_to_village(pos);
        self.fact(Some(pos), 41, value);
        value
    }

    fn poi_is_close_to_village(&self, pos: BlockPos, sections: i32) -> bool {
        let value = self.level.poi_is_close_to_village(pos, sections);
        self.fact(Some(pos), 42, (sections, value));
        value
    }

    fn raid_at(&self, pos: BlockPos) -> Option<crate::entity::raid::RaidView> {
        // 袭击状态跟着袭击者和村民走，按碰了实体算。
        // Raid state follows raiders and villagers, so it counts as touching entities.
        self.note_entities(31);
        self.level.raid_at(pos)
    }

    fn dragon_fight_view(&self) -> Option<crate::entity::mob::ender_dragon::FightView> {
        // 龙战的计数跟着水晶走，按碰了实体算。
        // The fight's counts follow the crystals, so they count as touching entities.
        self.note_entities(31);
        self.level.dragon_fight_view()
    }

    fn heightmap_no_leaves_y(&self, pos: BlockPos) -> i32 {
        self.level.heightmap_no_leaves_y(pos)
    }

    fn is_dark_outside(&self) -> bool {
        let value = self.level.is_dark_outside();
        self.time(43, value);
        value
    }

    fn hurt_player_now(
        &mut self,
        target: EntityUid,
        source: crate::entity::mob::DamageSource,
        amount: f32,
        attacker: Option<&EntityPublic>,
    ) -> Option<crate::level::PlayerHit> {
        self.note_entities(32);
        self.level.hurt_player_now(target, source, amount, attacker)
    }

    fn finish_waking_hit(
        &mut self,
        target: EntityUid,
        source: crate::entity::mob::DamageSource,
        amount: f32,
        attacker: Option<&EntityPublic>,
        accepted: crate::level::AcceptedHit,
        spot: Option<crate::respawn::RespawnSpot>,
    ) -> crate::level::PlayerHurtNow {
        self.level
            .finish_waking_hit(target, source, amount, attacker, accepted, spot)
    }

    fn apply_item_blocking_now(
        &mut self,
        target: EntityUid,
        source: crate::entity::mob::DamageSource,
        amount: f32,
    ) -> Option<(f32, Vec<crate::level::PendingGameEvent>)> {
        self.note_entities(33);
        self.level.apply_item_blocking_now(target, source, amount)
    }

    fn player_victim_effects_now(
        &self,
        target: EntityUid,
    ) -> Option<Vec<crate::entity::post_attack::VictimEffect>> {
        self.note_entities(47);
        self.level.player_victim_effects_now(target)
    }

    fn damage_player_item_now(
        &mut self,
        target: EntityUid,
        slot: mc_bamboo_protocol::packet::play::EquipmentSlot,
        amount: i32,
    ) -> bool {
        self.note_entities(48);
        self.level.damage_player_item_now(target, slot, amount)
    }

    fn player_random_float_now(&mut self, target: EntityUid) -> Option<f32> {
        self.note_entities(49);
        self.level.player_random_float_now(target)
    }

    fn teleport_player_now(
        &mut self,
        target: EntityUid,
        position: mc_bamboo_core::Vec3,
        portal_cooldown: bool,
    ) -> Option<crate::entity::thrown_egg::PearlTeleport> {
        self.note_entities(34);
        self.level
            .teleport_player_now(target, position, portal_cooldown)
    }

    fn knock_back_player_now(
        &mut self,
        target: EntityUid,
        strength: f64,
        direction: (f64, f64),
    ) -> bool {
        self.note_entities(35);
        self.level
            .knock_back_player_now(target, strength, direction)
    }

    fn player_knockback_resistance_now(&self, target: EntityUid) -> Option<f64> {
        self.note_entities(44);
        self.level.player_knockback_resistance_now(target)
    }

    fn push_player_now(&mut self, target: EntityUid, push: mc_bamboo_core::Vec3) -> bool {
        self.note_entities(36);
        self.level.push_player_now(target, push)
    }

    fn set_player_delta_now(&mut self, target: EntityUid, delta: mc_bamboo_core::Vec3) -> bool {
        self.note_entities(37);
        self.level.set_player_delta_now(target, delta)
    }

    fn ignite_player_now(&mut self, target: EntityUid, ticks: i32) -> bool {
        self.note_entities(38);
        self.level.ignite_player_now(target, ticks)
    }

    fn lightning_fire_player_now(&mut self, target: EntityUid, bolt: EntityUid) -> bool {
        self.note_entities(45);
        self.level.lightning_fire_player_now(target, bolt)
    }

    fn give_player_effect_now(
        &mut self,
        target: EntityUid,
        instance: &crate::entity::mob::effects::EffectInstance,
        source: Option<crate::entity::mob::effects::EffectSource>,
    ) -> bool {
        self.note_entities(39);
        self.level.give_player_effect_now(target, instance, source)
    }

    fn heal_player_now(&mut self, target: EntityUid, amount: f32) -> bool {
        self.note_entities(40);
        self.level.heal_player_now(target, amount)
    }

    fn warn_warden(&mut self, pos: BlockPos, target: EntityUid) -> Option<i32> {
        self.note_entities(41);
        self.level.warn_warden(pos, target)
    }

    fn monster_prevents_rest(&self, pos: BlockPos, player: [u8; 16]) -> bool {
        self.note_entities(42);
        self.level.monster_prevents_rest(pos, player)
    }

    fn difficulty_id(&self) -> i32 {
        let value = self.level.difficulty_id();
        self.fact(None, 44, value);
        value
    }

    fn unpack_entity_container_loot_table(&mut self, entity: i32) {
        self.note_entities(43);
        self.uncacheable(Uncacheable::Random);
        self.level.unpack_entity_container_loot_table(entity);
    }

    fn replace_block_entity_for_cache(&mut self, entity: Box<dyn BlockEntity>) {
        // 缓存重放自己的入口：照原样交给里面的世界，保留 ticker 编号和顺序。
        // The cache replay's own entry: hand it to the inner world as is, keeping the
        // ticker number and order.
        self.level.replace_block_entity_for_cache(entity);
    }
}

fn finish_record(mut frame: Frame) -> (Record, RuntimeRecord) {
    let nanos = u64::try_from(frame.started.elapsed().as_nanos()).unwrap_or(u64::MAX);
    frame.record.nanos = nanos;
    // section_start contains only sections that were read, including
    // reads carried across the boundary. No second scan of the trace.
    frame.record.sections = frame.section_start.into_iter().collect();
    frame.record.sections.sort_by_key(|(section, _)| *section);
    let sections = frame
        .record
        .sections
        .iter()
        .map(|&(section, hash)| SectionKey { section, hash })
        .collect();
    let trigger = frame.runtime.trigger.unwrap_or(frame.record.trigger);
    // 触发本身这一格的方块状态进守卫，确认它还是记录里那个方块。
    let mut reads = frame.runtime.reads;
    // 触发点的方块状态：录制时记下原始状态 ID，守卫在 World 层重查。
    reads.insert(
        0,
        GuardRead::trigger(trigger_pos(trigger), frame.runtime.trigger_state),
    );
    // 守卫读项必须覆盖每一个白名单里的实验读项：漏一个读就可能误命中。
    // `guarded_reads` 是录制时逐项记下的「这条实验读项有守卫」计数；
    // ticker 驱动的临时拿放实体（设计稿 §3.1）和 K_BLOCK / K_BLOCK_EVENT
    // 由段哈希、Trigger 覆盖，不产生守卫项，也不计入这里。
    // 另有触发本身，以及每次排刻/排事件的去重存在性。
    let expected_guards = frame.runtime.guarded_reads
        + reads
            .iter()
            .filter(|read| {
                matches!(
                    read.method,
                    ReadMethod::Dedup(_, _) | ReadMethod::BlockEventDedup(_)
                )
            })
            .count();
    // 方块实体 tick 的重放必须按 `RestorePistonMoving` 还原 tick 后的实体状态；
    // 没有这条效果（非移动活塞、或者实体被删了）就退回解释，别放它进缓存。
    let piston_tick_replayable = !matches!(trigger, Trigger::BlockEntityTick { .. })
        || frame
            .runtime
            .effects
            .iter()
            .any(|effect| matches!(effect, ReplayEffect::RestorePistonMoving { .. }));
    let rejected = frame.runtime.rejected
        || !piston_tick_replayable
        || reads.len().saturating_sub(1) != expected_guards
        || frame
            .record
            .reads
            .iter()
            .any(|read| !crate::cache::supported_kind(read.kind))
        || frame
            .record
            .writes
            .iter()
            .any(|write| !crate::cache::supported_write(*write));
    let runtime = RuntimeRecord {
        trigger,
        tick: frame.runtime.tick,
        nanos,
        interpreted_items: frame.record.reads.len() as u64 + frame.compact_block_reads,
        written_items: frame.record.writes.len() as u64,
        reads,
        effects: frame.runtime.effects,
        sections,
        uncacheable: frame.runtime.uncacheable.clone(),
        boundary_writes: frame.runtime.boundary_writes,
        rejected,
    };
    (frame.record, runtime)
}

const _: fn() = || {
    fn assert_level<T: Level + LevelSideState + LevelEntities>() {}
    assert_level::<Recording<'static>>();
};

/// 一组记录的命中统计，精确键和段哈希键各一份，严格口径和乐观口径各一份。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Hits {
    pub hits: usize,
    pub first_seen: usize,
    /// 键相同但效果不同的次数。非零说明录制漏了读。
    pub mismatched_effects: usize,
    /// 命中那些触发的耗时之和，单位纳秒。
    pub saved_nanos: u128,
    /// 不同键的数量，也就是要存多少条记录。
    pub records: usize,
    /// 触发数检查点上的不同键数（触发数, 精确, 段哈希）。
    pub growth: Vec<(usize, usize, usize)>,
}

/// 一次离线分析的结果。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HitRates {
    pub total_nanos: u128,
    pub exact_strict: Hits,
    pub exact_optimistic: Hits,
    /// 混合段哈希键（精确读集合 + 段哈希），严格 / 乐观。
    pub section_strict: Hits,
    pub section_optimistic: Hits,
    /// 纯段哈希键（9.3 第一版口径），严格 / 乐观。
    pub pure_strict: Hits,
    pub pure_optimistic: Hits,
}

impl HitRates {}

/// 离线算命中率。`growth_step` 是记录数曲线的采样间隔。
///
/// 命中 = 这个键在这次运行里之前出现过，而且那次的效果和这次相同。
pub fn hit_rates(records: &[Record], growth_step: usize) -> HitRates {
    let mut out = HitRates::default();
    let mut exact_strict: HashMap<u128, u128> = HashMap::new();
    let mut exact_optimistic: HashMap<u128, u128> = HashMap::new();
    let mut section_strict: HashMap<u128, u128> = HashMap::new();
    let mut section_optimistic: HashMap<u128, u128> = HashMap::new();
    let mut pure_strict: HashMap<u128, u128> = HashMap::new();
    let mut pure_optimistic: HashMap<u128, u128> = HashMap::new();
    for (index, record) in records.iter().enumerate() {
        let effect = record.effect_key();
        let nanos = u128::from(record.nanos);
        out.total_nanos += nanos;
        let strict = record.cacheable(true);
        let optimistic = record.cacheable(false);
        let count_hit =
            |map: &mut HashMap<u128, u128>, key: u128, hits: &mut Hits, nanos: u128| match map
                .get(&key)
            {
                Some(&previous) => {
                    if previous != effect {
                        hits.mismatched_effects += 1;
                    } else {
                        hits.hits += 1;
                        hits.saved_nanos += nanos;
                    }
                }
                None => {
                    map.insert(key, effect);
                    hits.first_seen += 1;
                }
            };
        if strict {
            count_hit(
                &mut exact_strict,
                record.exact_key(true),
                &mut out.exact_strict,
                nanos,
            );
            count_hit(
                &mut section_strict,
                record.section_key(true),
                &mut out.section_strict,
                nanos,
            );
            count_hit(
                &mut pure_strict,
                record.pure_section_key(true),
                &mut out.pure_strict,
                nanos,
            );
        }
        if optimistic {
            count_hit(
                &mut exact_optimistic,
                record.exact_key(false),
                &mut out.exact_optimistic,
                nanos,
            );
            count_hit(
                &mut section_optimistic,
                record.section_key(false),
                &mut out.section_optimistic,
                nanos,
            );
            count_hit(
                &mut pure_optimistic,
                record.pure_section_key(false),
                &mut out.pure_optimistic,
                nanos,
            );
        }
        out.exact_strict.records = exact_strict.len();
        out.exact_optimistic.records = exact_optimistic.len();
        out.section_strict.records = section_strict.len();
        out.section_optimistic.records = section_optimistic.len();
        out.pure_strict.records = pure_strict.len();
        out.pure_optimistic.records = pure_optimistic.len();
        if (index + 1) % growth_step == 0 || index + 1 == records.len() {
            let count = index + 1;
            out.exact_strict
                .growth
                .push((count, exact_strict.len(), section_strict.len()));
            out.exact_optimistic.growth.push((
                count,
                exact_optimistic.len(),
                section_optimistic.len(),
            ));
            out.section_strict
                .growth
                .push((count, exact_strict.len(), section_strict.len()));
            out.section_optimistic.growth.push((
                count,
                exact_optimistic.len(),
                section_optimistic.len(),
            ));
            out.pure_strict
                .growth
                .push((count, exact_strict.len(), pure_strict.len()));
            out.pure_optimistic
                .growth
                .push((count, exact_optimistic.len(), pure_optimistic.len()));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        level::{LevelTables, Trigger},
        testing::TestLevel,
    };

    #[test]
    fn first_write_and_replay_keep_the_current_section_hash() {
        use crate::level::RecordMode;
        for mode in [RecordMode::Off, RecordMode::Count, RecordMode::Full] {
            let mut level = TestLevel::new();
            let mut recorder = Recording::for_cache(&mut level);
            let pos = BlockPos::new(-1, 64, 3);
            let section = ChunkSection::of(pos);
            for (x, mode) in [mode, RecordMode::Off, RecordMode::Full]
                .into_iter()
                .enumerate()
            {
                recorder.set_record_mode(mode);
                let target = BlockPos::new(pos.x - x as i32, pos.y, pos.z);
                assert!(recorder.write_block(target, BlockState(mc_bamboo_data::blocks::STONE), 0));
                let actual = recorder
                    .level()
                    .section_hash(section.chunk, section.section_y);
                assert_eq!(
                    recorder.section_hash(section.chunk, section.section_y),
                    actual
                );
                recorder.ensure_section(section);
                assert_eq!(
                    recorder.section_hash(section.chunk, section.section_y),
                    actual
                );
            }
        }
    }

    #[test]
    fn runtime_only_keeps_the_same_guards_effects_and_work() {
        fn capture(compact: bool) -> Vec<RuntimeRecord> {
            let mut level = TestLevel::new();
            let first = BlockPos::new(-1, 64, 0);
            let other = BlockPos::new(0, 64, 0);
            let stone = BlockState(mc_bamboo_data::blocks::STONE);
            level.set(first, stone);
            let mut recorder = if compact {
                Recording::for_cache(&mut level)
            } else {
                Recording::new(&mut level)
            };
            let mut ticks = crate::BlockTicks::new();
            let mut world = crate::World::new(&mut recorder, &mut ticks);
            world.block_state(other);
            for state in [BlockState(mc_bamboo_data::blocks::DIRT), stone] {
                world.begin_trigger(Trigger::ScheduledTick {
                    pos: first,
                    kind: 0,
                });
                for _ in 0..200 {
                    world.block_state(first);
                    world.block_state(other);
                    world.block_state(first.above());
                }
                world.set_block(first, state, crate::world::UPDATE_ALL);
                world.block_state(first);
                world.set_comparator_output(other, 7);
                world.end_trigger();
            }
            let records = recorder.take_records();
            assert_eq!(records.len(), if compact { 0 } else { 2 });
            let mut runtime = recorder.take_runtime_records();
            assert_eq!(runtime.len(), 2);
            for item in &mut runtime {
                item.nanos = 0;
                assert!(item.interpreted_items >= 600);
                assert!(item.sections.len() >= 2);
            }
            runtime
        }
        assert_eq!(capture(true), capture(false));
    }

    /// 录制包装转发全部读写：同一个场景开/关录制，方块和红石记忆的最终状态相同。
    #[test]
    fn recording_does_not_change_the_world() {
        let mut plain = TestLevel::new();
        let mut recorded = TestLevel::new();
        let pos = BlockPos::new(1, 64, 1);
        for level in [&mut plain, &mut recorded] {
            level.set(pos, BlockState(mc_bamboo_data::blocks::REPEATER));
            level.set(pos.below(), BlockState(mc_bamboo_data::blocks::STONE));
        }
        let mut plain_ticks = crate::BlockTicks::new();
        let mut recorded_ticks = crate::BlockTicks::new();
        let mut recorder = Recording::new(&mut recorded);
        let mut world = crate::World::new(&mut recorder, &mut recorded_ticks);
        world.block_state(pos);
        world.set_comparator_output(pos, 7);
        world.push_effect(Effect::TorchBurnout { pos });
        world.begin_trigger(Trigger::ScheduledTick { pos, kind: 0 });
        world.block_state(pos);
        world.end_trigger();
        let records = recorder.take_records();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].reads.len(), 2);
        let mut world = crate::World::new(&mut plain, &mut plain_ticks);
        world.block_state(pos);
        world.set_comparator_output(pos, 7);
        world.push_effect(Effect::TorchBurnout { pos });
        assert_eq!(plain.get(pos), recorded.get(pos));
        assert_eq!(plain.redstone_table().comparator_output(pos), 7);
        assert_eq!(recorded.redstone_table().comparator_output(pos), 7);
    }

    #[test]
    fn collision_reader_records_the_same_cells_in_order() {
        let mut level = TestLevel::new();
        let pos = BlockPos::new(-1, 64, 0);
        level.set(pos, BlockState(mc_bamboo_data::blocks::STONE));
        let mut recorder = Recording::new(&mut level);
        let mut ticks = crate::BlockTicks::new();
        let world = crate::World::new(&mut recorder, &mut ticks);
        for batch in [false, true] {
            world.begin_trigger(Trigger::ScheduledTick { pos, kind: 0 });
            let mut scan = |read: &dyn Fn(BlockPos) -> BlockState| {
                for at in [pos, pos.east(), pos.above(), pos] {
                    read(at);
                }
            };
            if batch {
                world.with_block_reader(&mut scan);
            } else {
                scan(&|at| world.block_state(at));
            }
            world.end_trigger();
        }
        let records = recorder.take_records();
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].reads, records[1].reads);
    }

    /// 录制层把维度事实表转发给里面的世界。
    #[test]
    fn recording_forwards_the_dimension() {
        let mut level = TestLevel::new();
        level.dimension = &mc_bamboo_data::dimension::NETHER;
        let recorder = Recording::new(&mut level);
        assert_eq!(
            recorder.dimension().dim,
            mc_bamboo_core::DimId::Nether,
            "录制层要转发维度"
        );
    }

    /// 段哈希键包含精确读集合，所以它撞上的键不会比精确键多。
    #[test]
    fn section_key_is_no_coarser_than_exact_key() {
        let mut level = TestLevel::new();
        let mut recorder = Recording::new(&mut level);
        let mut ticks = crate::BlockTicks::new();
        let pos = BlockPos::new(0, 64, 0);
        let world = crate::World::new(&mut recorder, &mut ticks);
        world.begin_trigger(Trigger::ScheduledTick { pos, kind: 0 });
        world.block_state(pos);
        world.block_state(pos);
        world.end_trigger();
        let records = recorder.take_records();
        let rates = hit_rates(&records, 1);
        assert_eq!(rates.exact_strict.mismatched_effects, 0);
        assert_eq!(rates.section_strict.mismatched_effects, 0);
        assert_eq!(records[0].sections.len(), 1);
    }
}

#[cfg(test)]
pub(crate) mod forwarding_tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::testing::TestLevel;

    /// 去掉 `//` 注释、字符串和字符字面量，只留代码，括号计数才不会被文字里的括号带偏。
    ///
    /// Strip `//` comments, string and char literals so brace counting only sees code.
    pub(crate) fn code_only(src: &str) -> String {
        let bytes = src.as_bytes();
        let mut out = String::with_capacity(src.len());
        let mut i = 0;
        while i < bytes.len() {
            match bytes[i] {
                b'/' if bytes.get(i + 1) == Some(&b'/') => {
                    while i < bytes.len() && bytes[i] != b'\n' {
                        i += 1;
                    }
                }
                b'"' => {
                    i += 1;
                    while i < bytes.len() && bytes[i] != b'"' {
                        i += if bytes[i] == b'\\' { 2 } else { 1 };
                    }
                    i += 1;
                    out.push_str("\"\"");
                }
                b'\'' if bytes.get(i + 1) == Some(&b'\\') => {
                    i += 2;
                    while i < bytes.len() && bytes[i] != b'\'' {
                        i += 1;
                    }
                    i += 1;
                }
                b'\'' if bytes.get(i + 2) == Some(&b'\'') => i += 3,
                byte => {
                    out.push(char::from(byte));
                    i += 1;
                }
            }
        }
        out
    }

    /// `header` 后面第一对花括号里的内容。
    ///
    /// The contents of the first brace pair after `header`.
    pub(crate) fn block_after<'s>(src: &'s str, header: &str) -> &'s str {
        let start = src
            .find(header)
            .unwrap_or_else(|| panic!("{header} not found"));
        let open = start + src[start..].find('{').expect("an opening brace");
        let mut depth = 0_usize;
        for (offset, ch) in src[open..].char_indices() {
            match ch {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        return &src[open + 1..open + offset];
                    }
                }
                _ => {}
            }
        }
        panic!("{header} is not closed");
    }

    /// 块里最外层的 `fn` 名字（trait 的方法或 impl 的方法）。
    ///
    /// The names of the outermost `fn` items of a block (trait or impl methods).
    pub(crate) fn top_level_fns(block: &str) -> BTreeSet<String> {
        let mut names = BTreeSet::new();
        let mut depth = 0_usize;
        let bytes = block.as_bytes();
        for (i, &byte) in bytes.iter().enumerate() {
            match byte {
                b'{' => depth += 1,
                b'}' => depth -= 1,
                b'f' if depth == 0
                    && block[i..].starts_with("fn ")
                    && (i == 0 || !bytes[i - 1].is_ascii_alphanumeric()) =>
                {
                    let name: String = block[i + 3..]
                        .chars()
                        .take_while(|ch| ch.is_alphanumeric() || *ch == '_')
                        .collect();
                    names.insert(name);
                }
                _ => {}
            }
        }
        names
    }

    // 读、写各有独立的编号空间。检查录制时真正混进散列的标签，写入还要核对重放编号。
    // Reads and writes have separate tag spaces. Check the actual hashed tags and replay ids.
    #[test]
    fn recording_tags_are_unique() {
        let source = code_only(include_str!("recording.rs"));
        let hash = block_after(&source, "fn hash_effect(");
        let mut effects = BTreeSet::new();
        for arm in block_after(hash, "let tag = match effect").split_terminator(',') {
            if arm.trim().is_empty() {
                continue;
            }
            let (name, tag) = arm.split_once("=>").unwrap();
            let tag = tag.trim().trim_end_matches("_u8").parse::<u8>().unwrap();
            assert!(effects.insert(tag), "duplicate effect tag {tag} at {name}");
        }
        assert!(!effects.is_empty());

        let side = block_after(&source, "impl LevelSideState for Recording");
        let mut reads = BTreeSet::new();
        let mut writes = BTreeSet::new();
        for name in top_level_fns(side) {
            let body = block_after(side, &format!("fn {name}("));
            let body = body.split_whitespace().collect::<String>();
            if let Some((_, args)) = body.split_once("K_REDSTONE,(") {
                let tag = args.split_once("_u8").unwrap().0.parse::<u8>().unwrap();
                assert!(reads.insert(tag), "duplicate read tag {tag} at {name}");
            }
            if let Some((_, args)) = body.split_once("self.redstone_write(") {
                let mut args = args.splitn(3, ',').skip(1);
                let tag = args.next().unwrap().parse::<u8>().unwrap();
                let value = args.next().unwrap().trim_start_matches('(');
                assert_eq!(
                    value.split_once("_u8").unwrap().0.parse::<u8>().unwrap(),
                    tag,
                    "{name}"
                );
                assert!(writes.insert(tag), "duplicate write tag {tag} at {name}");
            }
        }
        assert!(!reads.is_empty() && !writes.is_empty());
    }

    /// 录制包装覆盖 `Level`、`LevelSideState`、`LevelEntities` 的每一个方法。trait 里新加
    /// 一个带缺省实现的方法而这里忘了转发，开着红石缓存时就会静默落到缺省值上，这个测试
    /// 让它当场失败。
    ///
    /// The recording wrapper overrides every method of `Level`, `LevelSideState` and
    /// `LevelEntities`. A new defaulted trait method that is not forwarded here would
    /// silently fall back to the default with the redstone cache on; this test fails then.
    #[test]
    fn recording_overrides_every_level_method() {
        let level = code_only(include_str!("level.rs"));
        let recording = code_only(include_str!("recording.rs"));
        for (trait_header, impl_header) in [
            (
                "pub trait Level: LevelSideState",
                "impl Level for Recording",
            ),
            (
                "pub trait LevelSideState",
                "impl LevelSideState for Recording",
            ),
            (
                "pub trait LevelEntities",
                "impl LevelEntities for Recording",
            ),
        ] {
            let wanted = top_level_fns(block_after(&level, trait_header));
            let forwarded = top_level_fns(block_after(&recording, impl_header));
            assert!(wanted.len() > 20, "{trait_header}: parsed {wanted:?}");
            let missing: Vec<_> = wanted.difference(&forwarded).collect();
            assert!(
                missing.is_empty(),
                "{impl_header} falls back to the trait default for {missing:?}"
            );
        }
    }

    #[test]
    fn recording_reports_known_containers_without_opening_them() {
        let mut level = TestLevel::new();
        let pos = BlockPos::new(3, 64, 2);
        level.set_container(pos, vec![ItemStack::empty(); 27]);
        let recording = Recording::new(&mut level);
        assert!(recording.known_container(pos));
        assert!(!recording.known_container(pos.above()));
    }

    /// 游戏层覆盖过的值穿过录制包装原样到达方块逻辑：天色、时钟、监守者警告。以前这三个
    /// 落到缺省值 0 / 0 / `None`。
    ///
    /// Values the game layer overrides reach block logic unchanged through the wrapper:
    /// sky darkness, the clock and warden warnings. They used to fall back to 0 / 0 /
    /// `None`.
    #[test]
    fn recording_forwards_game_layer_facts() {
        let mut level = TestLevel::new();
        level.sky_darken = 7;
        level.clock_ticks = 13_000;
        let mut recording = Recording::new(&mut level);
        assert_eq!(recording.sky_darken(), 7);
        assert_eq!(recording.clock_ticks(), 13_000);
        assert!(recording.is_dark_outside());
        assert!(!recording.is_bright_outside());
        assert_eq!(recording.warn_warden(BlockPos::new(0, 0, 0), 1), Some(1));
    }
}
