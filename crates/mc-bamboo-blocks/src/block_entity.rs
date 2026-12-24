//! 方块实体和方块事件，对应官方的 `BlockEntity`、`Level.blockEvents` 和方块实体的 ticker 列表。
//!
//! 方块实体挂在某一格上，活得比一次操作长；`mc-bamboo-blocks` 只定义它和存储的规则，
//! 具体的实体在所属的方块模块里。方块事件是活塞这类方块动画的第一步，官方在
//! `ServerLevel.tick` 里统一执行，见 [`World::run_block_events`]。
//!
//! 方块实体被移除时按容器内容生成物品实体。取数次数和官方 `dropContents` 一样，
//! 空槽也要取掉落点，否则后面的随机刻和计划刻会错开。
//!
//! Removing a block entity spawns item entities from its container. The number of draws
//! matches `dropContents`, including the drop point of every empty slot.

use std::{
    any::Any,
    cell::Cell,
    collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque},
    fmt,
    hash::BuildHasherDefault,
};

use mc_bamboo_core::{BlockPos, ChunkPos, Vec3};
use mc_bamboo_data::{BlockClass, items, registries, sounds::sound_event, tags::block_tags};
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::item::ItemStack;

use crate::{
    state::{
        BlockState, Property, SLOT_0_OCCUPIED, SLOT_1_OCCUPIED, SLOT_2_OCCUPIED, SLOT_3_OCCUPIED,
        SLOT_4_OCCUPIED, SLOT_5_OCCUPIED,
    },
    ticks::Busy,
    world::World,
    world_border::BlockBox,
};

mod watch;

pub use watch::Watch;
use watch::Watchers;

/// 一种方块实体，对应官方 `BlockEntity` 和它的 `BlockEntityTicker`。
///
/// 岛可以交给不同线程，实体并行计算期间只读其中的方块实体。
/// Islands move between threads. Entity workers share read-only block entities.
pub trait BlockEntity: Any + Send + Sync {
    /// 工作站采用本世界的配方；返回是否需要重新检查休眠条件。
    /// Bind workstation recipes and report whether the sleep schedule needs rechecking.
    fn bind_recipes(&mut self, _recipes: &mc_bamboo_recipes::RecipeSource) -> bool {
        false
    }

    /// `getBlockPos`。
    fn pos(&self) -> BlockPos;

    /// 每刻运行一次。要删掉自己时调用 [`World::remove_block_entity`]，和官方一样。
    fn tick(&mut self, world: &mut World);

    /// 这次 `tick` 通知比较器之后还会改物品时返回真。
    /// 驱动把实体放回表、跑完排队的读取，再调用一次 `tick`。
    ///
    /// Returns true when this tick notifies a comparator and then still changes items.
    /// The driver puts the entity back, runs the queued reads, and calls `tick` again.
    fn resume_tick(&self) -> bool {
        false
    }

    /// `preRemoveSideEffects`：这一格换成别的方块之前的副作用。
    ///
    /// 官方的顺序是先把新状态写进区块，再调用它，所以这时读到的已经是新状态。
    fn pre_remove_side_effects(&mut self, _world: &mut World, _pos: BlockPos, _state: BlockState) {}

    fn as_any(&self) -> &dyn Any;

    fn as_any_mut(&mut self) -> &mut dyn Any;

    /// `GameEventListener.getListenerRadius`：不是监听者返回 `None`。
    fn listener_radius(&self) -> Option<i32> {
        None
    }

    /// `GameEventListener.getDeliveryMode`：不是监听者返回 `None`。
    fn delivery_mode(&self) -> Option<crate::game_event::dispatch::DeliveryMode> {
        None
    }

    /// 振动监听者的 `canTriggerAvoidVibration()`，并且手上没有正在飞的振动
    /// （`Listener.handleGameEvent` 先查 `getCurrentVibration`）。只有幽匿感测体为真。
    ///
    /// `canTriggerAvoidVibration()` of a vibration listener with no vibration in flight
    /// (`Listener.handleGameEvent` checks `getCurrentVibration` first). Only sculk sensors.
    fn triggers_avoid_vibration(&self) -> bool {
        false
    }

    /// 一条振动到达这个监听者方块实体：做各自的有效性、能不能收的判断，能收就
    /// 记候选。返回是否真的记了候选。默认不是监听者，直接拒绝。
    ///
    /// `GameEventDispatcher` 已按距离排好序，这里对应官方 `VibrationSystem.Listener
    /// .handleGameEvent` 的判定链，只是「听哪些事件」和「收到后做什么」因实体而异。
    fn receive_vibration(
        &mut self,
        _world: &mut World,
        _event: crate::game_event::GameEvent,
        _source: Vec3,
        _listener_pos: Vec3,
        _context: crate::game_event::dispatch::EventContext,
        _now: i64,
    ) -> bool {
        false
    }

    /// 游戏事件直接落地（不经过 `VibrationSystem` 的候选 / 飞行）：催发体监听
    /// `ENTITY_DIE` 时用。返回是否要把这个方块实体叫醒。
    ///
    /// A game event handled immediately, without `VibrationSystem` candidates:
    /// used by the sculk catalyst's `ENTITY_DIE` listener. Returns whether to wake
    /// this block entity.
    fn receive_game_event(
        &mut self,
        _world: &mut World,
        _delivery: &crate::game_event::dispatch::Delivery,
        _source_entity: Option<&mut crate::entity::Entity>,
    ) -> bool {
        false
    }

    /// 官方 `saveAdditional`：写这个方块实体自己的键（不含 `id`、`x/y/z` 和 `components`）。
    ///
    /// 没有默认实现：新加一种方块实体时编译器会要求补上，内容不会悄悄漏存。
    /// 读盘时按 `id` 造回具体类型，见 [`crate::archive::block_entity`]。
    fn write_additional(&self) -> Result<Vec<(String, Tag)>, crate::archive::Error>;

    /// 自己的 `tick` 改没改要存的内容：跑之前和之后各问一次，两次相同就是没改，这个区块
    /// 不因为它变脏。`None`（默认）是说不准，跑过一次就当改了。
    ///
    /// 口径照官方的 `setChanged`：只是计时器走了一格不算。刷怪笼的 `Delay`、蜂在巢里待的刻数
    /// 官方也不为它标脏，别的改动标脏时才一起存下。`tick` 以外的改动不用管，拿可变引用、
    /// 放进和删除都会标脏。
    ///
    /// Whether its own `tick` changed anything to be saved: asked before and after the run,
    /// and two equal answers mean it did not, so the chunk stays clean. `None`, the default,
    /// means unknown and counts as changed.
    ///
    /// This follows vanilla `setChanged`: a timer moving on is no change. Changes outside
    /// `tick` need nothing here, since mutable access, insertion and removal all mark the chunk.
    fn saved_stamp(&self) -> Option<u64> {
        None
    }

    /// 这一刻的 `tick` 跑完之后，下一次**必须真跑**的绝对 `gameTime`。
    ///
    /// `None` = 每刻都跑（默认）；`Some(i64::MAX)` = 睡到外部叫醒。返回 `Some` 的实现
    /// 要保证中间每一刻都只是没有可见效果的线性推进，并且只读访问（菜单数据槽、
    /// 比较器、存档组装）能通过 [`block_entity_clock`] 按公式现算数值。
    /// 到点那一刻仍按官方顺序跑一次 `tick`，点火 / 熄火、物品挪动、`setChanged`
    /// 和随机数都在原刻原位置发生。
    ///
    /// The next `gameTime` that needs a real tick. `None` means every tick;
    /// `Some(i64::MAX)` means sleeping until an external change wakes it.
    fn sleep_from(&mut self, _now: i64) -> Option<i64> {
        None
    }

    /// 结束这段睡眠，把内部数值按公式推进到 `now`，回到每刻都跑的状态。
    ///
    /// 区块冻结、装盒、外部叫醒前调用。不许发效果、不许取随机数；默认实现从不睡。
    ///
    /// End this sleep and materialize the numeric fields at `now`. No effects or random draws.
    fn materialize(&mut self, _now: i64) {}

    /// 装盒放回时按目标表的时钟重新登记睡眠。`since` 是目标表的当前刻，
    /// `wake_at` 是绝对 `gameTime`。默认实现从不睡，什么都不做。
    ///
    /// Re-arm a sleep after a chunk box is put into a table with a different clock.
    fn resleep(&mut self, _since: i64, _wake_at: i64) {}

    /// 岛合并时把自己存的绝对时刻（睡眠的基准和到点时刻、上一次真跑的刻）平移
    /// `delta`，让「平移后再跑」等于「时钟本来就差 `delta` 时跑」。相对量不动。
    /// 默认实现不存绝对时刻，什么都不做。
    ///
    /// Shift every absolute instant this entity stores by `delta` when islands
    /// merge, so that running after the shift equals running on a clock that
    /// was always `delta` apart. Relative values stay. The default stores none.
    fn rebase(&mut self, _delta: i64) {}

    /// 刚排上日程的睡眠要关注什么：这些格子的方块 / 容器内容变了、或者有实体进出
    /// 这些盒子时要叫醒它。`None` = 只关注自己这一格（默认；到点或自己被写时醒）。
    ///
    /// What a sleep that was just scheduled watches. `None` means only its own cell.
    fn watch(&self) -> Option<Watch> {
        None
    }

    /// 世界边界同步碰到这个睡眠条目时，要不要按「醒着」处理、跳过暂停路径。
    /// 默认走暂停；闲置漏斗那种「安静刻只是每刻写时间字段」的睡眠在这里
    /// 用公式推进会和边界内外的刻序差一刻，索性不暂停，回来重新满足条件再睡。
    fn skips_border_pause(&self) -> bool {
        false
    }
}

// 方块实体读路径看到的当前 `gameTime`。睡着的实体按公式现算数值，菜单数据槽、
// 比较器、命令读值和存档组装都靠它。`World::new` 和每次方块实体阶段开头设成
// `BlockTicks::now()`（官方的 `getGameTime()`）；`BlockEntities` 的每次读访问也会
// 先把时钟拨回这张表自己的 `now`，免得同一个线程上多个世界互相串扰。
// 线程局部：世界线程串行地跑这些阶段，多个测试可以同时各跑一个世界。
thread_local! {
    static SLEEP_CLOCK: Cell<i64> = const { Cell::new(0) };
}

/// 把方块逻辑看到的 `gameTime` 交给读路径。
pub fn set_block_entity_clock(now: i64) {
    SLEEP_CLOCK.with(|clock| clock.set(now));
}

/// 睡着的实体按公式现算数值时用的当前刻。
pub fn block_entity_clock() -> i64 {
    SLEEP_CLOCK.with(|clock| clock.get())
}

/// 按格子记的表。漏斗搬一件要查十几次，用便宜的哈希；遍历次序本来就不能依赖。
///
/// A table keyed by cell. One hopper transfer looks a dozen cells up, so the hash is a cheap
/// one; iteration order was never something to rely on.
pub(crate) type CellMap<V> = HashMap<BlockPos, V, BuildHasherDefault<crate::ticks::ChunkHasher>>;

/// 单元编号占 ordinal 的高位；一个单元内不会用到这么多 ordinal。
const UNIT_SHIFT: u32 = 40;

/// 方块实体和它们的运行顺序。
///
/// 对应官方的 `LevelChunk.blockEntities`、`Level.blockEntityTickers`、
/// `Level.pendingBlockEntityTickers` 和 `LevelChunk.tickersInLevel`。几条规则都照官方：
///
/// - 同一格重新登记时复用列表里的位置，官方 `RebindableTickingBlockEntityWrapper.rebind`。
/// - tick 阶段里新登记的排到下一刻，官方放进 `pendingBlockEntityTickers`。
/// - 被删掉的槽位不再运行，下一刻开头回收。
pub struct BlockEntities {
    recipes: mc_bamboo_recipes::RecipeSource,
    entities: CellMap<Stored>,
    /// 形状可能变过的次数（方块实体增删、取出 tick、放回、叫醒）。守卫者的激光视线
    /// 缓存拿它当岛级版本戳的一部分：移动活塞 / 潜影盒的碰撞形状必须即时失效。
    ///
    /// Shape-change counter (insert / remove / take / put / wake). Part of the
    /// island-level stamp used by the guardian laser sight cache.
    shape_stamp: std::cell::Cell<u64>,
    /// 正在 tick、已经从表里拿出来的实体，值是它的编号。
    taken: CellMap<u64>,
    /// 正在跑自己的 `tick` 的那一个：编号和跑之前的 [`BlockEntity::saved_stamp`]。
    /// The one running its own `tick`: its id and its [`BlockEntity::saved_stamp`] before that.
    running: Option<(u64, Option<u64>)>,
    /// 方块实体改过、还没存的区块，由 [`Self::take_unsaved`] 取走。
    /// Chunks whose block entities changed since the last [`Self::take_unsaved`].
    unsaved: BTreeSet<ChunkPos>,
    /// tick 里被删掉的编号，放回去的时候直接扔掉。
    removed_while_taken: HashSet<u64>,
    /// 空出来的槽位，见 [`BlockEntities::begin_tick`]。
    slots: Vec<Option<Ticker>>,
    /// 运行顺序，值是 `slots` 的下标。
    order: Vec<usize>,
    /// tick 阶段里登记、等下一刻并入 `order` 的槽位。
    pending: Vec<usize>,
    free: Vec<usize>,
    /// 每一格现在的槽位，官方 `tickersInLevel`。
    positions: CellMap<usize>,
    /// 每个区块里可能有方块实体的位置，语义是超集：删掉的格子可以不从里面去掉。
    /// 按区块取出时只走这个集合，不扫整张表。
    by_chunk: HashMap<ChunkPos, HashSet<BlockPos>>,
    /// [`Self::take_chunk`] 搬走了内容、槽位还没回收（下一次 begin_tick 回收）的位置，按区块。
    /// 那一区块的 `by_chunk` 已经去掉了，岛拆分靠这份找到这些槽位。是超集：槽位被同一格
    /// 新放的实体复用以后条目留着也不要紧。
    ///
    /// Positions whose content [`Self::take_chunk`] moved out while their slot
    /// waits for the next begin_tick, by chunk. That chunk's `by_chunk` entry
    /// is gone, so an island split finds these slots here. A superset: an
    /// entry may outlive the slot's reuse by a new entity in the same cell.
    unloaded_slots: HashMap<ChunkPos, Vec<BlockPos>>,
    /// 一直醒着的条目，按运行顺序的序号排列。
    awake: BTreeSet<u64>,
    /// 睡着的条目按绝对 `gameTime` 分桶。`i64::MAX` 表示等外部叫醒，永不到期。
    sleeping: BTreeMap<i64, BTreeSet<u64>>,
    /// 序号到 `slots` 下标的反查。
    ordinals: HashMap<u64, usize>,
    /// 这一刻要真跑的序号，升序。外部叫醒和到点都进这里。
    due: Vec<u64>,
    /// 这一刻的 `gameTime`。
    now: i64,
    /// 这一刻已经跑过的最大序号，判断中途叫醒在游标前还是后。
    cursor: u64,
    /// 只给测试用的对照开关：关掉时所有条目每刻都跑。
    sleep_enabled: bool,
    /// 上一刻真跑过的 ticker 数，差分测试和测量用。
    last_ran: usize,
    /// 这一刻真跑过的 ticker 数。
    ran: usize,
    ticking: bool,
    next: usize,
    next_id: u64,
    next_ordinal: u64,
    /// 上一次 [`Self::sync_border`] 记下的边界盒；`None` 是还没同步过。
    border: Option<BlockBox>,
    /// 睡到外部变化的条目关注的格子和实体盒子，见 [`Self::notify_cell`]。
    watchers: Watchers,
    /// 单元编号占 ordinal 的高 24 位，见 [`Self::split_off`]。
    unit: u64,
    /// `absorb` 时临时把新登记的 ordinal 放到这段高位号段，避免和本表低位撞号。
    absorb_base: Option<u64>,
}

impl Default for BlockEntities {
    fn default() -> Self {
        Self {
            recipes: Default::default(),
            entities: CellMap::default(),
            shape_stamp: std::cell::Cell::new(0),
            taken: CellMap::default(),
            running: None,
            unsaved: BTreeSet::new(),
            removed_while_taken: HashSet::new(),
            slots: Vec::new(),
            order: Vec::new(),
            pending: Vec::new(),
            free: Vec::new(),
            positions: CellMap::default(),
            by_chunk: HashMap::new(),
            unloaded_slots: HashMap::new(),
            awake: BTreeSet::new(),
            sleeping: BTreeMap::new(),
            ordinals: HashMap::new(),
            due: Vec::new(),
            now: 0,
            cursor: 0,
            sleep_enabled: true,
            last_ran: 0,
            ran: 0,
            ticking: false,
            next: 0,
            next_id: 0,
            next_ordinal: 0,
            border: None,
            watchers: Watchers::default(),
            unit: 0,
            absorb_base: None,
        }
    }
}

/// 实体计算期间借用的两张只读表。休眠时钟和调度状态留给岛线程。
/// The two maps borrowed during entity computation. The sleep clock and scheduler stay on the island thread.
pub struct BlockEntityLookup<'a> {
    entities: &'a CellMap<Stored>,
    taken: &'a CellMap<u64>,
}

impl<'a> BlockEntityLookup<'a> {
    /// 和 [`BlockEntities::contains`] 一致。 / Matches [`BlockEntities::contains`].
    pub fn contains(&self, pos: BlockPos) -> bool {
        self.entities.contains_key(&pos) || self.taken.contains_key(&pos)
    }

    /// 只读未借出的方块实体，不改休眠时钟。 / Read an available entry without changing the sleep clock.
    pub fn get<T: BlockEntity>(&self, pos: BlockPos) -> Option<&'a T> {
        self.entities.get(&pos)?.entity.as_any().downcast_ref()
    }
}

struct Stored {
    id: u64,
    entity: Box<dyn BlockEntity>,
}

#[derive(Clone, Copy)]
struct Ticker {
    pos: BlockPos,
    id: u64,
    /// 进入运行顺序时的单调序号；叫醒后按它归位，不按 `slots` 下标（空槽会复用）。
    ordinal: u64,
    /// 睡到第几刻。`None` 是醒着。
    wake_at: Option<i64>,
}

impl Ticker {
    const fn new(pos: BlockPos, id: u64, ordinal: u64) -> Self {
        Self {
            pos,
            id,
            ordinal,
            wake_at: None,
        }
    }
}

impl BlockEntities {
    /// 并行算阶段的只读查询。 / Read-only queries during parallel computation.
    pub fn lookup(&self) -> BlockEntityLookup<'_> {
        BlockEntityLookup {
            entities: &self.entities,
            taken: &self.taken,
        }
    }

    /// 此岛为工作站使用的配方。
    /// The recipes used by this island's workstations.
    pub fn recipes(&self) -> &mc_bamboo_recipes::RecipeSource {
        &self.recipes
    }

    /// 在刻边界重绑现有机器并唤醒使用旧配方计算休眠时间的机器。
    /// Rebind existing machines at the tick boundary and wake machines sleeping on old recipes.
    pub fn set_recipes(&mut self, recipes: mc_bamboo_recipes::RecipeSource) {
        if self.recipes == recipes {
            return;
        }
        self.recipes = recipes;
        let mut changed = Vec::new();
        for (&pos, stored) in &mut self.entities {
            if stored.entity.bind_recipes(&self.recipes) {
                changed.push(pos);
            }
        }
        for pos in changed {
            self.wake(pos);
        }
    }

    /// 形状版本戳，见 [`Self::shape_stamp`] 字段。
    ///
    /// The shape stamp, see the [`Self::shape_stamp`] field.
    pub fn shape_stamp(&self) -> u64 {
        self.shape_stamp.get()
    }

    fn bump_shape_stamp(&self) {
        self.shape_stamp.set(self.shape_stamp.get().wrapping_add(1));
    }

    /// 现在能不能按区块搬方块实体：不在 tick 中途，也没有实体被拿出去还没放回。
    ///
    /// [`Self::take_chunk`] 的前提，可以在动手之前只读地问一声，好让一次要搬几张表的
    /// 调用方先检查全部前提。
    pub fn ready_to_move_chunks(&self) -> bool {
        !self.ticking && self.taken.is_empty() && self.removed_while_taken.is_empty()
    }

    /// 有计时器正在走的（睡到某一刻的炉子、酿造台、营火、漏斗）都当作改过：全量存盘时叫一次，
    /// 重启以后进度接得上。平时存盘不管它们，官方的计时器走动也不标脏。
    ///
    /// Count every running timer (a furnace, brewing stand, campfire or hopper asleep until some
    /// tick) as changed. Called for a full save, so progress survives a restart; paced saves
    /// ignore them, as vanilla does.
    pub fn mark_timers_unsaved(&mut self) {
        for (_, ordinals) in self.sleeping.range(..i64::MAX) {
            for ordinal in ordinals {
                if let Some(ticker) = self.ordinals.get(ordinal).and_then(|&i| self.slots[i]) {
                    self.unsaved.insert(ticker.pos.chunk());
                }
            }
        }
    }

    /// 这个区块卸载时要不要当成改过：方块实体改过，或者有计时器正在走（见
    /// [`Self::mark_timers_unsaved`]），不存的话重新加载以后进度就倒回去了。
    ///
    /// Whether an unloading chunk counts as changed: a block entity changed, or a timer is
    /// running (see [`Self::mark_timers_unsaved`]) and would fall back without a save.
    pub fn owes_save(&self, chunk: ChunkPos) -> bool {
        self.unsaved.contains(&chunk)
            || self.by_chunk.get(&chunk).is_some_and(|positions| {
                positions.iter().any(|pos| {
                    self.positions
                        .get(pos)
                        .and_then(|&index| self.slots[index]?.wake_at)
                        .is_some_and(|at| at != i64::MAX)
                })
            })
    }

    /// 取走方块实体改过的区块。 / Take the chunks whose block entities changed.
    pub fn take_unsaved(&mut self) -> BTreeSet<ChunkPos> {
        std::mem::take(&mut self.unsaved)
    }

    /// `Level.setBlockEntity`：放进这一格并登记 ticker。
    ///
    /// 调用方要保证这一格的状态有方块实体，官方也只在这种情况下才放。
    pub fn insert(&mut self, entity: Box<dyn BlockEntity>) {
        self.unsaved.insert(entity.pos().chunk());
        self.place(entity);
    }

    fn place(&mut self, mut entity: Box<dyn BlockEntity>) {
        entity.bind_recipes(&self.recipes);
        self.bump_shape_stamp();
        let pos = entity.pos();

        let id = self.next_id;
        self.next_id += 1;
        if self.entities.insert(pos, Stored { id, entity }).is_none() {
            self.by_chunk.entry(pos.chunk()).or_default().insert(pos);
        }

        if let Some(&index) = self.positions.get(&pos) {
            // 同一个位置换了一个实体，包装还在列表里，位置不变。
            if let Some(old) = self.slots[index] {
                self.unschedule(old.ordinal, old.wake_at);
                self.slots[index] = Some(Ticker::new(pos, id, old.ordinal));
                self.mark_awake(old.ordinal);
            }
            return;
        }
        let index = match self.free.pop() {
            Some(index) => index,
            None => {
                self.slots.push(None);
                self.slots.len() - 1
            }
        };
        let ordinal = if let Some(base) = self.absorb_base {
            let value = base | self.next_ordinal;
            self.next_ordinal += 1;
            value
        } else {
            let value = (self.unit << UNIT_SHIFT) | self.next_ordinal;
            self.next_ordinal += 1;
            value
        };
        self.slots[index] = Some(Ticker::new(pos, id, ordinal));
        self.ordinals.insert(ordinal, index);
        self.positions.insert(pos, index);
        if self.ticking {
            // 官方把 tick 阶段里新登记的排到下一刻。
            self.pending.push(index);
        } else {
            self.order.push(index);
            self.mark_awake(ordinal);
        }
    }

    /// `getBlockEntity(pos)` 之后按类型取，类型不对时是 `None`。
    ///
    /// 正在 tick 或被 [`World::with_block_entity`](crate::World::with_block_entity) 拿出来的那一个
    /// 不在表里，这里和 [`BlockEntities::get_dyn`] 都返回 `None`。比较器要读它时先排进队列，放回去再读。
    ///
    /// `getBlockEntity(pos)`, then downcast. The wrong type is `None`.
    ///
    /// An entity that is ticking, or held by [`World::with_block_entity`](crate::World::with_block_entity),
    /// is not in the map, so this returns `None`. Comparator reads are queued and run after it is put back.
    pub fn get<T: BlockEntity>(&self, pos: BlockPos) -> Option<&T> {
        set_block_entity_clock(self.now);
        self.lookup().get(pos)
    }

    /// 只读地按位置取方块实体，供实体碰撞查询动态形状。不碰休眠时钟：
    /// 活塞的进度直接存在实体里，不像睡着的容器那样要按时钟现算。
    ///
    /// Read-only access by position for entity collision queries. Unlike a sleeping
    /// container, a piston stores its progress directly and needs no sleep clock.
    pub fn find_dyn(&self, pos: BlockPos) -> Option<&dyn BlockEntity> {
        Some(self.entities.get(&pos)?.entity.as_ref())
    }

    /// 见 [`BlockEntities::get`]，不按具体类型取。给 dyn 安全的 [`crate::LevelSideState`] 用，
    /// 向下转型放在调用方。
    ///
    /// See [`BlockEntities::get`] without a concrete type. For the object-safe
    /// [`crate::LevelSideState`]; the caller downcasts.
    pub fn get_dyn(&self, pos: BlockPos) -> Option<&dyn BlockEntity> {
        set_block_entity_clock(self.now);
        Some(self.entities.get(&pos)?.entity.as_ref())
    }

    /// 缓存重放：原地换掉实体内容，保留 id 和 ticker 顺序。
    pub fn replace_in_place(&mut self, entity: Box<dyn BlockEntity>) {
        let pos = entity.pos();
        if let Some(stored) = self.entities.get_mut(&pos) {
            stored.entity = entity;
            self.unsaved.insert(pos.chunk());
        }
    }

    /// 见 [`BlockEntities::get`]，拿的是可变引用。实体正在 tick 时不在表里，返回 `None`。
    ///
    /// See [`BlockEntities::get`], but mutable. Returns `None` while that entity is ticking,
    /// because it is not in the map.
    pub fn get_mut<T: BlockEntity>(&mut self, pos: BlockPos) -> Option<&mut T> {
        self.bump_shape_stamp();
        set_block_entity_clock(self.now);
        let entity = self.entities.get_mut(&pos)?.entity.as_any_mut();
        let entity = entity.downcast_mut()?;
        self.unsaved.insert(pos.chunk());
        Some(entity)
    }

    /// 这一格有没有方块实体。被拿出去、还没被删掉的那一个也算。
    ///
    /// Whether this cell has a block entity. One that was taken out and has not been removed counts.
    pub fn contains(&self, pos: BlockPos) -> bool {
        self.lookup().contains(pos)
    }

    /// 这一格的方块实体是不是正被 tick 或 [`World::with_block_entity`](crate::World::with_block_entity) 拿在外面。
    ///
    /// Whether this cell's block entity is out of the map for a tick or
    /// [`World::with_block_entity`](crate::World::with_block_entity).
    pub fn is_taken(&self, pos: BlockPos) -> bool {
        self.taken.contains_key(&pos)
    }

    /// `removeBlockEntity(pos)` 加上 `setRemoved`。ticker 槽位在下一次 tick 开头回收。
    ///
    /// 实体正在 tick 时（已经从表里拿出来）调用它表示把自己删掉：返回值是 `None`，
    /// 放回去的时候会扔掉。删掉之后 [`BlockEntities::contains`] 也不再算这一格。
    pub fn remove(&mut self, pos: BlockPos) -> Option<Box<dyn BlockEntity>> {
        self.unsaved.insert(pos.chunk());
        self.detach(pos)
    }

    fn detach(&mut self, pos: BlockPos) -> Option<Box<dyn BlockEntity>> {
        self.bump_shape_stamp();
        if let Some(&index) = self.positions.get(&pos)
            && let Some(old) = self.slots[index]
        {
            self.unschedule(old.ordinal, old.wake_at);
            self.awake.remove(&old.ordinal);
        }
        if let Some(stored) = self.entities.remove(&pos) {
            return Some(stored.entity);
        }
        if let Some(id) = self.taken.remove(&pos) {
            self.removed_while_taken.insert(id);
        }
        None
    }

    /// 把这一格的实体拿出来，不管编号。调用方用完要用 [`BlockEntities::put`] 放回去。
    pub fn take_at(&mut self, pos: BlockPos) -> Option<(u64, Box<dyn BlockEntity>)> {
        self.bump_shape_stamp();
        let stored = self.entities.remove(&pos)?;
        self.taken.insert(pos, stored.id);
        self.unsaved.insert(pos.chunk());
        Some((stored.id, stored.entity))
    }

    /// 把这一格的实体拿出来跑它自己的 tick，编号对不上时不动它。放回时按
    /// [`BlockEntity::saved_stamp`] 判断区块脏没脏。
    pub fn take(&mut self, pos: BlockPos, id: u64) -> Option<Box<dyn BlockEntity>> {
        self.bump_shape_stamp();
        if self.entities.get(&pos).is_none_or(|stored| stored.id != id) {
            return None;
        }
        let entity = self.entities.remove(&pos)?.entity;
        self.taken.insert(pos, id);
        self.running = Some((id, entity.saved_stamp()));
        Some(entity)
    }

    /// 把 [`BlockEntities::take`] 拿出来的实体放回去。它在这期间被删掉或者被顶替时扔掉。
    pub fn put(&mut self, pos: BlockPos, id: u64, entity: Box<dyn BlockEntity>) {
        self.bump_shape_stamp();
        self.taken.remove(&pos);
        if let Some((_, before)) = self.running.take_if(|(running, _)| *running == id)
            && (before.is_none() || before != entity.saved_stamp())
        {
            self.unsaved.insert(pos.chunk());
        }
        if self.removed_while_taken.remove(&id) || self.entities.contains_key(&pos) {
            return;
        }
        self.entities.insert(pos, Stored { id, entity });
    }

    /// 表里每个还在的方块实体。正在 tick、被拿出来的那一个不在这里。
    ///
    /// Every block entity still in the map. The one taken out for its tick is not included.
    pub fn visit(&self, mut visit: impl FnMut(BlockPos, &dyn BlockEntity)) {
        set_block_entity_clock(self.now);
        for (&pos, stored) in &self.entities {
            visit(pos, stored.entity.as_ref());
        }
    }

    /// 只看 `chunk` 里的 [`Self::visit`]，按位置升序；不扫整张表。
    ///
    /// [`Self::visit`] for one chunk, by ascending position, without scanning
    /// the whole table.
    pub fn visit_chunk(&self, chunk: ChunkPos, mut visit: impl FnMut(BlockPos, &dyn BlockEntity)) {
        let Some(positions) = self.by_chunk.get(&chunk) else {
            return;
        };
        set_block_entity_clock(self.now);
        let mut positions: Vec<BlockPos> = positions.iter().copied().collect();
        positions.sort_unstable();
        for pos in positions {
            // 索引是超集，已经删掉的位置跳过。
            if let Some(stored) = self.entities.get(&pos) {
                visit(pos, stored.entity.as_ref());
            }
        }
    }

    /// `Level.tickBlockEntities` 的开头：并进上一刻新登记的，回收已经删掉的槽位，
    /// 再取出这一刻到期的条目。`now` 是官方的 `getGameTime()`。
    ///
    /// 睡着的条目不进 `due`，每刻的开销只和这一刻真跑的条目数成正比。
    pub fn begin_tick(&mut self, now: i64) {
        self.bump_shape_stamp();
        debug_assert!(!self.ticking);
        self.ticking = true;
        self.next = 0;
        self.now = now;
        self.cursor = 0;
        self.last_ran = self.ran;
        self.ran = 0;
        set_block_entity_clock(now);

        let previous = std::mem::take(&mut self.order);
        let pending = std::mem::take(&mut self.pending);
        let mut order = Vec::with_capacity(previous.len() + pending.len());
        for index in previous.into_iter().chain(pending) {
            if self.is_live(index) {
                order.push(index);
                continue;
            }
            if let Some(ticker) = self.slots[index] {
                self.unschedule(ticker.ordinal, ticker.wake_at);
                self.awake.remove(&ticker.ordinal);
                self.ordinals.remove(&ticker.ordinal);
                if self.positions.get(&ticker.pos) == Some(&index) {
                    self.positions.remove(&ticker.pos);
                }
            }
            self.slots[index] = None;
            self.free.push(index);
        }
        self.order = order;
        // 卸载留下的槽位刚刚都回收了。
        // The slots unloading left behind were just recycled.
        self.unloaded_slots.clear();

        let mut due: Vec<u64> = self.awake.iter().copied().collect();
        while let Some(entry) = self.sleeping.first_entry()
            && *entry.key() <= now
        {
            for ordinal in entry.remove() {
                let Some(&index) = self.ordinals.get(&ordinal) else {
                    continue;
                };
                let Some(ticker) = self.slots[index] else {
                    continue;
                };
                if ticker.wake_at.is_none() {
                    continue;
                }
                self.slots[index] = Some(Ticker {
                    wake_at: None,
                    ..ticker
                });
                if !self.watchers.is_empty() {
                    self.watchers.unwatch(ticker.pos);
                }
                self.awake.insert(ordinal);
                due.push(ordinal);
            }
        }
        due.sort_unstable();
        due.dedup();
        self.due = due;
    }

    /// 下一个要运行的 ticker。按运行顺序里的序号升序返回这一刻该跑的条目；
    /// 睡着的条目不在 `due` 里，连被跳过的开销都没有。
    pub fn next_ticker(&mut self) -> Option<(BlockPos, u64)> {
        if !self.sleep_enabled {
            // 测试对照：所有条目每刻都跑，仍按官方顺序。
            while self.next < self.order.len() {
                let index = self.order[self.next];
                self.next += 1;
                let Some(Some(ticker)) = self.slots.get(index).copied() else {
                    continue;
                };
                if self
                    .entities
                    .get(&ticker.pos)
                    .is_some_and(|stored| stored.id == ticker.id)
                {
                    self.cursor = ticker.ordinal;
                    self.ran += 1;
                    return Some((ticker.pos, ticker.id));
                }
            }
            return None;
        }
        while self.next < self.due.len() {
            let ordinal = self.due[self.next];
            self.next += 1;
            let Some(&index) = self.ordinals.get(&ordinal) else {
                continue;
            };
            let Some(Some(ticker)) = self.slots.get(index).copied() else {
                continue;
            };
            if ticker.wake_at.is_some() {
                continue;
            }
            if self
                .entities
                .get(&ticker.pos)
                .is_some_and(|stored| stored.id == ticker.id)
            {
                self.cursor = ticker.ordinal;
                self.ran += 1;
                return Some((ticker.pos, ticker.id));
            }
        }
        None
    }

    /// `Level.tickBlockEntities` 的结尾。
    pub fn end_tick(&mut self) {
        self.ticking = false;
        self.due.clear();
    }

    /// 一次 `tick` 跑完后登记下一次到点时刻。`None` 表示每刻都跑。
    pub fn schedule_wake(&mut self, pos: BlockPos, wake_at: Option<i64>) {
        if !self.sleep_enabled {
            return;
        }
        let Some(&index) = self.positions.get(&pos) else {
            return;
        };
        let Some(ticker) = self.slots[index] else {
            return;
        };
        self.unschedule(ticker.ordinal, ticker.wake_at);
        self.awake.remove(&ticker.ordinal);
        if let Some(at) = wake_at {
            let at = at.max(self.now + 1);
            self.slots[index] = Some(Ticker {
                wake_at: Some(at),
                ..ticker
            });
            self.sleeping.entry(at).or_default().insert(ticker.ordinal);
            if let Some(watch) = self
                .entities
                .get(&pos)
                .and_then(|stored| stored.entity.watch())
            {
                self.watchers.watch(pos, watch);
            }
        } else {
            self.slots[index] = Some(Ticker {
                wake_at: None,
                ..ticker
            });
            self.mark_awake(ticker.ordinal);
        }
    }

    /// 睡着的条目被提前叫醒或者停住：正在走的计时器走到了哪里从此记在实体里，不再能从
    /// [`Self::owes_save`] 的日程里看出来，算作改过。
    ///
    /// A sleeper is woken or paused early. From here on the entity itself holds how far its
    /// timer got and the schedule no longer shows it ([`Self::owes_save`]), so it counts as
    /// changed.
    fn end_sleep(&mut self, ticker: Ticker) {
        self.unschedule(ticker.ordinal, ticker.wake_at);
        if ticker.wake_at.is_some_and(|at| at != i64::MAX) {
            self.unsaved.insert(ticker.pos.chunk());
        }
    }

    /// 外部变化叫醒这一格。实体正在被拿着时（它自己的 tick 里写方块）跳过，
    /// 免得 tick 自己的写入把自己叫醒；别的实体这一刻写它时会叫醒。
    ///
    /// 方块实体阶段中途叫醒分两种：排在游标后面就插进这一刻还没跑到的部分
    /// （官方这一刻会跑它并看到新物品）；排在前面说明官方这一刻已经跑过它了，
    /// 新物品下一刻才处理，只把数值按公式推进到这一刻。
    pub fn wake(&mut self, pos: BlockPos) {
        self.bump_shape_stamp();
        if self.taken.contains_key(&pos) {
            return;
        }
        let Some(&index) = self.positions.get(&pos) else {
            return;
        };
        let Some(ticker) = self.slots[index] else {
            return;
        };
        if ticker.wake_at.is_none() {
            return;
        }
        self.end_sleep(ticker);
        self.slots[index] = Some(Ticker {
            wake_at: None,
            ..ticker
        });
        // 这一刻还会不会真跑一次 `tick`？不在 tick 阶段（动作发生在方块实体阶段
        // 之前）或排在游标后面都会跑，这时只推进到上一刻，让 `tick` 自己加这一刻。
        // 只有排在游标前面（官方这一刻已经跑过它了）才把这一刻的增量按公式补上。
        let runs_later = !self.ticking || ticker.ordinal > self.cursor;
        let in_suffix = self.sleep_enabled && self.ticking && runs_later;
        if let Some(stored) = self.entities.get_mut(&pos) {
            // `World::new` 已经把时钟拨到这一刻；`self.now` 还是上一次
            // `begin_tick` 记下的值，不能用它推进数值。
            let now = block_entity_clock();
            let target = if runs_later {
                now.saturating_sub(1)
            } else {
                now
            };
            stored.entity.materialize(target);
        }
        self.mark_awake(ticker.ordinal);
        if in_suffix {
            self.push_due(ticker.ordinal);
        }
    }

    /// 这一格的方块或容器内容变了：叫醒关注它的睡眠条目（不含这一格自己的实体，
    /// 那由 [`Self::wake`] 负责）。没有任何关注时只是一次分支。
    ///
    /// The block or container contents at `pos` changed: wake the sleepers watching it.
    pub fn notify_cell(&mut self, pos: BlockPos) {
        self.bump_shape_stamp();
        if self.watchers.is_empty() {
            return;
        }
        let Some(watchers) = self.watchers.cell_watchers(pos) else {
            return;
        };
        let watchers = watchers.to_vec();
        for watcher in watchers {
            self.wake(watcher);
        }
    }

    /// 有没有任何睡眠条目登记了关注格子 / 盒子。
    pub fn has_any_watchers(&self) -> bool {
        !self.watchers.is_empty()
    }

    /// 这一格有没有别的睡眠条目关注（自己关注自己不算）。
    pub fn has_cell_watchers(&self, pos: BlockPos) -> bool {
        self.watchers
            .cell_watchers(pos)
            .is_some_and(|list| list.iter().any(|&watcher| watcher != pos))
    }

    /// 有实体在 `area` 里出现、移动或者换了物品：叫醒盒子和它相交的睡眠条目。
    ///
    /// An entity appeared, moved or changed its stack inside `area`.
    pub fn notify_box(&mut self, area: crate::shape::Aabb) {
        self.bump_shape_stamp();
        if self.watchers.is_empty() {
            return;
        }
        let mut found = Vec::new();
        self.watchers.box_watchers(area, &mut found);
        found.sort_unstable();
        found.dedup();
        for watcher in found {
            self.wake(watcher);
        }
    }

    /// 关注盒子覆盖的 16³ 段变过时交出现在的集合，实体表据此决定哪些移动要报告。
    pub fn take_watched_sections(&mut self) -> Option<HashSet<(i32, i32, i32)>> {
        self.watchers.take_changed_sections()
    }

    /// 区块冻结或恢复：把这一区块睡着的实体按公式推进到当前刻并结束睡眠，
    /// 下一刻重新算日程。官方在不能 tick 的刻根本不跑，恢复后从原进度接着烧。
    pub fn set_chunk_ticking(&mut self, chunk: ChunkPos, _ticks: bool) {
        let Some(positions) = self.by_chunk.get(&chunk) else {
            return;
        };
        let positions: Vec<BlockPos> = positions.iter().copied().collect();
        let target = block_entity_clock().saturating_sub(1);
        for pos in positions {
            self.pause(pos, target);
        }
    }

    /// 世界边界这一刻的方块盒子。上一次同步之后离开边界的格子，睡着的实体按公式推进到
    /// 上一刻并结束睡眠，和区块冻结（[`Self::set_chunk_ticking`]）是同一条暂停路径：
    /// 官方 `LevelChunk.isTicking` 在边界外的刻根本不跑，回来后从原进度接着走。
    ///
    /// 进入边界不用处理：边界外的实体从不睡（只有真跑过一次才会排日程），醒着的条目
    /// 回到界内就照常跑。只查「上一次盒子摸到、这一次盒子没完全盖住」的那一圈区块；
    /// 圈比表里的区块还多（边界很大或者一下子跳很远）时改为扫表里的区块，
    /// 开销取两者较小的那个，和已加载区块总数无关。
    ///
    /// The world border's block box at this tick. Sleeping entities in cells that left the
    /// border since the last sync are materialized at the previous tick and woken, the same
    /// pause path as a frozen chunk. Entering the border needs nothing: entities outside
    /// never sleep. Only the ring of chunks the old box touched and the new box does not
    /// fully cover is visited, or the table's chunks when that is smaller.
    pub fn sync_border(&mut self, border: BlockBox) {
        let old = self.border.replace(border);
        if old == Some(border) || !self.sleep_enabled {
            return;
        }
        // 第一次同步时不知道之前的边界（比如读盘放回的实体带着睡眠）：把表里没被
        // 新盒子完全盖住的区块都查一遍，只发生一次。
        let chunks = match old {
            Some(old) => lost_chunks(old, border, &self.by_chunk),
            None => self
                .by_chunk
                .keys()
                .copied()
                .filter(|&chunk| !border.covers_chunk(chunk))
                .collect(),
        };
        let target = block_entity_clock().saturating_sub(1);
        for chunk in chunks {
            let Some(positions) = self.by_chunk.get(&chunk) else {
                continue;
            };
            let positions: Vec<BlockPos> = positions
                .iter()
                .copied()
                .filter(|&pos| old.is_none_or(|old| old.contains(pos)) && !border.contains(pos))
                .collect();
            for pos in positions {
                // 闲置漏斗：按「醒着」处理，不进暂停路径。停在上一刻的
                // 数值上，之后每刻都真跑，等重新满足闲置条件再睡。
                if self
                    .entities
                    .get(&pos)
                    .is_some_and(|stored| stored.entity.skips_border_pause())
                {
                    self.wake_at_previous_tick(pos, target);
                } else {
                    self.pause(pos, target);
                }
            }
        }
    }

    /// 按「醒着」结束睡眠：数值算到上一刻、清掉睡眠标记，但不排进本刻的 due
    /// （这一刻的 BE 阶段还没开始，条目本来就是醒着的集合成员）。
    fn wake_at_previous_tick(&mut self, pos: BlockPos, target: i64) {
        let Some(&index) = self.positions.get(&pos) else {
            return;
        };
        let Some(ticker) = self.slots[index] else {
            return;
        };
        if ticker.wake_at.is_none() {
            return;
        }
        self.end_sleep(ticker);
        self.slots[index] = Some(Ticker {
            wake_at: None,
            ..ticker
        });
        if let Some(stored) = self.entities.get_mut(&pos) {
            stored.entity.materialize(target);
        }
        self.mark_awake(ticker.ordinal);
    }

    /// 结束这一格的睡眠：数值按公式算到 `target` 那一刻结束时，回到醒着的集合。
    fn pause(&mut self, pos: BlockPos, target: i64) {
        let Some(&index) = self.positions.get(&pos) else {
            return;
        };
        let Some(ticker) = self.slots[index] else {
            return;
        };
        if ticker.wake_at.is_none() {
            return;
        }
        self.end_sleep(ticker);
        self.slots[index] = Some(Ticker {
            wake_at: None,
            ..ticker
        });
        if let Some(stored) = self.entities.get_mut(&pos) {
            stored.entity.materialize(target);
        }
        self.mark_awake(ticker.ordinal);
        if self.sleep_enabled && self.ticking {
            self.push_due(ticker.ordinal);
        }
    }

    /// 所有 ticker 的位置，压测工具比对存档字段用。
    /// The position of every ticker, for the load tools.
    #[doc(hidden)]
    pub fn ticker_positions(&self) -> impl Iterator<Item = (BlockPos, u64)> + '_ {
        self.positions
            .iter()
            .map(|(&pos, &index)| (pos, index as u64))
    }

    /// 这一刻有多少个 ticker 真跑过，差分测试和测量用。
    #[doc(hidden)]
    pub fn due_count(&self) -> usize {
        self.last_ran
    }

    /// 休眠是否启用（差分测试会关掉）。
    #[doc(hidden)]
    pub fn sleep_enabled(&self) -> bool {
        self.sleep_enabled
    }

    /// 让这一格的实体自己算下一次到点时刻；只在休眠启用时调用。
    pub(crate) fn sleep_from(&mut self, pos: BlockPos, now: i64) -> Option<i64> {
        self.entities.get_mut(&pos)?.entity.sleep_from(now)
    }

    /// 只给差分测试用的开关：关掉休眠，退回「每个 ticker 每刻都跑」。
    #[doc(hidden)]
    pub fn set_sleep_enabled(&mut self, enabled: bool) {
        if enabled == self.sleep_enabled {
            return;
        }
        self.sleep_enabled = enabled;
        if !enabled {
            // 全部实体按公式推进到当前刻，日程清空。
            for stored in self.entities.values_mut() {
                stored.entity.materialize(self.now);
            }
            self.sleeping.clear();
            self.watchers = Watchers::default();
            for ticker in self.slots.iter_mut().flatten() {
                ticker.wake_at = None;
            }
        }
    }

    fn push_due(&mut self, ordinal: u64) {
        if let Err(at) = self.due.binary_search(&ordinal) {
            self.due.insert(at, ordinal);
        }
    }

    fn mark_awake(&mut self, ordinal: u64) {
        self.awake.insert(ordinal);
        // 在 tick 阶段里新登记的按官方排到下一刻，不进这一刻的 due。
        if !self.ticking {
            self.push_due(ordinal);
        }
    }

    fn unschedule(&mut self, ordinal: u64, wake_at: Option<i64>) {
        let Some(at) = wake_at else { return };
        // 睡眠结束（叫醒、暂停、删除、重新排期）都经过这里，关注登记跟着撤掉。
        if !self.watchers.is_empty()
            && let Some(&index) = self.ordinals.get(&ordinal)
            && let Some(ticker) = self.slots[index]
        {
            self.watchers.unwatch(ticker.pos);
        }
        if let std::collections::btree_map::Entry::Occupied(mut entry) = self.sleeping.entry(at) {
            entry.get_mut().remove(&ordinal);
            if entry.get().is_empty() {
                entry.remove();
            }
        }
    }

    fn is_live(&self, index: usize) -> bool {
        let Some(Some(ticker)) = self.slots.get(index) else {
            return false;
        };
        self.entities
            .get(&ticker.pos)
            .is_some_and(|stored| stored.id == ticker.id)
    }

    /// 哪些区块里有醒着的 ticker，按区块坐标升序。给下一步的忙区块划分用，
    /// 复杂度和醒着的 ticker 数成正比，不扫全部方块实体。
    pub fn awake_chunks(&self) -> BTreeSet<ChunkPos> {
        let mut out = BTreeSet::new();
        for &ordinal in &self.awake {
            if let Some(&index) = self.ordinals.get(&ordinal)
                && let Some(Some(ticker)) = self.slots.get(index)
            {
                out.insert(ticker.pos.chunk());
            }
        }
        out
    }

    /// 关注关系有没有跨过 `chunks` 这组区块的边界。为真时下一步划单元必须
    /// 把两侧合成一个单元（本次不改驱动，只报告事实）。
    pub fn watchers_cross_chunks(&self, chunks: &BTreeSet<ChunkPos>) -> bool {
        self.watchers.crosses_chunks(chunks)
    }

    /// 睡眠方块实体的关注关系，按区块去重后升序返回 `(关注者, 被关注格)`。
    /// 只报跨区块的关系：同一区块里的关注不会把两个单元连起来。
    /// 划分阶段每刻问一次，代价和睡眠条目数成正比。
    pub fn watcher_pairs(&self) -> Vec<(ChunkPos, ChunkPos)> {
        self.watchers.cross_chunk_pairs()
    }

    /// 拆出 `chunks` 这些区块的方块实体，造出另一个单元的表。
    ///
    /// 走和 `take_chunk` / `insert_chunk` 相同的装盒路径：源表里这些区块的
    /// ticker 槽位在下一次 `begin_tick` 回收，别的区块的 ordinal 和运行顺序
    /// 不变；新表按位置升序重新登记，ordinal 用 `unit` 占高位，合回来后
    /// 全局顺序仍然确定。`watchers` 的跨单元关系不拆，由
    /// [`Self::watchers_cross_chunks`] 报告给下一步。
    pub fn split_off(&mut self, chunks: &BTreeSet<ChunkPos>, unit: u64) -> Result<Self, Busy> {
        if !self.ready_to_move_chunks() {
            return Err(Busy);
        }
        assert_ne!(unit, self.unit, "单元编号不能和原表相同");
        // 按位置把内容、taken、positions、by_chunk 拆开；ordinal 等调度元数据
        // 按槽位里的 ticker 位置拆，原 ordinal 原样保留，所以合回来后运行顺序确定。
        let mut out = Self {
            recipes: self.recipes.clone(),
            unit,
            now: self.now,
            cursor: self.cursor,
            sleep_enabled: self.sleep_enabled,
            border: self.border,
            last_ran: self.last_ran,
            ran: self.ran,
            ..Self::default()
        };

        let inside = |pos: BlockPos| chunks.contains(&pos.chunk());
        let (out_entities, entities) = self.entities.drain().partition(|(pos, _)| inside(*pos));
        self.entities = entities;
        out.entities = out_entities;
        let (out_taken, taken) = self.taken.drain().partition(|(pos, _)| inside(*pos));
        self.taken = taken;
        out.taken = out_taken;
        let (out_positions, positions): (CellMap<_>, CellMap<_>) =
            self.positions.drain().partition(|(pos, _)| inside(*pos));
        self.positions = positions;
        let (out_by_chunk, by_chunk) = self
            .by_chunk
            .drain()
            .partition(|(chunk, _)| chunks.contains(chunk));
        self.by_chunk = by_chunk;
        out.by_chunk = out_by_chunk;
        out.unsaved = take_chunks(&mut self.unsaved, chunks);

        // 槽位表按位置分派：两边各自留原来的 Vec 下标结构和 ordinal。
        let mut slot_map = vec![None; self.slots.len()];
        for (index, slot) in self.slots.iter().enumerate() {
            if let Some(ticker) = slot
                && inside(ticker.pos)
            {
                slot_map[index] = Some(out.slots.len());
                out.slots.push(*slot);
                out.ordinals.insert(ticker.ordinal, out.slots.len() - 1);
                if ticker.wake_at.is_none() {
                    out.awake.insert(ticker.ordinal);
                } else if let Some(at) = ticker.wake_at {
                    out.sleeping.entry(at).or_default().insert(ticker.ordinal);
                }
            } else if let Some(ticker) = slot {
                self.ordinals.insert(ticker.ordinal, index);
            }
        }
        // 新表的槽位是压紧的，位置表里的下标跟着换成新表的下标。
        out.positions = out_positions
            .into_iter()
            .filter_map(|(pos, index)| Some((pos, slot_map.get(index).copied().flatten()?)))
            .collect();
        // 原表把拆走的槽位置空，留到下一次 begin_tick 回收（和 remove 一致）。
        for (index, &moved) in slot_map.iter().enumerate() {
            if moved.is_some() {
                self.slots[index] = None;
                self.free.push(index);
            }
        }
        let (out_order, order): (Vec<_>, Vec<_>) = self
            .order
            .drain(..)
            .partition(|index| slot_map[*index].is_some());
        self.order = order;
        out.order = out_order
            .into_iter()
            .map(|index| slot_map[index].expect("刚判过"))
            .collect();
        let (out_pending, pending): (Vec<_>, Vec<_>) = self
            .pending
            .drain(..)
            .partition(|index| slot_map[*index].is_some());
        self.pending = pending;
        out.pending = out_pending
            .into_iter()
            .map(|index| slot_map[index].expect("刚判过"))
            .collect();
        // awake / sleeping / due 只按「这个 ordinal 属于哪份」拆，
        // `out.ordinals` 是唯一判据，不看已经置空的槽位。
        let (out_awake, awake): (BTreeSet<_>, BTreeSet<_>) = self
            .awake
            .iter()
            .copied()
            .partition(|ordinal| out.ordinals.contains_key(ordinal));
        self.awake = awake;
        out.awake = out_awake;
        let sleeping = std::mem::take(&mut self.sleeping);
        for (at, ordinals) in sleeping {
            let (moved, rest): (BTreeSet<_>, BTreeSet<_>) = ordinals
                .into_iter()
                .partition(|ordinal| out.ordinals.contains_key(ordinal));
            if !moved.is_empty() {
                out.sleeping.entry(at).or_default().extend(moved);
            }
            if !rest.is_empty() {
                self.sleeping.insert(at, rest);
            }
        }
        let (out_due, due): (Vec<_>, Vec<_>) = self
            .due
            .drain(..)
            .partition(|ordinal| out.ordinals.contains_key(ordinal));
        self.due = due;
        out.due = out_due;
        out.watchers = self.watchers.clone_split(chunks);
        // 关注关系跨区块，两边的表都保留完整登记；是否必须合并由
        // watchers_cross_chunks 报告，下一步划单元时处理。
        Ok(out)
    }

    /// 岛拆分（岛的实施计划 3.3）：拆出 `chunks` 的方块实体。和 [`Self::split_off`] 一样按
    /// 位置拆内容、槽位和日程，原 ordinal 原样保留；不同的是：
    ///
    /// - 新表**不占新的单元编号**，`next_ordinal` / `next_id` 照抄原表，两边接着往上数
    ///   （合并时撞号由 [`Self::absorb_island`] 重排）；
    /// - 原表里搬走的 ordinal 一并删掉；
    /// - 关注表真的分开（[`Watchers::split_off_watchers`]）：岛之间不相邻，关注关系不会跨岛
    ///   （调试构建断言）；
    /// - 只走按区块的位置索引 `by_chunk`（它是全部内容、槽位和关注者位置的超集），按位置
    ///   的几张表只碰要搬的那些位置，不扫整张表。还按整张表走的只有三份下标清单
    ///   （`order`、`pending`、`due`，一个数一项，保持原来的先后）。结果和逐项扫整张表
    ///   时逐位相同。
    ///
    /// Island split: like [`Self::split_off`] but with no new unit number (the
    /// counters are copied), the moved ordinals removed from this table, and
    /// the watchers really split (no watch relation crosses islands). Only the
    /// per-chunk position index `by_chunk` (a superset of every entity, slot and
    /// watcher position) is walked, so the positional tables touch only the
    /// positions that move; only the three index lists (`order`, `pending`,
    /// `due`, one number per entry, order kept) are still walked whole. The
    /// result is bit-identical to scanning every table.
    pub fn split_off_island(&mut self, chunks: &BTreeSet<ChunkPos>) -> Result<Self, Busy> {
        if !self.ready_to_move_chunks() {
            return Err(Busy);
        }
        debug_assert!(
            !self.watchers.crosses_chunks(chunks),
            "方块实体的关注关系跨了两个岛"
        );
        debug_assert!(self.index_covers_tables(), "方块实体的按区块索引漏了位置");
        let mut out = Self {
            recipes: self.recipes.clone(),
            unit: self.unit,
            now: self.now,
            cursor: self.cursor,
            sleep_enabled: self.sleep_enabled,
            border: self.border,
            last_ran: self.last_ran,
            ran: self.ran,
            next_id: self.next_id,
            next_ordinal: self.next_ordinal,
            ..Self::default()
        };
        // 要搬的位置：按区块索引整份带走（超集，删掉的格子也一起走，和以前按区块拆
        // 索引相同）。
        // The positions to move: the chunk index entries move whole (a superset,
        // removed cells included, as when the index was split by chunk).
        let mut moved_positions: Vec<BlockPos> = Vec::new();
        for chunk in chunks {
            if let Some(positions) = self.by_chunk.remove(chunk) {
                moved_positions.extend(positions.iter().copied());
                out.by_chunk.insert(*chunk, positions);
            }
            if let Some(positions) = self.unloaded_slots.remove(chunk) {
                moved_positions.extend(positions.iter().copied());
                out.unloaded_slots.insert(*chunk, positions);
            }
        }
        out.unsaved = take_chunks(&mut self.unsaved, chunks);
        moved_positions.sort_unstable();
        moved_positions.dedup();
        for pos in &moved_positions {
            if let Some(stored) = self.entities.remove(pos) {
                out.entities.insert(*pos, stored);
            }
        }
        // 槽位：每个有 ticker 的槽位在 `positions` 里恰好登记着它的位置，按原来的下标升序
        // 搬进新表（新表压紧）。
        // Slots: every slot with a ticker is registered under its position in
        // `positions`; they move in ascending original index (packed in the new table).
        let mut moved_slots: Vec<(usize, BlockPos)> = moved_positions
            .iter()
            .filter_map(|pos| Some((self.positions.remove(pos)?, *pos)))
            .collect();
        moved_slots.sort_unstable();
        // 下标清单要按整张表走一遍，所以搬走的槽位记在一张按下标的表里（一个数一格），
        // 每项查一次是一次数组访问。
        // The index lists are walked whole, so the moved slots are noted in a
        // table by slot index (one number each) and each lookup is an array access.
        const STAYS: u32 = u32::MAX;
        let mut slot_map: Vec<u32> = if moved_slots.is_empty() {
            Vec::new()
        } else {
            vec![STAYS; self.slots.len()]
        };
        let mut moved_ordinals: Vec<u64> = Vec::with_capacity(moved_slots.len());
        for &(index, pos) in &moved_slots {
            let slot = self.slots[index];
            let ticker = slot.expect("登记在位置表里的槽位有 ticker");
            debug_assert_eq!(ticker.pos, pos, "位置表和槽位对不上");
            let new_index = out.slots.len();
            slot_map[index] = new_index as u32;
            moved_ordinals.push(ticker.ordinal);
            out.slots.push(slot);
            out.positions.insert(pos, new_index);
            out.ordinals.insert(ticker.ordinal, new_index);
            self.ordinals.remove(&ticker.ordinal);
            if self.awake.remove(&ticker.ordinal) {
                out.awake.insert(ticker.ordinal);
            }
            if let Some(at) = ticker.wake_at {
                // 睡着的条目只在它自己的 `wake_at` 那一桶里（`unschedule` 也按它找）。
                // A sleeping entry lives only in its own `wake_at` bucket
                // (`unschedule` finds it the same way).
                if let std::collections::btree_map::Entry::Occupied(mut bucket) =
                    self.sleeping.entry(at)
                {
                    bucket.get_mut().remove(&ticker.ordinal);
                    if bucket.get().is_empty() {
                        bucket.remove();
                    }
                }
                out.sleeping.entry(at).or_default().insert(ticker.ordinal);
            }
            // 原表把拆走的槽位置空，留到下一次 begin_tick 回收（和 remove 一致）。
            self.slots[index] = None;
            self.free.push(index);
        }
        debug_assert!(
            self.sleeping
                .values()
                .flatten()
                .all(|ordinal| !out.ordinals.contains_key(ordinal)),
            "搬走的条目还留在原表的睡眠日程里"
        );
        if !moved_slots.is_empty() {
            let moves = |index: &usize| slot_map.get(*index).is_some_and(|&to| to != STAYS);
            let (out_order, order): (Vec<_>, Vec<_>) = self.order.drain(..).partition(moves);
            self.order = order;
            out.order = out_order
                .into_iter()
                .map(|index| slot_map[index] as usize)
                .collect();
            let (out_pending, pending): (Vec<_>, Vec<_>) = self.pending.drain(..).partition(moves);
            self.pending = pending;
            out.pending = out_pending
                .into_iter()
                .map(|index| slot_map[index] as usize)
                .collect();
            moved_ordinals.sort_unstable();
            let (out_due, due): (Vec<_>, Vec<_>) = self
                .due
                .drain(..)
                .partition(|ordinal| moved_ordinals.binary_search(ordinal).is_ok());
            self.due = due;
            out.due = out_due;
        }
        out.watchers = self.watchers.split_off_watchers(&moved_positions);
        Ok(out)
    }

    /// 只给改坏确认用：从按区块的位置索引里漏掉一格（拆分要被核对或断言抓到）。
    ///
    /// Break-it checks only: drop one cell from the per-chunk index (a split
    /// must then be caught by the checks or the assertion).
    #[doc(hidden)]
    pub fn forget_chunk_index_for_test(&mut self, pos: BlockPos) {
        if let Some(positions) = self.by_chunk.get_mut(&pos.chunk()) {
            positions.remove(&pos);
        }
    }

    /// 按区块的位置索引是不是盖住了全部内容、槽位和关注者的位置（调试构建的断言用）。
    ///
    /// Whether the per-chunk index covers every entity, slot and watcher
    /// position (for debug assertions).
    fn index_covers_tables(&self) -> bool {
        let covered = |pos: &BlockPos| {
            self.by_chunk
                .get(&pos.chunk())
                .is_some_and(|positions| positions.contains(pos))
                || self
                    .unloaded_slots
                    .get(&pos.chunk())
                    .is_some_and(|positions| positions.contains(pos))
        };
        let slots_registered = self.slots.iter().enumerate().all(|(index, slot)| {
            slot.is_none_or(|ticker| self.positions.get(&ticker.pos) == Some(&index))
        });
        slots_registered
            && self.entities.keys().all(covered)
            && self.positions.keys().all(covered)
            && self.watchers.watcher_positions().all(|pos| covered(&pos))
    }

    /// 岛合并：[`Self::split_off_island`] 的逆操作。两边拆开以后各自新登记的 ticker
    /// 可能用了同一个 ordinal；撞了就把两边的全部 ticker 按（ordinal，吸收方在前）排好、
    /// 从 0 重新编号——每个岛自己的运行顺序不变，新登记的仍排在最后。没撞（拆了马上
    /// 合，或者只有一边登记过）时原样保留，结果和从没拆过逐位相同。
    ///
    /// Island merge: the inverse of [`Self::split_off_island`]. Tickers both
    /// sides registered after the split may share ordinals; if so, renumber
    /// every ticker from 0 in (ordinal, absorber first) order, which keeps each
    /// island's run order. Without a collision nothing is renumbered.
    pub fn absorb_island(&mut self, mut other: Self) {
        debug_assert!(self.ready_to_move_chunks() && other.ready_to_move_chunks());
        // 空了 300 刻的下界和末地不跑方块实体，那边的 `now` 停在最后跑的一刻；有人这时传送过去，
        // 两边就差几刻。两个岛的时钟由调用的人对齐，这里取新的，和下一次 `begin_tick` 直接跳过去一样。
        // The nether and the end skip block entities once empty for 300 ticks, so `now` stays at
        // the last tick that ran and differs from that of whoever teleports in. The islands' own
        // clocks already agree; take the later one, as the next `begin_tick` would.
        self.now = self.now.max(other.now);
        let collides = other
            .ordinals
            .keys()
            .any(|ordinal| self.ordinals.contains_key(ordinal));
        if collides {
            let mut all: Vec<(u64, u8, u64)> = self
                .slots
                .iter()
                .flatten()
                .map(|ticker| (ticker.ordinal, 0, ticker.ordinal))
                .chain(
                    other
                        .slots
                        .iter()
                        .flatten()
                        .map(|ticker| (ticker.ordinal, 1, ticker.ordinal)),
                )
                .collect();
            all.sort_unstable();
            let mut mine = HashMap::new();
            let mut theirs = HashMap::new();
            for (next, (_, side, old)) in all.into_iter().enumerate() {
                let renumbered = (self.unit << UNIT_SHIFT) | next as u64;
                if side == 0 {
                    mine.insert(old, renumbered);
                } else {
                    theirs.insert(old, renumbered);
                }
            }
            let count = (mine.len() + theirs.len()) as u64;
            self.renumber(&mine);
            other.renumber(&theirs);
            self.next_ordinal = count;
            other.next_ordinal = count;
        }
        let free_base = self.slots.len();
        let other_free: Vec<usize> = other
            .free
            .drain(..)
            .map(|index| free_base + index)
            .collect();
        let next_id = other.next_id;
        self.absorb(other);
        self.free.extend(other_free);
        self.next_id = self.next_id.max(next_id);
    }

    /// 按 `map` 换掉每个 ticker 的 ordinal，日程和反查表跟着换。只在 tick 边界用。
    ///
    /// tick 之外 `due` 不一定是空的：方块实体阶段之后（收包、实体阶段）新登记或被叫醒的
    /// ticker 也会排进去，下一刻 `begin_tick` 再按 `awake` 重建。这里照样换号，不要求它空。
    ///
    /// Outside a tick `due` may be non-empty: tickers registered or woken
    /// after the block-entity phase (inbound, entity phase) are pushed there and
    /// `begin_tick` rebuilds it from `awake`. It is renumbered too.
    fn renumber(&mut self, map: &HashMap<u64, u64>) {
        debug_assert!(!self.ticking);
        let mut due: Vec<u64> = self
            .due
            .iter()
            .filter_map(|ordinal| map.get(ordinal).copied())
            .collect();
        due.sort_unstable();
        due.dedup();
        self.due = due;
        for ticker in self.slots.iter_mut().flatten() {
            ticker.ordinal = map[&ticker.ordinal];
        }
        self.ordinals = self
            .ordinals
            .drain()
            .filter_map(|(ordinal, index)| Some((*map.get(&ordinal)?, index)))
            .collect();
        self.awake = self
            .awake
            .iter()
            .filter_map(|ordinal| map.get(ordinal).copied())
            .collect();
        self.sleeping = std::mem::take(&mut self.sleeping)
            .into_iter()
            .map(|(at, ordinals)| {
                (
                    at,
                    ordinals
                        .iter()
                        .filter_map(|ordinal| map.get(ordinal).copied())
                        .collect(),
                )
            })
            .collect();
    }

    /// 测试和差分用：表的 `now`，以及按运行顺序（ordinal 升序）排好的每个 ticker 的
    /// 位置和睡到第几刻（`None` 是醒着）。不含 ordinal 的绝对值。
    ///
    /// For tests: the table's `now` and every ticker in run order with its
    /// position and wake instant (`None` when awake), without raw ordinals.
    #[doc(hidden)]
    pub fn schedule_rows(&self) -> (i64, Vec<(BlockPos, Option<i64>)>) {
        let mut rows: Vec<(u64, BlockPos, Option<i64>)> = self
            .slots
            .iter()
            .flatten()
            .filter(|ticker| {
                self.entities
                    .get(&ticker.pos)
                    .is_some_and(|stored| stored.id == ticker.id)
            })
            .map(|ticker| (ticker.ordinal, ticker.pos, ticker.wake_at))
            .collect();
        rows.sort_unstable_by_key(|row| row.0);
        (
            self.now,
            rows.into_iter().map(|(_, pos, at)| (pos, at)).collect(),
        )
    }

    /// 并回一个单元的方块实体表：按原 ordinal 把槽位接在末尾，
    /// `order` / `awake` / `sleeping` 归并后仍按 ordinal 升序。
    pub fn absorb(&mut self, mut other: Self) {
        debug_assert!(self.ready_to_move_chunks() && other.ready_to_move_chunks());
        // 另一份的槽位下标整体平移，ordinals / order / pending 跟着改。
        let base = self.slots.len();
        for (pos, stored) in other.entities.drain() {
            self.entities.insert(pos, stored);
        }
        for (pos, id) in other.taken.drain() {
            self.taken.insert(pos, id);
        }
        self.unsaved.append(&mut other.unsaved);
        for (pos, index) in other.positions.drain() {
            self.positions.insert(pos, base + index);
        }
        for (chunk, positions) in other.by_chunk.drain() {
            self.by_chunk.entry(chunk).or_default().extend(positions);
        }
        for (chunk, positions) in other.unloaded_slots.drain() {
            self.unloaded_slots
                .entry(chunk)
                .or_default()
                .extend(positions);
        }
        self.slots.append(&mut other.slots);
        // `order` / `pending` 是运行顺序，按 ordinal 升序归并，不能简单接到末尾：
        // 两个单元各自的 ordinal 号段不同，合回来后仍要等于「从没拆过」的顺序。
        self.order
            .extend(other.order.drain(..).map(|index| base + index));
        self.pending
            .extend(other.pending.drain(..).map(|index| base + index));
        let ordinal_of = |index: usize| {
            self.slots
                .get(index)
                .copied()
                .flatten()
                .map(|ticker| ticker.ordinal)
                .unwrap_or(u64::MAX)
        };
        self.order.sort_by_key(|&index| ordinal_of(index));
        self.pending.sort_by_key(|&index| ordinal_of(index));
        for (ordinal, index) in other.ordinals.drain() {
            self.ordinals.insert(ordinal, base + index);
        }
        self.awake.extend(other.awake);
        for (at, ordinals) in other.sleeping {
            self.sleeping.entry(at).or_default().extend(ordinals);
        }
        self.due.extend(other.due);
        self.due.sort_unstable();
        self.due.dedup();
        self.watchers.absorb(other.watchers);
        self.next_ordinal = self.next_ordinal.max(other.next_ordinal);
    }

    /// 岛合并前把这张表的全部绝对时刻平移 `delta`（`吸收方.now − 被吸收方.now`）：
    /// 表自己的 `now`、睡眠日程的分桶键和每个 ticker 的 `wake_at`（`i64::MAX` 的
    /// 「等外部叫醒」不动），以及每个方块实体自己存的时刻（[`BlockEntity::rebase`]）。
    /// 只在 tick 边界调用。
    ///
    /// Shift every absolute instant in this table by `delta` before an island
    /// merge: the table's `now`, the sleep buckets and each ticker's `wake_at`
    /// (keeping the `i64::MAX` "until woken" sentinel), and each entity's own
    /// instants. Tick boundary only.
    pub fn rebase(&mut self, delta: i64) {
        self.rebase_filtered(delta, &|_| true);
    }

    /// 同 [`Self::rebase`]，但只平移 `include` 选中的方块实体自己存的时刻；表的日程
    /// 照常平移。给改坏确认用：故意漏掉一类，测试要能抓到。
    ///
    /// Like [`Self::rebase`] but only entities picked by `include` shift their
    /// own instants; the schedule always shifts. For break-it checks.
    #[doc(hidden)]
    pub fn rebase_filtered(&mut self, delta: i64, include: &dyn Fn(&dyn BlockEntity) -> bool) {
        debug_assert!(self.ready_to_move_chunks());
        use crate::sleep_clock::rebase_instant;
        self.now = self.now.saturating_add(delta);
        self.sleeping = std::mem::take(&mut self.sleeping)
            .into_iter()
            .map(|(at, ordinals)| (rebase_instant(at, delta), ordinals))
            .collect();
        for ticker in self.slots.iter_mut().flatten() {
            if let Some(at) = &mut ticker.wake_at {
                *at = rebase_instant(*at, delta);
            }
        }
        for stored in self.entities.values_mut() {
            if include(stored.entity.as_ref()) {
                stored.entity.rebase(delta);
            }
        }
    }

    /// 只给改坏确认用：只平移表的睡眠日程，不平移方块实体自己存的时刻。
    ///
    /// Break-it checks only: shift the table's schedule but no entity's own instants.
    #[doc(hidden)]
    pub fn rebase_schedule_only(&mut self, delta: i64) {
        self.rebase_filtered(delta, &|_| false);
    }

    /// 只给改坏确认用：只平移方块实体自己存的时刻，不平移表的 `now` 和睡眠日程。
    ///
    /// Break-it checks only: shift entities' own instants but not the table's
    /// `now` or sleep schedule.
    #[doc(hidden)]
    pub fn rebase_entities_only(&mut self, delta: i64) {
        for stored in self.entities.values_mut() {
            stored.entity.rebase(delta);
        }
    }

    /// 把 `chunk` 里的方块实体装进盒子搬走。只在 tick 边界调用。
    ///
    /// 走的是和 [`Self::remove`] 完全相同的删除路径：ticker 槽位留到下一次
    /// [`Self::begin_tick`] 统一回收，`order` / `pending` 不动，所以别的区块的
    /// 运行顺序不受影响。正在 tick 或有实体被拿出去还没放回时返回 [`Err`]。
    pub fn take_chunk(&mut self, chunk: ChunkPos) -> Result<ChunkBlockEntities, Busy> {
        if !self.ready_to_move_chunks() {
            return Err(Busy);
        }
        let Some(positions) = self.by_chunk.remove(&chunk) else {
            return Ok(ChunkBlockEntities::default());
        };
        let mut positions: Vec<BlockPos> = positions.into_iter().collect();
        positions.sort_unstable();
        let mut entities = Vec::with_capacity(positions.len());
        let mut sleep_in = Vec::with_capacity(positions.len());
        for &pos in &positions {
            // 索引是超集，已经删掉的位置 `remove` 会落空，跳过即可。
            let remaining = self.positions.get(&pos).and_then(|&index| {
                let ticker = self.slots[index]?;
                let at = ticker.wake_at?;
                // 绝对时刻换成相对延迟；`i64::MAX` 是「等外部叫醒」，原样带上。
                Some(if at == i64::MAX {
                    i64::MAX
                } else {
                    at.saturating_sub(self.now)
                })
            });
            if let Some(mut entity) = self.detach(pos) {
                if remaining.is_some() {
                    entity.materialize(self.now);
                }
                entities.push(entity);
                sleep_in.push(remaining);
            }
        }
        // 删掉的 ticker 槽位留到下一次 begin_tick 才回收（同一格再放进实体时复用这个槽位
        // 和它的 ordinal）；这期间岛拆分要能按区块找到它们，另记一份。
        // Removed tickers keep their slot until the next begin_tick (a new
        // entity in the same cell reuses the slot and its ordinal); an island
        // split meanwhile must still find them by chunk, so they are noted apart.
        let dead: Vec<BlockPos> = positions
            .into_iter()
            .filter(|pos| self.positions.contains_key(pos))
            .collect();
        if !dead.is_empty() {
            self.unloaded_slots.entry(chunk).or_default().extend(dead);
        }
        Ok(ChunkBlockEntities {
            entities,
            sleep_in,
            by_position: Vec::new(),
        })
    }

    /// 把盒子里的方块实体放回表里。只在 tick 边界调用。
    ///
    /// 等价于按盒子里的顺序逐个 [`Self::insert`]，只是不标脏：内容和盘上（或搬走前）一样。重新登记的 ticker 追加到运行顺序
    /// 末尾，和官方区块重新加载时把 ticker 加进列表末尾一致。
    /// 调用方保证表里已经没有 `chunk` 的方块实体。
    pub fn insert_chunk(&mut self, entities: ChunkBlockEntities) {
        let ChunkBlockEntities {
            entities, sleep_in, ..
        } = entities;
        for (mut entity, remaining) in entities
            .into_iter()
            .zip(sleep_in.into_iter().chain(std::iter::repeat(None)))
        {
            // 边界外的实体不跑，也就不能带着睡眠回来：数值在装盒时已经按公式算到
            // 源表的最后一刻，不再登记睡眠，回到界内时从这些数值接着跑。
            let outside = self
                .border
                .is_some_and(|border| !border.contains(entity.pos()));
            let changed = entity.bind_recipes(&self.recipes);
            if let Some(remaining) = remaining
                && !changed
                && !outside
            {
                // 相对延迟换算到目标时钟；下一次 tick 会重新算出真实日程。
                entity.resleep(self.now, self.now.saturating_add(remaining));
            }
            self.place(entity);
        }
    }
}

/// 从 `from` 里分出 `chunks` 的那部分。 / Split the part inside `chunks` off `from`.
fn take_chunks(from: &mut BTreeSet<ChunkPos>, chunks: &BTreeSet<ChunkPos>) -> BTreeSet<ChunkPos> {
    let (moved, kept) = std::mem::take(from)
        .into_iter()
        .partition(|chunk| chunks.contains(chunk));
    *from = kept;
    moved
}

/// 一个区块的全部方块实体。从表里取出来的按位置排序。
/// Every block entity of a chunk, sorted by position when taken out of the table.
///
/// 字段不公开：区块束只把它整体搬走，不逐个读内容。
#[derive(Default)]
pub struct ChunkBlockEntities {
    entities: Vec<Box<dyn BlockEntity>>,
    /// 每个睡着的实体还剩几刻；`None` 表示醒着。装盒时存相对量，
    /// 放回时按目标表的时钟换算（计划刻的 `SavedTick.delay` 是同一套做法）。
    sleep_in: Vec<Option<i64>>,
    /// `entities` 没按位置排好时（读盘照盘上的顺序放，运行顺序跟着它），按位置排的下标。
    /// Indexes into `entities` by position, kept only when it is not sorted: a load keeps the
    /// order on disk, which the ticking order follows.
    by_position: Vec<u32>,
}

impl ChunkBlockEntities {
    /// 盒子里的方块实体。按位置找用 [`Self::find`]。
    /// The boxed block entities; look one up by position with [`Self::find`].
    ///
    /// 装盒时已经把睡着的数值按公式算到当时那一刻，所以存档组装读到的就是现算值。
    pub fn entities(&self) -> &[Box<dyn BlockEntity>] {
        &self.entities
    }

    /// 存档解码时建盒子，实体照给的顺序放。
    /// Build a box when loading a save, keeping the entities in the order given.
    pub fn from_entities(entities: Vec<Box<dyn BlockEntity>>) -> Self {
        let mut by_position = Vec::new();
        if !entities.is_sorted_by_key(|entity| entity.pos()) {
            by_position.extend(0..entities.len() as u32);
            by_position.sort_by_key(|&index| entities[index as usize].pos());
        }
        // 读盘回来的实体没有当时的日程，下一次 tick 重新算，等价于立刻醒。
        Self {
            sleep_in: vec![None; entities.len()],
            entities,
            by_position,
        }
    }

    /// 这一格的方块实体；坏档里同一格有几个时是最前面那个。
    /// The block entity of a cell, the first one if a damaged save holds several.
    pub fn find(&self, pos: BlockPos) -> Option<&dyn BlockEntity> {
        let entity = if self.by_position.is_empty() {
            let at = self.entities.partition_point(|entity| entity.pos() < pos);
            self.entities.get(at)
        } else {
            let before = |&index: &u32| self.entities[index as usize].pos() < pos;
            let at = self.by_position.partition_point(before);
            self.by_position
                .get(at)
                .map(|&index| &self.entities[index as usize])
        }?;
        (entity.pos() == pos).then_some(entity.as_ref())
    }

    /// 盒子里有没有方块实体。`is_pristine` 用它判断盒子能不能丢掉。
    pub fn is_empty(&self) -> bool {
        self.entities.is_empty()
    }
}

impl fmt::Debug for ChunkBlockEntities {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ChunkBlockEntities")
            .field("count", &self.entities.len())
            .field(
                "positions",
                &self
                    .entities
                    .iter()
                    .map(|entity| entity.pos())
                    .collect::<Vec<_>>(),
            )
            .finish()
    }
}

const _: fn() = || {
    fn assert_send_debug<T: Send + fmt::Debug>() {}
    assert_send_debug::<ChunkBlockEntities>();
};

/// `BlockEventData`：`level.blockEvent` 排进队列的一项。方块是注册表 ID。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BlockEvent {
    pub pos: BlockPos,
    pub block: usize,
    pub param_a: i32,
    pub param_b: i32,
}

/// `Level.blockEvents`：官方的 `LinkedHashSet`，同一项只排一次。
///
/// 队列管顺序，集合管查重，两边始终是同一批事件。出队以后集合里也删掉，
/// 所以和官方一样，处理过的事件同一轮里还能再排进来。
///
/// 官方在方块所在区块不能 tick 时把事件收进 `blockEventsToReschedule`，这一轮
/// 全部处理完之后才 `addAll` 放回队列，下一刻再看；见 `ServerLevel.runBlockEvents`。
/// [`BlockEvents::reschedule`] 实现这一步，和官方的 `LinkedHashSet.addAll` 一样，
/// 这一轮里又排进来的同一项不会被覆盖也不会重复。
///
/// Vanilla's `LinkedHashSet`: an event is queued only once. The deque keeps the order and the
/// set answers the duplicate check; both always hold the same events. Popping removes the event
/// from the set too, so, as in vanilla, a processed event can be queued again in the same round.
/// Events in chunks that cannot tick are collected and added back only after the whole round,
/// preserving their order and not duplicating an event queued again during the round.
#[derive(Debug, Default)]
pub struct BlockEvents {
    queue: VecDeque<BlockEvent>,
    queued: HashSet<BlockEvent>,
    /// 每条事件入队时的全局序号。`absorb` 靠它把拆出去的那份按原顺序插回，
    /// 而不是简单接到队尾。序号只在拆合时用，平时不影响出队和查重。
    order: HashMap<BlockEvent, u64>,
    next_order: u64,
    /// 本刻第一次排进事件的区块，给下一步的忙区块划分增量更新用。
    /// 只在入队成功时记一次，不影响出队和查重。
    touched: Vec<ChunkPos>,
}

impl BlockEvents {
    /// `ServerLevel.blockEvent`。
    pub fn push(&mut self, event: BlockEvent) {
        if self.queued.insert(event) {
            self.queue.push_back(event);
            self.order.insert(event, self.next_order);
            self.next_order += 1;
            let chunk = event.pos.chunk();
            if !self.touched.contains(&chunk) {
                self.touched.push(chunk);
            }
        }
    }

    /// 这一条事件是不是已经在队列里。
    pub fn contains(&self, event: BlockEvent) -> bool {
        self.queued.contains(&event)
    }

    /// 按排队的顺序取出一项。
    pub fn pop(&mut self) -> Option<BlockEvent> {
        let event = self.queue.pop_front()?;
        self.queued.remove(&event);
        self.order.remove(&event);
        Some(event)
    }

    /// `ServerLevel.runBlockEvents` 末尾的 `blockEvents.addAll(blockEventsToReschedule)`。
    pub fn reschedule(&mut self, events: Vec<BlockEvent>) {
        for event in events {
            self.push(event);
        }
    }

    /// 本刻排过事件的区块，给下一步的忙区块划分用。
    pub fn drain_touched_chunks(&mut self) -> Vec<ChunkPos> {
        std::mem::take(&mut self.touched)
    }

    /// 划分开关关着时也要每刻清掉本刻清单，否则它会一直增长。
    pub fn clear_touched_chunks(&mut self) {
        self.touched.clear();
    }

    /// 只读地看本刻排过事件的区块，不清空。
    pub fn touched_chunks(&self) -> &[ChunkPos] {
        &self.touched
    }

    /// 这个区块有没有排着事件（含下一刻才看的重新排队项），给忙区块查询用。
    pub fn chunk_has_queued(&self, chunk: ChunkPos) -> bool {
        self.queue.iter().any(|event| event.pos.chunk() == chunk)
    }

    /// 还排着事件的全部区块，按坐标升序。划分阶段每刻问一次，队列通常是空的。
    pub fn queued_chunks(&self) -> BTreeSet<ChunkPos> {
        self.queue.iter().map(|event| event.pos.chunk()).collect()
    }

    /// 拆出 `chunks` 这些区块里排着的事件，两边都保持原来的排队顺序。
    pub fn split_off(&mut self, chunks: &BTreeSet<ChunkPos>) -> Self {
        // 拆出去的那份从原表的序号接着数：两边各自新排的事件都排在拆之前的后面。
        let mut out = Self {
            next_order: self.next_order,
            ..Self::default()
        };
        let mut rest = VecDeque::new();
        for event in std::mem::take(&mut self.queue) {
            if chunks.contains(&event.pos.chunk()) {
                out.queued.insert(event);
                out.queue.push_back(event);
                if let Some(seq) = self.order.remove(&event) {
                    out.order.insert(event, seq);
                }
                let chunk = event.pos.chunk();
                if !out.touched.contains(&chunk) {
                    out.touched.push(chunk);
                }
            } else {
                rest.push_back(event);
            }
        }
        self.queue = rest;
        self.queued
            .retain(|event| !chunks.contains(&event.pos.chunk()));
        self.touched.retain(|chunk| !chunks.contains(chunk));
        out
    }

    /// 并回另一份的事件队列：按全局入队序号归并，结果和「从没拆过」逐条相同。
    pub fn absorb(&mut self, other: Self) {
        let mut merged: Vec<(u64, BlockEvent)> = self
            .queue
            .iter()
            .map(|&event| (self.order.get(&event).copied().unwrap_or(0), event))
            .collect();
        for event in &other.queue {
            merged.push((
                other.order.get(event).copied().unwrap_or(self.next_order),
                *event,
            ));
        }
        merged.sort_by_key(|(seq, _)| *seq);
        self.queue = merged.iter().map(|(_, event)| *event).collect();
        self.queued = merged.iter().map(|(_, event)| *event).collect();
        self.order = merged.iter().map(|(seq, event)| (*event, *seq)).collect();
        self.next_order = self.next_order.max(other.next_order);
        for chunk in other.touched {
            if !self.touched.contains(&chunk) {
                self.touched.push(chunk);
            }
        }
    }
}

/// `ChiseledBookShelfBlock.SLOT_OCCUPIED_PROPERTIES`。
const SLOT_OCCUPIED: [Property<bool>; 6] = [
    SLOT_0_OCCUPIED,
    SLOT_1_OCCUPIED,
    SLOT_2_OCCUPIED,
    SLOT_3_OCCUPIED,
    SLOT_4_OCCUPIED,
    SLOT_5_OCCUPIED,
];

/// `Containers.dropItemStack`：生成真的物品实体，取数次数和 `dropContents` 一样。
///
/// 熔炉燃料余料和酿造台余料的取数走这里，方块实体拆除走 [`drop_slots`]，两套一致。
///
/// `Containers.dropItemStack` spawns the item entities. The draws match `dropContents`.
/// Fuel and brewing remainders share this sequence with [`drop_slots`].
pub(crate) fn drop_item_stack(world: &mut World, pos: BlockPos, stack: &ItemStack) {
    let (x, y, z) = (f64::from(pos.x), f64::from(pos.y), f64::from(pos.z));
    world.drop_container_stack(x, y, z, stack.clone());
}

/// 熔炉系列和酿造台的内容在方块实体上，不在区域的容器表里。
///
/// 有实体时由实体的 `preRemoveSideEffects` 掉落；没有实体时仍走按数量的那条。
///
/// Furnace-family and brewing contents live on the block entity, not in the region
/// container table. An entity drops them itself; without one, the stack-based drop runs.
pub(crate) fn drops_own_contents(state: BlockState) -> bool {
    use registries::block_entity_type as E;
    matches!(
        state.block().block_entity_type,
        Some(E::FURNACE | E::SMOKER | E::BLAST_FURNACE | E::BREWING_STAND | E::CAMPFIRE)
    )
}

/// `Containers.dropContents`：从第 0 格到 `size - 1`，空格也调用 `dropItemStack`。
///
/// `Containers.dropContents`: every slot from 0 to `size - 1` calls `dropItemStack`, including empty ones.
fn drop_slots(world: &mut World, pos: BlockPos, slots: i32, stacks: &[ItemStack]) {
    let (x, y, z) = (f64::from(pos.x), f64::from(pos.y), f64::from(pos.z));
    for slot in 0..slots {
        let stack = stacks
            .get(slot as usize)
            .cloned()
            .unwrap_or_else(ItemStack::empty);
        world.drop_container_stack(x, y, z, stack);
    }
}

/// `JukeboxBlockEntity.popOutTheItem`：非空时 `offsetRandomXZ` 两个 `nextFloat`，再生成物品。
///
/// `JukeboxBlockEntity.popOutTheItem`: a non-empty record draws two `nextFloat`s, then spawns the item.
fn pop_jukebox(world: &mut World, pos: BlockPos, stack: ItemStack) {
    if stack.is_empty() {
        return;
    }
    let dx = (world.random().next_float() - 0.5_f32) * 0.7_f32;
    let dz = (world.random().next_float() - 0.5_f32) * 0.7_f32;
    let at = Vec3::new(
        f64::from(pos.x) + 0.5 + f64::from(dx),
        f64::from(pos.y) + 1.01,
        f64::from(pos.z) + 0.5 + f64::from(dz),
    );
    world.spawn_at_location(at, stack);
}

/// `LecternBlockEntity.preRemoveSideEffects`：`HAS_BOOK` 为真才掉书，落点朝讲台正面偏 0.25，
/// 高一格。`ItemEntity` 用实体自己的 `RandomSource`，不取 `level.random`。
///
/// `LecternBlockEntity.preRemoveSideEffects`: the book drops only when `HAS_BOOK` is set, 0.25
/// towards the front and one block up. The item entity uses its own `RandomSource`, not
/// `level.random`.
fn drop_lectern_book(state: BlockState, world: &mut World, pos: BlockPos) {
    if !state.get(crate::state::HAS_BOOK) {
        return;
    }
    let Some(book) = world.take_lectern_book(pos) else {
        return;
    };
    let (step_x, _, step_z) = state.get(crate::state::HORIZONTAL_FACING).normal();
    let at = Vec3::new(
        f64::from(pos.x) + 0.5 + f64::from(0.25_f32 * step_x as f32),
        f64::from(pos.y) + 1.0,
        f64::from(pos.z) + 0.5 + f64::from(0.25_f32 * step_z as f32),
    );
    world.spawn_at_location(at, book);
}

/// 这种方块的方块实体在游戏层有内容或者菜单要跟着去掉，见 [`crate::Level::clear_container`]。
/// 红石机器里不停换来换去的移动活塞、比较器没有这些，不必问。
///
/// Whether this block's entity has contents or menus in the game layer that go with it, see
/// [`crate::Level::clear_container`]. The moving pistons and comparators that redstone keeps
/// replacing have none and need not ask.
pub(crate) fn holds_contents(state: BlockState) -> bool {
    use registries::block_entity_type as E;
    matches!(
        state.block().block_entity_type,
        Some(
            E::CHEST
                | E::TRAPPED_CHEST
                | E::ENDER_CHEST
                | E::BARREL
                | E::SHULKER_BOX
                | E::FURNACE
                | E::SMOKER
                | E::BLAST_FURNACE
                | E::BREWING_STAND
                | E::HOPPER
                | E::DISPENSER
                | E::DROPPER
                | E::CRAFTER
                | E::SHELF
                | E::DECORATED_POT
                | E::CAMPFIRE
                | E::CHISELED_BOOKSHELF
                | E::JUKEBOX
                | E::LECTERN
                | E::BEACON
        )
    )
}

/// `BlockEntity.preRemoveSideEffects`。`stacks` 是这一格自己那张物品表。
///
/// `BlockEntity.preRemoveSideEffects`. `stacks` is this block entity's own item list.
pub(crate) fn pre_remove_side_effects(
    state: BlockState,
    world: &mut World,
    pos: BlockPos,
    stacks: &[ItemStack],
) {
    let Some(entity) = state.block().block_entity_type else {
        return;
    };
    use registries::block_entity_type as E;

    match entity {
        // `ChestBlockEntity`、`TrappedChestBlockEntity`（铜箱子也是这个实体）、`BarrelBlockEntity`。
        E::CHEST | E::TRAPPED_CHEST | E::BARREL => drop_slots(world, pos, 27, stacks),
        // `AbstractFurnaceBlockEntity`：三格。经验来自空的 `recipesUsed`，不取数。
        //
        // `AbstractFurnaceBlockEntity`: three slots. Experience comes from an empty `recipesUsed` and draws nothing.
        E::FURNACE | E::SMOKER | E::BLAST_FURNACE => drop_slots(world, pos, 3, stacks),
        E::HOPPER | E::BREWING_STAND => drop_slots(world, pos, 5, stacks),
        E::DISPENSER | E::DROPPER | E::CRAFTER => drop_slots(world, pos, 9, stacks),
        E::SHELF => drop_slots(world, pos, 3, stacks),
        E::DECORATED_POT => drop_slots(world, pos, 1, stacks),
        E::CAMPFIRE => drop_slots(world, pos, 4, stacks),
        // 有 6 格物品栏时按堆掉。没有条目时退回 `SLOT_OCCUPIED`，占着的格子掉一本普通书。
        //
        // A 6-slot list drops those stacks. Without one, fall back to `SLOT_OCCUPIED`:
        // each occupied slot drops one plain book.
        E::CHISELED_BOOKSHELF => {
            if stacks.len() == 6 {
                drop_slots(world, pos, 6, stacks);
            } else {
                let books: Vec<ItemStack> = SLOT_OCCUPIED
                    .iter()
                    .map(|slot| {
                        if state.get(*slot) {
                            ItemStack::new(items::BOOK, 1)
                        } else {
                            ItemStack::empty()
                        }
                    })
                    .collect();
                drop_slots(world, pos, 6, &books);
            }
        }
        // 通知邻居在 `World::set_block_state` 里：正在放的那一次在取数之前，另一次在取数之后。
        //
        // Neighbor notifications live in `World::set_block_state`: the playing song's one is
        // before the rolls, the other after.
        E::JUKEBOX => {
            pop_jukebox(
                world,
                pos,
                stacks.first().cloned().unwrap_or_else(ItemStack::empty),
            );
        }
        E::LECTERN => drop_lectern_book(state, world, pos),
        // 潜影盒把 `preRemoveSideEffects` 覆盖成空的。
        _ => {}
    }
}

/// `BlockEntity.setRemoved`：这个位置在 `preRemoveSideEffects` 之后，不管跳过副作用与否都会走到。
pub(crate) fn removed_side_effects(state: BlockState, world: &mut World, pos: BlockPos) {
    match state.block().block_entity_type {
        // `BeaconBlockEntity.setRemoved`。
        Some(registries::block_entity_type::BEACON) => {
            world.play_block_sound(
                pos,
                sound_event("minecraft:block.beacon.deactivate"),
                1.0,
                1.0,
            );
        }
        // `JukeboxBlockEntity.setRemoved`：没在放歌也发 `JUKEBOX_STOP_PLAY`（无源，旧状态）再报 1011。
        // `JukeboxBlockEntity.setRemoved`: `JUKEBOX_STOP_PLAY` (no source, old state) and 1011
        // even when nothing is playing.
        Some(registries::block_entity_type::JUKEBOX) => {
            world.game_event_at_block(
                crate::game_event::GameEvent::JukeboxStopPlay,
                pos,
                None,
                Some(state),
            );
            world.level_event(1011, pos, 0);
        }
        _ => {}
    }
}

/// `state.shouldChangedStateKeepBlockEntity(old)`：新状态的方块决定旧的方块实体留不留。
pub fn keeps_block_entity(state: BlockState, old: BlockState) -> bool {
    match state.class() {
        BlockClass::CopperChestBlock | BlockClass::WeatheringCopperChestBlock => {
            old.is_tagged(block_tags::COPPER_CHESTS)
        }
        BlockClass::CopperGolemStatueBlock | BlockClass::WeatheringCopperGolemStatueBlock => {
            old.is_tagged(block_tags::COPPER_GOLEM_STATUES)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 只带位置和编号的测试用方块实体。
    #[derive(Debug)]
    struct Dummy {
        pos: BlockPos,
        value: i32,
    }

    impl Dummy {
        fn boxed(pos: BlockPos, value: i32) -> Box<dyn BlockEntity> {
            Box::new(Self { pos, value })
        }
    }

    impl BlockEntity for Dummy {
        fn pos(&self) -> BlockPos {
            self.pos
        }

        fn tick(&mut self, _world: &mut World) {}

        fn as_any(&self) -> &dyn Any {
            self
        }

        fn as_any_mut(&mut self) -> &mut dyn Any {
            self
        }

        fn write_additional(&self) -> Result<Vec<(String, Tag)>, crate::archive::Error> {
            Ok(Vec::new())
        }
    }

    /// 哪些动作让区块要存：放进、拿可变引用、删除都算；只读、读盘装入和说得清没改的 tick 不算。
    #[test]
    fn only_real_changes_leave_a_chunk_unsaved() {
        /// 数值变了才算改过；`tick` 由外面替它做。
        struct Stamped(i32);
        impl BlockEntity for Stamped {
            fn pos(&self) -> BlockPos {
                A1
            }
            fn tick(&mut self, _world: &mut World) {}
            fn saved_stamp(&self) -> Option<u64> {
                Some(self.0 as u64)
            }
            fn as_any(&self) -> &dyn Any {
                self
            }
            fn as_any_mut(&mut self) -> &mut dyn Any {
                self
            }
            fn write_additional(&self) -> Result<Vec<(String, Tag)>, crate::archive::Error> {
                Ok(Vec::new())
            }
        }
        fn tick(table: &mut BlockEntities, change: i32) -> bool {
            table.begin_tick(1);
            while let Some((pos, id)) = table.next_ticker() {
                let mut entity = table.take(pos, id).expect("在表里");
                if let Some(stamped) = entity.as_any_mut().downcast_mut::<Stamped>() {
                    stamped.0 += change;
                }
                table.put(pos, id, entity);
            }
            table.end_tick();
            !table.take_unsaved().is_empty()
        }

        let mut table = BlockEntities::default();
        table.insert_chunk(ChunkBlockEntities::from_entities(vec![Box::new(Stamped(
            1,
        ))]));
        assert!(table.take_unsaved().is_empty(), "读盘装入");
        assert!(!tick(&mut table, 0), "tick 没改");
        assert!(tick(&mut table, 1), "tick 改了");
        assert!(table.get::<Stamped>(A1).is_some());
        assert!(table.take_unsaved().is_empty(), "只读");
        assert!(table.get_mut::<Stamped>(A1).is_some());
        assert_eq!(table.take_unsaved(), [CHUNK_A].into(), "可变引用");
        let (id, entity) = table.take_at(A1).expect("在表里");
        table.put(A1, id, entity);
        assert_eq!(table.take_unsaved(), [CHUNK_A].into(), "拿出去再放回");
        // 睡到某一刻的只在全量存盘时算，等外部叫醒的不算。
        table.schedule_wake(A1, Some(i64::MAX));
        table.mark_timers_unsaved();
        assert!(table.take_unsaved().is_empty(), "没有计时器");
        table.schedule_wake(A1, Some(40));
        assert!(!tick(&mut table, 1), "还没到点");
        table.mark_timers_unsaved();
        // 拆出去的那一半带着自己的标记走。
        let mut split = table
            .split_off_island(&[CHUNK_A].into())
            .expect("不在 tick");
        assert!(table.take_unsaved().is_empty());
        assert_eq!(split.take_unsaved(), [CHUNK_A].into(), "计时器跟着拆走");
        split.insert(Dummy::boxed(B1, 1));
        table.absorb_island(split);
        assert_eq!(table.take_unsaved(), [B1.chunk()].into(), "合并");
        table.remove(A1);
        assert_eq!(table.take_unsaved(), [CHUNK_A].into(), "删除");
        // 说不清的，跑过就算改了。
        table.insert(Dummy::boxed(A1, 1));
        table.take_unsaved();
        assert!(tick(&mut table, 0));
    }

    const CHUNK_A: ChunkPos = ChunkPos::new(0, 0);
    const A1: BlockPos = BlockPos::new(1, 64, 1);
    const A2: BlockPos = BlockPos::new(2, 64, 2);
    const B1: BlockPos = BlockPos::new(20, 64, 1);
    const B2: BlockPos = BlockPos::new(21, 64, 2);

    /// 关注关系跨过区块边界时要能报告出来，下一步划单元据此合并。
    #[test]
    fn cross_chunk_watchers_are_reported() {
        struct Watcher(BlockPos, BlockPos);
        impl BlockEntity for Watcher {
            fn pos(&self) -> BlockPos {
                self.0
            }
            fn tick(&mut self, _world: &mut World) {}
            fn as_any(&self) -> &dyn Any {
                self
            }
            fn as_any_mut(&mut self) -> &mut dyn Any {
                self
            }
            fn write_additional(&self) -> Result<Vec<(String, Tag)>, crate::archive::Error> {
                Ok(Vec::new())
            }
            fn watch(&self) -> Option<Watch> {
                Some(Watch {
                    cells: vec![self.1],
                    boxes: Vec::new(),
                })
            }
        }
        let mut entities = BlockEntities::default();
        // 关注者在 0 号区块，关注的是 1 号区块的格子。
        entities.insert(Box::new(Watcher(A1, B1)));
        entities.schedule_wake(A1, Some(10));
        let wanted: BTreeSet<ChunkPos> = [CHUNK_A].into_iter().collect();
        assert!(entities.watchers_cross_chunks(&wanted));
        // 只把 0 号连同 1 号一起划进来，就不算跨单元了。
        let both: BTreeSet<ChunkPos> = [CHUNK_A, B1.chunk()].into_iter().collect();
        assert!(!entities.watchers_cross_chunks(&both));
    }

    /// 拆成两个单元再并回来：位置集合、内容、ticker 相对顺序、醒着的区块
    /// 都和「从没拆过」一致；ordinal 号段不撞号。
    #[test]
    fn block_entities_split_and_absorb_keep_content_and_ticker_order() {
        let mut reference = BlockEntities::default();
        let mut split = BlockEntities::default();
        // 按区块交错登记，检查运行顺序不是「按区块再按位置」。
        for (pos, value) in [(B1, 1), (A1, 2), (B2, 3), (A2, 4)] {
            reference.insert(Dummy::boxed(pos, value));
            split.insert(Dummy::boxed(pos, value));
        }
        // 参照的全局 ticker 顺序在 0 号区块上的子序列。
        let global_order = ticker_order(&mut reference);
        let expected_unit: Vec<_> = global_order
            .iter()
            .copied()
            .filter(|(pos, _)| pos.chunk() == CHUNK_A)
            .collect();
        let wanted: BTreeSet<ChunkPos> = [CHUNK_A].into_iter().collect();
        let unit = split.split_off(&wanted, 1).unwrap();
        assert_eq!(unit.positions.len(), 2);
        assert_eq!(split.positions.len(), 2);
        assert_eq!(unit.awake_chunks(), wanted);
        assert_eq!(split.awake_chunks(), [B1.chunk()].into_iter().collect());

        // 拆出去那份自己的 ticker 顺序是源表该区块上的子序列。
        let mut unit = unit;
        let unit_order = ticker_order(&mut unit);
        assert_eq!(unit_order, expected_unit);

        // 原样合并：全部位置、内容、ticker 顺序等于参照。
        let mut fresh = BlockEntities::default();
        for (pos, value) in [(B1, 1), (A1, 2), (B2, 3), (A2, 4)] {
            fresh.insert(Dummy::boxed(pos, value));
        }
        let mut merged = fresh;
        let unit = merged.split_off(&wanted, 1).unwrap();
        merged.absorb(unit);
        let before = ticker_order(&mut reference);
        let after = ticker_order(&mut merged);
        assert_eq!(after, before);
        // 存档字段逐项相同：拆合不能悄悄改内容。
        let mut before_fields: Vec<_> = reference
            .entities
            .values()
            .map(|stored| format!("{:?}", stored.entity.write_additional()))
            .collect();
        let mut after_fields: Vec<_> = merged
            .entities
            .values()
            .map(|stored| format!("{:?}", stored.entity.write_additional()))
            .collect();
        before_fields.sort();
        after_fields.sort();
        assert_eq!(before_fields, after_fields);
        // 对照组：按区块再按位置的顺序和真实运行顺序不同。
        let mut chunked = before.clone();
        chunked.sort_by_key(|(pos, _)| (pos.chunk(), *pos));
        assert_ne!(after, chunked);

        // 合并后新登记的 ordinal 不与任何已有 ordinal 撞号。
        let seen: BTreeSet<u64> = merged.awake.iter().copied().collect();
        assert_eq!(seen.len(), merged.awake.len(), "ordinal 全局唯一");
        merged.insert(Dummy::boxed(BlockPos::new(40, 64, 1), 5));
        let seen2: BTreeSet<u64> = merged.awake.iter().copied().collect();
        assert_eq!(seen2.len(), merged.awake.len());
    }

    /// 岛的拆合：两边按原 ordinal 各自保序；拆开以后两边都新登记 ticker（ordinal 撞号），
    /// 合回来重排后每一边的运行顺序不变、新登记的排在最后、ordinal 全局唯一。
    /// 拆了马上合则逐项不变（不重排）。
    #[test]
    fn island_split_and_absorb_keep_each_side_in_order() {
        let mut table = BlockEntities::default();
        // 两个区块交错登记，运行顺序和「按区块」明显不同。
        let positions = [
            A1,
            B1,
            A2,
            B2,
            BlockPos::new(3, 64, 3),
            BlockPos::new(22, 64, 3),
        ];
        for (value, &pos) in positions.iter().enumerate() {
            table.insert(Dummy::boxed(pos, value as i32));
        }
        let wanted: BTreeSet<ChunkPos> = [CHUNK_A].into_iter().collect();
        let control_rows = table.schedule_rows();

        // 拆了马上合：逐项相同，ordinal 不变。
        let mut round_trip = table.split_off_island(&wanted).unwrap();
        assert_eq!(round_trip.next_ordinal, table.next_ordinal);
        assert!(
            round_trip
                .ordinals
                .keys()
                .all(|o| !table.ordinals.contains_key(o))
        );
        let mut merged = BlockEntities::default();
        std::mem::swap(&mut merged, &mut table);
        merged.absorb_island(std::mem::take(&mut round_trip));
        assert_eq!(merged.schedule_rows(), control_rows);
        let mut ordinals: Vec<u64> = merged.ordinals.keys().copied().collect();
        ordinals.sort_unstable();
        assert_eq!(ordinals, (0..6).collect::<Vec<u64>>(), "拆了马上合不重排");

        // 拆开以后两边都登记新的 ticker：ordinal 撞号，合回来重排。
        let mut island = merged.split_off_island(&wanted).unwrap();
        // 新表的槽位压紧之后，位置表要指向新的下标（改坏确认：原来的单元拆分漏了这一步）。
        let consistent = |table: &BlockEntities| {
            table.positions.iter().all(|(pos, &index)| {
                table
                    .slots
                    .get(index)
                    .copied()
                    .flatten()
                    .is_some_and(|ticker| ticker.pos == *pos)
            })
        };
        assert!(consistent(&island) && consistent(&merged));
        assert_eq!(island.positions.len(), 3);
        merged.insert(Dummy::boxed(BlockPos::new(23, 64, 4), 10));
        island.insert(Dummy::boxed(BlockPos::new(4, 64, 4), 11));
        let rest_order = ticker_order(&mut merged);
        let island_order = ticker_order(&mut island);
        assert_eq!(
            rest_order.iter().map(|row| row.1).collect::<Vec<_>>(),
            [1, 3, 5, 10]
        );
        assert_eq!(
            island_order.iter().map(|row| row.1).collect::<Vec<_>>(),
            [0, 2, 4, 11]
        );
        merged.absorb_island(island);
        let order: Vec<i32> = ticker_order(&mut merged).iter().map(|row| row.1).collect();
        // 原来的六个按原顺序，两边新登记的在后面（同一个 ordinal 时吸收方在前）。
        assert_eq!(order, [0, 1, 2, 3, 4, 5, 10, 11]);
        let unique: BTreeSet<u64> = merged.ordinals.keys().copied().collect();
        assert_eq!(unique.len(), 8);
        merged.insert(Dummy::boxed(BlockPos::new(5, 64, 5), 12));
        assert_eq!(
            ticker_order(&mut merged).last().map(|row| row.1),
            Some(12),
            "合并后新登记的仍排在最后"
        );
    }

    /// 拆开以后两边在 tick 之外各登记一个 ticker（还在 `due` 里、没跑过一刻），马上合并：
    /// ordinal 撞号要重排，`due` 里的号跟着换，不能因为 `due` 非空就拒绝（运行时拆合发生在
    /// 收包阶段，玩家刚放下的漏斗就是这种状态）。
    ///
    /// Both sides register a ticker outside a tick after a split (still in
    /// `due`, never ticked) and merge at once: the ordinals collide and are
    /// renumbered, `due` follows, and a non-empty `due` is not refused (a run-time
    /// merge in the inbound phase sees a freshly placed hopper in this state).
    #[test]
    fn island_absorb_renumbers_tickers_registered_outside_a_tick() {
        let mut table = BlockEntities::default();
        for (value, &pos) in [A1, B1, A2, B2].iter().enumerate() {
            table.insert(Dummy::boxed(pos, value as i32));
        }
        let _ = ticker_order(&mut table);
        let wanted: BTreeSet<ChunkPos> = [CHUNK_A].into_iter().collect();
        let mut island = table.split_off_island(&wanted).unwrap();
        table.insert(Dummy::boxed(BlockPos::new(23, 64, 4), 10));
        island.insert(Dummy::boxed(BlockPos::new(4, 64, 4), 11));
        assert!(!table.due.is_empty() && !island.due.is_empty());
        table.absorb_island(island);
        assert!(
            table
                .due
                .iter()
                .all(|ordinal| table.ordinals.contains_key(ordinal)),
            "due 里的号都换成了新号"
        );
        let order: Vec<i32> = ticker_order(&mut table).iter().map(|row| row.1).collect();
        assert_eq!(order, [0, 1, 2, 3, 10, 11]);
    }

    /// 卸载一个区块（内容搬走、槽位等下一次 begin_tick 回收）之后、下一次 begin_tick 之前
    /// 拆岛，等着回收的槽位跟着区块走：区块再交付回来、同一格放回实体时复用原来的槽位和
    /// ordinal，并回去以后的运行顺序和从没卸载、拆分过一样。改坏确认：拆分时不看卸载留下的
    /// 槽位（只走 `by_chunk`），顺序变成 B 在前。
    ///
    /// An island split right after unloading a chunk (content moved out, the
    /// slots waiting for the next begin_tick) carries those slots along: when
    /// the chunk comes back the cells reuse their slots and ordinals, and after
    /// merging back the run order is as if nothing happened. Break-it: walking
    /// only `by_chunk` leaves the slots behind and B runs first.
    #[test]
    fn an_island_split_right_after_unloading_carries_the_waiting_slots() {
        let mut table = BlockEntities::default();
        for (value, &pos) in [A1, B1, A2, B2].iter().enumerate() {
            table.insert(Dummy::boxed(pos, value as i32));
        }
        let _ = ticker_order(&mut table);
        let boxed = table.take_chunk(CHUNK_A).unwrap();
        let wanted: BTreeSet<ChunkPos> = [CHUNK_A].into_iter().collect();
        let mut island = table.split_off_island(&wanted).unwrap();
        island.insert_chunk(boxed);
        table.absorb_island(island);
        let order: Vec<i32> = ticker_order(&mut table).iter().map(|row| row.1).collect();
        assert_eq!(order, [0, 1, 2, 3]);
    }

    fn ticker_order(entities: &mut BlockEntities) -> Vec<(BlockPos, i32)> {
        entities.begin_tick(0);
        let mut order = Vec::new();
        while let Some((pos, id)) = entities.next_ticker() {
            let entity = entities.take(pos, id).unwrap();
            order.push((pos, entity.as_any().downcast_ref::<Dummy>().unwrap().value));
            entities.put(pos, id, entity);
        }
        entities.end_tick();
        order
    }

    fn event(x: i32, param_b: i32) -> BlockEvent {
        BlockEvent {
            pos: BlockPos::new(x, 64, 0),
            block: 1,
            param_a: 0,
            param_b,
        }
    }

    #[test]
    fn block_events_keep_order_and_skip_queued_duplicates() {
        let mut events = BlockEvents::default();
        events.push(event(1, 0));
        events.push(event(2, 0));
        events.push(event(1, 0));
        // 参数不同就是另一项。
        // Different parameters make a different event.
        events.push(event(1, 3));

        assert_eq!(events.pop(), Some(event(1, 0)));
        // 出队以后同一项可以再排进来，排在最后。
        // Once popped, the same event can be queued again, at the back.
        events.push(event(1, 0));
        assert_eq!(events.pop(), Some(event(2, 0)));
        assert_eq!(events.pop(), Some(event(1, 3)));
        assert_eq!(events.pop(), Some(event(1, 0)));
        assert_eq!(events.pop(), None);
    }

    /// 改坏确认的对照组：拆合不能把排队顺序变成「按区块再按位置」。
    #[test]
    fn block_events_split_and_absorb_keep_the_queue_order() {
        let at = |x: i32, param_b: i32| BlockEvent {
            pos: BlockPos::new(x, 2, 3),
            block: 7,
            param_a: 1,
            param_b,
        };
        // 两个区块的事件交错，队列顺序和按区块顺序明显不同。
        let all = [
            at(20, 1),
            at(1, 2),
            at(21, 3),
            at(2, 4),
            at(22, 5),
            at(3, 6),
        ];
        let mut reference = BlockEvents::default();
        let mut split = BlockEvents::default();
        for &event in &all {
            reference.push(event);
            split.push(event);
        }
        let wanted: BTreeSet<ChunkPos> = [ChunkPos::new(0, 0)].into_iter().collect();
        let unit = split.split_off(&wanted);
        // 拆出去的只剩 0 号区块，顺序仍是原队列里这三条的相对顺序。
        assert!(unit.chunk_has_queued(ChunkPos::new(0, 0)));
        assert!(!unit.chunk_has_queued(ChunkPos::new(1, 0)));
        assert!(split.chunk_has_queued(ChunkPos::new(1, 0)));
        assert!(!split.chunk_has_queued(ChunkPos::new(0, 0)));
        let mut unit_events = Vec::new();
        let mut unit = unit;
        while let Some(event) = unit.pop() {
            unit_events.push(event);
        }
        assert_eq!(unit_events, [at(1, 2), at(2, 4), at(3, 6)]);

        // 原样合并：整条队列逐条等于参照，不是「先一个区块再另一个」。
        // 上面那次已经把 0 号区块拆空了，重新造一份。
        let mut fresh = BlockEvents::default();
        for &event in &all {
            fresh.push(event);
        }
        let mut split = fresh;
        unit = split.split_off(&wanted);
        split.absorb(unit);
        let mut got = Vec::new();
        while let Some(event) = split.pop() {
            got.push(event);
        }
        let mut expected = Vec::new();
        while let Some(event) = reference.pop() {
            expected.push(event);
        }
        assert_eq!(got, expected);
        // 对照组：按区块再按位置排出来的顺序确实不同。
        let mut chunked = expected.clone();
        chunked.sort_by_key(|event| (event.pos.chunk(), event.pos));
        assert_ne!(got, chunked);
    }

    #[test]
    fn block_events_track_touched_chunks_once_per_tick() {
        let mut events = BlockEvents::default();
        events.push(event(1, 0));
        events.push(event(17, 1));
        events.push(event(2, 2));
        assert_eq!(
            events.drain_touched_chunks(),
            [ChunkPos::new(0, 0), ChunkPos::new(1, 0)]
        );
        assert!(events.drain_touched_chunks().is_empty());
        // 重复入队不记，出队也不记。
        events.push(event(1, 0));
        let _ = events.pop();
        assert!(events.drain_touched_chunks().is_empty());
    }

    #[test]
    fn taking_a_chunk_leaves_no_trace_and_keeps_other_chunks() {
        let mut entities = BlockEntities::default();
        entities.insert(Dummy::boxed(A1, 1));
        entities.insert(Dummy::boxed(B1, 2));
        entities.insert(Dummy::boxed(A2, 3));
        entities.insert(Dummy::boxed(B2, 4));

        let boxed = entities.take_chunk(CHUNK_A).unwrap();
        assert!(format!("{boxed:?}").contains("ChunkBlockEntities"));
        assert!(!entities.contains(A1));
        assert!(!entities.contains(A2));
        assert!(entities.get::<Dummy>(A1).is_none());
        assert!(entities.get::<Dummy>(A2).is_none());
        assert_eq!(entities.get::<Dummy>(B1).unwrap().value, 2);
        assert_eq!(entities.get::<Dummy>(B2).unwrap().value, 4);
        // 别的区块的运行顺序一点没变。槽位按官方留到下一次 begin_tick 回收。
        assert_eq!(ticker_order(&mut entities), [(B1, 2), (B2, 4)]);

        // 取出再放回：内容和查询都回来了。
        entities.insert_chunk(boxed);
        assert_eq!(entities.get::<Dummy>(A1).unwrap().value, 1);
        assert_eq!(entities.get::<Dummy>(A2).unwrap().value, 3);
        assert!(entities.contains(A1));
    }

    #[test]
    fn taking_and_putting_back_keeps_other_chunks_ticking_order() {
        let mut untouched = BlockEntities::default();
        let mut moved = BlockEntities::default();
        for &(pos, value) in &[(A1, 1), (B1, 2), (A2, 3), (B2, 4)] {
            untouched.insert(Dummy::boxed(pos, value));
            moved.insert(Dummy::boxed(pos, value));
        }
        let boxed = moved.take_chunk(CHUNK_A).unwrap();
        moved.insert_chunk(boxed);

        // 取出走的是现有 remove：槽位留着，insert 复用它，运行顺序也和没搬过完全一样。
        assert_eq!(
            ticker_order(&mut untouched),
            [(A1, 1), (B1, 2), (A2, 3), (B2, 4)]
        );
        assert_eq!(
            ticker_order(&mut moved),
            [(A1, 1), (B1, 2), (A2, 3), (B2, 4)]
        );
    }

    #[test]
    fn a_box_moves_into_a_new_table() {
        let mut source = BlockEntities::default();
        source.insert(Dummy::boxed(A1, 7));
        source.insert(Dummy::boxed(B1, 8));
        let boxed = source.take_chunk(CHUNK_A).unwrap();

        let mut target = BlockEntities::default();
        target.insert(Dummy::boxed(A2, 9));
        target.insert_chunk(boxed);
        assert_eq!(target.get::<Dummy>(A1).unwrap().value, 7);
        assert_eq!(target.get::<Dummy>(A2).unwrap().value, 9);
        assert_eq!(ticker_order(&mut target), [(A2, 9), (A1, 7)]);
        // 源表里只剩别的区块。
        assert_eq!(ticker_order(&mut source), [(B1, 8)]);
    }

    /// 只读查询和 `take_chunk` 用的是同一个前提，tick 中途问一次就能整批不动。
    #[test]
    fn the_ready_query_tracks_a_mid_tick_table() {
        let mut entities = BlockEntities::default();
        entities.insert(Dummy::boxed(A1, 1));
        assert!(entities.ready_to_move_chunks());

        entities.begin_tick(0);
        assert!(!entities.ready_to_move_chunks());
        assert!(entities.next_ticker().is_some());
        assert!(!entities.ready_to_move_chunks());
        entities.end_tick();
        assert!(entities.ready_to_move_chunks());

        let (id, entity) = entities.take_at(A1).unwrap();
        assert!(!entities.ready_to_move_chunks());
        entities.put(A1, id, entity);
        assert!(entities.ready_to_move_chunks());

        let (_id, _entity) = entities.take_at(A1).unwrap();
        assert!(entities.remove(A1).is_none());
        assert!(!entities.ready_to_move_chunks());
        assert!(entities.take_chunk(CHUNK_A).is_err());
    }

    #[test]
    fn taking_a_chunk_is_busy_mid_tick() {
        let mut entities = BlockEntities::default();
        entities.insert(Dummy::boxed(A1, 1));
        entities.begin_tick(0);
        assert!(matches!(entities.take_chunk(CHUNK_A), Err(Busy)));
        entities.end_tick();
        assert!(entities.take_chunk(CHUNK_A).is_ok());

        // 拿出去还没放回也算 tick 中途。
        entities.insert(Dummy::boxed(A2, 2));
        let (pos, id, entity) = {
            let (id, entity) = entities.take_at(A2).unwrap();
            (A2, id, entity)
        };
        assert!(matches!(entities.take_chunk(CHUNK_A), Err(Busy)));
        entities.put(pos, id, entity);
        assert!(entities.take_chunk(CHUNK_A).is_ok());

        // 拿出去时被删掉，残留的登记也要挡住（这时 taken 和 removed_while_taken 都有条目）。
        entities.insert(Dummy::boxed(A2, 3));
        let (_id, _entity) = entities.take_at(A2).unwrap();
        assert!(entities.remove(A2).is_none());
        assert!(matches!(entities.take_chunk(CHUNK_A), Err(Busy)));
    }

    /// 「旧盒子摸到、新盒子没盖住」的那一圈，两条路（逐个列圈、在表里筛）都和
    /// 逐个区块按定义算的一致。
    #[test]
    fn lost_chunks_is_the_ring_the_new_box_does_not_cover() {
        let boxes = [
            BlockBox {
                min_x: -20,
                max_x: 30,
                min_z: -5,
                max_z: 7,
            },
            BlockBox {
                min_x: 0,
                max_x: 16,
                min_z: 0,
                max_z: 16,
            },
            BlockBox {
                min_x: 1,
                max_x: 15,
                min_z: -33,
                max_z: 2,
            },
            BlockBox {
                min_x: 5,
                max_x: 5,
                min_z: 0,
                max_z: 9,
            },
            BlockBox {
                min_x: -64,
                max_x: 64,
                min_z: -64,
                max_z: 64,
            },
            BlockBox {
                min_x: 100,
                max_x: 140,
                min_z: 100,
                max_z: 110,
            },
        ];
        let mut table: HashMap<ChunkPos, ()> = HashMap::new();
        for x in -12..14 {
            for z in -12..14 {
                table.insert(ChunkPos::new(x, z), ());
            }
        }
        for old in boxes {
            for new in boxes {
                let mut expected: Vec<ChunkPos> = table
                    .keys()
                    .copied()
                    .filter(|&chunk| old.touches_chunk(chunk) && !new.covers_chunk(chunk))
                    .collect();
                expected.sort_unstable();
                let ring = Ring::new(old, new);
                let mut listed = ring.chunks();
                listed.sort_unstable();
                assert_eq!(listed, expected, "ring: old {old:?} new {new:?}");
                assert_eq!(
                    ring.len(),
                    expected.len() as i128,
                    "len: old {old:?} new {new:?}"
                );
                let mut picked = lost_chunks(old, new, &table);
                picked.sort_unstable();
                assert_eq!(picked, expected, "table: old {old:?} new {new:?}");
                let small: HashMap<ChunkPos, ()> = [(ChunkPos::new(0, 0), ())].into();
                let mut filtered = lost_chunks(old, new, &small);
                filtered.sort_unstable();
                let want: Vec<ChunkPos> = expected
                    .iter()
                    .copied()
                    .filter(|c| *c == ChunkPos::new(0, 0))
                    .collect();
                filtered.retain(|c| small.contains_key(c));
                assert_eq!(filtered, want, "small table: old {old:?} new {new:?}");
            }
        }
    }

    /// 盒子六千万格宽时圈的大小不溢出，圈太大就退回在表里筛。
    #[test]
    fn a_huge_border_ring_falls_back_to_the_table() {
        let max = 29_999_984;
        let old = BlockBox {
            min_x: -max,
            max_x: max,
            min_z: -max,
            max_z: max,
        };
        let new = BlockBox {
            min_x: -10,
            max_x: 10,
            min_z: -10,
            max_z: 10,
        };
        let table: HashMap<ChunkPos, ()> =
            [(ChunkPos::new(0, 0), ()), (ChunkPos::new(5, 5), ())].into();
        let mut got = lost_chunks(old, new, &table);
        got.sort_unstable();
        assert_eq!(got, vec![ChunkPos::new(0, 0), ChunkPos::new(5, 5)]);
        assert!(Ring::new(old, new).len() > 10_000_000);
    }

    /// 边界缩到一个睡着的实体外面：数值停在上一刻，转醒，之后边界外不再排日程。
    #[test]
    fn leaving_the_border_pauses_a_sleeping_entity() {
        #[derive(Debug)]
        struct Clock {
            pos: BlockPos,
            since: Option<i64>,
            materialized: Vec<i64>,
        }
        impl BlockEntity for Clock {
            fn pos(&self) -> BlockPos {
                self.pos
            }
            fn tick(&mut self, _world: &mut World) {}
            fn as_any(&self) -> &dyn Any {
                self
            }
            fn as_any_mut(&mut self) -> &mut dyn Any {
                self
            }
            fn write_additional(&self) -> Result<Vec<(String, Tag)>, crate::archive::Error> {
                Ok(Vec::new())
            }
            fn materialize(&mut self, tick: i64) {
                if self.since.take().is_some() {
                    self.materialized.push(tick);
                }
            }
            fn resleep(&mut self, since: i64, _wake_at: i64) {
                self.since = Some(since);
            }
        }
        let inside = BlockPos::new(3, 64, 3);
        let outside = BlockPos::new(40, 64, 3);
        let mut table = BlockEntities::default();
        for pos in [inside, outside] {
            table.insert(Box::new(Clock {
                pos,
                since: Some(0),
                materialized: Vec::new(),
            }));
        }
        let wide = BlockBox {
            min_x: -100,
            max_x: 100,
            min_z: -100,
            max_z: 100,
        };
        set_block_entity_clock(5);
        table.sync_border(wide);
        table.begin_tick(5);
        while table.next_ticker().is_some() {}
        table.schedule_wake(inside, Some(50));
        table.schedule_wake(outside, Some(50));
        table.end_tick();

        // 第 10 刻边界缩到 x < 16：只有 `outside` 出界。
        set_block_entity_clock(10);
        let narrow = BlockBox {
            min_x: -16,
            max_x: 16,
            min_z: -16,
            max_z: 16,
        };
        table.sync_border(narrow);
        let clock = |table: &BlockEntities, pos| {
            table
                .entities
                .get(&pos)
                .and_then(|s| s.entity.as_any().downcast_ref::<Clock>())
                .map(|c| c.materialized.clone())
        };
        assert_eq!(
            clock(&table, outside),
            Some(vec![9]),
            "出界的实体停在上一刻"
        );
        assert_eq!(clock(&table, inside), Some(vec![]), "界内的实体接着睡");
        table.begin_tick(10);
        let mut due = Vec::new();
        while let Some((pos, _)) = table.next_ticker() {
            due.push(pos);
        }
        table.end_tick();
        assert_eq!(due, vec![outside], "出界的实体醒着，由调用方按边界跳过");
    }
}

/// 上一次的盒子摸到、这一次的盒子没有完全盖住的区块：离开边界的格子只可能在这些区块里。
///
/// 那一圈比表里有方块实体的区块还多时，改为在表里的区块里筛，开销取两者较小的那个。
fn lost_chunks<V>(old: BlockBox, new: BlockBox, table: &HashMap<ChunkPos, V>) -> Vec<ChunkPos> {
    let ring = Ring::new(old, new);
    if ring.len() > table.len() as i128 {
        return table
            .keys()
            .copied()
            .filter(|chunk| ring.contains(*chunk))
            .collect();
    }
    ring.chunks()
}

/// 区块坐标上的一圈：外框是旧盒子摸到的区块，挖掉新盒子完全盖住的区块。都是闭区间。
#[derive(Debug, Clone, Copy)]
struct Ring {
    outer: Option<(i64, i64, i64, i64)>,
    inner: (i64, i64, i64, i64),
}

impl Ring {
    fn new(old: BlockBox, new: BlockBox) -> Self {
        // 方块坐标换成区块坐标：摸到的区块是 [floor(min/16), floor((max-1)/16)]，
        // 完全盖住的区块是 [ceil(min/16), floor(max/16) - 1]。
        let outer = (!old.is_empty()).then(|| {
            (
                old.min_x.div_euclid(16),
                (old.max_x - 1).div_euclid(16),
                old.min_z.div_euclid(16),
                (old.max_z - 1).div_euclid(16),
            )
        });
        let inner = (
            -((-new.min_x).div_euclid(16)),
            new.max_x.div_euclid(16) - 1,
            -((-new.min_z).div_euclid(16)),
            new.max_z.div_euclid(16) - 1,
        );
        Self { outer, inner }
    }

    fn contains(self, chunk: ChunkPos) -> bool {
        let Some((ox0, ox1, oz0, oz1)) = self.outer else {
            return false;
        };
        let (x, z) = (i64::from(chunk.x), i64::from(chunk.z));
        let (ix0, ix1, iz0, iz1) = self.inner;
        x >= ox0
            && x <= ox1
            && z >= oz0
            && z <= oz1
            && !(x >= ix0 && x <= ix1 && z >= iz0 && z <= iz1)
    }

    /// 圈里的区块数。用 `i128`：盒子可以有六千万格宽。
    fn len(self) -> i128 {
        let Some((ox0, ox1, oz0, oz1)) = self.outer else {
            return 0;
        };
        let (ix0, ix1, iz0, iz1) = self.inner;
        let span = |a: i64, b: i64| i128::from(b.saturating_sub(a).saturating_add(1).max(0));
        span(ox0, ox1) * span(oz0, oz1)
            - span(ox0.max(ix0), ox1.min(ix1)) * span(oz0.max(iz0), oz1.min(iz1))
    }

    /// 逐个列出圈里的区块。调用方保证圈不比表大，所以只在圈小时用。
    fn chunks(self) -> Vec<ChunkPos> {
        let Some((ox0, ox1, oz0, oz1)) = self.outer else {
            return Vec::new();
        };
        let (ix0, ix1, iz0, iz1) = self.inner;
        let mut out = Vec::new();
        for z in oz0..=oz1 {
            let Ok(chunk_z) = i32::try_from(z) else {
                continue;
            };
            let mut push = |x: i64| {
                if let Ok(chunk_x) = i32::try_from(x) {
                    out.push(ChunkPos::new(chunk_x, chunk_z));
                }
            };
            if z >= iz0 && z <= iz1 && ix0 <= ix1 {
                for x in ox0..=ox1.min(ix0 - 1) {
                    push(x);
                }
                for x in ox0.max(ix1 + 1)..=ox1 {
                    push(x);
                }
            } else {
                for x in ox0..=ox1 {
                    push(x);
                }
            }
        }
        out
    }
}
