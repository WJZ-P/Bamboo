//! 这个 crate 和世界存储的边界。

use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    fmt,
};

use mc_bamboo_core::{
    BlockPos, ChunkPos, Hand, LightLayer,
    sign::{SignContent, SignTextSlot},
};
use mc_bamboo_data::SoundSource;
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::item::ItemStack;

use crate::{
    block_entity::{BlockEntities, BlockEntity, BlockEvent, BlockEvents, CellMap},
    container::Container,
    entity::{Entity, EntityPublic, EntityStore, EntityUid, mob::DamageSource},
    gamerules::BlockGameRules,
    hopper::HopperEntity,
    random::LevelRandom,
    shape::Aabb,
    state::{BlockState, NoteBlockInstrument},
    ticks::TickPriority,
    touched::TouchedChunks,
    world_border::BlockBox,
};

pub use crate::composter::CompostInput;

/// 堆肥桶一次加层时的交互者。 The interacting entity for a compost attempt.
#[derive(Clone, Copy)]
pub enum CompostSource {
    /// 玩家实体编号。 Player id.
    Player(EntityUid),
    /// 工作中的村民位置。 Working villager's position.
    Villager(mc_bamboo_core::Vec3),
}

/// `ComposterBlock.addLayer` 当前看到的方块和物品。
/// The current block and item for `ComposterBlock.addLayer`.
#[derive(Clone, Copy)]
pub struct CompostAttempt<'a> {
    pub pos: BlockPos,
    pub state: BlockState,
    pub source: Option<CompostSource>,
    pub input: &'a CompostInput,
}

/// 一次只读扫描内借用的逐格读函数。
/// A block reader borrowed for one read-only scan.
pub type BlockReader<'a> = &'a dyn Fn(BlockPos) -> BlockState;

/// 发射器前方一格里、可能被穿上装备的生物。
///
/// A living entity in front of a dispenser that might receive equipment.
///
/// `equipment` 的下标是组件里的 `equipment_slot`：0 主手、1 脚、2 腿、3 胸、4 头、5 副手、
/// 6 身体、7 鞍。`None` 表示这个实体没有这一格，`Some` 空物品表示格子是空的。
///
/// `equipment` is indexed by the component `equipment_slot`: 0 mainhand, 1 feet, 2 legs,
/// 3 chest, 4 head, 5 offhand, 6 body, 7 saddle. `None` means the entity has no such slot.
/// `Some` empty stack means the slot exists and is empty.
#[derive(Clone, Debug)]
pub struct EquipTarget {
    pub entity_id: i32,
    pub bounds: Aabb,
    /// `isSpectator`。
    pub spectator: bool,
    /// `minecraft:entity_type` 的注册表 ID。
    pub entity_type: i32,
    /// `AgeableMob.isBaby()`：快乐恶魂幼年不能穿 BODY 槽的挽具。
    ///
    /// `AgeableMob.isBaby()`: a baby happy ghast cannot wear a BODY harness.
    pub baby: bool,
    pub equipment: [Option<ItemStack>; 8],
}

/// 试炼刷怪笼一次玩家探测看到的一名玩家：UUID、眼睛位置和身上的不祥效果。
///
/// 效果信息在游戏层（`PlayerView` 没有它），所以 [`Level::trial_spawner_players`]
/// 负责距离筛选并给出眼睛位置；视线遮挡由方块层用 [`World::clip_visual`] 再滤一遍。
///
/// One player seen by the trial spawner's detector: its UUID, eye position and
/// ominous effects. The effect facts live in the game layer, so
/// [`Level::trial_spawner_players`] filters by distance and reports the eye
/// position; the block layer then applies the line-of-sight clip.
#[derive(Clone, Debug, Copy, PartialEq)]
pub struct TrialSpawnerPlayer {
    pub uuid: [u8; 16],
    /// 身上有 `TRIAL_OMEN`。
    pub trial_omen: bool,
    /// 身上的 `BAD_OMEN` 等级；没有时是 `None`。
    pub bad_omen_amplifier: Option<i32>,
    /// 眼睛位置，`levelEvent(3020, ...)` 用 `BlockPos::containing`。
    pub eye_position: mc_bamboo_core::Vec3,
}

/// `PlayerDetector.NO_CREATIVE_PLAYERS` 的玩家条件（视线另由方块层滤）：不是创造、不是
/// 旁观，且 `blockPosition().closerThan(pos, range)`，即脚底所在整块到 `pos` 的平方距离
/// `< range²`。官方不看玩家死没死。游戏层和对拍工具的 [`Level::trial_spawner_players`]
/// 都用它，对拍才比得到真实服务端的筛选。
///
/// The player condition of `PlayerDetector.NO_CREATIVE_PLAYERS` (line of sight is
/// applied by the block layer): neither creative nor spectator, and
/// `blockPosition().closerThan(pos, range)`, i.e. the squared distance from the feet
/// block to `pos` is `< range²`. Vanilla does not check whether the player is alive.
/// Both the game layer's and the oracle's [`Level::trial_spawner_players`] use this,
/// so the oracle exercises the real server's filter.
pub fn trial_spawner_detects(
    pos: BlockPos,
    range: f64,
    feet: mc_bamboo_core::Vec3,
    creative: bool,
    spectator: bool,
) -> bool {
    if creative || spectator {
        return false;
    }
    let block = BlockPos::containing(feet);
    let dx = i64::from(block.x) - i64::from(pos.x);
    let dy = i64::from(block.y) - i64::from(pos.y);
    let dz = i64::from(block.z) - i64::from(pos.z);
    ((dx * dx + dy * dy + dz * dz) as f64) < range * range
}

/// 一次触发的种类。
///
/// 计划刻和方块事件是设计稿 9.1 定义的两种触发；流体刻和方块实体的 ticker
/// 也按一次触发计，因为漏斗、熔炉这些机器只在这些循环里工作。
///
/// The kind of a trigger. Scheduled block ticks and block events are the two kinds
/// in §9.1; fluid ticks and block-entity tickers count as triggers too, because
/// hopper and furnace machines only run in those loops.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Trigger {
    /// 一条到期的方块计划刻。`kind` 是方块的注册表 ID。
    ScheduledTick { pos: BlockPos, kind: usize },
    /// 一条到期的流体计划刻。`kind` 是流体的注册表 ID。
    ScheduledFluidTick { pos: BlockPos, kind: i32 },
    /// 一个方块事件。`kind` 是方块的注册表 ID，参数照 `BlockEventData`。
    BlockEvent {
        pos: BlockPos,
        kind: usize,
        param_a: i32,
        param_b: i32,
    },
    /// 方块实体 ticker 的一次 tick。`kind` 是这一格方块的注册表 ID。
    BlockEntityTick { pos: BlockPos, kind: usize },
}

/// 录制包装的工作模式。缓存驱动按触发点切换，见 `cache_run::run_cached_trigger`。
///
/// `Off` 只做一次布尔判断；`Count` 只累加一个计数器，用来估计这次解释执行的工作量；
/// `Full` 才是实验和缓存录制用的完整记账。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordMode {
    Off,
    Count,
    Full,
}

/// 方块逻辑里不经过 [`Level`] 读写方法的那些事件，默认谁也不看。
///
/// `World` 在每次触发的开头结尾、读世界时间、收集对外效果、查/排计划刻时各报一次。
/// 录制实现靠它把「读集合」和「效果」补全；默认实现什么都不做，正常执行时只有一次
/// 虚调用的开销。
///
/// Events in block logic that bypass [`Level`] read/write methods. `World` reports
/// each trigger boundary, world-time read, outgoing effect and scheduled-tick
/// query/scheduling. A recording implementation uses them to complete its read set
/// and effect list; the default implementation does nothing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Observation<'a> {
    TriggerBegin(Trigger),
    TriggerEnd,
    /// 切换录制包装的记账模式。守卫/重放期间是 `Off`，试探便宜触发点时是 `Count`。
    /// 实验驱动不报这个事件，历史数字不变。
    RecordMode(RecordMode),
    /// 一次活塞音高取数。重放时照样从世界随机源取一个数、按 `scale`/`base` 算 pitch。
    PistonPitch {
        pos: BlockPos,
        sound: i32,
        source: mc_bamboo_data::SoundSource,
        volume: f32,
        scale: f32,
        base: f32,
        except_initiator: bool,
    },
    /// `World::game_time()` 被读了。
    TimeRead,
    /// `World::push_effect` 收进去的音效、世界事件等。
    Effect(&'a Effect),
    /// `has_scheduled_tick` 或 `will_tick_this_tick` 的查询结果。
    TickQuery {
        pos: BlockPos,
        kind: usize,
        will_tick_this_tick: bool,
        result: bool,
    },
    /// 新排的一个方块或流体计划刻，延迟是触发时刻起的相对刻数。
    /// `existed` 是排之前这一格这一种刻/事件是不是已经排着：
    /// `BlockTicks::schedule` 和 `BlockEvents::push` 在重复时不产生变化，
    /// 也不递增内部序号，守卫必须复核（设计稿 §3.1）。
    TickScheduled {
        pos: BlockPos,
        kind: i64,
        fluid: bool,
        delay: i32,
        priority: TickPriority,
        existed: bool,
    },
    /// 排一个方块事件之前，它是不是已经在队列里。
    BlockEventQueued {
        event: crate::block_entity::BlockEvent,
        existed: bool,
    },
    /// 方块实体 tick 开始，记下这一格本刻 tick 过。
    NoteBlockEntityTick {
        pos: BlockPos,
    },
    /// 方块实体 tick 结束后，这一格的 `PistonMoving` 状态。缓存重放时按它写回，
    /// 保留 ticker 编号与顺序；实验的 `Record` 忽略这个事件（历史数字不变）。
    PistonTickState {
        pos: BlockPos,
        moved_state: u32,
        direction: u8,
        extending: bool,
        source: bool,
        progress: u32,
        progress_o: u32,
    },
    /// 一次触发通过 `Level` 读或写了这一格。多区域 tick 第 2 步的越界统计
    /// 只用它判断「碰到的区块在不在自己单元范围内」；默认实现什么都不做。
    ChunkAccess {
        pos: BlockPos,
        write: bool,
    },
    /// 发出一次游戏事件，见 [`crate::World::game_event`]。没有监听者、提前返回的那几条路也报。
    /// 录制包装把它记成一条可重放的效果，并从这里起暂停记账，直到配对的
    /// [`Observation::GameEventDispatched`]：分发（找监听者、投递）读写的东西不是这次
    /// 触发的输入，重放时照样按当时的监听者重新分发。
    ///
    /// A game event goes out, see [`crate::World::game_event`]; the early returns with no
    /// listener report it too. The recording wrapper keeps it as a replayable effect and
    /// pauses accounting until the matching [`Observation::GameEventDispatched`]: what the
    /// dispatch reads and writes is not an input of the trigger, replay dispatches afresh.
    GameEvent {
        event: crate::game_event::GameEvent,
        source: mc_bamboo_core::Vec3,
        context: crate::game_event::dispatch::EventContext,
    },
    /// 上一条 [`Observation::GameEvent`] 分发完了。`delivered` 为真表示至少有一个监听者
    /// 在范围里、事件投递了出去：监听者被改的状态没有可重放的表示，重放再投递一次就会生效
    /// 两次，录制包装把这次触发作废。
    ///
    /// The dispatch of the last [`Observation::GameEvent`] finished. `delivered` means at least
    /// one listener was in range; its changed state has no replayable form and a replay would
    /// deliver a second time, so the recording wrapper drops the trigger.
    GameEventDispatched {
        delivered: bool,
    },
}

/// 方块状态装不下、跟着位置走的世界数据：方块实体、方块事件、红石记忆。
///
/// 每个方法是一次具体的读或写，位置当参数传进来。方块逻辑只能通过这些方法碰这三样东西：
/// 以后它们按区块存放，或者外面套一层记录读写的实现时，这里的签名都不用改。
///
/// 用整张表存这三样东西的世界实现 [`LevelTables`] 就自动得到这个 trait；按区块存、
/// 或者要录制读写的实现者直接实现这个 trait，不必交出一整张表的引用。
///
/// World data that block states cannot hold: block entities, block events and redstone
/// memory. Every method is one concrete read or write, with the position passed in.
/// A world backed by whole tables implements [`LevelTables`]; an implementation that
/// splits state by chunk, or records reads and writes, implements this trait directly.
pub trait LevelSideState {
    /// 当前世界的工作站配方。
    /// The workstations' recipe tables in this world.
    fn recipes(&self) -> &mc_bamboo_recipes::RecipeSource {
        &mc_bamboo_recipes::RecipeSource::CORE
    }

    // 红石记忆：每个方法对应 `RedstoneMemory` 上的一个操作。
    fn comparator_output(&self, pos: BlockPos) -> i32;
    fn set_comparator_output(&mut self, pos: BlockPos, signal: i32);
    fn last_bookshelf_slot(&self, pos: BlockPos) -> Option<usize>;
    fn set_last_bookshelf_slot(&mut self, pos: BlockPos, slot: usize);
    fn is_jukebox_playing(&self, pos: BlockPos) -> bool;
    fn set_jukebox_playing(&mut self, pos: BlockPos, playing: bool);
    /// 在放的唱片机和各自的 `ticksSinceSongStarted`，按位置排好。
    ///
    /// Playing jukeboxes with their `ticksSinceSongStarted`, sorted by position.
    fn playing_jukeboxes(&self) -> Vec<(BlockPos, i64)>;
    /// 写一台在放的唱片机的 `ticksSinceSongStarted`。
    ///
    /// Write a playing jukebox's `ticksSinceSongStarted`.
    fn set_jukebox_ticks(&mut self, pos: BlockPos, ticks: i64);
    /// `TestBlockEntity.isPowered`。 / `TestBlockEntity.isPowered`.
    fn is_test_block_powered(&self, pos: BlockPos) -> bool;
    fn set_test_block_powered(&mut self, pos: BlockPos, powered: bool);
    /// `TestBlockEntity.hasTriggered`：不存盘。 / `TestBlockEntity.hasTriggered`, not saved.
    fn is_test_block_triggered(&self, pos: BlockPos) -> bool;
    fn set_test_block_triggered(&mut self, pos: BlockPos, triggered: bool);
    fn crafter_disabled(&self, pos: BlockPos) -> u16;
    fn set_crafter_disabled(&mut self, pos: BlockPos, mask: u16);
    fn set_crafter_crafting(&mut self, pos: BlockPos, remaining: i32);
    /// 全部还在倒数的合成器倒计时，按位置排序。
    fn crafter_crafting(&self) -> Vec<(BlockPos, i32)>;
    /// 这一格合成器还剩几刻，没有记录是 0。
    fn crafter_crafting_at(&self, pos: BlockPos) -> i32;
    fn forget_block_entity_memory(&mut self, pos: BlockPos);
    fn set_pending_lectern(&mut self, facts: LecternFacts);
    fn take_pending_lectern(&mut self) -> Option<LecternFacts>;
    fn set_lectern(&mut self, pos: BlockPos, facts: LecternFacts);
    fn lectern(&self, pos: BlockPos) -> Option<LecternFacts>;
    fn clear_lectern(&mut self, pos: BlockPos);
    fn forget_torch_toggles_before(&mut self, when: i64);
    fn record_torch_toggle(&mut self, pos: BlockPos, when: i64);
    fn torch_toggle_count(&self, pos: BlockPos) -> usize;

    // 方块事件。
    /// 这一条方块事件是不是已经在队列里（`BlockEvents::queued`）。
    fn block_event_queued(&self, _event: BlockEvent) -> bool {
        false
    }
    fn push_block_event(&mut self, event: BlockEvent);
    fn pop_block_event(&mut self) -> Option<BlockEvent>;
    /// 一轮方块事件结束后，按原顺序放回那些所在区块不能 tick 的事件。
    /// 默认逐个走 [`LevelSideState::push_block_event`]，和官方 `LinkedHashSet.addAll` 一样
    /// 由实现者负责查重；用整张表的实现转发到 [`BlockEvents::reschedule`]。
    fn reschedule_block_events(&mut self, events: Vec<BlockEvent>) {
        for event in events {
            self.push_block_event(event);
        }
    }

    // 方块实体和它们的 ticker。
    fn block_entity_dyn(&self, pos: BlockPos) -> Option<&dyn BlockEntity>;
    /// 一次 tick 跑完后，按实体自己的公式算下一次到点时刻；休眠被关掉时返回 `None`。
    fn block_entity_sleep_from(&mut self, pos: BlockPos, now: i64) -> Option<i64>;
    /// 休眠是否启用（差分测试会关掉）。
    fn block_entity_sleep_enabled(&self) -> bool;
    fn has_block_entity(&self, pos: BlockPos) -> bool;
    fn insert_block_entity(&mut self, entity: Box<dyn BlockEntity>);
    fn remove_block_entity(&mut self, pos: BlockPos) -> Option<Box<dyn BlockEntity>>;
    fn take_block_entity_at(&mut self, pos: BlockPos) -> Option<(u64, Box<dyn BlockEntity>)>;
    fn take_block_entity(&mut self, pos: BlockPos, id: u64) -> Option<Box<dyn BlockEntity>>;
    fn put_block_entity(&mut self, pos: BlockPos, id: u64, entity: Box<dyn BlockEntity>);
    fn is_block_entity_taken(&self, pos: BlockPos) -> bool;
    fn wake_block_entity(&mut self, pos: BlockPos);
    fn schedule_block_entity_wake(&mut self, pos: BlockPos, wake_at: Option<i64>);
    fn set_chunk_block_entity_ticking(&mut self, chunk: ChunkPos, ticks: bool);
    /// 把这一刻世界边界的方块盒交给方块实体表，离开边界的睡眠实体暂停，见
    /// [`BlockEntities::sync_border`]。
    fn sync_block_entity_border(&mut self, border: BlockBox);
    /// 这一岛的游戏事件监听者登记表。没有登记表的世界（世界生成、压测）返回 `None`，
    /// 游戏事件在那里不投递。
    fn game_event_listeners(&self) -> Option<&crate::game_event::registry::GameEventListeners> {
        None
    }
    /// 见 [`LevelSideState::game_event_listeners`]。
    fn game_event_listeners_mut(
        &mut self,
    ) -> Option<&mut crate::game_event::registry::GameEventListeners> {
        None
    }

    /// 这一格的方块或容器内容变了：叫醒关注它的睡眠条目，见 [`BlockEntities::notify_cell`]。
    /// 默认什么都不做（没有休眠的世界）。
    fn notify_block_entity_cell(&mut self, _pos: BlockPos) {}
    /// 世界里有没有任何睡着的条目登记了关注格子。没有时写入口直接跳过通知。
    fn has_any_block_entity_watchers(&self) -> bool {
        false
    }
    /// 这一格有没有别的睡眠条目关注它。方块实体自己 tick 改了物品时要查。
    fn has_block_entity_watchers(&self, _pos: BlockPos) -> bool {
        false
    }
    /// 有实体在这个盒子里出现、移动或换了物品，见 [`BlockEntities::notify_box`]。
    fn notify_block_entity_box(&mut self, _area: Aabb) {}
    /// 睡眠条目关注的 16³ 段变过时交出现在的集合，见 [`BlockEntities::take_watched_sections`]。
    fn take_block_entity_watched_sections(
        &mut self,
    ) -> Option<std::collections::HashSet<(i32, i32, i32)>> {
        None
    }
    fn begin_block_entity_tick(&mut self, now: i64);
    fn next_block_entity_ticker(&mut self) -> Option<(BlockPos, u64)>;
    fn end_block_entity_tick(&mut self);
}

/// 用一整张表存方块实体、方块事件和红石记忆的世界。
///
/// 实现它就自动得到 [`LevelSideState`]。这五个方法只有存储实现者能碰到：
/// [`Level`] 不把它当父 trait，方块逻辑拿到的 `&mut dyn Level` 够不着整张表。
///
/// A world that stores these three kinds of state in whole tables. Implementing this
/// trait provides [`LevelSideState`]. [`Level`] does not require it, so block logic
/// holding a `&mut dyn Level` cannot reach the tables.
pub trait LevelTables {
    fn block_entities_table(&self) -> &BlockEntities;
    fn block_entities_table_mut(&mut self) -> &mut BlockEntities;
    fn block_events_table(&self) -> &BlockEvents;
    fn block_events_table_mut(&mut self) -> &mut BlockEvents;
    fn redstone_table(&self) -> &RedstoneMemory;
    fn redstone_table_mut(&mut self) -> &mut RedstoneMemory;
    /// 游戏层记「这个区块的持久化内容可能改了」。默认什么都不做，
    /// `LevelSideState` 的 blanket impl 在每个带位置的写方法上调它。
    /// 宁多勿少：多存一次没有错，漏存一次才是错。
    /// Game layer hook: mark a chunk as possibly changed. Called from every
    /// positional write in the blanket impl; over-marking is harmless.
    fn mark_chunk_dirty(&mut self, _pos: ChunkPos) {}
    /// 见 [`LevelSideState::game_event_listeners`]。
    fn game_event_listeners(&self) -> Option<&crate::game_event::registry::GameEventListeners> {
        None
    }
    /// 见 [`LevelSideState::game_event_listeners`]。
    fn game_event_listeners_mut(
        &mut self,
    ) -> Option<&mut crate::game_event::registry::GameEventListeners> {
        None
    }
}

impl<T: LevelTables + ?Sized> LevelSideState for T {
    fn recipes(&self) -> &mc_bamboo_recipes::RecipeSource {
        self.block_entities_table().recipes()
    }
    fn comparator_output(&self, pos: BlockPos) -> i32 {
        self.redstone_table().comparator_output(pos)
    }

    fn set_comparator_output(&mut self, pos: BlockPos, signal: i32) {
        self.mark_chunk_dirty(pos.chunk());
        self.redstone_table_mut().set_comparator_output(pos, signal);
    }

    fn last_bookshelf_slot(&self, pos: BlockPos) -> Option<usize> {
        self.redstone_table().last_bookshelf_slot(pos)
    }

    fn set_last_bookshelf_slot(&mut self, pos: BlockPos, slot: usize) {
        self.mark_chunk_dirty(pos.chunk());
        self.redstone_table_mut().set_last_bookshelf_slot(pos, slot);
    }

    fn is_jukebox_playing(&self, pos: BlockPos) -> bool {
        self.redstone_table().is_jukebox_playing(pos)
    }

    fn set_jukebox_playing(&mut self, pos: BlockPos, playing: bool) {
        self.mark_chunk_dirty(pos.chunk());
        self.redstone_table_mut().set_jukebox_playing(pos, playing);
    }

    fn playing_jukeboxes(&self) -> Vec<(BlockPos, i64)> {
        self.redstone_table().playing_jukeboxes()
    }

    fn set_jukebox_ticks(&mut self, pos: BlockPos, ticks: i64) {
        self.mark_chunk_dirty(pos.chunk());
        self.redstone_table_mut().set_jukebox_ticks(pos, ticks);
    }

    fn is_test_block_powered(&self, pos: BlockPos) -> bool {
        self.redstone_table().is_test_block_powered(pos)
    }

    fn set_test_block_powered(&mut self, pos: BlockPos, powered: bool) {
        self.mark_chunk_dirty(pos.chunk());
        self.redstone_table_mut()
            .set_test_block_powered(pos, powered);
    }

    fn is_test_block_triggered(&self, pos: BlockPos) -> bool {
        self.redstone_table().is_test_block_triggered(pos)
    }

    fn set_test_block_triggered(&mut self, pos: BlockPos, triggered: bool) {
        self.redstone_table_mut()
            .set_test_block_triggered(pos, triggered);
    }

    fn crafter_disabled(&self, pos: BlockPos) -> u16 {
        self.redstone_table().crafter_disabled(pos)
    }

    fn set_crafter_disabled(&mut self, pos: BlockPos, mask: u16) {
        self.mark_chunk_dirty(pos.chunk());
        self.redstone_table_mut().set_crafter_disabled(pos, mask);
    }

    fn set_crafter_crafting(&mut self, pos: BlockPos, remaining: i32) {
        self.mark_chunk_dirty(pos.chunk());
        self.redstone_table_mut()
            .set_crafter_crafting(pos, remaining);
    }

    fn crafter_crafting(&self) -> Vec<(BlockPos, i32)> {
        self.redstone_table().crafter_crafting()
    }

    fn crafter_crafting_at(&self, pos: BlockPos) -> i32 {
        self.redstone_table().crafter_crafting_at(pos)
    }

    fn forget_block_entity_memory(&mut self, pos: BlockPos) {
        self.mark_chunk_dirty(pos.chunk());
        self.redstone_table_mut().forget_block_entity(pos);
    }

    fn set_pending_lectern(&mut self, facts: LecternFacts) {
        self.redstone_table_mut().set_pending_lectern(facts);
    }

    fn take_pending_lectern(&mut self) -> Option<LecternFacts> {
        self.redstone_table_mut().take_pending_lectern()
    }

    fn set_lectern(&mut self, pos: BlockPos, facts: LecternFacts) {
        self.mark_chunk_dirty(pos.chunk());
        self.redstone_table_mut().set_lectern(pos, facts);
    }

    fn lectern(&self, pos: BlockPos) -> Option<LecternFacts> {
        self.redstone_table().lectern(pos)
    }

    fn clear_lectern(&mut self, pos: BlockPos) {
        self.mark_chunk_dirty(pos.chunk());
        self.redstone_table_mut().clear_lectern(pos);
    }

    fn forget_torch_toggles_before(&mut self, when: i64) {
        self.redstone_table_mut().forget_torch_toggles_before(when);
    }

    fn record_torch_toggle(&mut self, pos: BlockPos, when: i64) {
        self.mark_chunk_dirty(pos.chunk());
        self.redstone_table_mut().record_torch_toggle(pos, when);
    }

    fn torch_toggle_count(&self, pos: BlockPos) -> usize {
        self.redstone_table().torch_toggle_count(pos)
    }

    fn block_event_queued(&self, event: BlockEvent) -> bool {
        self.block_events_table().contains(event)
    }

    fn push_block_event(&mut self, event: BlockEvent) {
        self.block_events_table_mut().push(event);
    }

    fn pop_block_event(&mut self) -> Option<BlockEvent> {
        self.block_events_table_mut().pop()
    }

    fn reschedule_block_events(&mut self, events: Vec<BlockEvent>) {
        self.block_events_table_mut().reschedule(events);
    }

    fn block_entity_dyn(&self, pos: BlockPos) -> Option<&dyn BlockEntity> {
        self.block_entities_table().get_dyn(pos)
    }

    fn block_entity_sleep_enabled(&self) -> bool {
        self.block_entities_table().sleep_enabled()
    }

    fn block_entity_sleep_from(&mut self, pos: BlockPos, now: i64) -> Option<i64> {
        let table = self.block_entities_table_mut();
        if !table.sleep_enabled() {
            return None;
        }
        table.sleep_from(pos, now)
    }

    fn has_block_entity(&self, pos: BlockPos) -> bool {
        self.block_entities_table().contains(pos)
    }

    fn insert_block_entity(&mut self, entity: Box<dyn BlockEntity>) {
        self.mark_chunk_dirty(entity.pos().chunk());
        self.block_entities_table_mut().insert(entity);
    }

    fn remove_block_entity(&mut self, pos: BlockPos) -> Option<Box<dyn BlockEntity>> {
        self.mark_chunk_dirty(pos.chunk());
        self.block_entities_table_mut().remove(pos)
    }

    fn take_block_entity_at(&mut self, pos: BlockPos) -> Option<(u64, Box<dyn BlockEntity>)> {
        self.block_entities_table_mut().take_at(pos)
    }

    fn take_block_entity(&mut self, pos: BlockPos, id: u64) -> Option<Box<dyn BlockEntity>> {
        self.block_entities_table_mut().take(pos, id)
    }

    fn put_block_entity(&mut self, pos: BlockPos, id: u64, entity: Box<dyn BlockEntity>) {
        self.block_entities_table_mut().put(pos, id, entity);
    }

    fn is_block_entity_taken(&self, pos: BlockPos) -> bool {
        self.block_entities_table().is_taken(pos)
    }

    fn wake_block_entity(&mut self, pos: BlockPos) {
        self.block_entities_table_mut().wake(pos);
    }

    fn schedule_block_entity_wake(&mut self, pos: BlockPos, wake_at: Option<i64>) {
        self.block_entities_table_mut().schedule_wake(pos, wake_at);
    }

    fn set_chunk_block_entity_ticking(&mut self, chunk: ChunkPos, _ticks: bool) {
        self.block_entities_table_mut()
            .set_chunk_ticking(chunk, _ticks);
    }

    fn sync_block_entity_border(&mut self, border: BlockBox) {
        self.block_entities_table_mut().sync_border(border);
    }

    fn notify_block_entity_cell(&mut self, pos: BlockPos) {
        self.block_entities_table_mut().notify_cell(pos);
    }

    fn has_block_entity_watchers(&self, pos: BlockPos) -> bool {
        self.block_entities_table().has_cell_watchers(pos)
    }

    fn has_any_block_entity_watchers(&self) -> bool {
        self.block_entities_table().has_any_watchers()
    }

    fn notify_block_entity_box(&mut self, area: Aabb) {
        self.block_entities_table_mut().notify_box(area);
    }

    fn take_block_entity_watched_sections(
        &mut self,
    ) -> Option<std::collections::HashSet<(i32, i32, i32)>> {
        self.block_entities_table_mut().take_watched_sections()
    }

    fn game_event_listeners(&self) -> Option<&crate::game_event::registry::GameEventListeners> {
        LevelTables::game_event_listeners(self)
    }

    fn game_event_listeners_mut(
        &mut self,
    ) -> Option<&mut crate::game_event::registry::GameEventListeners> {
        LevelTables::game_event_listeners_mut(self)
    }

    fn begin_block_entity_tick(&mut self, now: i64) {
        self.block_entities_table_mut().begin_tick(now);
    }

    fn next_block_entity_ticker(&mut self) -> Option<(BlockPos, u64)> {
        self.block_entities_table_mut().next_ticker()
    }

    fn end_block_entity_tick(&mut self) {
        self.block_entities_table_mut().end_tick();
    }
}

/// 方块逻辑能碰到的实体表：一次调用一个具体读或写，位置、范围或 ID 当参数。
///
/// 和 [`LevelSideState`] 一样，用整张表存实体的世界实现 [`EntityTables`] 就自动得到它；
/// 按区块存或者要录制读写的实现者可以直接实现这个 trait，不必交出整张表。
/// 漏斗吸物品这类方块实体阶段的写入是串行的，直接走这里，不经过实体命令。
pub trait LevelEntities {
    /// 岛的冻结监听表，读取它不构成世界状态依赖。 / Frozen listeners, outside recorded world inputs.
    fn entity_hooks(&self) -> &crate::entity::hooks::EntityHooks {
        &self.entities_table().hooks
    }

    /// 记录导航通知，返回是否有候选路径。返回真时配对调用 `end_navigation_update`。
    /// Record the notification. Pair a true result with `end_navigation_update`.
    fn begin_navigation_update(&self, _pos: BlockPos, _old: BlockState, _new: BlockState) -> bool {
        self.entities_table().has_navigators()
    }

    /// 导航通知结束，恢复方块逻辑记账。
    /// Resume accounting for block logic after notifying navigators.
    fn end_navigation_update(&self) {}

    /// 岛交回时处理的珍珠状态变化。 / A pearl change for island hand-back.
    fn pearl_event(&mut self, _event: crate::entity::thrown_egg::PearlEvent) {}

    fn entity_count(&self) -> usize;
    /// 按 uid 升序，也就是生成的先后。
    fn entity_uids(&self) -> Vec<EntityUid>;
    /// 已经在 tick 列表里的实体。正在 tick 的那一个看不到。
    fn entity(&self, uid: EntityUid) -> Option<Entity>;
    fn entity_public(&self, uid: EntityUid) -> Option<EntityPublic>;
    /// 借用式读取公开数据，找到时返回 `true`，省掉整份克隆。默认回落到
    /// [`Self::entity_public`] 的克隆实现；有整张实体表的实现覆盖成直接借用那一行。
    ///
    /// Borrows the public data and returns `true` when found, avoiding a full clone.
    /// The default falls back to the cloning [`Self::entity_public`]; implementations
    /// with a whole entity table override it to borrow the row directly.
    fn with_entity_public(&self, uid: EntityUid, visit: &mut dyn FnMut(&EntityPublic)) -> bool {
        match self.entity_public(uid) {
            Some(public) => {
                visit(&public);
                true
            }
            None => false,
        }
    }
    /// 按精确 tick 名单借读当前公开数据。行号可能因本刻前面的操作过期。
    /// Borrow live public data for an exact tick. Earlier entities may have invalidated the hint.
    fn with_tick_entity_public(
        &self,
        uid: EntityUid,
        _row: Option<usize>,
        visit: &mut dyn FnMut(&EntityPublic),
    ) -> bool {
        self.with_entity_public(uid, visit)
    }
    /// 空间索引范围查询，按 uid 升序访问。
    fn for_each_entity_in(&self, area: Aabb, visit: &mut dyn FnMut(&EntityPublic));
    /// 同 [`Self::for_each_entity_in`]，但只访问 `types` 里那几种注册表实体类型。
    /// 没有按类型建索引的实现退回全量扫描加过滤，顺序和结果都不变。
    ///
    /// Like [`Self::for_each_entity_in`] but only the given registry entity types.
    /// Implementations without a type index fall back to a filtered full scan;
    /// the order and the result are unchanged.
    fn for_each_entity_of_types_in(
        &self,
        area: Aabb,
        types: &[i32],
        visit: &mut dyn FnMut(&EntityPublic),
    ) {
        self.for_each_entity_in(area, &mut |public| {
            if types.contains(&public.kind.entity_type()) {
                visit(public);
            }
        });
    }
    /// `getEntitiesOfClass` 的官方分区顺序（`SectionPos.asLong` 升序，段内加入顺序）。
    ///
    /// Vanilla `EntitySectionStorage` order for `getEntitiesOfClass`.
    fn for_each_entity_in_section_order(&self, area: Aabb, visit: &mut dyn FnMut(&EntityPublic));
    /// 同 [`Self::for_each_entity_in`]，但最多访问 `limit` 个。
    fn for_each_pushable_in(
        &self,
        area: Aabb,
        limit: usize,
        visit: &mut dyn FnMut(&EntityPublic) -> bool,
    ) {
        let mut seen = 0;
        self.for_each_entity_in(area, &mut |public| {
            if seen < limit && visit(public) {
                seen += 1;
            }
        });
    }
    /// `ComparatorBlock.getItemFrame`：在 `pos` 这一格内查找面向 `facing` 的唯一展示框，
    /// 恰好找到 1 个时返回其 `getAnalogOutput()`。
    ///
    /// `ComparatorBlock.getItemFrame`: return `getAnalogOutput()` when exactly one
    /// item frame facing `facing` intersects cell `pos`.
    fn comparator_item_frame_signal(
        &self,
        facing: mc_bamboo_core::Direction,
        pos: BlockPos,
    ) -> Option<i32> {
        use mc_bamboo_data::registries::entity_type;
        let cell = Aabb::new(
            f64::from(pos.x),
            f64::from(pos.y),
            f64::from(pos.z),
            f64::from(pos.x + 1),
            f64::from(pos.y + 1),
            f64::from(pos.z + 1),
        );
        let mut count = 0usize;
        let mut signal = 0i32;
        self.for_each_entity_of_types_in(
            cell,
            &[entity_type::ITEM_FRAME, entity_type::GLOW_ITEM_FRAME],
            &mut |public| {
                if !public.removed
                    && let crate::entity::KindPublic::ItemFrame(frame) = &public.kind
                    && frame.direction == facing
                {
                    count += 1;
                    signal = frame.analog_output();
                }
            },
        );
        (count == 1).then_some(signal)
    }
    /// `addFreshEntity`：当场入表，所有查询都看得见；tick 名单在一刻开头拍好，所以 tick
    /// 期间生成的实体下一 tick 才动。
    ///
    /// `addFreshEntity`: the entity enters the table at once and every query sees
    /// it; the tick list is taken at the start of the tick, so one spawned during
    /// the tick first moves next tick.
    fn spawn_entity(&mut self, entity: Entity) -> EntityUid {
        self.spawn_entity_with_reason(entity, crate::entity::hooks::SpawnReason::Other)
    }
    /// 新建行的加入来源。 / Cause of this newly constructed row.
    fn spawn_entity_with_reason(
        &mut self,
        entity: Entity,
        reason: crate::entity::hooks::SpawnReason,
    ) -> EntityUid;
    /// 构造实体：分配 ID、取种子和构造时的随机数，还不放进世界，见 [`EntityStore::prepare`]。
    fn prepare_entity(&mut self, entity: Entity) -> Entity;
    /// 放进一个 [`Self::prepare_entity`] 过的实体。
    fn add_prepared_entity(&mut self, entity: Entity) -> EntityUid {
        self.add_prepared_entity_with_reason(entity, crate::entity::hooks::SpawnReason::Other)
    }
    /// 按来源加入已准备的实体。 / Admit a prepared entity with its origin.
    fn add_prepared_entity_with_reason(
        &mut self,
        entity: Entity,
        reason: crate::entity::hooks::SpawnReason,
    ) -> EntityUid;
    /// 查找已经发布的活物，不加载区块。 / Look up a published living entity without loading chunks.
    fn loaded_anger_target(
        &self,
        uuid: &[u8; 16],
    ) -> Option<crate::entity::mob::neutral::LoadedTarget>;
    /// 世界里有没有这个 UUID 的生物。
    fn has_mob_uuid(&self, uuid: &[u8; 16]) -> bool;
    /// 改表里的一个实体（包括这一刻刚生成的）。回调把它标成 removed 时它当场离表，见
    /// [`EntityStore::with_mut`]。
    ///
    /// Edit one entity in the table, including one spawned this tick. When the
    /// callback marks it removed it leaves the table at once, see
    /// [`EntityStore::with_mut`].
    fn with_entity_mut(&mut self, uid: EntityUid, f: &mut dyn FnMut(&mut Entity)) -> bool;
    /// 不取出整行就推一下，见 [`EntityStore::push_in_place`]。返回 `false` 时什么都没做，
    /// 调用方走 [`Self::with_entity_mut`]。
    ///
    /// Push without taking the row out, see [`EntityStore::push_in_place`]. `false` means
    /// nothing was done and the caller goes through [`Self::with_entity_mut`].
    fn push_entity_in_place(
        &mut self,
        _uid: EntityUid,
        _push: Option<mc_bamboo_core::Vec3>,
        _hurt_sync: bool,
    ) -> bool {
        false
    }
    /// 实体这一拍被丢弃时，把它身上攒下的生物事件留给同步层。
    /// 默认什么都不做，按实体表建模的世界覆盖。
    ///
    /// Keep a discarded entity's pending mob events for the sync layer.
    fn keep_departed_mob_events(&mut self, _entity: &crate::entity::Entity) {}
    /// `discard`：当场离表，见 [`EntityStore::with_mut`]。
    ///
    /// `discard`: the entity leaves the table at once, see [`EntityStore::with_mut`].
    fn discard_entity(&mut self, uid: EntityUid) -> bool;
    /// 从 tick 列表里立刻拿掉。
    fn remove_entity(&mut self, uid: EntityUid) {
        self.remove_entity_with_reason(uid, crate::entity::hooks::RemoveReason::Other);
    }
    /// 按原因移除。 / Remove a row with its cause.
    fn remove_entity_with_reason(
        &mut self,
        uid: EntityUid,
        reason: crate::entity::hooks::RemoveReason,
    );
    fn begin_entity_tick(&mut self);
    fn end_entity_tick(&mut self);
    /// 独立寻路阶段：把上一刻的结果挂到各生物的导航上。缺省什么都不做。
    fn begin_path_tick(&mut self) {}
    /// 收走这一刻挂起的寻路请求。缺省没有。
    fn take_path_requests(&mut self, _now: i64) -> Vec<crate::entity::mob::pathfinding::Pending> {
        Vec::new()
    }
    /// 取出寻路阶段状态（精确驱动在算搜索时临时搬出去，避免和只读方块视图同时借）。
    fn take_pathfinding(&mut self) -> crate::entity::mob::pathfinding::PhaseState {
        Default::default()
    }
    fn put_pathfinding(&mut self, _state: crate::entity::mob::pathfinding::PhaseState) {}
    fn take_entity(&mut self, uid: EntityUid) -> Option<Entity>;
    fn put_entity(&mut self, entity: Entity);
    /// 实体这一刻留在表里没被取出来（乘客、不在实体 tick 范围的实体），但所在区块照
    /// [`Self::put_entity`] 的老规矩标脏，存盘的行为不变。缺省什么都不做。
    ///
    /// The entity stayed in the table this tick (a passenger, or outside the
    /// entity-ticking range), but its chunk is still marked dirty as
    /// [`Self::put_entity`] would, so saving is unchanged. No-op by default.
    fn mark_entity_chunk_dirty(&mut self, _chunk: ChunkPos) {}
    fn live_entities(&self) -> Vec<Entity>;
    /// 并行驱动用：算阶段读整张实体表，落地时只发布变了的那几行。
    fn entities_table(&self) -> &EntityStore;
    fn entities_table_mut(&mut self) -> &mut EntityStore;
    fn publish_entity_rows(
        &mut self,
        rows: &[usize],
        public: Vec<crate::entity::EntityPublic>,
        state: Vec<crate::entity::EntityState>,
    );
    /// 并行驱动原地发布完整实体，复用各槽位上一刻的 `Box<MobPublic>` 缓冲。
    /// `entities` 逐个给出（行号，实体），每行最多一次；边取边发布，不另攒一份。
    /// 实现必须把迭代器取完：调用方在取的同时收集丢弃的实体和有没有命令。
    ///
    /// Publish computed entities in place for the parallel driver, reusing each
    /// slot's previous `Box<MobPublic>` buffer. `entities` yields (row, entity) pairs,
    /// each row at most once, published as they come without another staging copy.
    /// Implementations must drain the iterator: the caller collects discarded entities
    /// and whether any commands exist while it is being drained.
    fn publish_entities(&mut self, entities: &mut dyn Iterator<Item = (usize, Entity)>);
    /// 取走实体表攒下的位置事件，见 [`EntityStore::take_wake_events`]。
    fn take_entity_wake_events(&mut self) -> Vec<Aabb> {
        Vec::new()
    }
    /// 把关注段集合交给实体表，见 [`EntityStore::set_watched_sections`]。
    fn set_entity_watched_sections(
        &mut self,
        _sections: std::collections::HashSet<(i32, i32, i32)>,
    ) {
    }
    /// 发布时移除算阶段丢弃的行。 / Detach a computed discard at publication.
    fn remove_computed_entity(&mut self, entity: &Entity);
    /// 末次命令后通知一次并保存同步事件。 / Report removal once and save packets after the last command.
    fn keep_final_entity_events(&mut self, entity: &Entity);
}

/// 用一整张 [`EntityStore`] 存实体的世界。实现它就自动得到 [`LevelEntities`]。
///
/// [`Level`] 不把它当父 trait，方块逻辑拿到的 `&mut dyn Level` 够不着整张表。
pub trait EntityTables {
    fn entities_table(&self) -> &EntityStore;
    fn entities_table_mut(&mut self) -> &mut EntityStore;
    /// 实体写也要把所在区块标脏（实体 NBT 独立于区块文件）。
    fn mark_chunk_dirty(&mut self, _pos: ChunkPos) {}
}

impl<T: EntityTables + ?Sized> LevelEntities for T {
    fn pearl_event(&mut self, event: crate::entity::thrown_egg::PearlEvent) {
        self.entities_table_mut().pearl_events.push(event);
    }

    fn entity_count(&self) -> usize {
        self.entities_table().len()
    }

    fn entity_uids(&self) -> Vec<EntityUid> {
        self.entities_table().ids()
    }

    fn entity(&self, uid: EntityUid) -> Option<Entity> {
        self.entities_table().get(uid)
    }

    fn entity_public(&self, uid: EntityUid) -> Option<EntityPublic> {
        self.entities_table().public_at(uid).cloned()
    }

    fn with_entity_public(&self, uid: EntityUid, visit: &mut dyn FnMut(&EntityPublic)) -> bool {
        match self.entities_table().public_at(uid) {
            Some(public) => {
                visit(public);
                true
            }
            None => false,
        }
    }

    fn with_tick_entity_public(
        &self,
        uid: EntityUid,
        row: Option<usize>,
        visit: &mut dyn FnMut(&EntityPublic),
    ) -> bool {
        let table = self.entities_table();
        let public = row
            .and_then(|hint| table.row_at(hint))
            .map(|entry| &entry.public)
            .filter(|public| public.uid == uid)
            .or_else(|| table.public_at(uid));
        if let Some(public) = public {
            visit(public);
        }
        public.is_some()
    }

    fn for_each_entity_in(&self, area: Aabb, visit: &mut dyn FnMut(&EntityPublic)) {
        self.entities_table().for_each_in(area, visit);
    }

    fn for_each_entity_of_types_in(
        &self,
        area: Aabb,
        types: &[i32],
        visit: &mut dyn FnMut(&EntityPublic),
    ) {
        self.entities_table()
            .for_each_of_types_in(area, types, visit);
    }

    fn for_each_entity_in_section_order(&self, area: Aabb, visit: &mut dyn FnMut(&EntityPublic)) {
        self.entities_table().for_each_in_section_order(area, visit);
    }

    fn for_each_pushable_in(
        &self,
        area: Aabb,
        limit: usize,
        visit: &mut dyn FnMut(&EntityPublic) -> bool,
    ) {
        self.entities_table()
            .for_each_in_limited(area, limit, visit);
    }

    fn spawn_entity_with_reason(
        &mut self,
        entity: Entity,
        reason: crate::entity::hooks::SpawnReason,
    ) -> EntityUid {
        self.mark_chunk_dirty(entity.block_position().chunk());
        let table = self.entities_table_mut();
        let entity = table.prepare(entity);
        table.add_with_reason(entity, reason)
    }

    fn prepare_entity(&mut self, entity: Entity) -> Entity {
        self.entities_table_mut().prepare(entity)
    }

    fn add_prepared_entity_with_reason(
        &mut self,
        entity: Entity,
        reason: crate::entity::hooks::SpawnReason,
    ) -> EntityUid {
        self.mark_chunk_dirty(entity.block_position().chunk());
        self.entities_table_mut().add_with_reason(entity, reason)
    }

    fn loaded_anger_target(
        &self,
        uuid: &[u8; 16],
    ) -> Option<crate::entity::mob::neutral::LoadedTarget> {
        self.entities_table().loaded_anger_target(uuid)
    }

    fn has_mob_uuid(&self, uuid: &[u8; 16]) -> bool {
        self.entities_table().has_mob_uuid(uuid)
    }

    fn push_entity_in_place(
        &mut self,
        uid: EntityUid,
        push: Option<mc_bamboo_core::Vec3>,
        hurt_sync: bool,
    ) -> bool {
        self.entities_table_mut()
            .push_in_place(uid, push, hurt_sync)
    }

    fn with_entity_mut(&mut self, uid: EntityUid, f: &mut dyn FnMut(&mut Entity)) -> bool {
        // 回调丢掉的实体当场离表（`EntityStore::with_mut`），它登记所在的区块（回调之前的
        // 位置）的实体文件要重写。
        // An entity the callback discards leaves the table at once
        // (`EntityStore::with_mut`), so the chunk it was filed under (its position
        // before the callback) must have its entity file rewritten.
        let mut departed = None;
        let found = self
            .entities_table_mut()
            .with_mut(uid, |entity| {
                let chunk = entity.block_position().chunk();
                f(entity);
                if entity.removed {
                    departed = Some(chunk);
                }
            })
            .is_some();
        if let Some(chunk) = departed {
            self.mark_chunk_dirty(chunk);
        }
        found
    }

    fn keep_departed_mob_events(&mut self, entity: &crate::entity::Entity) {
        self.entities_table_mut().keep_departed_events(entity);
    }

    fn remove_computed_entity(&mut self, entity: &Entity) {
        if let Some(public) = self.entities_table().public_at(entity.id) {
            self.mark_chunk_dirty(public.chunk_position());
        }
        self.entities_table_mut()
            .remove_without_notification(entity.id);
    }

    fn keep_final_entity_events(&mut self, entity: &Entity) {
        self.entities_table().notify_removed(entity);
        self.entities_table_mut().keep_departed_packets(entity);
    }

    fn discard_entity(&mut self, uid: EntityUid) -> bool {
        if let Some(public) = self.entities_table().public_at(uid) {
            self.mark_chunk_dirty(public.chunk_position());
        }
        self.entities_table_mut()
            .with_mut(uid, |entity| entity.discard())
            .is_some()
    }

    fn remove_entity_with_reason(
        &mut self,
        uid: EntityUid,
        reason: crate::entity::hooks::RemoveReason,
    ) {
        if let Some(public) = self.entities_table().public_at(uid) {
            self.mark_chunk_dirty(public.chunk_position());
        }
        self.entities_table_mut().remove_with_reason(uid, reason);
    }

    fn begin_entity_tick(&mut self) {
        self.entities_table_mut().begin_tick();
    }

    fn end_entity_tick(&mut self) {
        self.entities_table_mut().end_tick();
    }

    fn begin_path_tick(&mut self) {
        self.entities_table_mut().begin_path_tick();
    }

    fn take_path_requests(&mut self, now: i64) -> Vec<crate::entity::mob::pathfinding::Pending> {
        self.entities_table_mut().take_path_requests(now)
    }

    fn take_pathfinding(&mut self) -> crate::entity::mob::pathfinding::PhaseState {
        std::mem::take(self.entities_table_mut().pathfinding_mut())
    }

    fn put_pathfinding(&mut self, state: crate::entity::mob::pathfinding::PhaseState) {
        *self.entities_table_mut().pathfinding_mut() = state;
    }

    fn take_entity(&mut self, uid: EntityUid) -> Option<Entity> {
        // 原样交回取到的 `Option`，不拆开再包一层，省一次整份实体的搬运。
        // Hand back the `Option` as taken instead of unwrapping and wrapping
        // it again, which saves moving the whole entity once more.
        let entity = self.entities_table_mut().take(uid);
        // 取出时也标一次：实体放回时可能已经换了区块，原来那个区块的实体也变了。
        // Mark on take too: by the time it is put back the entity may have
        // left this chunk, whose entity list then changed as well.
        if let Some(entity) = &entity {
            self.mark_chunk_dirty(entity.block_position().chunk());
        }
        entity
    }

    fn put_entity(&mut self, entity: Entity) {
        self.mark_chunk_dirty(entity.block_position().chunk());
        self.entities_table_mut().put(entity);
    }

    fn mark_entity_chunk_dirty(&mut self, chunk: ChunkPos) {
        self.mark_chunk_dirty(chunk);
    }

    fn live_entities(&self) -> Vec<Entity> {
        self.entities_table().iter().collect()
    }

    fn entities_table(&self) -> &EntityStore {
        <T as EntityTables>::entities_table(self)
    }

    fn entities_table_mut(&mut self) -> &mut EntityStore {
        <T as EntityTables>::entities_table_mut(self)
    }

    fn publish_entity_rows(
        &mut self,
        rows: &[usize],
        public: Vec<crate::entity::EntityPublic>,
        state: Vec<crate::entity::EntityState>,
    ) {
        // 并行驱动的发布等于一批取出再放回：新旧两个区块都标脏。
        // Publishing is a batch of take-and-put: mark both the old and the new chunk.
        for row in &public {
            if let Some(old) = self.entities_table().public_at(row.uid) {
                let old = old.chunk_position();
                self.mark_chunk_dirty(old);
            }
            self.mark_chunk_dirty(row.chunk_position());
        }
        self.entities_table_mut().publish_rows(rows, public, state);
    }

    fn publish_entities(&mut self, entities: &mut dyn Iterator<Item = (usize, Entity)>) {
        // 并行驱动的发布等于一批取出再放回：新旧两个区块都标脏。标脏只是往集合里加，
        // 和每行发布交错进行、新旧同一区块只加一次，得到的集合都和先全标再全发布相同。
        // Publishing is a batch of take-and-put: mark both the old and the new chunk.
        // Marking only adds to a set, so interleaving it with each row and adding a
        // shared old/new chunk once leaves the same set as marking everything first.
        let mut orders =
            crate::entity::store::SectionOrders::new(entities.size_hint().1.unwrap_or(1024));
        for (row, entity) in entities {
            let new_chunk = entity.block_position().chunk();
            if let Some(old) = self.entities_table().row_at(row) {
                let old_chunk = old.public.chunk_position();
                self.mark_chunk_dirty(old_chunk);
                if old_chunk != new_chunk {
                    self.mark_chunk_dirty(new_chunk);
                }
            } else {
                self.mark_chunk_dirty(new_chunk);
            }
            self.entities_table_mut()
                .publish_entity(row, entity, &mut orders);
        }
        self.entities_table().end_publish();
    }

    fn take_entity_wake_events(&mut self) -> Vec<Aabb> {
        self.entities_table_mut().take_wake_events()
    }

    fn set_entity_watched_sections(
        &mut self,
        sections: std::collections::HashSet<(i32, i32, i32)>,
    ) {
        self.entities_table_mut().set_watched_sections(sections);
    }
}

/// 世界的存储和世界外的一切。`mc-bamboo-game` 和 oracle 各有一个实现。
pub trait Level: LevelSideState + LevelEntities {
    /// 有插件要方块变化的记录。没有时 [`Self::blame`] 什么都不做。
    /// Whether a plugin wants a record of block changes; [`Self::blame`] does nothing otherwise.
    fn logs_writes(&self) -> bool {
        false
    }

    /// 从现在起写的方块算在它头上，返回原来的，用完换回去。
    /// Blocks written from now on are put down to it. Returns the previous one, to be put back.
    fn blame(&mut self, _: crate::block_hooks::Blame) -> crate::block_hooks::Blame {
        crate::block_hooks::Blame::default()
    }

    /// 这个世界能不能跑 `findNearestMapStructure`（游戏层开了结构生成）。为假时海豚找
    /// 宝藏当场按「没找到」处理。
    ///
    /// Whether this level can run `findNearestMapStructure` (the game layer generates
    /// structures). When false, a dolphin's treasure lookup is answered "not found" at once.
    fn locates_structures(&self) -> bool {
        false
    }

    /// 重锤着地点所需的玩家脚下状态。 / Player footing for a mace impact.
    fn player_footing(&self, _uid: i32) -> (bool, Option<BlockPos>) {
        (false, None)
    }

    /// 给被蜇的玩家加一根蜂针。 / Embed a stinger in the player.
    fn sting_player_now(&mut self, _target: crate::entity::EntityUid) {}

    /// 下落方块触门后的目标维度，规则或乘客阻止传送时返回空。
    /// Destination of a falling block unless a rule or a passenger prevents transfer.
    fn falling_portal_target(
        &self,
        kind: crate::portal_travel::PortalKind,
        _passengers: &[i32],
    ) -> Option<mc_bamboo_core::DimId> {
        use crate::portal_travel::PortalKind;
        use mc_bamboo_core::DimId;
        let from = self.dimension().dim;
        Some(match kind {
            PortalKind::EndGateway => from,
            PortalKind::Nether if from != DimId::Nether => DimId::Nether,
            PortalKind::End if from != DimId::End => DimId::End,
            _ => DimId::Overworld,
        })
    }

    /// 是否有玩家正跟踪这个实体。 / Is any player tracking this entity?
    fn has_tracking_players(&self, _uid: EntityUid) -> bool {
        false
    }

    /// 实体离表时解除配对，排在已经产生的事件之后。
    /// End pairing on departure, after any effects already emitted.
    fn on_tracking_end(&mut self, _uid: EntityUid, _effects: &mut Vec<Effect>) {}

    /// 不穿透的箭射中玩家：身上插着的箭加一（`setArrowCount(getArrowCount() + 1)`）。
    ///
    /// A non-piercing arrow hit the player: one more arrow stuck in the body.
    fn stick_arrow_in_player_now(&mut self, _target: crate::entity::EntityUid) {}

    /// 在伤害包之前广播监守者的攻击动画和声音。
    /// Broadcast the warden's animation and impact sound before the damage packet.
    fn warden_attack_now(
        &mut self,
        _uid: i32,
        _at: mc_bamboo_core::Vec3,
        _pitch: Option<f32>,
    ) -> bool {
        false
    }

    /// 在并行提交的一次玩家近战期间借出玩家侧状态，返回是否切换成功。
    /// Lend the player side for one melee command during parallel commit.
    fn set_parallel_melee_players(&mut self, _enabled: bool) -> bool {
        false
    }

    /// 玩家传送由岛主控落地。 / Player pearl teleports are routed by the island master.
    fn routes_pearl_impacts(&self) -> bool {
        false
    }
    /// 当前活动方块可推动的玩家。 / Players available to the active block.
    fn push_players(&mut self) -> Option<&mut dyn crate::world::block_push::PushPlayers> {
        None
    }

    /// 方块对拍的假世界记下发出的每个游戏事件，但不分发（官方假世界也不分发）。
    ///
    /// The block oracle's fake world records every emitted game event without posting it
    /// (the official fake world does not post either).
    #[cfg(any(test, feature = "oracle-samples"))]
    fn records_game_events(&self) -> bool {
        false
    }

    /// 见 [`Self::records_game_events`]。
    #[cfg(any(test, feature = "oracle-samples"))]
    fn record_game_event(
        &mut self,
        _event: crate::game_event::GameEvent,
        _source: mc_bamboo_core::Vec3,
        _context: crate::game_event::dispatch::EventContext,
    ) {
    }

    /// 世界外返回 `void_air`。
    fn block_state(&self, pos: BlockPos) -> BlockState;

    /// 用与逐格查询等价的读函数调用一次 `run`，只在这次只读扫描内复用区块。
    /// Call `run` once with an equivalent block reader scoped to this read-only scan.
    fn with_block_reader(&self, run: &mut dyn FnMut(BlockReader<'_>)) {
        run(&|pos| self.block_state(pos));
    }

    /// 扫描范围（含两端）可能有超出本格的碰撞形状或移动活塞。不确定时保留外圈。
    /// Whether the inclusive scan may contain an oversized shape or a moving piston.
    fn needs_collision_margin(&self, _min: BlockPos, _max: BlockPos) -> bool {
        true
    }

    /// 玩家脚下的攀爬状态。 / Climbing at the player's feet.
    fn player_on_climbable(&self, player: &crate::entity::ctx::PlayerView) -> bool {
        crate::entity::mob::living::player_climbing(player, |pos| self.block_state(pos))
    }

    /// 写入一格，不做任何连锁。高度超出世界时什么也不做，返回 `false`。
    ///
    /// `flags` 是 [`set_block`](crate::World::set_block) 的那一组，存储只需要看
    /// [`UPDATE_CLIENTS`](crate::world::UPDATE_CLIENTS)：官方只在带这个标记时才把改动发给客户端。
    fn write_block(&mut self, pos: BlockPos, state: BlockState, flags: u32) -> bool;

    /// 这些盒子（世界坐标）和所有挡路的实体都没有正体积重叠。
    fn is_unobstructed(&self, boxes: &[Aabb]) -> bool;

    /// 世界最低的一层，`getMinY`。
    fn min_y(&self) -> i32;

    /// 世界最高的一层（含），`getMaxY`。
    fn max_y(&self) -> i32;

    /// `Level.getSeaLevel()`：海平面。噪声主世界是 63，超平坦是 -63。
    ///
    /// `Level.getSeaLevel()`: the sea level. 63 for the noise overworld and -63 for
    /// superflat.
    fn sea_level(&self) -> i32 {
        63
    }

    /// 这个世界所在维度的事实表：`Level.dimension()`、`dimensionType()` 和维度层的环境属性。
    /// 缺省是主世界；包着别的 `Level` 的实现（录制层等）要转发。
    ///
    /// The fact table of this level's dimension: `Level.dimension()`,
    /// `dimensionType()` and the dimension layer of the environment attributes.
    /// Defaults to the overworld; wrappers around another `Level` must forward.
    fn dimension(&self) -> &'static mc_bamboo_data::dimension::DimensionFacts {
        &mc_bamboo_data::dimension::OVERWORLD
    }

    /// `Level.random` 和 `randValue`，方块逻辑的随机数都从这里取。
    fn random(&self) -> &LevelRandom;

    /// 只有包改过提供器时才查世界表。 / Only worlds with changed providers need a lookup.
    fn enchantment_providers(&self) -> Option<&dyn crate::enchantment::EnchantmentProviders> {
        None
    }

    /// 生物初始化用的随机源。主世界生成区域使用独立的区域随机源。
    /// Mob initialization draws from the region source during overworld generation.
    fn mob_spawn_random(&self) -> &dyn crate::random::RandomSource {
        self.random().source()
    }

    /// 通过游戏层的附魔表执行生成装备附魔。
    ///
    /// Apply the mob-spawn equipment enchantment provider from the game registry.
    fn enchant_mob_spawn_equipment(&self, _stack: &mut ItemStack, _special: f32) {}

    /// 同一套附魔提供器，但用调用方给的随机源（陷阱骑士用骷髅自己的
    /// `getRandom()`，不是 `level.random`）。默认退回世界随机源。
    ///
    /// Same provider with an explicit random source (trap riders use the
    /// skeleton's own random, not the level random).
    fn enchant_mob_spawn_equipment_from(
        &self,
        stack: &mut ItemStack,
        special: f32,
        _random: &dyn crate::random::RandomSource,
    ) {
        self.enchant_mob_spawn_equipment(stack, special);
    }

    /// 这次挖掘挂上的主手工具（官方 `playerWillDestroy` 读的 `player.getMainHandItem()`）
    /// 有没有带这个附魔标签的附魔，即 `EnchantmentHelper.hasTag`。只有玩家挖掘的路径挂
    /// 工具，别的路径是空手，返回假。
    ///
    /// Whether the main-hand tool attached to this break (the `player.getMainHandItem()`
    /// vanilla `playerWillDestroy` reads) carries an enchantment in the tag, i.e.
    /// `EnchantmentHelper.hasTag`. Only the player mining path attaches a tool; other
    /// paths are bare-handed and answer false.
    fn break_tool_has_enchantment_tag(&self, _tag: &str) -> bool {
        false
    }

    /// 只取一个 `next_float()`，供活塞音高这类「取数 → 算参数 → 发效果」的动作使用。
    /// 默认实现转发给 [`Self::random`]；录制包装覆盖它把这次取数记成可重放的效果。
    fn next_random_float(&self) -> f32 {
        self.random().source().next_float()
    }

    /// `LevelChunkSection.isRandomlyTicking`：这个区块里纵坐标是 `section_y`（方块的 `y >> 4`）的区块段里
    /// 有会随机刻的方块或者流体，也就是有状态的 `is_randomly_ticking` 或者 `is_fluid_randomly_ticking` 为真。
    fn is_randomly_ticking_section(&self, chunk: ChunkPos, section_y: i32) -> bool;

    /// `section_y`（方块的 `y >> 4`）这一段的整段方块状态哈希，红石缓存的键读它。
    ///
    /// 默认实现逐格重算；有区块存储的实现应该覆盖它，直接读区块段里维护好的哈希。
    /// 段内坐标用于哈希，段坐标本身另进缓存键。段超出世界高度或所在区块不可用时
    /// 返回 `None`：这时调用方必须退回解释执行。
    fn section_hash(&self, _chunk: ChunkPos, _section_y: i32) -> Option<u128> {
        None
    }

    /// 官方 `PoiManager.getInRange(#bee_home, center, radius, ANY)`：`beehive` /
    /// `bee_nest` 两类 POI 的全部位置，保持官方遍历序（欧氏半径过滤）。
    /// 有 POI 表的实现（精确 / 并行驱动、游戏层只读视图）覆盖它查询 `PoiStore`；
    /// 没有 POI 数据的假世界默认返回空。
    ///
    /// Vanilla `PoiManager.getInRange(#bee_home, center, radius, ANY)`: all
    /// `beehive` / `bee_nest` POIs in official traversal order. Levels with a
    /// POI store override it; fake levels without POI data return empty.
    fn beehives_near(&self, _center: BlockPos, _radius: i32) -> Vec<BlockPos> {
        Vec::new()
    }

    /// 这个区块里哪些区块段 [`is_randomly_ticking_section`](Self::is_randomly_ticking_section)：
    /// 第 i 位对应从世界底部数起的第 i 段。
    ///
    /// 随机刻每刻对每个区块问一次。默认实现逐段去问；手里有整个区块的实现应该覆盖它，
    /// 一次答完，答案必须和逐段问的相同。
    fn randomly_ticking_sections(&self, chunk: ChunkPos) -> u32 {
        let first = self.min_y() >> 4;
        let last = self.max_y() >> 4;
        (first..=last)
            .enumerate()
            .filter(|&(_, section_y)| self.is_randomly_ticking_section(chunk, section_y))
            .fold(0, |mask, (index, _)| mask | 1 << index)
    }

    /// `ChunkMap.anyPlayerCloseEnoughTo`：有不是旁观者的玩家，脚到这一格最小的角不到 `max_distance` 格。
    fn any_player_close_enough_to(&self, pos: BlockPos, max_distance: i32) -> bool;

    /// `ServerLevel.anyPlayerCloseEnoughForSpawning(pos)`：有不是旁观者的玩家，水平距这一格所在区块的
    /// 中心不到 128 格。没有玩家表的实现（夹具、生成）答假。
    ///
    /// `ServerLevel.anyPlayerCloseEnoughForSpawning(pos)`: a non-spectator
    /// player within 128 blocks horizontally of the chunk centre. Levels
    /// without players answer false.
    fn any_player_close_enough_for_spawning(&self, _pos: BlockPos) -> bool {
        false
    }

    /// `getBrightness(layer, pos)`：这一格的天空光或者方块光，0 到 15。
    fn brightness(&self, layer: LightLayer, pos: BlockPos) -> i32;

    /// `getBlockEntity(pos) instanceof SignBlockEntity` 之后读到的内容。
    ///
    /// 还没写过字的告示牌返回 [`SignContent::BLANK`]，官方也是按状态新建一个空的方块实体。
    /// 不是告示牌方块时返回 `None`。
    fn sign(&self, pos: BlockPos) -> Option<SignContent>;

    /// 改写告示牌的内容，对应 `SignBlockEntity` 里那几个字段。不是告示牌方块时返回 `false`。
    fn set_sign(&mut self, pos: BlockPos, content: SignContent) -> bool;

    /// `getBlockEntity(pos) instanceof SkullBlockEntity` 时它的 `getNoteBlockSound`。
    ///
    /// 官方把物品上的 `note_block_sound` 组件搬进头颅方块实体，音符盒响的时候按它找自定义
    /// 音效，见 [`Effect::NoteBlockPlayed`]。不是头颅方块实体、或者头颅没带音效时返回
    /// `None`，官方对应 `null`。
    fn note_block_sound(&self, pos: BlockPos) -> Option<String>;

    /// `CopperGolemStatueBlockEntity.components().get(CUSTOM_NAME)` 对应的文本组件标签。
    /// 官方把它存进 `components` 组件表；没建模的世界返回 `None`。
    ///
    /// The text-component tag behind a statue's `CUSTOM_NAME`. Vanilla stores it in the
    /// `components` map; unmodelled worlds return `None`.
    fn statue_custom_name(&self, _pos: BlockPos) -> Option<mc_bamboo_nbt::Tag> {
        None
    }

    /// 把铜傀儡的自定义名写进雕像方块实体的组件表。没建模的世界什么都不做。
    ///
    /// Write a copper golem's custom name into the statue block entity's components.
    /// Unmodelled worlds do nothing.
    fn set_statue_custom_name(&mut self, _pos: BlockPos, _name: Option<mc_bamboo_nbt::Tag>) {}

    /// 这个区块现在跑不跑方块逻辑（计划刻、流体刻、方块事件、方块实体）。默认都跑。
    ///
    /// 到期的计划刻在不能跑的区块里留在队列里，等这个区块重新能跑时按原来的排序键执行。
    /// 和 [`crate::entity::ctx::BlockView::chunk_ticks_entities`] 是两件不同的事；
    /// [`crate::World`] 实现后者时转发到 [`Level::chunk_ticks_entities`]，两者必须给出同样的答案。
    ///
    /// Whether this chunk runs block logic now: scheduled block/fluid ticks, block events and
    /// block entities. All chunks do by default. Due ticks in a chunk that cannot run stay in
    /// the queue and keep their original sort key until it can run again.
    fn chunk_ticks_blocks(&self, _chunk: ChunkPos) -> bool {
        true
    }

    /// 这个区块里的实体现在 tick 不 tick。默认都 tick。
    ///
    /// 不 tick 的实体仍在世界里：别的实体照样查得到它，只是自己这一刻不动。
    /// 和 [`crate::entity::ctx::BlockView::chunk_ticks_entities`] 必须给出同样的答案；
    /// [`crate::World`] 实现后者时转发到这里，并行驱动从只读方块视图读同一个判断。
    ///
    /// Whether entities in this chunk tick now. All do by default. An entity that does not tick
    /// stays in the world and remains visible to other entities; only its own tick is skipped.
    fn chunk_ticks_entities(&self, _chunk: ChunkPos) -> bool {
        true
    }

    /// 这个区块里的实体在不在官方 `EntityTickList` 里：区块的 `FullChunkStatus` 到了
    /// `ENTITY_TICKING`（加载等级 ≤ 31、周围两圈都已完整）。名单里的实体每刻都跑
    /// `checkDespawn`，哪怕不在实体 tick 范围（模拟距离外）里、这一刻不 tick；名单外的
    /// 什么都不跑。缺省和 [`Self::chunk_ticks_entities`] 相同（不区分这两件事的世界）。
    ///
    /// Whether this chunk's entities are in vanilla's `EntityTickList`: its
    /// `FullChunkStatus` reached `ENTITY_TICKING` (loading level ≤ 31 with two
    /// full rings around). Listed entities run `checkDespawn` every tick even
    /// outside the entity-ticking range (beyond the simulation distance), where
    /// they do not tick; unlisted ones run nothing. Defaults to
    /// [`Self::chunk_ticks_entities`] for worlds that do not tell the two apart.
    fn chunk_has_entity_ticking_status(&self, chunk: ChunkPos) -> bool {
        self.chunk_ticks_entities(chunk)
    }

    /// 爆炸对拍的改坏确认钩子：正式世界恒为 0。位 0 让 `explode_tnt` 跳过
    /// `hurtEntities`，位 1 让它丢掉爆炸中心的 `getY(0.0625)` 抬升。
    ///
    /// Oracle break-test hook for explosions; real levels always return 0. Bit 0 makes
    /// `explode_tnt` skip `hurtEntities`; bit 1 drops the `getY(0.0625)` centre lift.
    #[cfg(feature = "oracle-samples")]
    fn explosion_break(&self) -> u8 {
        0
    }

    /// 这一格的方块实体这一刻要不要跑。默认要跑。
    ///
    /// 方块 oracle 的假世界只登记漏斗和移动中的活塞，熔炉和酿造台不跑。
    ///
    /// Whether this cell's block entity ticks. The default is yes.
    ///
    /// The block oracle's fake level only registers hoppers and moving pistons, so furnaces
    /// and brewing stands do not tick.
    fn runs_block_entity_tick(&self, _pos: BlockPos) -> bool {
        true
    }

    /// 地图放大配方读取的存档比例。 / Saved scale used by the map extending recipe.
    fn map_scale(&self, _id: i32) -> Option<i8> {
        None
    }

    /// 合成器出货之前，应用地图后处理组件。 / Apply map post-processing before ejection.
    fn process_crafted_map(&mut self, _stack: &mut ItemStack) {}

    /// 无主投射物按服务器默认游戏模式判断破坏权限。
    /// Ownerless projectiles check the server's default game mode.
    fn default_adventure_mode(&self) -> bool {
        false
    }

    /// 投射物的方块实体谓词，仅命中饰纹陶罐时可能匹配。
    /// A projectile's block entity predicate can match only on a decorated pot.
    fn projectile_matches_nbt(
        &self,
        _pos: BlockPos,
        _expected: &[(String, mc_bamboo_nbt::Tag)],
    ) -> bool {
        false
    }

    /// 方块逻辑读到的游戏规则快照。默认是官方默认值。
    ///
    /// The game-rule snapshot block logic reads. The default is the vanilla defaults.
    fn block_game_rules(&self) -> BlockGameRules {
        BlockGameRules::vanilla()
    }

    /// 方块逻辑读到的天气快照。默认是晴天，权威副本在世界线程的 `Global` 上。
    ///
    /// The weather snapshot block logic reads. The default is clear weather; the
    /// authoritative copy lives on the world thread's `Global`.
    fn block_weather(&self) -> crate::weather::BlockWeather {
        crate::weather::BlockWeather::CLEAR
    }

    /// 官方 `MinecraftServer.isUnderSpawnProtection(level, pos, player)`：这名玩家在 `pos`
    /// 是不是受出生点保护。默认不保护；游戏层按 `spawn-protection`、OP 名单和出生点覆盖。
    ///
    /// Official `MinecraftServer.isUnderSpawnProtection(level, pos, player)`: whether
    /// this player is spawn protected at `pos`. Nothing is protected by default; the game
    /// layer overrides it from `spawn-protection`, the op list and the world spawn.
    fn spawn_protected(&self, _player: crate::entity::EntityUid, _pos: BlockPos) -> bool {
        false
    }

    /// `Level.getWorldBorder()`：这一维度的世界边界。默认是官方默认边界，权威副本
    /// 在世界线程的 `Global` 上，游戏层和实体的只读视图各覆盖一份快照。
    ///
    /// `Level.getWorldBorder()`: this dimension's world border. The default is the
    /// vanilla default border; the authoritative copy lives on the world thread's
    /// `Global`, and the game layer and entity read-only views each supply a snapshot.
    fn world_border(&self) -> crate::WorldBorder {
        crate::WorldBorder::default()
    }

    /// `BlockAndLightGetter.canSeeSky(pos)`：天空光是 15 就看得见天。
    ///
    /// `isRainingAt` 用得到。默认实现读上一轮算好的天空光，和官方一致。
    fn can_see_sky(&self, pos: BlockPos) -> bool {
        self.brightness(LightLayer::Sky, pos) >= 15
    }

    /// `getHeightmapPos(MOTION_BLOCKING, pos).getY()`：这一列挡运动的最高方块上面一格。
    /// 整列都是空气时是世界底部下面一格。
    ///
    /// `isRainingAt` 和 `tickPrecipitation` 用得到。有真实高度图的实现应该覆盖它。
    /// `Level.isRainingAt(pos)`：精确世界按天气、天空可见性、高度图和降水类型算；
    /// 夹具可以直接覆盖，让注入的天气状态与官方假世界一致。
    ///
    /// `Level.isRainingAt(pos)`: the precise world derives it from weather, sky
    /// visibility, the heightmap and precipitation; oracles may override it.
    fn is_raining_at(&self, pos: BlockPos) -> bool {
        if !self.block_weather().is_raining() || !self.can_see_sky(pos) {
            return false;
        }
        if self.heightmap_y(pos) > pos.y {
            return false;
        }
        self.precipitation_facts(pos).precipitation == crate::weather::Precipitation::Rain
    }

    fn heightmap_y(&self, pos: BlockPos) -> i32 {
        for y in (self.min_y()..=self.max_y()).rev() {
            let state = self.block_state(BlockPos::new(pos.x, y, pos.z));
            if state.is_tagged(mc_bamboo_data::tags::block_tags::BLOCKS_MOTION_IN_HEIGHTMAP)
                || !state.fluid().is_empty()
            {
                return y + 1;
            }
        }
        self.min_y() - 1
    }

    /// `getHeight(WORLD_SURFACE, pos)`：最高的非空气方块上面一格，整列是空气时是世界底部。
    /// 自然刷怪取随机起点用得到（`NaturalSpawner.getRandomPosWithin`）。有真实高度图的
    /// 实现应该覆盖它。
    ///
    /// `getHeight(WORLD_SURFACE, pos)`: one above the highest non-air block, or the world
    /// bottom for an all-air column. Used by `NaturalSpawner.getRandomPosWithin`; levels
    /// with a real heightmap should override it.
    fn world_surface_y(&self, pos: BlockPos) -> i32 {
        for y in (self.min_y()..=self.max_y()).rev() {
            if !self.block_state(BlockPos::new(pos.x, y, pos.z)).is_air() {
                return y + 1;
            }
        }
        self.min_y()
    }

    /// 这一格所在群系的降水条件，`Biome.getPrecipitationAt(pos, seaLevel)` 加上    /// `Biome.warmEnoughToRain(pos, seaLevel)`。默认平原（测试用），真实实现读区块的
    /// 群系调色板再按 `mc-bamboo-worldgen` 算温度。
    fn precipitation_facts(&self, _pos: BlockPos) -> crate::weather::PrecipitationFacts {
        crate::weather::PrecipitationFacts::PLAINS
    }

    /// 群系取自 `biome_pos`、温度和降水按 `pos` 算的降水条件。官方
    /// `ServerLevel.tickPrecipitation` 只在高度图那一格问一次 `getBiome`，再拿这一个群系去算
    /// 下面一格的 `shouldFreeze` / `getPrecipitationAt`。默认按 `pos` 自己的群系，给群系处处
    /// 相同的夹具用；真实世界覆盖它。
    ///
    /// Precipitation facts with the biome taken at `biome_pos` and temperature at `pos`.
    /// Vanilla `ServerLevel.tickPrecipitation` asks `getBiome` once at the heightmap cell and
    /// uses that one biome for the cell below. Defaults to `pos`'s own biome for fixtures
    /// with a uniform biome; real worlds override it.
    fn precipitation_facts_from(
        &self,
        _biome_pos: BlockPos,
        pos: BlockPos,
    ) -> crate::weather::PrecipitationFacts {
        self.precipitation_facts(pos)
    }

    /// `tickPrecipitation` 的两份天气事实：同一个群系（取在 `biome_pos`），温度分别看
    /// `first` 和 `second`。和调两次 [`Self::precipitation_facts_from`] 相同，缺省就是这么做的；
    /// 真实世界覆盖它，群系只查一次。
    ///
    /// The two precipitation facts of `tickPrecipitation`: one biome (taken at
    /// `biome_pos`), temperatures at `first` and at `second`. Same as two calls of
    /// [`Self::precipitation_facts_from`], which is the default; real worlds override it
    /// to look the biome up once.
    fn precipitation_facts_pair(
        &self,
        biome_pos: BlockPos,
        first: BlockPos,
        second: BlockPos,
    ) -> (
        crate::weather::PrecipitationFacts,
        crate::weather::PrecipitationFacts,
    ) {
        (
            self.precipitation_facts_from(biome_pos, first),
            self.precipitation_facts_from(biome_pos, second),
        )
    }

    /// 这一格的群系注册表 ID，官方 `Level.getBiome(pos)`（八角插值）。自然刷怪的群系表、
    /// 生物按群系挑花色、流浪商人等都读它。没有缺省实现：每个世界都必须说清楚自己的群系，
    /// 夹具显式返回自己的固定群系。
    ///
    /// The biome registry id at this cell, vanilla `Level.getBiome(pos)` (octant
    /// interpolated). Natural spawn tables, biome mob variants, the wandering trader and so
    /// on read it. No default: every level must state its biomes; fixtures return their
    /// fixed biome explicitly.
    fn biome_id(&self, pos: BlockPos) -> i32;

    /// 这一格所在 quart 的群系注册表 ID，官方 `BiomeManager.getNoiseBiomeAtPosition(pos)`
    /// （不插值）。不做全分辨率的环境属性（`SNOW_GOLEM_MELTS`、`CAN_PILLAGER_PATROL_SPAWN`）
    /// 读它。同样没有缺省实现。
    ///
    /// The biome registry id of the quart containing this cell, vanilla
    /// `BiomeManager.getNoiseBiomeAtPosition(pos)` (no interpolation). Environment
    /// attributes without full-resolution biomes read it. No default either.
    fn noise_biome_id(&self, pos: BlockPos) -> i32;

    /// 官方 `ServerLevel.findLightningRod`：在 POI 里按 `LIGHTNING_ROD` 类型、
    /// `ANY` 占用口径、半径 `radius` 取最近的一根，再用 `WORLD_SURFACE - 1`
    /// 的高度过滤（只认露天的那一格），返回它上方一格。并列距离时 POI 遍历序
    /// 里的第一根胜出；没有 POI 数据的视图返回 `None`。
    ///
    /// Vanilla `ServerLevel.findLightningRod`: the closest `LIGHTNING_ROD` POI
    /// (`ANY`, within `radius`) that sits on `WORLD_SURFACE - 1`, mapped to the
    /// cell above it. Ties go to the first in POI traversal order; views without
    /// POI data return `None`.
    fn lightning_rod_near(&self, center: BlockPos, radius: i32) -> Option<BlockPos> {
        let kind = mc_bamboo_data::poi::poi_type_id("lightning_rod")?;
        self.poi_find_closest(center, radius, kind, 2, &|pos| {
            pos.y == self.world_surface_y(pos) - 1
        })
        .map(|pos| pos.above())
    }

    /// 这个区块现在有没有加载。默认都加载；已加载模式的世界覆盖它。
    ///
    /// Whether this chunk is currently loaded. All chunks are loaded by default;
    /// loaded-mode worlds override it.
    fn chunk_is_loaded(&self, _chunk: ChunkPos) -> bool {
        true
    }

    /// `ChunkGenerator.getMobsAt` 的加权表。默认取群系表；对拍场景可以固定候选表。
    ///
    /// The weighted table from `ChunkGenerator.getMobsAt`. Defaults to the biome table;
    /// oracle scenes can supply a fixed candidate table.
    fn natural_spawn_table(
        &self,
        pos: BlockPos,
        category: mc_bamboo_data::spawning::MobCategory,
    ) -> &[mc_bamboo_data::spawning::MobSpawnerDef] {
        mc_bamboo_data::spawning::mobs_for_biome_id(self.biome_id(pos), category)
    }

    /// 按当前位置的完整群系查询自然刷怪代价。
    /// Query natural spawn cost at the full-resolution biome of this position.
    fn natural_spawn_cost(
        &self,
        pos: BlockPos,
        entity_type: i32,
    ) -> Option<mc_bamboo_data::spawning::MobSpawnCostDef> {
        mc_bamboo_data::spawning::for_biome_id(self.biome_id(pos)).spawn_cost(entity_type)
    }

    /// 本世界有没有哪个群系（或刷怪时间线）给这种生物记了自然刷怪代价。为假时
    /// [`Self::natural_spawn_cost`] 处处为空，调用方可以不查群系。只看世界的配置，不看位置。
    ///
    /// Whether any biome (or spawn timeline) of this world charges a natural spawn cost for
    /// this entity type. When false, [`Self::natural_spawn_cost`] is empty everywhere and
    /// callers may skip the biome lookup. Depends on the world's configuration only.
    fn charges_natural_spawn_cost(&self, entity_type: i32) -> bool {
        mc_bamboo_data::spawning::any_spawn_cost(entity_type)
    }

    /// `ChunkGenerator.getMobsAt` 的结构刷怪覆盖：位置落在某结构的覆盖盒里时，用
    /// 该结构的怪物表替换群系表（掠夺者前哨站、女巫小屋等）。没有运行时结构数据的
    /// 实现（测试用的假世界、无结构维度）默认返回 `None`，走群系表。
    ///
    /// The structure spawn override of `ChunkGenerator.getMobsAt`: when a position
    /// lies in a structure's override box, replace the biome table with the
    /// structure's monster list (pillager outposts, swamp huts, ...). Levels with
    /// no runtime structure data default to `None` and fall back to the biome table.
    fn structure_spawn_override(
        &self,
        _pos: BlockPos,
        _category: mc_bamboo_data::spawning::MobCategory,
    ) -> Option<&[mc_bamboo_data::spawning::MobSpawnerDef]> {
        None
    }

    /// `StructureCheck` 对 `#minecraft:cats_spawn_as_black`（`minecraft:swamp_hut` 结构件）的判定：
    /// 官方 `Cat.finalizeSpawn` 通过 `VariantUtils.selectVariantToSpawn` 查该位置是否落在
    /// 女巫小屋结构件内，若是则必选 `minecraft:all_black`（优先级 1）。没有运行时结构数据的
    /// 实现默认返回 `false`。
    ///
    /// `StructureCheck` for `#minecraft:cats_spawn_as_black` (`minecraft:swamp_hut`
    /// piece): `Cat.finalizeSpawn` selects `minecraft:all_black` (priority 1) inside
    /// a swamp hut piece. Levels without runtime structure data default to `false`.
    fn cats_spawn_as_black(&self, _pos: BlockPos) -> bool {
        false
    }

    /// 官方 `StructureManager.getStructureWithPieceAt` 对单个结构的判定：位置所在区块引用的
    /// `structure` 起点里，有没有结构件的盒子含这一格。变种的 `minecraft:structure` 生成条件
    /// 用它；没有运行时结构数据的实现默认返回 `false`。
    ///
    /// Official `StructureManager.getStructureWithPieceAt` for one structure: whether a start of
    /// `structure` referenced by the chunk of the position has a piece box containing it. The
    /// `minecraft:structure` spawn condition of variants uses it; levels without runtime structure
    /// data default to `false`.
    fn structure_piece_at(&self, _pos: BlockPos, _structure: &str) -> bool {
        false
    }

    /// `EnvironmentAttributes.CAN_PILLAGER_PATROL_SPAWN`：群系属性（只有蘑菇岛关掉）
    /// 叠加「早期世界」时间线（主世界时钟 120000 刻之前不刷巡逻队）的结果。
    /// 默认真，供没有时间线的测试世界使用。
    ///
    /// `EnvironmentAttributes.CAN_PILLAGER_PATROL_SPAWN`: the biome attribute (only
    /// mushroom fields disables it) combined with the early-game timeline (no patrols
    /// before overworld-clock tick 120000). Defaults to true for timeless test levels.
    fn can_pillager_patrol_spawn(&self, _pos: BlockPos) -> bool {
        true
    }

    /// `ServerLevel.hasChunksAt(...)`：巡逻队落点周围 10 格的方块是否都已加载。
    /// 默认真，供整块都在的测试世界使用。
    ///
    /// `ServerLevel.hasChunksAt(...)`: whether the 10-block margin around a patrol
    /// landing spot is loaded. Defaults to true for fully-present test levels.
    fn patrol_chunks_loaded(&self, _center: BlockPos, _margin: i32) -> bool {
        true
    }

    /// 不打开物品栏就能确认的普通容器。返回假时仍需按原规则查找。
    /// A regular container known without opening it. False still needs normal lookup.
    fn known_container(&self, _pos: BlockPos) -> bool {
        false
    }

    /// 这一格的物品栏，对应官方的 `getBlockContainer`（摆在方块里的那个）。
    ///
    /// 双箱已经按官方 `CompoundContainer` 的顺序合并成一张表。这一格不是容器方块时
    /// 不调用 `f`，返回 `false`。
    /// 漏斗取放物品时官方会忽略压住箱子的方块（`getContainerAt` 传 `ignoreBeingBlocked=true`），
    /// 所以这里的容器是能取到的那个，和比较器看到的可能不同。
    fn with_container(&mut self, pos: BlockPos, f: &mut dyn FnMut(&mut dyn Container)) -> bool {
        let _ = (pos, f);
        false
    }

    /// 这一格自己那张物品栏里每格有多少个物品，双箱只算这一半。
    ///
    /// 官方的 `BlockEntity.preRemoveSideEffects` 掉落的是方块实体自己的 `getItems`，
    /// 所以它和 [`Level::with_container`] 不同：不合并双箱，也不管压住箱子的方块。
    /// 没有物品表时返回空表，调用方按空槽处理。
    fn own_container_counts(&self, pos: BlockPos) -> Vec<i32> {
        let _ = pos;
        Vec::new()
    }

    /// 比较器从这一格的容器读到的模拟信号，官方 `getRedstoneSignalFromBlockEntity`。
    ///
    /// 双箱按合并后的 54 格算，和被压住读不到时是 0，见 `ChestBlock.getAnalogOutputSignal`。
    fn container_signal(&self, pos: BlockPos) -> i32 {
        let _ = pos;
        0
    }

    /// 这一格 `CommandBlockEntity` 的红石相关字段。这一格不是命令方块、或者世界没有命令方块表时
    /// 是 `None`（官方 `getBlockEntity(pos) instanceof CommandBlockEntity` 不成立）。
    ///
    /// The redstone-facing fields of this cell's `CommandBlockEntity`. `None` when the cell is
    /// not a command block or the world keeps no command block table (official
    /// `getBlockEntity(pos) instanceof CommandBlockEntity` fails).
    fn command_block(&self, pos: BlockPos) -> Option<CommandBlockFlags> {
        let _ = pos;
        None
    }

    /// `CommandBlockEntity.setPowered`。这一格不是命令方块时什么也不做。
    ///
    /// `CommandBlockEntity.setPowered`; does nothing when the cell is not a command block.
    fn set_command_block_powered(&mut self, pos: BlockPos, powered: bool) {
        let _ = (pos, powered);
    }

    /// 写 `CommandBlockEntity.conditionMet`（`markConditionMet` 的结果）。不是命令方块时什么也不做。
    ///
    /// Write `CommandBlockEntity.conditionMet` (what `markConditionMet` computed); does nothing
    /// when the cell is not a command block.
    fn set_command_block_condition_met(&mut self, pos: BlockPos, met: bool) {
        let _ = (pos, met);
    }

    /// `ChestBlockEntity.openersCounter.openCount`：这一刻有几个 `ContainerUser`
    /// 开着这个箱子。陷阱箱的信号和铜傀儡的排队判定读它；没有容器表时返回 0。
    ///
    /// The chest's `ContainerOpenersCounter.openCount`; read by the trapped chest's signal and
    /// the copper golem's queue check. Worlds without a container table report zero.
    fn container_open_count(&self, _pos: BlockPos) -> i32 {
        0
    }

    /// `BaseContainerBlockEntity.isLocked`，只看这一格；没有容器表时都没上锁。
    ///
    /// `BaseContainerBlockEntity.isLocked` for this cell alone. Worlds without a container table
    /// have no locks.
    fn container_locked(&self, _pos: BlockPos) -> bool {
        false
    }

    /// `Container.startOpen/stopOpen`：生物开合箱子，人数增减 `delta`，从零变成有人时排上定期
    /// 复核。声音、开盖和通知由调用方做。
    ///
    /// A mob opening or closing a chest: change the count by `delta` and schedule the periodic
    /// recheck when it leaves zero. The caller does the sound, the lid and the notifications.
    fn change_container_open_count(&mut self, _pos: BlockPos, _delta: i32) {}

    /// 唤醒当前关注这一格或相连容器的方块实体。通知本身不读取电路输入。
    /// Resolve the current listeners (including both halves of a chest) at
    /// notification time. Listener bookkeeping is not a circuit input.
    fn notify_storage_change(&mut self, pos: BlockPos) {
        if !self.has_any_block_entity_watchers() {
            return;
        }
        self.notify_block_entity_cell(pos);
        for other in self.container_positions(pos) {
            if other != pos {
                self.notify_block_entity_cell(other);
            }
        }
    }

    /// 这一格容器背后的方块位置：单箱是这一格，双箱是两半，见 `CompoundContainer.setChanged`。
    ///
    /// 和 [`Level::with_container`] 一样按能取到的那条规则算，被压住的箱子也算能取到。
    fn container_positions(&self, pos: BlockPos) -> Vec<BlockPos> {
        vec![pos]
    }

    /// `TransportItemsBetweenContainers.getTransportTarget` 的只读查询，见
    /// [`BlockView::chest_positions_in`](crate::entity::ctx::BlockView::chest_positions_in)。
    ///
    /// The read-only query behind `getTransportTarget`, see
    /// [`BlockView::chest_positions_in`](crate::entity::ctx::BlockView::chest_positions_in).
    fn chest_positions_in(
        &self,
        _center: BlockPos,
        _horizontal: i32,
        _vertical: i32,
    ) -> Vec<BlockPos> {
        Vec::new()
    }

    /// 带着这一格的漏斗方块实体运行一段代码。这一格没有漏斗实体时不调用 `f`，返回 `false`。
    ///
    /// 实体正在 tick 时已经从表里拿出来了，这里取不到。漏斗的物品在槽位表，不在这个实体上。
    ///
    /// While the entity is ticking it is out of the map, so this cannot see it.
    /// Hopper items live in the slot table, not on the entity.
    fn with_hopper(&mut self, pos: BlockPos, f: &mut dyn FnMut(&mut HopperEntity)) -> bool {
        let _ = (pos, f);
        false
    }

    /// 雕纹书架、唱片机、饰纹陶罐和合成器的槽位表。没有这张表时不调用 `f`。
    ///
    /// Slot list for a chiseled bookshelf, jukebox, decorated pot or crafter. `f` is not called
    /// when the list is absent.
    fn with_slots(
        &mut self,
        pos: BlockPos,
        len: usize,
        f: &mut dyn FnMut(&mut [ItemStack]),
    ) -> bool {
        let _ = (pos, len, f);
        false
    }

    /// 这一格容器现在的槽位。没有容器时是空的。
    ///
    /// The container slots at this position, or an empty list when there is no container.
    fn slots_at(&self, pos: BlockPos) -> Vec<ItemStack> {
        let _ = pos;
        Vec::new()
    }

    /// 这一格的方块实体没了：删掉容器槽位、讲台上的书，关掉开着它的菜单。换掉方块时在掉落
    /// 之后调用（官方 `removeBlockEntity`）；破坏唱片机时 `setTheItem(EMPTY)` 在通知邻居之前
    /// 清空。
    ///
    /// The block entity at this position is gone: drop its container slots and lectern book and
    /// close the menus on it. Runs after the drops when a block is replaced (vanilla
    /// `removeBlockEntity`); breaking a jukebox runs `setTheItem(EMPTY)` before neighbors are
    /// told.
    fn clear_container(&mut self, pos: BlockPos) {
        let _ = pos;
    }

    /// 拿走讲台上的书，换掉讲台时掉落用。假世界没有书。
    ///
    /// Take the book off a lectern, to drop it when the lectern is replaced. Fake worlds have
    /// none.
    fn take_lectern_book(&mut self, pos: BlockPos) -> Option<ItemStack> {
        let _ = pos;
        None
    }

    /// `BlockBehaviour.onExplosionHit` 里的 `state.getDrops`。
    ///
    /// TNT 的 `tntExplosionDropDecay` 默认是假，所以没有 `EXPLOSION_RADIUS`，`explosion_decay`
    /// 不取数。假世界没有战利品表时返回空，这样不会多取 `level.random`。
    ///
    /// `state.getDrops` inside `BlockBehaviour.onExplosionHit`.
    ///
    /// `source_type` 是 `getDirectSourceEntity()` 的实体类型，表里的 `THIS_ENTITY`
    /// （紫颂花和雪的 `entity_properties(this, {})` 看它在不在）。
    ///
    /// `tntExplosionDropDecay` defaults to false, so there is no `EXPLOSION_RADIUS` and
    /// `explosion_decay` draws nothing. A world without loot tables returns nothing, and does
    /// not draw extra `level.random` values. `source_type` is the entity type of
    /// `getDirectSourceEntity()`, the table's `THIS_ENTITY`, which chorus flower and snow
    /// test for with `entity_properties(this, {})`.
    fn explosion_block_drops(
        &mut self,
        state: BlockState,
        pos: BlockPos,
        source_type: Option<i32>,
    ) -> Vec<ItemStack> {
        let _ = (state, pos, source_type);
        Vec::new()
    }

    /// `DESTROY_WITH_DECAY` 爆炸里的 `getDrops`：多一个 `EXPLOSION_RADIUS` 参数，
    /// 战利品表的 `survives_explosion` / `explosion_decay` 按它取随机数。缺省不带半径。
    ///
    /// `getDrops` in a `DESTROY_WITH_DECAY` explosion: the extra `EXPLOSION_RADIUS`
    /// parameter drives `survives_explosion` / `explosion_decay`. Default: no radius.
    fn explosion_block_drops_decayed(
        &mut self,
        state: BlockState,
        pos: BlockPos,
        radius: f32,
        source_type: Option<i32>,
    ) -> Vec<ItemStack> {
        let _ = radius;
        self.explosion_block_drops(state, pos, source_type)
    }

    /// 数据包覆盖的堆肥层数，返回空时走内置分布。
    /// Composting override, falling back to the built-in distribution when absent.
    fn compost_layers(&self, _attempt: CompostAttempt<'_>) -> Option<i32> {
        None
    }

    /// 消耗燃料之前在工作站当前位置求值。缺少世界视图时回落到配方源。
    ///
    /// Evaluate before consuming fuel at this workstation. Without a world view use the
    /// recipe source's fallback.
    fn workstation_fuel(
        &self,
        _machine: &dyn crate::BlockEntity,
        _items: &[ItemStack],
        _fuel: &ItemStack,
        _station: mc_bamboo_recipes::FuelStation,
    ) -> Option<(i32, f32)> {
        None
    }

    /// `Block.getDrops`，`destroyBlock` 在移除方块之前按战利品表算出的每一组。
    /// `breaker_type` 是破坏方块的实体类型（`THIS_ENTITY`），没有实体时是 `None`。
    ///
    /// 空堆也交给调用方 `popResource`：官方对每一组都取三次位置偏移。
    /// 方块 oracle 把表换成空表，这里默认返回空，不额外取数。
    ///
    /// `Block.getDrops`, the stacks `destroyBlock` computes before removing the block.
    /// `breaker_type` is the breaking entity's type (`THIS_ENTITY`), `None` without one.
    /// Even an empty stack reaches `popResource` in vanilla, which draws three position
    /// offsets. The block oracle empties those tables, so the default here draws nothing.
    fn block_loot_drops(
        &mut self,
        state: BlockState,
        pos: BlockPos,
        breaker_type: Option<i32>,
    ) -> Vec<ItemStack> {
        let _ = (state, pos, breaker_type);
        Vec::new()
    }

    /// 转换方块前的交互掉落表。独立方块环境只提供核心的垂根掉落。
    /// Block interaction loot before transformation. Standalone levels only know the core roots drop.
    fn interact_loot(
        &mut self,
        _pos: BlockPos,
        _state: BlockState,
        table: &str,
        _player: i32,
        _tool: &ItemStack,
    ) -> Vec<ItemStack> {
        if table == "minecraft:till/rooted_dirt" {
            vec![ItemStack::new(mc_bamboo_data::items::HANGING_ROOTS, 1)]
        } else {
            Vec::new()
        }
    }

    /// `Block.dropFromBlockInteractLootTable` 的求值部分：按 `block_interact` 参数集（方块中心、
    /// 状态、可选的方块实体和交互实体，没有工具）求一张表，走表自己的随机序列。缺省没有
    /// 收获物，和对拍里清空的表一致。
    ///
    /// The evaluation part of `Block.dropFromBlockInteractLootTable` with the `block_interact`
    /// parameters (centre, state, optional block entity and interacting entity, no tool), using
    /// the table's random sequence. No items by default, matching the oracle's emptied tables.
    fn block_interact_loot(
        &mut self,
        table: &str,
        state: BlockState,
        pos: BlockPos,
        interacting: Option<crate::entity::EntityUid>,
    ) -> Vec<ItemStack> {
        let _ = (table, state, pos, interacting);
        Vec::new()
    }

    /// 求值一张考古战利品表，返回第一个物品堆。
    /// Evaluate an archaeology loot table and return its first stack.
    fn brush_loot(
        &mut self,
        _pos: BlockPos,
        _table: &str,
        _seed: i64,
        _player: i32,
        _tool: &ItemStack,
    ) -> ItemStack {
        ItemStack::empty()
    }

    /// 写客户端渲染可刷方块所需的标签。
    /// Write the update tag the client uses to render the brushable block.
    fn set_brush_update_tag(&mut self, _pos: BlockPos, _tag: &Tag) {}

    /// 生物死时的战利品，取战利品表自己的随机序列。默认不掉落。
    ///
    /// Mob death loot. The draw uses the table's random sequence. Default: nothing.
    fn mob_loot_drops(
        &mut self,
        loot: crate::entity::mob::MobDeathLoot,
        victim_entity: &crate::entity::Entity,
    ) -> Vec<ItemStack> {
        let _ = (loot, victim_entity);
        Vec::new()
    }

    /// `dropFromShearingLootTable` / `dropFromGiftLootTable`：原点和实体本身（剪毛时还有工具）。
    /// 缺省没有掉落。
    ///
    /// `dropFromShearingLootTable` / `dropFromGiftLootTable`: origin and this entity, plus the
    /// tool when shearing. No drops by default.
    fn entity_loot_drops(
        &mut self,
        request: crate::entity::mob::EntityLootRequest,
    ) -> Vec<ItemStack> {
        let _ = request;
        Vec::new()
    }

    /// `AbstractVillager.getOffers()` 的懒生成（`updateTrades`）：按村民的职业、等级、
    /// 品种和位置求交易表，随机源和打开交易界面时是同一套。`None` 表示这个世界生成不了。
    ///
    /// The lazy generation in `AbstractVillager.getOffers()` (`updateTrades`): evaluate the
    /// offers for the villager's profession, level, type and position, from the same
    /// random sources the trading screen uses. `None` when this level cannot generate.
    fn merchant_offers(
        &mut self,
        request: &crate::entity::mob::villager::MerchantOffersRequest,
    ) -> Option<Vec<mc_bamboo_protocol::merchant::MerchantOffer>> {
        let _ = request;
        None
    }

    /// 巡逻队先在全员中抽签，再检查旁观和村庄。首列为加入次序。
    /// Patrols draw from the entire list before checking spectator and village status.
    /// The first field is the join order.
    fn patrol_players(&self, visit: &mut dyn FnMut(u64, mc_bamboo_core::Vec3, bool)) {
        let mut index = 0;
        self.for_each_player(&mut |p| {
            visit(index, p.position, p.spectator);
            index += 1;
        });
    }

    /// 世界里的玩家，供生物 AI 查询。
    fn for_each_player(&self, _visit: &mut dyn FnMut(&crate::entity::ctx::PlayerView)) {}

    /// 按 uid 找 [`Self::for_each_player`] 名单里的一名玩家。缺省逐个比；游戏层的世界
    /// 在缓存好的视图上二分查找。
    ///
    /// One player of the [`Self::for_each_player`] list by uid. The default
    /// compares one by one; the game layer binary-searches its cached views.
    fn player_view(&self, uid: crate::entity::EntityUid) -> Option<crate::entity::ctx::PlayerView> {
        let mut found = None;
        self.for_each_player(&mut |player| {
            if player.uid == uid {
                found = Some(*player);
            }
        });
        found
    }

    /// 玩家装备按装备槽枚举顺序排列，供可见度查询读取。
    ///
    /// Player equipment in slot ordinal order for visibility queries.
    fn player_visibility_equipment(&self, _uid: EntityUid) -> [Option<&ItemStack>; 8] {
        [None; 8]
    }

    /// 玩家快捷栏九格（官方 `Inventory` 的 0–8 格）。找不到这名玩家（测试、对拍的假世界）时
    /// 是 `None`，通了红石的架子就按「手上那件在第 0 格、其余是空的」算。
    ///
    /// The player's nine hotbar slots (`Inventory` slots 0–8 in vanilla). `None` without such
    /// a player (tests, oracle fake worlds); a powered shelf then assumes the held stack sits
    /// in slot 0 and the rest are empty.
    fn player_hotbar(&self, _uid: EntityUid) -> Option<[ItemStack; 9]> {
        None
    }

    /// 和 [`Self::for_each_player`] 同一份名单，按值返回；给降频算档用。
    /// 默认实现仍然走一遍 `for_each_player`，两种驱动看到同一份玩家。
    fn player_views(&self) -> Vec<crate::entity::ctx::PlayerView> {
        let mut out = Vec::new();
        self.for_each_player(&mut |player| out.push(*player));
        out
    }

    /// `Entity.isInWaterOrRain()`：这名玩家的身体碰水，或者脚下 / 碰撞盒顶上在下雨。
    /// 方块层只有方块状态和天气，默认判定雨；游戏层覆盖它，补上玩家碰撞盒真正
    /// 接触 `#water` 的那部分。
    ///
    /// `Entity.isInWaterOrRain()`: the player touches water or rain is falling at
    /// the feet / bounding-box top. The block layer only sees block states and
    /// weather; the game layer overrides this to add body contact with `#water`.
    fn player_in_water_or_rain(&self, player: &crate::entity::ctx::PlayerView) -> bool {
        let feet = mc_bamboo_core::BlockPos::containing(player.position);
        let top = mc_bamboo_core::BlockPos::containing(mc_bamboo_core::Vec3::new(
            player.position.x,
            player.position.y + f64::from(player.height),
            player.position.z,
        ));
        self.is_raining_at(feet) || self.is_raining_at(top)
    }

    /// 玩家最近一次进入所在段的顺序，和实体表共用序号。
    /// The player's latest section entry, on the same counter as the entity store.
    fn player_section_order(&self, _uid: EntityUid) -> u64 {
        0
    }

    /// 刷怪蛋写入刷怪笼时检查的 `PlayerList.isOp`，与游戏模式无关。
    ///
    /// `PlayerList.isOp` for spawn eggs on spawners, independent of game mode.
    fn player_is_op(&self, _uid: EntityUid) -> bool {
        false
    }

    /// 这名玩家在不在床上（`LivingEntity.isSleeping()`）。末影珍珠决定要不要传送主人时读它。
    ///
    /// Whether this player is sleeping (`LivingEntity.isSleeping()`), read when an
    /// ender pearl decides whether it may teleport its owner.
    fn player_sleeping(&self, _uid: EntityUid) -> bool {
        false
    }

    /// 这名玩家的 `Player.getSleepTimer()`：睡着时涨到 100 封顶，醒来后从 100 涨到
    /// 110 归零。猫的 `CatRelaxOnOwnerGoal.stop` 读它决定送不送礼。
    ///
    /// This player's `Player.getSleepTimer()`: up to 100 while asleep, then from 100
    /// to 110 and back to 0 after waking. `CatRelaxOnOwnerGoal.stop` reads it.
    fn player_sleep_timer(&self, _uid: EntityUid) -> i32 {
        0
    }

    /// `CatalystListener.handleGameEvent` 读玩家的 `wasExperienceConsumed()` 和
    /// `Player.getBaseExperienceReward`：不是玩家或已消耗过经验返回 `None`；
    /// 否则 `keepInventory || isSpectator()` 返回 `Some(0)`，其余返回
    /// `Some((experienceLevel * 7).min(100))`。
    ///
    /// Player experience reward for `CatalystListener.handleGameEvent`: `None` if not
    /// a player or `wasExperienceConsumed()` is already true; otherwise `Some(0)` under
    /// `keepInventory` or spectator mode, or `Some((experienceLevel * 7).min(100))`.
    fn player_catalyst_experience(&self, _uid: EntityUid) -> Option<i32> {
        None
    }

    /// 标记玩家 `LivingEntity.skipDropExperience()`（`wasExperienceConsumed = true`）。
    ///
    /// Mark `LivingEntity.skipDropExperience()` on a player (`wasExperienceConsumed = true`).
    fn mark_player_experience_consumed(&mut self, _uid: EntityUid) {}

    /// `Player.canEat(false)`：这名玩家现在吃不吃得下不是「随时能吃」的东西——能力无敌
    /// （创造、旁观）或者饱食度没满。蛋糕读它。方块层自己的世界里没有饱食度，缺省是真。
    ///
    /// `Player.canEat(false)`: whether this player can eat something that is not always
    /// edible right now, i.e. invulnerable by ability (creative, spectator) or not full.
    /// Cake reads it. The block layer's own worlds have no food level, so it defaults to true.
    fn player_can_eat(&self, _uid: EntityUid) -> bool {
        true
    }

    /// `player.getFoodData().eat(nutrition, saturationModifier)`：给这名玩家加饱食度和饱和度
    /// （蛋糕的一口）。缺省什么都不做。
    ///
    /// `player.getFoodData().eat(nutrition, saturationModifier)`: feed this player (a bite of
    /// cake). A no-op by default.
    fn feed_player(&mut self, _uid: EntityUid, _nutrition: i32, _saturation_modifier: f32) {}

    // 试炼刷怪笼的世界副作用。方块层只跑状态机，这些副作用里需要游戏层数据
    // （玩家的不祥效果、装备表、战利品表、实体位置）的都由游戏层实现；缺省是
    // 「没有玩家 / 不生成 / 不掉落」，只读测试世界和方块 oracle 走这一条。
    // The trial spawner's world side effects. The block layer only runs the state
    // machine; hooks that need game-layer data default to no players / no spawn /
    // no drops, which the block oracle and read-only test worlds use.

    /// `PlayerDetector.detect` 的候选玩家：`pos` 附近 `range` 格内、带不祥效果和眼睛
    /// 位置的玩家。视线遮挡由方块层用 [`World::clip_visual`] 再滤。默认没有玩家。
    fn trial_spawner_players(&self, _pos: BlockPos, _range: f64) -> Vec<TrialSpawnerPlayer> {
        Vec::new()
    }

    /// `EquipmentTable` 套到一只还没放进世界的生物上：按战利品表给装备槽，写
    /// 掉率。返回被替换掉、要按掉落几率掉出来的旧装备（调用方 `spawnAtLocation`）。
    /// 默认不做事、不掉落。
    fn equip_mob(
        &mut self,
        _entity: &mut crate::entity::Entity,
        _equipment: &Tag,
    ) -> Vec<mc_bamboo_protocol::item::ItemStack> {
        Vec::new()
    }

    /// `TrialSpawner.ejectReward`：按战利品表在 `pos` 弹出一组奖励，返回有没有弹过。
    /// 默认不弹。
    fn trial_spawner_eject_reward(&mut self, _pos: BlockPos, _loot_table: &str) -> bool {
        false
    }

    /// [`Self::trial_spawner_eject_reward`] 的战利品部分：只算出要弹的物品，不生成实体。
    /// 表不存在时是 `None`。世界方块事件有人听时由 [`World`] 自己生成实体。
    ///
    /// The loot half of [`Self::trial_spawner_eject_reward`]: the items only, no entities.
    /// `None` when the table is missing. With a world block listener [`World`] spawns them.
    fn trial_spawner_reward_items(
        &mut self,
        _pos: BlockPos,
        _loot_table: &str,
    ) -> Option<Vec<ItemStack>> {
        None
    }

    /// `TrialSpawnerStateData.getDispensingItems`：按战利品表和 lowResolutionPosition
    /// 求出一组（数量为 1 的物品堆，权重 = 原数量）。默认空。
    fn trial_spawner_dispensing(
        &mut self,
        _pos: BlockPos,
        _loot_table: &str,
    ) -> Vec<(ItemStack, i32)> {
        Vec::new()
    }

    /// `resetAfterBecomingOminous`：变成不祥试炼时让已记录的生物消失。默认不做事。
    fn trial_spawner_discard_mobs(&mut self, _mobs: &[[u8; 16]]) {}

    /// `shouldMobBeUntracked`：这只已记录的生物是否已经不活 / 太远 / 换维度。
    /// 默认只在实体不存在时算「已不活」。
    fn trial_spawner_mob_untracked(&self, uuid: [u8; 16], _pos: BlockPos) -> bool {
        !self.has_mob_uuid(&uuid)
    }

    /// `getOrCreateDisplayEntity` 能不能造出显示实体。默认可以，让刷怪笼从
    /// `inactive` 推进到 `waiting_for_players`。
    fn trial_spawner_has_display_entity(&self) -> bool {
        true
    }

    // 宝库的世界副作用。方块层只跑状态机；需要游戏层数据的（玩家探测、VAULT
    // 战利品表、世界随机源、玩家物品栏）由游戏层实现，缺省是「没有玩家 / 空奖励 /
    // 不消耗」，只读测试世界和方块 oracle 走这一条。

    /// `PlayerDetector.detect` 的候选玩家：`pos` 附近 `range` 格内的玩家 UUID
    /// （`INCLUDING_CREATIVE_PLAYERS`、`lineOfSight=false`）。默认没有玩家。
    fn vault_players(&self, _pos: BlockPos, _range: f64) -> Vec<[u8; 16]> {
        Vec::new()
    }

    /// `resolveItemsToEject`：按 VAULT 战利品表（玩家 luck / this_entity / 钥匙 tool）
    /// 弹出一组物品。默认空。
    fn vault_resolve_reward(
        &mut self,
        _pos: BlockPos,
        _player: [u8; 16],
        _key: &ItemStack,
        _loot_table: &str,
    ) -> Vec<ItemStack> {
        Vec::new()
    }

    /// `getRandomDisplayItemFromLootTable`：用世界随机源从表里取一件展示物品。
    /// 默认空。
    fn vault_random_display_item(&mut self, _loot_table: &str, _pos: BlockPos) -> ItemStack {
        ItemStack::empty()
    }

    /// `ItemStack.consume`：消耗玩家手里的 `count` 把钥匙。默认不消耗。
    fn vault_consume_key(&mut self, _player: [u8; 16], _count: i32) {}

    /// 现实中的本地日期，不是世界时间。
    ///
    /// The local calendar date, independent of the world clock.
    fn is_halloween(&self) -> bool {
        false
    }

    /// 箭命中时更新射手的攻击目标，射中非活体时清除。
    /// Update the shooter's attack memory at impact, clearing it for nonliving hits.
    fn set_player_last_hurt_mob(&mut self, _uid: EntityUid, _target: Option<EntityUid>) {}

    /// 玩家 `uid` 造成 `source` 这次伤害时要带上的信息；`victim` 是被打的生物（求
    /// `mob_experience` 的条件用）。
    ///
    /// What a damage `source` caused by player `uid` carries; `victim` is the mob struck (for the
    /// `mob_experience` conditions).
    fn player_mob_attack(
        &self,
        _uid: EntityUid,
        _source: &crate::entity::mob::DamageSource,
        _victim: Option<&crate::enchantment::attack::Struck>,
    ) -> Option<crate::entity::mob::PlayerMobAttack> {
        None
    }

    /// 玩家主手的物品，空手和不在本岛是 `None`。 / A player's main-hand item; `None` when empty or absent.
    fn player_weapon(&self, _uid: EntityUid) -> Option<mc_bamboo_protocol::item::ItemStack> {
        None
    }

    /// 一个实体（按 UUID 找它的计分板名字）所在的队伍，和
    /// [`PlayerView::team`](crate::entity::ctx::PlayerView::team) 用同一套下标。默认谁都不在队伍里。
    ///
    /// The team of an entity looked up by UUID, indexed like `PlayerView::team`.
    fn entity_team(&self, _uuid: &[u8; 16]) -> Option<u32> {
        None
    }

    /// 计分板队伍的碰撞规则，0 为始终碰撞。
    ///
    /// Scoreboard team collision rule, with 0 for always.
    fn team_collision_rule(&self, _index: u32) -> i32 {
        0
    }

    /// 有没有队伍的碰撞规则不是「始终」。没有的话推挤不用查任何队伍。
    ///
    /// Whether any team has a collision rule other than "always". Without one,
    /// pushing need not look up any team.
    fn team_collisions_restricted(&self) -> bool {
        false
    }

    /// 官方 `ServerPlayer.canHarmPlayer`：PVP 开着，并且 `doTeamsAllowDamage` 放行
    /// （不同队，或者这一队允许友军伤害）。参数是两名玩家的队伍下标。
    ///
    /// Official `ServerPlayer.canHarmPlayer`: PVP is on and `doTeamsAllowDamage` agrees
    /// (different teams, or the team allows friendly fire). The arguments are the two
    /// players' team indexes.
    fn players_can_harm(&self, _attacker: Option<u32>, _target: Option<u32>) -> bool {
        true
    }

    /// 官方 `Entity.doTeamsAllowDamage`：攻击方没队伍、两边不同队，或这一队允许友军伤害。
    /// 参数为双方的队伍下标；与 `players_can_harm` 不同，这里不叠 `pvp` 规则。
    ///
    /// Official `Entity.doTeamsAllowDamage`: the attacker has no team, the two are in
    /// different teams, or the team allows friendly fire. The arguments are the two
    /// team indexes; unlike `players_can_harm`, this does not fold in the `pvp` rule.
    fn teams_allow_damage(&self, _attacker: Option<u32>, _target: Option<u32>) -> bool {
        true
    }

    /// `getSkyDarken()`。天色由主控的时钟和天气发布，这一层只读快照。
    fn sky_darken(&self) -> i32 {
        0
    }

    /// 岛级的方块变更版本戳，见 [`BlockView::block_change_stamp`](crate::entity::ctx::BlockView::block_change_stamp)。
    /// 默认 0：没有版本戳的世界不复用视线结果。
    ///
    /// Island-level block-change stamp; 0 by default means no sight-result reuse.
    fn block_change_stamp(&self) -> u64 {
        0
    }

    /// `Level.isBrightOutside()`：主世界没有固定时间，`skyDarken < 4` 就是白天。
    fn is_bright_outside(&self) -> bool {
        !self.dimension_has_fixed_time() && self.sky_darken() < 4
    }

    /// `DimensionType.hasFixedTime()`：读 [`Level::dimension`]。主世界为假，下界和末地为真。
    ///
    /// `DimensionType.hasFixedTime()` from [`Level::dimension`]: false in the overworld,
    /// true in the Nether and the End.
    fn dimension_has_fixed_time(&self) -> bool {
        self.dimension().has_fixed_time
    }

    /// 维度默认时间线及当前测试追加的层。 / Default dimension timelines plus any active test layers.
    fn timelines(&self) -> crate::sky::Timelines {
        crate::sky::Timelines::of(self.dimension())
    }

    /// `EnvironmentAttributes.BEES_STAY_IN_HIVE`：`day` 时间线和天气层。
    /// 没有天气的维度主控发布的是晴天，天气层自然不起作用。
    /// 对拍夹具可以直接给官方那一侧算出的布尔值。
    ///
    /// `EnvironmentAttributes.BEES_STAY_IN_HIVE`: the `day` timeline and
    /// the weather layers. Dimensions without weather are published as clear.
    fn bees_stay_in_hive(&self) -> bool {
        self.timelines()
            .bees_stay_in_hive_in(self.dimension(), self.clock_ticks())
            || self.block_weather().rain_level > 0.0
            || self.block_weather().thunder_level > 0.0
    }

    /// `EnvironmentAttributes.CREAKING_ACTIVE`：有 `day` 时间线时按当前时钟求值。
    /// Use the current clock when the day track is active.
    fn creaking_active(&self) -> bool {
        self.timelines()
            .creaking_active_in(self.dimension(), self.clock_ticks())
    }

    /// `EnvironmentAttributes.EYEBLOSSOM_OPEN`：主世界按 `day` 时间线求值；
    /// 没有这条时间线的维度停在 `DEFAULT`，是 `None`。
    ///
    /// `EnvironmentAttributes.EYEBLOSSOM_OPEN`: the `day` timeline in the overworld,
    /// `None` (`DEFAULT`) in dimensions without it.
    fn eyeblossom_open(&self) -> Option<bool> {
        self.timelines()
            .eyeblossom_open_in(self.dimension(), self.clock_ticks())
    }

    /// `EnvironmentAttributes.MONSTERS_BURN`：按 `day` 时间线在 [`Level::clock_ticks`] 处求值。
    /// Read the day track at the current clock tick.
    fn monsters_burn(&self) -> bool {
        self.timelines()
            .monsters_burn_in(self.dimension(), self.clock_ticks())
    }

    /// `EnvironmentAttributes.VILLAGER_ACTIVITY`：主控按主世界时钟和
    /// `villager_schedule.json` 关键帧发布给各岛，和 `sky_darken` 走同一条路径。
    ///
    /// `EnvironmentAttributes.VILLAGER_ACTIVITY`: published by the master from the
    /// overworld clock and `villager_schedule.json` keyframes, on the same path as
    /// `sky_darken`.
    fn villager_activity(&self) -> crate::entity::mob::brain::Activity {
        crate::sky::villager_activity_in(self.dimension(), self.clock_ticks())
    }

    /// `EnvironmentAttributes.BABY_VILLAGER_ACTIVITY`：幼年村民的日程活动。
    ///
    /// `EnvironmentAttributes.BABY_VILLAGER_ACTIVITY`: the baby villager schedule activity.
    fn baby_villager_activity(&self) -> crate::entity::mob::brain::Activity {
        crate::sky::baby_villager_activity_in(self.dimension(), self.clock_ticks())
    }

    /// `EnvironmentAttributes.SNOW_GOLEM_MELTS`：这个属性不是全分辨率群系，官方按
    /// `getNoiseBiomeAtPosition` 取这一格所在 quart 的群系，再查生成的表。
    /// 生成的表是群系修饰叠在缺省值假上的结果；群系只会把它改成真，所以叠在维度层
    /// （下界为真）上就是两者取或。夹具可以覆盖它，模拟热群系。
    ///
    /// `EnvironmentAttributes.SNOW_GOLEM_MELTS`: not a full-resolution attribute, so
    /// vanilla reads the quart biome via `getNoiseBiomeAtPosition`, then the generated
    /// table. The table overlays the biome modifier on the false default; biomes only
    /// ever set it to true, so on top of the dimension layer (true in the Nether) the
    /// result is the two or-ed. Oracles can override it for hot biomes.
    fn snow_golem_melts(&self, pos: BlockPos) -> bool {
        self.dimension().attributes.snow_golem_melts
            || mc_bamboo_data::spawning::SNOW_GOLEM_MELTS
                .get(usize::try_from(self.noise_biome_id(pos)).unwrap_or(usize::MAX))
                .copied()
                .unwrap_or(false)
    }

    /// 时间线之前的火焰烧尽属性，按所在四分之一格的群系采样。
    /// Fire burnout before timelines, sampled from the containing quart biome.
    fn fire_burnout_base(&self, pos: BlockPos) -> bool {
        self.dimension().attributes.increased_fire_burnout
            || core_fire_burnout(self.noise_biome_id(pos))
    }

    /// `getOverworldClockTime()`：主世界时钟的整数刻，和算 `skyDarken` 的是同一个值。
    /// 默认 0（新世界的第一刻）。
    fn clock_ticks(&self) -> i64 {
        0
    }

    /// 数据包覆盖的实时地物表。默认使用内置放置器。
    /// Live feature tables from packs. Use the built-in placer by default.
    fn live_features(&self) -> Option<std::sync::Arc<dyn crate::features::FeaturePlacer>> {
        None
    }

    /// `WorldGenLevel.getSeed()`：世界种子，史莱姆区块读它。默认 0。
    ///
    /// `WorldGenLevel.getSeed()`: the world seed, read for slime chunks. Defaults to 0.
    fn world_seed(&self) -> i64 {
        0
    }

    /// 区块的 `InhabitedTime`：区域难度读它。默认 0。
    fn inhabited_time(&self, _chunk: ChunkPos) -> i64 {
        0
    }

    /// `PoiManager.existsAtPosition` / `getType`：这一格登记的 POI 类型 ID，
    /// `None` 表示没有。默认没有（只读测试视图）。
    fn poi_type_at(&self, _pos: BlockPos) -> Option<u8> {
        None
    }

    /// `PoiManager.getCountInRange`：以 `center` 为心、`radius` 格内
    /// 指定类型 / 占用口径的记录条数。默认 0。
    ///
    /// `occupancy`：`0 = HAS_SPACE`、`1 = IS_OCCUPIED`、`2 = ANY`。
    fn poi_count_in_range(
        &self,
        _center: BlockPos,
        _radius: i32,
        _kind: u8,
        _occupancy: u8,
    ) -> usize {
        0
    }

    /// `PoiManager.findClosest`：按官方遍历序取距离最近的一格；并列时取遍历序
    /// 第一个。默认没有。
    fn poi_find_closest(
        &self,
        _center: BlockPos,
        _radius: i32,
        _kind: u8,
        _occupancy: u8,
        _position_filter: &dyn Fn(BlockPos) -> bool,
    ) -> Option<BlockPos> {
        None
    }

    /// `PoiManager.getInRange`：按官方遍历序返回半径内匹配类型位掩码（`1 << kind`）
    /// 与占用口径的全部 `(kind, pos)`。默认为空。
    ///
    /// `PoiManager.getInRange`: all `(kind, pos)` within `radius` matching `type_mask`
    /// (`1 << kind`) and `occupancy`, in vanilla traversal order. Empty by default.
    fn poi_in_range(
        &self,
        _center: BlockPos,
        _radius: i32,
        _type_mask: u32,
        _occupancy: u8,
    ) -> Vec<(u8, BlockPos)> {
        Vec::new()
    }

    /// `PoiManager.take`：在 `pos` 处若存在匹配 `type_mask` 且 `HAS_SPACE` 的 POI 则扣一张票。
    ///
    /// `PoiManager.take`: consumes one ticket at `pos` if a matching `HAS_SPACE` POI exists.
    fn poi_take(&mut self, _pos: BlockPos, _type_mask: u32) -> bool {
        false
    }

    /// `PoiManager.release`：归还 `pos` 处 POI 的一张票。
    ///
    /// `PoiManager.release`: releases one ticket for the POI at `pos`.
    fn poi_release(&mut self, _pos: BlockPos) -> bool {
        false
    }

    /// 向记忆所在的维度归还村民的票。 / Return a villager's ticket in its remembered dimension.
    fn release_remembered_poi(&mut self, poi: crate::entity::mob::villager::RememberedPoi) {
        if self.dimension().dim == poi.dimension
            && self
                .poi_type_at(poi.pos)
                .is_some_and(|kind| poi.matches(kind))
        {
            self.poi_release(poi.pos);
        }
    }

    /// `ServerLevel.sectionsToVillage(SectionPos.of(pos))`。默认 7（不可达）。
    fn poi_sections_to_village(&self, _pos: BlockPos) -> i32 {
        7
    }

    /// `ServerLevel.isCloseToVillage(pos, sections)`。默认假。
    fn poi_is_close_to_village(&self, _pos: BlockPos, _sections: i32) -> bool {
        false
    }

    /// `ServerLevel.getRaidAt(pos)`：`Raids.getNearbyRaid` 找到的那场袭击。
    /// 默认没有袭击（夹具 / 非主世界）。
    ///
    /// `ServerLevel.getRaidAt(pos)`: the raid found by `Raids.getNearbyRaid`;
    /// none by default (fixtures / non-overworld dimensions).
    fn raid_at(&self, _pos: BlockPos) -> Option<crate::entity::raid::RaidView> {
        None
    }

    /// 末地的龙战给龙看的那几个数（`ServerLevel.getDragonFight()`）。缺省没有龙战。
    ///
    /// What the dragon reads from `ServerLevel.getDragonFight()`; none by default.
    fn dragon_fight_view(&self) -> Option<crate::entity::mob::ender_dragon::FightView> {
        None
    }

    /// `getHeightmapPos(MOTION_BLOCKING_NO_LEAVES, pos).getY()`。缺省和
    /// [`Self::heightmap_y`] 一样（不分树叶）；有真实高度图的实现覆盖它。
    ///
    /// `getHeightmapPos(MOTION_BLOCKING_NO_LEAVES, pos).getY()`.
    fn heightmap_no_leaves_y(&self, pos: BlockPos) -> i32 {
        self.heightmap_y(pos)
    }

    /// `Level.isDarkOutside()`：没有固定时间的维度里 `skyDarken >= 4`，有固定时间的维度恒假。
    /// 床的 `when_dark` 规则走这个判断。
    ///
    /// `Level.isDarkOutside()`: `skyDarken >= 4` in dimensions without a fixed time,
    /// always false otherwise. The bed's `when_dark` rule uses it.
    fn is_dark_outside(&self) -> bool {
        !self.dimension_has_fixed_time() && self.sky_darken() >= 4
    }

    /// 精确驱动处理生物打玩家。普通命中直接返回结果，睡眠命中把床位交给世界，
    /// 以便解除占用并从下床处继续结算。没有玩家借用时返回 `None`，由效果阶段执行。
    /// `attacker` 是正在 tick 的生物，死亡消息读取它的名字。
    ///
    /// Resolve an ordinary mob hit immediately. For a sleeper, return the bed so the world
    /// can vacate it before resuming damage. Without player access, defer the hit as an effect.
    /// The current attacker supplies the name for the death message while outside the entity table.
    fn hurt_player_now(
        &mut self,
        _target: crate::entity::EntityUid,
        _source: crate::entity::mob::DamageSource,
        _amount: f32,
        _attacker: Option<&crate::entity::EntityPublic>,
    ) -> Option<PlayerHit> {
        None
    }

    /// 世界清理床后，从下床位置继续这次已通过判定的伤害。
    /// Resume an accepted hit at the bed exit after the world has vacated the bed.
    fn finish_waking_hit(
        &mut self,
        _target: crate::entity::EntityUid,
        _source: crate::entity::mob::DamageSource,
        _amount: f32,
        _attacker: Option<&crate::entity::EntityPublic>,
        _accepted: AcceptedHit,
        _spot: Option<crate::respawn::RespawnSpot>,
    ) -> PlayerHurtNow {
        PlayerHurtNow::default()
    }

    /// 精确驱动当场对玩家调一次 `LivingEntity.applyItemBlocking(level, source, amount)`
    /// （山羊冲撞在伤害之外单独问一次盾牌，挡下了就把击退减半）。返回挡下的量和
    /// 这期间攒下的游戏事件（破盾 `stopUsingItem` 的 `ITEM_INTERACT_FINISH`），事件由
    /// 世界按顺序投递；`None` 表示这一层做不到，按没挡算。
    ///
    /// Calls `LivingEntity.applyItemBlocking(level, source, amount)` on a player at once
    /// in the precise driver (a goat ram asks the shield separately from the damage and
    /// halves the knockback when it blocks). Returns the blocked amount and the game
    /// events queued meanwhile (the `ITEM_INTERACT_FINISH` of a disabling
    /// `stopUsingItem`), which the world delivers in order; `None` means this level
    /// cannot, which counts as not blocked.
    fn apply_item_blocking_now(
        &mut self,
        _target: crate::entity::EntityUid,
        _source: crate::entity::mob::DamageSource,
        _amount: f32,
    ) -> Option<(f32, Vec<PendingGameEvent>)> {
        None
    }

    /// 精确驱动当场读一名玩家装备上被打者一侧的 `post_attack` 附魔效果（荆棘），按官方
    /// `EquipmentSlot.VALUES` 的顺序。`None` 表示这一层读不到玩家，这时打他的伤害也一定是
    /// 延后落地的，效果由落地那一方补跑。
    ///
    /// Reads the victim-side `post_attack` enchantment effects (Thorns) on a player's equipment
    /// at once in the precise driver, in vanilla `EquipmentSlot.VALUES` order. `None` means this
    /// level cannot reach the player; a hit on them is then deferred too, and whoever lands it
    /// runs the effects.
    fn player_victim_effects_now(
        &self,
        _target: EntityUid,
    ) -> Option<Vec<crate::entity::post_attack::VictimEffect>> {
        None
    }

    /// 精确驱动当场给玩家这个装备槽的物品跑一次 `hurtAndBreak(amount, level, player, onBreak)`
    /// （`change_item_damage`）。`false` 表示这一层做不到。
    ///
    /// Runs `hurtAndBreak(amount, level, player, onBreak)` on the item in this slot of a player
    /// at once in the precise driver (`change_item_damage`). `false` means this level cannot.
    fn damage_player_item_now(
        &mut self,
        _target: EntityUid,
        _slot: mc_bamboo_protocol::packet::play::EquipmentSlot,
        _amount: i32,
    ) -> bool {
        false
    }

    /// 精确驱动当场从玩家自己的随机源取一次 `nextFloat()`（`DamageEntity` 的
    /// `Mth.randomBetween`）。`None` 表示这一层做不到，调用方改成延后的
    /// [`Effect::HurtPlayerBetween`]。
    ///
    /// Draws one `nextFloat()` from the player's own random at once in the precise driver
    /// (`DamageEntity`'s `Mth.randomBetween`). `None` means this level cannot, and the caller
    /// defers an [`Effect::HurtPlayerBetween`].
    fn player_random_float_now(&mut self, _target: EntityUid) -> Option<f32> {
        None
    }

    /// 精确驱动当场把玩家放到 `position`（末影珍珠的 `ServerPlayer.teleport` 落点）。
    /// `None` 表示这一层做不到，调用方改成延后的 [`Effect::EnderPearlTeleport`]。
    ///
    /// Apply an ender pearl teleport to a player at once in the precise driver.
    /// `None` means this level cannot, and the caller defers an
    /// [`Effect::EnderPearlTeleport`].
    fn teleport_player_now(
        &mut self,
        _target: crate::entity::EntityUid,
        _position: mc_bamboo_core::Vec3,
        _portal_cooldown: bool,
    ) -> Option<crate::entity::thrown_egg::PearlTeleport> {
        None
    }

    /// 精确驱动当场给玩家一次 `LivingEntity.knockback(strength, dx, dz)`（山羊冲撞）。
    /// `false` 表示这一层做不到，这次击退就没有了。
    ///
    /// Applies one `LivingEntity.knockback(strength, dx, dz)` to a player at once in the
    /// precise driver (a goat ram). `false` means this level cannot, and the push is lost.
    fn knock_back_player_now(
        &mut self,
        _target: crate::entity::EntityUid,
        _strength: f64,
        _direction: (f64, f64),
    ) -> bool {
        false
    }

    /// 玩家这一刻的 `KNOCKBACK_RESISTANCE` 属性值（疣猪兽顶飞读它）。`None` 表示这一层
    /// 读不到，按 0 算。
    ///
    /// The player's current `KNOCKBACK_RESISTANCE` attribute value (read by the hoglin's
    /// throw). `None` means this level cannot tell, which counts as 0.
    fn player_knockback_resistance_now(&self, _target: crate::entity::EntityUid) -> Option<f64> {
        None
    }

    /// 精确驱动当场给玩家加一次 `Entity.push(dx, dy, dz)`（音波命中）。
    fn push_player_now(
        &mut self,
        _target: crate::entity::EntityUid,
        _push: mc_bamboo_core::Vec3,
    ) -> bool {
        false
    }

    /// 精确驱动当场把附着烟花算出的加速速度写进玩家 `getDeltaMovement()`（鞘翅滑翔）。
    /// `false` 表示这一层做不到，这次加速就丢了。默认不改，游戏层和对拍夹具各自覆盖。
    ///
    /// Lands an attached firework's boosted velocity on the player's `getDeltaMovement()`
    /// at once in the precise driver (elytra gliding). `false` means this level cannot and
    /// the boost is dropped. The default is a no-op; the game layer and the oracle override it.
    fn set_player_delta_now(
        &mut self,
        _target: crate::entity::EntityUid,
        _delta: mc_bamboo_core::Vec3,
    ) -> bool {
        false
    }

    /// 精确驱动当场给玩家点火（`Entity.igniteForSeconds`）。`false` 表示不能当场做，
    /// 调用方改成延后的 [`Effect::IgnitePlayer`]。
    fn ignite_player_now(&mut self, _target: crate::entity::EntityUid, _ticks: i32) -> bool {
        false
    }

    /// `Entity.thunderHit` 写玩家火刻。返回 `false` 时改由游戏层落地。
    ///
    /// Update a player's fire timer for `Entity.thunderHit`. Returns `false` to defer to the game layer.
    fn lightning_fire_player_now(&mut self, _target: EntityUid, _bolt: EntityUid) -> bool {
        false
    }

    /// 精确驱动当场给玩家挂一个状态效果（药水箭命中）。`false` 表示不能当场做，
    /// 调用方改成延后的 [`Effect::PlayerEffect`]。
    ///
    /// Applies a potion effect to a player at once in the precise driver.
    /// `false` means this level cannot, and the caller falls back to a deferred
    /// [`Effect::PlayerEffect`].
    fn give_player_effect_now(
        &mut self,
        _target: crate::entity::EntityUid,
        _instance: &crate::entity::mob::effects::EffectInstance,
        _source: Option<crate::entity::mob::effects::EffectSource>,
    ) -> bool {
        false
    }

    /// 精确驱动当场治疗一名玩家（喷溅治疗药水）。`false` 表示不能当场做，
    /// 调用方改成延后的 [`Effect::HealPlayer`]。
    ///
    /// Heals a player at once in the precise driver (splash healing potion).
    /// `false` means this level cannot, and the caller falls back to [`Effect::HealPlayer`].
    fn heal_player_now(&mut self, _target: crate::entity::EntityUid, _amount: f32) -> bool {
        false
    }

    /// 幽匿尖啸体 `tryToWarn`：给这名玩家加一级监守者警告，返回警告后的等级。
    /// `None` 表示没加成（冷却中，或这个世界不存玩家警告等级）。默认不做，
    /// 测试和游戏层各自覆盖。
    fn warn_warden(&mut self, _pos: BlockPos, _target: crate::entity::EntityUid) -> Option<i32> {
        None
    }

    /// `ServerPlayer.startSleepInBed` 的怪物查询：以床的 `Vec3.atBottomCenterOf(pos)` 为中心、
    /// 水平 ±8、竖直 ±5 的盒，`getEntitiesOfClass(Monster.class, box,
    /// m -> m.isPreventingPlayerRest(level, player))` 非空。
    ///
    /// 僵尸和尸壳都不覆盖 `isPreventingPlayerRest`（缺省恒真）；僵尸猪灵覆盖成
    /// `isAngryAt(player)`，只有恨着这个玩家（`player` 是他的 UUID）才挡。官方的实体查询只看
    /// 碰撞箱和盒相交（严格不等，只碰到表面不算），不看死活：倒地动画里的僵尸还在区块里，
    /// 照样挡着；被移除（`discard`）之后才不算。
    ///
    /// The monster query of `ServerPlayer.startSleepInBed`: any monster whose box
    /// intersects the ±8 / ±5 / ±8 box around the bed's bottom centre. Zombified piglins
    /// override `isPreventingPlayerRest` with `isAngryAt(player)`, so they only count while
    /// angry at this player (`player` is the UUID). Dying monsters still count, as in
    /// vanilla; discarded ones do not.
    fn monster_prevents_rest(&self, pos: BlockPos, player: [u8; 16]) -> bool {
        monster_prevents_rest_in(self, pos, player)
    }

    /// `getDifficulty().getId()`：0 和平、1 简单、2 普通、3 困难。
    /// 权威副本在 `GlobalView`，方块世界和并行只读视图都要给同一份答案。
    /// 默认是普通，和没有难度配置时的旧行为一致。
    ///
    /// `getDifficulty().getId()`: 0 peaceful, 1 easy, 2 normal, 3 hard.
    /// The authoritative value lives in `GlobalView`; both the block world and
    /// the parallel read-only view must answer alike. Normal by default.
    fn difficulty_id(&self) -> i32 {
        2
    }

    /// 官方 `RandomizableContainer.unpackLootTable` 的调用点。有战利品表的容器在
    /// 第一次被读或写之前先填好内容，返回这次有没有真的填。默认空实现用于没有战利品表的
    /// 假世界。
    ///
    /// The hook for vanilla `RandomizableContainer.unpackLootTable`. A container with a
    /// loot table is filled before its first read or write; returns whether this call filled
    /// it. Fake worlds leave this empty.
    fn unpack_loot_table(&mut self, _pos: BlockPos) -> bool {
        false
    }

    /// 官方 `ContainerEntity.unpackChestVehicleLootTable(null)`：漏斗读实体容器
    /// （运输船）的槽位之前先填好战利品表。默认空实现用于没有战利品表的假世界。
    ///
    /// The hook for `ContainerEntity.unpackChestVehicleLootTable(null)`: a hopper
    /// fills the table before reading a container entity's slots. Fake worlds
    /// leave this empty.
    fn unpack_entity_container_loot_table(&mut self, _entity: i32) {}

    /// 这一格有没有还没解包的战利品表。缓存守卫用它确认解包动作可以重放，
    /// 默认返回 `false`（假世界没有战利品表）；游戏层按容器条目覆盖。
    fn loot_table_pending(&self, _pos: BlockPos) -> bool {
        false
    }

    /// 官方 `ShulkerBoxBlock.playerWillDestroy` 的创造模式分支：非空潜影盒直接
    /// 掉出带 `BlockEntity.collectComponents()` 的方块物品。默认没有这类物品。
    ///
    /// Vanilla `ShulkerBoxBlock.playerWillDestroy` in creative mode: a non-empty
    /// shulker box drops the block item with `BlockEntity.collectComponents()`.
    fn creative_container_drop(&mut self, _pos: BlockPos, _item: i32) -> Option<ItemStack> {
        None
    }

    /// `EnchantmentHelper.processBlockExperience(level, tool, amount)`：`tryDropExperience`
    /// 抽出来的经验量按 `tool` 上附魔的 `minecraft:block_experience` 效果改值（精准采集
    /// `set(0)`）。附魔定义在游戏层，默认不认识任何附魔，原样返回。
    ///
    /// `EnchantmentHelper.processBlockExperience(level, tool, amount)`: the amount
    /// `tryDropExperience` sampled, changed by the `minecraft:block_experience` effects of the
    /// enchantments on `tool` (silk touch sets 0). Enchantment definitions live in the game
    /// layer; the default knows none and returns the amount unchanged.
    fn process_block_experience(&mut self, tool: &ItemStack, amount: i32) -> i32 {
        let _ = tool;
        amount
    }
    /// `getEntitiesOfClass(LivingEntity, box)` 能看见的生物。默认没有。
    ///
    /// Living entities visible to `getEntitiesOfClass`. None by default.
    fn dispenser_targets(&self) -> Vec<EquipTarget> {
        Vec::new()
    }

    /// 获取前方碰撞盒内的装备目标。
    /// Equipment candidates intersecting the front cell.
    fn dispenser_targets_in(&self, bounds: Aabb) -> Vec<EquipTarget> {
        self.dispenser_targets()
            .into_iter()
            .filter(|target| target.bounds.intersects(bounds))
            .collect()
    }

    /// `LivingEntity.setItemSlot`。写不进这一格时返回 `None`。
    ///
    /// 返回值是玩家物品栏菜单槽，调用方用它发 `container_set_slot`。不是玩家时可以是任意非空值。
    ///
    /// `LivingEntity.setItemSlot`. `None` when the slot cannot be stored.
    ///
    /// The value is the player's inventory-menu slot, used to send `container_set_slot`.
    /// A non-player may return any `Some`.
    fn set_dispenser_equipment(
        &mut self,
        entity_id: i32,
        component_slot: i32,
        stack: ItemStack,
    ) -> Option<u16> {
        let _ = (entity_id, component_slot, stack);
        None
    }

    /// 取走录制包装产出的运行时记录。默认实现为空：只有 [`crate::recording::Recording`]
    /// 会返回内容，缓存驱动用它收成一条记录。
    fn runtime_records(&self) -> Vec<crate::cache::RuntimeRecord> {
        Vec::new()
    }

    /// 取走 [`RecordMode::Count`] 累计的读写项数。只有录制包装会返回非零值。
    fn take_counted_reads(&self) -> u64 {
        0
    }

    /// 缓存重放：原地换掉这一格的方块实体但保留 ticker 编号和顺序。
    /// 默认实现走 `insert`，会分配新编号；带表的实现覆盖它。
    fn replace_block_entity_for_cache(&mut self, entity: Box<dyn BlockEntity>) {
        self.insert_block_entity(entity);
    }

    /// 观察一次不经过本 trait 读写方法的事件，见 [`Observation`]。
    ///
    /// 默认是空的。接收者是 `&self`：读方法也要能报事件，录制实现用内部可变性记账。
    /// 实现者不能因为观察到事件而改变方块逻辑的结果。
    ///
    /// Observe an event that bypasses this trait's read/write methods; see
    /// [`Observation`]. The default does nothing. The receiver is `&self` because
    /// read-only paths report events too; a recording implementation uses
    /// interior mutability. An implementation must not change block behaviour.
    fn observe(&self, _event: Observation<'_>) {}

    /// 多区域 tick 第 2 步的越界统计开着没有。`World::new` 问一次并记成布尔值，
    /// 之后每次读写只有一次布尔判断；关着时连 `observe` 的虚调用都没有。
    ///
    /// Whether step-2 out-of-unit statistics are on. `World::new` asks once and
    /// caches the answer, so a read costs only one bool test when they are off.
    fn observe_partition_enabled(&self) -> bool {
        false
    }

    /// `server.properties` 的 `max-chained-neighbor-updates`：`CollectingNeighborUpdater`
    /// 一串邻居更新最多排多少条，负数不限。`World` 在每串更新开头问一次。
    ///
    /// `max-chained-neighbor-updates` from `server.properties`: how many updates one
    /// `CollectingNeighborUpdater` chain may queue, negative for no limit. `World` asks once
    /// when a chain starts.
    fn max_chained_neighbor_updates(&self) -> i32 {
        crate::world::MAX_CHAINED_NEIGHBOR_UPDATES
    }
}

/// 红石用到的、方块状态装不下的世界数据，活得比一次操作长。
///
/// 官方把这些放在方块实体（比较器的输出、雕纹书架最近动过的格子、唱片机在不在放）
/// 和按世界分组的静态表（火把最近的开关）里。
/// [`RedstoneMemory`] 测试方块表的 `powered` 位。 / The `powered` bit of the test block table.
const TEST_BLOCK_POWERED: u8 = 1;
/// [`RedstoneMemory`] 测试方块表的 `triggered` 位。 / The `triggered` bit of the test block table.
const TEST_BLOCK_TRIGGERED: u8 = 2;

#[derive(Debug, Default)]
pub struct RedstoneMemory {
    /// `ComparatorBlockEntity.outputSignal`。没有记录的格子是 0，和空的方块实体一样。
    comparator_outputs: HashMap<BlockPos, i32>,
    /// `ChiseledBookShelfBlockEntity.lastInteractedSlot`。没有记录的格子是 -1，也就是没动过。
    bookshelf_slots: HashMap<BlockPos, usize>,
    /// `JukeboxBlockEntity` 的 `songPlayer.isPlaying()`，值是 `ticksSinceSongStarted`。唱片在
    /// 容器槽位里。场景里直接摆下的 `has_record=true` 唱机没有经过 `setTheItem`，所以没在放。
    /// 按位置有序，唱片机的 ticker 每刻整表走一遍。
    ///
    /// `JukeboxSongPlayer.isPlaying`, valued with `ticksSinceSongStarted`. The disc lives in the
    /// container slot. A scene jukebox placed with `has_record=true` never went through
    /// `setTheItem`, so it is not playing. Ordered by position; the jukebox ticker walks the
    /// whole map every tick.
    jukebox_playing: BTreeMap<BlockPos, i64>,
    /// `TestBlockEntity` 的两个标志：[`TEST_BLOCK_POWERED`] 存盘，[`TEST_BLOCK_TRIGGERED`]
    /// 不存盘（区块卸载时丢掉）。两位都是 0 的格子不在表里。
    ///
    /// The two `TestBlockEntity` flags: [`TEST_BLOCK_POWERED`] is saved,
    /// [`TEST_BLOCK_TRIGGERED`] is not (dropped when the chunk unloads). Cells with both bits
    /// clear are not in the table.
    test_blocks: HashMap<BlockPos, u8>,
    /// `CrafterBlockEntity` 的禁用槽。位 `n` 为 1 表示第 `n` 格禁用。没有记录时全是 0。
    ///
    /// Disabled slots of a `CrafterBlockEntity`. Bit `n` set means slot `n` is disabled.
    /// Missing positions are all enabled.
    crafter_disabled: HashMap<BlockPos, u16>,
    /// `CrafterBlockEntity.craftingTicksRemaining`，只记大于 0 的。官方的 ticker 每刻减 1，
    /// 区块不能 tick 或在世界边界外时 ticker 不跑、倒计时停住，所以存剩余刻数而不是
    /// 到期时刻。条目只在亮起后的几刻里存在，按位置有序，每刻整表走一遍。
    ///
    /// `CrafterBlockEntity.craftingTicksRemaining`, positive values only. Stored as remaining
    /// ticks because the vanilla ticker pauses in frozen chunks and outside the world border.
    crafter_crafting: BTreeMap<BlockPos, i32>,
    torch_toggles: TorchToggles,
    /// `LecternBlockEntity` 的页码。比较器只读得了这三项，书本身在游戏层。
    ///
    /// Page, page count, and whether the book has writable or written content.
    /// The item stack itself lives in the game layer.
    lecterns: HashMap<BlockPos, LecternFacts>,
    /// 这次右键即将放上的书。方块逻辑看不见物品组件，由调用方先放进来。
    ///
    /// The book about to be placed. Block logic cannot see item components,
    /// so the caller deposits the facts before the use.
    pending_lectern: Option<LecternFacts>,
    /// 改过的区块，见 [`crate::touched`]。 / Chunks written to, see [`crate::touched`].
    touched: TouchedChunks,
    /// 每个区块里**可能**有红石记忆的位置，是超集：一张表里删掉的格子可不去掉。
    /// 只在某张表新增键时登记，按区块取出时只走这个集合。
    by_chunk: HashMap<ChunkPos, HashSet<BlockPos>>,
}

/// `RedstoneTorchBlock.RECENT_TOGGLES` 里属于这个世界的那一项，按时刻升序。
///
/// 每根火把的计划刻都要扔掉过期的，再数自己那一格还有几次。火把塔成片工作时最近 60 刻的
/// 记录有几万条，所以每一格的次数另外记着，不逐条数。
///
/// This world's entry of `RedstoneTorchBlock.RECENT_TOGGLES`, in time order. Every torch tick
/// drops the expired records and counts those of its own cell. A field of torch towers keeps
/// tens of thousands of records from the last 60 ticks, so the count per cell is kept rather
/// than taken by scanning.
#[derive(Debug, Default)]
struct TorchToggles {
    /// （位置，时刻，入队序号）。[`Self::absorb`] 靠序号把拆出去的那份按原来的（时刻、先后）
    /// 顺序插回，和从没拆过逐条相同。
    ///
    /// Position, instant and sequence number. The number lets [`Self::absorb`] put a split
    /// part back in its original order.
    records: VecDeque<(BlockPos, i64, u64)>,
    /// `records` 里每一格有几条，没有的格子不在表里。
    counts: CellMap<usize>,
    next_order: u64,
}

impl TorchToggles {
    fn push(&mut self, pos: BlockPos, when: i64) {
        self.push_ordered(pos, when, self.next_order);
        self.next_order += 1;
    }

    fn push_ordered(&mut self, pos: BlockPos, when: i64, order: u64) {
        self.records.push_back((pos, when, order));
        *self.counts.entry(pos).or_default() += 1;
    }

    fn forget_before(&mut self, when: i64) {
        while let Some(&(pos, toggled_at, _)) = self.records.front()
            && toggled_at < when
        {
            self.records.pop_front();
            if let Some(left) = self.counts.get_mut(&pos) {
                *left -= 1;
                if *left == 0 {
                    self.counts.remove(&pos);
                }
            }
        }
    }

    fn count(&self, pos: BlockPos) -> usize {
        self.counts.get(&pos).copied().unwrap_or(0)
    }

    /// 按时刻升序的（位置，时刻）。
    fn rows(&self) -> impl Iterator<Item = (BlockPos, i64)> + '_ {
        self.records.iter().map(|&(pos, when, _)| (pos, when))
    }

    /// 拆出 `moves` 点中的区块的记录，两边都保持原来的先后。
    fn split_off(&mut self, moves: impl Fn(ChunkPos) -> bool) -> Self {
        let (mut kept, mut out) = (Self::default(), Self::default());
        if !self.records.iter().any(|(pos, ..)| moves(pos.chunk())) {
            out.next_order = self.next_order;
            return out;
        }
        for &(pos, when, order) in &self.records {
            let side = if moves(pos.chunk()) {
                &mut out
            } else {
                &mut kept
            };
            side.push_ordered(pos, when, order);
        }
        kept.next_order = self.next_order;
        out.next_order = self.next_order;
        *self = kept;
        out
    }

    fn absorb(&mut self, other: Self) {
        for (pos, when, order) in other.records {
            self.push_ordered(pos, when, order);
        }
        self.records
            .make_contiguous()
            .sort_by_key(|&(_, when, order)| (when, order));
        self.next_order = self.next_order.max(other.next_order);
    }
}

/// 把拆出去的条目并回一张表。
fn absorb_positions<C, V>(into: &mut C, from: &mut C)
where
    C: PositionalMap<V>,
{
    for (pos, value) in from.drain_all() {
        into.insert_at(pos, value);
    }
}

trait PositionalMap<V> {
    fn drain_all(&mut self) -> Vec<(BlockPos, V)>;
    fn insert_at(&mut self, pos: BlockPos, value: V);
}

macro_rules! positional_map {
    ($ty:ty) => {
        impl<V> PositionalMap<V> for $ty {
            fn drain_all(&mut self) -> Vec<(BlockPos, V)> {
                std::mem::take(self).into_iter().collect()
            }

            fn insert_at(&mut self, pos: BlockPos, value: V) {
                self.insert(pos, value);
            }
        }
    };
}

positional_map!(HashMap<BlockPos, V>);
positional_map!(BTreeMap<BlockPos, V>);

impl PositionalMap<()> for HashSet<BlockPos> {
    fn drain_all(&mut self) -> Vec<(BlockPos, ())> {
        std::mem::take(self)
            .into_iter()
            .map(|pos| (pos, ()))
            .collect()
    }

    fn insert_at(&mut self, pos: BlockPos, _value: ()) {
        self.insert(pos);
    }
}

impl RedstoneMemory {
    /// 只给改坏确认用：从按区块的索引里漏掉一格。
    ///
    /// Break-it checks only: drop one cell from the per-chunk index.
    #[doc(hidden)]
    pub fn forget_chunk_index_for_test(&mut self, pos: BlockPos) {
        if let Some(positions) = self.by_chunk.get_mut(&pos.chunk()) {
            positions.remove(&pos);
        }
    }

    /// 六张按位置的表的每个键都在按区块的索引里（调试构建的断言用）。
    fn index_covers_tables(&self) -> bool {
        let covered = |pos: &BlockPos| {
            self.by_chunk
                .get(&pos.chunk())
                .is_some_and(|positions| positions.contains(pos))
        };
        self.comparator_outputs.keys().all(covered)
            && self.bookshelf_slots.keys().all(covered)
            && self.jukebox_playing.keys().all(covered)
            && self.test_blocks.keys().all(covered)
            && self.crafter_disabled.keys().all(covered)
            && self.crafter_crafting.keys().all(covered)
            && self.lecterns.keys().all(covered)
    }

    /// 某张表第一次记下这一格时登记位置。
    fn note_pos(&mut self, pos: BlockPos) {
        self.by_chunk.entry(pos.chunk()).or_default().insert(pos);
    }

    /// `forget_block_entity` 把这一格的所有记忆都清掉，索引也一起删。
    fn forget_pos(&mut self, pos: BlockPos) {
        let chunk = pos.chunk();
        let Some(positions) = self.by_chunk.get_mut(&chunk) else {
            return;
        };
        positions.remove(&pos);
        if positions.is_empty() {
            self.by_chunk.remove(&chunk);
        }
    }
}

/// 方块层要读的 `CommandBlockEntity` 字段：`powered`、`auto`、`conditionMet` 和
/// `BaseCommandBlock.successCount`。命令文本、输出这些只有游戏层用。
///
/// The `CommandBlockEntity` fields the block layer reads: `powered`, `auto`, `conditionMet`
/// and `BaseCommandBlock.successCount`. The command text and output stay in the game layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandBlockFlags {
    pub powered: bool,
    pub automatic: bool,
    pub condition_met: bool,
    pub success_count: i32,
}

/// 讲台比较器要的三项，对应 `LecternBlockEntity` 的 `page`、`pageCount` 和 `hasBook()`。
///
/// The three facts a lectern comparator reads: `page`, `pageCount`, and `hasBook()`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LecternFacts {
    pub page: i32,
    pub page_count: i32,
    pub has_content: bool,
}

impl LecternFacts {
    /// `LecternBlockEntity.getRedstoneSignal`。
    ///
    /// `pageCount > 1` 时进度是 `page / (pageCount - 1)`，否则是 1。
    /// `Mth.floor` 先把 float 提升成 double。
    ///
    /// Progress is `page / (pageCount - 1)` when `pageCount > 1`, otherwise 1.
    /// `Mth.floor` widens the float to double before truncating.
    pub fn signal(self) -> i32 {
        let progress = if self.page_count > 1 {
            self.page as f32 / (self.page_count as f32 - 1.0_f32)
        } else {
            1.0_f32
        };
        mc_bamboo_core::mth::floor(f64::from(progress * 14.0_f32)) + i32::from(self.has_content)
    }
}

impl RedstoneMemory {
    /// `ComparatorBlockEntity.getOutputSignal`。
    pub fn comparator_output(&self, pos: BlockPos) -> i32 {
        self.comparator_outputs.get(&pos).copied().unwrap_or(0)
    }

    /// `ComparatorBlockEntity.setOutputSignal`。
    pub fn set_comparator_output(&mut self, pos: BlockPos, signal: i32) {
        let before = self.comparator_outputs.insert(pos, signal);
        if before != Some(signal) {
            self.touched.mark(pos.chunk());
        }
        if before.is_none() {
            self.note_pos(pos);
        }
    }

    /// `ChiseledBookShelfBlockEntity.getLastInteractedSlot`，没动过时是 `None`。
    pub fn last_bookshelf_slot(&self, pos: BlockPos) -> Option<usize> {
        self.bookshelf_slots.get(&pos).copied()
    }

    /// 放进或者拿出一本书时记下是哪一格。
    pub fn set_last_bookshelf_slot(&mut self, pos: BlockPos, slot: usize) {
        self.touched.mark(pos.chunk());
        if self.bookshelf_slots.insert(pos, slot).is_none() {
            self.note_pos(pos);
        }
    }

    /// `JukeboxSongPlayer.isPlaying`。
    pub fn is_jukebox_playing(&self, pos: BlockPos) -> bool {
        self.jukebox_playing.contains_key(&pos)
    }

    /// `JukeboxSongPlayer.play`、`stop` 之后记下这一格在不在放；`play` 把计时归零。
    ///
    /// Record whether this cell plays after `play` / `stop`; `play` resets the timer.
    pub fn set_jukebox_playing(&mut self, pos: BlockPos, playing: bool) {
        self.touched.mark(pos.chunk());
        if playing {
            self.set_jukebox_ticks(pos, 0);
        } else {
            self.jukebox_playing.remove(&pos);
        }
    }

    /// 在放的唱片机和各自的 `ticksSinceSongStarted`，按位置排好。
    ///
    /// Playing jukeboxes with their `ticksSinceSongStarted`, sorted by position.
    pub fn playing_jukeboxes(&self) -> Vec<(BlockPos, i64)> {
        self.jukebox_playing
            .iter()
            .map(|(&pos, &ticks)| (pos, ticks))
            .collect()
    }

    /// `setSongWithoutPlaying` / 唱片机 ticker 写计时；没在放的格子从此算在放。
    ///
    /// The timer write of `setSongWithoutPlaying` and the jukebox ticker; a cell that was not
    /// playing counts as playing from now on.
    pub fn set_jukebox_ticks(&mut self, pos: BlockPos, ticks: i64) {
        if self.jukebox_playing.insert(pos, ticks).is_none() {
            self.note_pos(pos);
        }
    }

    /// `TestBlockEntity.isPowered`。 / `TestBlockEntity.isPowered`.
    pub fn is_test_block_powered(&self, pos: BlockPos) -> bool {
        self.test_block_flag(pos, TEST_BLOCK_POWERED)
    }

    /// `TestBlockEntity.setPowered`。 / `TestBlockEntity.setPowered`.
    pub fn set_test_block_powered(&mut self, pos: BlockPos, powered: bool) {
        self.set_test_block_flag(pos, TEST_BLOCK_POWERED, powered);
    }

    /// `TestBlockEntity.hasTriggered`。 / `TestBlockEntity.hasTriggered`.
    pub fn is_test_block_triggered(&self, pos: BlockPos) -> bool {
        self.test_block_flag(pos, TEST_BLOCK_TRIGGERED)
    }

    /// `trigger` 置位、`reset` 清掉。 / Set by `trigger`, cleared by `reset`.
    pub fn set_test_block_triggered(&mut self, pos: BlockPos, triggered: bool) {
        self.set_test_block_flag(pos, TEST_BLOCK_TRIGGERED, triggered);
    }

    fn test_block_flag(&self, pos: BlockPos, flag: u8) -> bool {
        self.test_blocks
            .get(&pos)
            .is_some_and(|flags| flags & flag != 0)
    }

    fn set_test_block_flag(&mut self, pos: BlockPos, flag: u8, on: bool) {
        self.touched.mark(pos.chunk());
        if on {
            let flags = self.test_blocks.entry(pos).or_insert(0);
            let fresh = *flags == 0;
            *flags |= flag;
            if fresh {
                self.note_pos(pos);
            }
        } else if let Some(flags) = self.test_blocks.get_mut(&pos) {
            *flags &= !flag;
            if *flags == 0 {
                self.test_blocks.remove(&pos);
            }
        }
    }

    /// `CrafterBlockEntity.isSlotDisabled` 的九个位。
    ///
    /// The nine bits behind `CrafterBlockEntity.isSlotDisabled`.
    pub fn crafter_disabled(&self, pos: BlockPos) -> u16 {
        self.crafter_disabled.get(&pos).copied().unwrap_or(0)
    }

    /// 写下合成器的禁用槽。全是 0 时不留记录。
    ///
    /// Store a crafter's disabled slots. An all-zero mask is not recorded.
    pub fn set_crafter_disabled(&mut self, pos: BlockPos, mask: u16) {
        self.touched.mark(pos.chunk());
        if mask == 0 {
            self.crafter_disabled.remove(&pos);
        } else if self.crafter_disabled.insert(pos, mask).is_none() {
            self.note_pos(pos);
        }
    }

    /// `CrafterBlockEntity.setCraftingTicksRemaining`。0 及以下不留记录。
    ///
    /// `CrafterBlockEntity.setCraftingTicksRemaining`. Zero or less is not recorded.
    pub fn set_crafter_crafting(&mut self, pos: BlockPos, remaining: i32) {
        if remaining > 0 {
            if self.crafter_crafting.insert(pos, remaining).is_none() {
                self.note_pos(pos);
            }
        } else {
            self.crafter_crafting.remove(&pos);
            self.touched.mark(pos.chunk());
        }
    }

    /// 全部还在倒数的合成器和剩余刻数，按位置排序。
    ///
    /// Every running crafter countdown with its remaining ticks, ordered by position.
    pub fn crafter_crafting(&self) -> Vec<(BlockPos, i32)> {
        self.crafter_crafting
            .iter()
            .map(|(&pos, &remaining)| (pos, remaining))
            .collect()
    }

    /// `CrafterBlockEntity.craftingTicksRemaining`，没有记录是 0。
    ///
    /// `CrafterBlockEntity.craftingTicksRemaining`; 0 when absent.
    pub fn crafter_crafting_at(&self, pos: BlockPos) -> i32 {
        self.crafter_crafting.get(&pos).copied().unwrap_or(0)
    }

    /// 这一格换了方块，官方把方块实体删掉，下次新建的是空的。
    pub fn forget_block_entity(&mut self, pos: BlockPos) {
        self.touched.mark(pos.chunk());
        self.comparator_outputs.remove(&pos);
        self.bookshelf_slots.remove(&pos);
        self.jukebox_playing.remove(&pos);
        self.test_blocks.remove(&pos);
        self.crafter_disabled.remove(&pos);
        self.crafter_crafting.remove(&pos);
        self.lecterns.remove(&pos);
        self.forget_pos(pos);
    }

    /// 这次交互要放上的书。方块行为在 `placeBook` 里取走。
    ///
    /// Facts for the book the current interaction is placing. `placeBook` takes them.
    pub fn set_pending_lectern(&mut self, facts: LecternFacts) {
        self.pending_lectern = Some(facts);
    }

    /// 取走上一段放进来的书。没有就返回 `None`。
    ///
    /// Takes the facts deposited for this interaction, if any.
    pub fn take_pending_lectern(&mut self) -> Option<LecternFacts> {
        self.pending_lectern.take()
    }

    /// 记下这一格讲台的页码。
    ///
    /// Stores the lectern facts at `pos`.
    pub fn set_lectern(&mut self, pos: BlockPos, facts: LecternFacts) {
        self.touched.mark(pos.chunk());
        if self.lecterns.insert(pos, facts).is_none() {
            self.note_pos(pos);
        }
    }

    /// 这一格讲台的页码。没有记录时是 `None`。
    ///
    /// Lectern facts at `pos`, if a book was recorded there.
    pub fn lectern(&self, pos: BlockPos) -> Option<LecternFacts> {
        self.lecterns.get(&pos).copied()
    }

    /// 取书或拆掉讲台时丢掉页码。
    ///
    /// Drops the lectern facts when the book is removed or the block goes away.
    pub fn clear_lectern(&mut self, pos: BlockPos) {
        self.touched.mark(pos.chunk());
        self.lecterns.remove(&pos);
    }

    /// 这个区块上次整柱拍快照以后改过没有，或者有走着的计时（在放的唱片机、在合成的合成器）。
    ///
    /// Whether the chunk changed since its last whole snapshot, or holds a running clock (a
    /// playing jukebox, a crafting crafter).
    pub fn touched(&self, chunk: ChunkPos) -> bool {
        self.touched.contains(chunk)
            || (!(self.jukebox_playing.is_empty() && self.crafter_crafting.is_empty())
                && self.by_chunk.get(&chunk).is_some_and(|positions| {
                    positions.iter().any(|pos| {
                        self.jukebox_playing.contains_key(pos)
                            || self.crafter_crafting.contains_key(pos)
                    })
                }))
    }

    /// 整柱拍过快照了，见 [`TouchedChunks::take`]。 / Snapshot whole, see [`TouchedChunks::take`].
    pub fn take_touched(&mut self, chunk: ChunkPos) -> bool {
        self.touched.take(chunk)
    }

    /// 清空开关记录。存档往返用：官方不存 `RECENT_TOGGLES`，读回后是空的。
    pub fn clear_torch_toggles(&mut self) {
        self.torch_toggles = TorchToggles::default();
    }

    /// 扔掉 `when` 之前的开关记录，官方在红石火把的计划刻开头做这件事。
    pub fn forget_torch_toggles_before(&mut self, when: i64) {
        self.torch_toggles.forget_before(when);
    }

    /// 岛合并前把火把开关记录的时刻平移 `delta`。只平移不重排：所有记录同加一个数，
    /// 时刻顺序和入队序号都不变。其余几张表存的不是时刻。
    ///
    /// Shift the torch-toggle instants by `delta` before an island merge. Every
    /// entry moves by the same amount, so their order and sequence numbers are
    /// unchanged. The other tables hold no instants.
    pub fn rebase(&mut self, delta: i64) {
        for (_, when, _) in &mut self.torch_toggles.records {
            *when = when.saturating_add(delta);
        }
    }

    /// 记下一次开关。
    pub fn record_torch_toggle(&mut self, pos: BlockPos, when: i64) {
        self.torch_toggles.push(pos, when);
    }

    /// 这一格还留着几次开关记录。
    pub fn torch_toggle_count(&self, pos: BlockPos) -> usize {
        self.torch_toggles.count(pos)
    }

    /// 拆出 `chunks` 这些区块的红石记忆，造出另一个单元的表。
    ///
    /// 六张按位置的表按 `by_chunk` 里的位置超集拆开（删掉的格子两边都查不到
    /// 值，结果与不拆一致），只碰要搬的区块的那些位置，不扫整张表；火把开关记录
    /// 按位置拆，各自仍按时刻升序（这份记录只留最近的开关，很短）。
    /// `pending_lectern` 是一次交互内的瞬时量，tick 边界上一定是 `None`。
    ///
    /// The six positional tables split by the position superset in
    /// `by_chunk`, touching only the moved chunks' positions; torch toggles
    /// (only recent ones, a short list) split by position in time order.
    pub fn split_off(&mut self, chunks: &std::collections::BTreeSet<ChunkPos>) -> Self {
        debug_assert!(self.pending_lectern.is_none());
        debug_assert!(self.index_covers_tables(), "红石记忆的按区块索引漏了位置");
        let mut out = Self {
            touched: self.touched.split_off(chunks),
            ..Self::default()
        };
        // 要搬的区块比索引里的区块少时逐个取，否则扫一遍索引；结果相同。
        // Take chunk by chunk when fewer chunks move than are indexed, else
        // scan the index once; same result.
        let moved: Vec<(ChunkPos, HashSet<BlockPos>)> = if chunks.len() < self.by_chunk.len() {
            chunks
                .iter()
                .filter_map(|chunk| Some((*chunk, self.by_chunk.remove(chunk)?)))
                .collect()
        } else {
            let (moved, kept): (HashMap<_, _>, HashMap<_, _>) = self
                .by_chunk
                .drain()
                .partition(|(chunk, _)| chunks.contains(chunk));
            self.by_chunk = kept;
            moved.into_iter().collect()
        };
        for (chunk, positions) in moved {
            for &pos in &positions {
                if let Some(signal) = self.comparator_outputs.remove(&pos) {
                    out.comparator_outputs.insert(pos, signal);
                }
                if let Some(slot) = self.bookshelf_slots.remove(&pos) {
                    out.bookshelf_slots.insert(pos, slot);
                }
                if let Some(ticks) = self.jukebox_playing.remove(&pos) {
                    out.jukebox_playing.insert(pos, ticks);
                }
                if let Some(flags) = self.test_blocks.remove(&pos) {
                    out.test_blocks.insert(pos, flags);
                }
                if let Some(mask) = self.crafter_disabled.remove(&pos) {
                    out.crafter_disabled.insert(pos, mask);
                }
                if let Some(remaining) = self.crafter_crafting.remove(&pos) {
                    out.crafter_crafting.insert(pos, remaining);
                }
                if let Some(facts) = self.lecterns.remove(&pos) {
                    out.lecterns.insert(pos, facts);
                }
            }
            out.by_chunk.insert(chunk, positions);
        }
        out.torch_toggles = self
            .torch_toggles
            .split_off(|chunk| chunks.contains(&chunk));
        out
    }

    /// 测试用：有记录的全部位置（各张表和火把记录），按位置排序去重。
    ///
    /// For tests: every position with a record, sorted and deduplicated.
    #[doc(hidden)]
    pub fn positions(&self) -> Vec<BlockPos> {
        let mut out: Vec<BlockPos> = self
            .comparator_outputs
            .keys()
            .chain(self.bookshelf_slots.keys())
            .chain(self.jukebox_playing.keys())
            .chain(self.test_blocks.keys())
            .chain(self.crafter_disabled.keys())
            .chain(self.crafter_crafting.keys())
            .chain(self.lecterns.keys())
            .copied()
            .chain(self.torch_toggles.rows().map(|(pos, _)| pos))
            .collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    /// 测试和差分用：全部记录按位置排好的文本，火把记录按原来的先后、带绝对时刻。
    ///
    /// For tests: every record sorted by position; torch toggles in their
    /// original order with absolute instants.
    #[doc(hidden)]
    pub fn debug_rows(&self) -> String {
        fn sorted<K: Ord + std::fmt::Debug, V: std::fmt::Debug>(
            rows: impl Iterator<Item = (K, V)>,
        ) -> String {
            let mut rows: Vec<(K, V)> = rows.collect();
            rows.sort_by(|a, b| a.0.cmp(&b.0));
            format!("{rows:?}")
        }
        let jukebox = &self.jukebox_playing;
        format!(
            "comparators {} bookshelves {} jukebox {jukebox:?} crafter {} crafting {:?} lecterns {} torches {:?} pending {:?}",
            sorted(self.comparator_outputs.iter()),
            sorted(self.bookshelf_slots.iter()),
            sorted(self.crafter_disabled.iter()),
            self.crafter_crafting,
            sorted(self.lecterns.iter()),
            self.torch_toggles.rows().collect::<Vec<_>>(),
            self.pending_lectern,
        )
    }

    /// 并回一个单元的红石记忆：位置表直接合并，火把记录按全局入队序号稳定
    /// 归并（先按时刻，同一时刻按原来的先后），结果等于从没拆过。
    pub fn absorb(&mut self, mut other: Self) {
        debug_assert!(self.pending_lectern.is_none() && other.pending_lectern.is_none());
        absorb_positions(&mut self.comparator_outputs, &mut other.comparator_outputs);
        absorb_positions(&mut self.bookshelf_slots, &mut other.bookshelf_slots);
        absorb_positions(&mut self.jukebox_playing, &mut other.jukebox_playing);
        absorb_positions(&mut self.test_blocks, &mut other.test_blocks);
        absorb_positions(&mut self.crafter_disabled, &mut other.crafter_disabled);
        absorb_positions(&mut self.crafter_crafting, &mut other.crafter_crafting);
        absorb_positions(&mut self.lecterns, &mut other.lecterns);
        for (chunk, positions) in std::mem::take(&mut other.by_chunk) {
            self.by_chunk.entry(chunk).or_default().extend(positions);
        }
        self.torch_toggles.absorb(other.torch_toggles);
        self.touched.absorb(other.touched);
    }

    /// 把 `chunk` 里的红石记忆装进盒子搬走。只在 tick 边界调用。
    ///
    /// 火把开关记录带世界时间，盒子里改成相对年龄（`now` - 记录时刻），
    /// 这样目标表的时钟不同也能保持剩余寿命。`pending_lectern` 是一次交互内部的
    /// 瞬时量，tick 边界上一定是 `None`，不搬。
    pub fn take_chunk(&mut self, chunk: ChunkPos, now: i64) -> ChunkRedstone {
        debug_assert!(self.pending_lectern.is_none());
        let mut memory = ChunkRedstone::default();
        if let Some(positions) = self.by_chunk.remove(&chunk) {
            let mut positions: Vec<BlockPos> = positions.into_iter().collect();
            positions.sort_unstable();
            for pos in positions {
                // 索引是超集，已经删掉的格子查出来就是空。
                if let Some(signal) = self.comparator_outputs.remove(&pos) {
                    memory.comparator_outputs.push((pos, signal));
                }
                if let Some(slot) = self.bookshelf_slots.remove(&pos) {
                    memory.bookshelf_slots.push((pos, slot));
                }
                if let Some(ticks) = self.jukebox_playing.remove(&pos) {
                    memory.jukebox_playing.push((pos, ticks));
                }
                // `triggered` 不存盘，搬走时只留 `powered`。
                // `triggered` is not saved; only `powered` moves.
                if self
                    .test_blocks
                    .remove(&pos)
                    .is_some_and(|flags| flags & TEST_BLOCK_POWERED != 0)
                {
                    memory.test_blocks_powered.push(pos);
                }
                if let Some(mask) = self.crafter_disabled.remove(&pos) {
                    memory.crafter_disabled.push((pos, mask));
                }
                // 表里本来就是剩余刻数，和时钟无关，原样搬。
                if let Some(remaining) = self.crafter_crafting.remove(&pos) {
                    memory.crafter_crafting.push((pos, remaining));
                }
                if let Some(facts) = self.lecterns.remove(&pos) {
                    memory.lecterns.push((pos, facts));
                }
            }
        }
        // 火把记录不进位置索引，得单独取；它只保留最近 60 刻，允许整表扫。
        memory.torch_toggles = self
            .torch_toggles
            .split_off(|moved| moved == chunk)
            .rows()
            .map(|(pos, toggled_at)| (pos, now.saturating_sub(toggled_at)))
            .collect();
        memory
    }

    /// 只读快照：和 [`Self::take_chunk`] 一样收集这一区块会存盘的红石记忆，
    /// 但只 `.get()` 不 `.remove()`，也不要求 `pending_lectern` 为空（补 11）。
    /// 给已加载区块的只读存档编码用，原表分毫不动。
    /// Read-only snapshot: gather the same saved redstone state as `take_chunk`
    /// with `.get()` instead of `.remove()`, no `pending_lectern` precondition
    /// (item 11). The original memory is untouched.
    pub fn snapshot_chunk(&self, chunk: ChunkPos, now: i64) -> ChunkRedstone {
        let mut memory = ChunkRedstone::default();
        if let Some(positions) = self.by_chunk.get(&chunk) {
            let mut positions: Vec<BlockPos> = positions.iter().copied().collect();
            positions.sort_unstable();
            for pos in positions {
                self.copy_cell(pos, &mut memory);
            }
        }
        memory.torch_toggles = self
            .torch_toggles
            .rows()
            .filter(|&(pos, _)| pos.chunk() == chunk)
            .map(|(pos, toggled_at)| (pos, now.saturating_sub(toggled_at)))
            .collect();
        memory
    }

    /// 只有 `pos` 这一格存盘的那几项，读写单个方块实体用，不必把整块抄一遍。
    /// Just the saved entries of `pos`, for access to a single block entity without copying the
    /// whole chunk's.
    pub fn snapshot_cell(&self, pos: BlockPos) -> ChunkRedstone {
        let mut memory = ChunkRedstone::default();
        self.copy_cell(pos, &mut memory);
        memory
    }

    fn copy_cell(&self, pos: BlockPos, memory: &mut ChunkRedstone) {
        if let Some(&signal) = self.comparator_outputs.get(&pos) {
            memory.comparator_outputs.push((pos, signal));
        }
        if let Some(&slot) = self.bookshelf_slots.get(&pos) {
            memory.bookshelf_slots.push((pos, slot));
        }
        if let Some(&ticks) = self.jukebox_playing.get(&pos) {
            memory.jukebox_playing.push((pos, ticks));
        }
        if self.test_block_flag(pos, TEST_BLOCK_POWERED) {
            memory.test_blocks_powered.push(pos);
        }
        if let Some(&mask) = self.crafter_disabled.get(&pos) {
            memory.crafter_disabled.push((pos, mask));
        }
        if let Some(&remaining) = self.crafter_crafting.get(&pos) {
            memory.crafter_crafting.push((pos, remaining));
        }
        if let Some(&facts) = self.lecterns.get(&pos) {
            memory.lecterns.push((pos, facts));
        }
    }

    /// 把盒子里的红石记忆放回表里。只在 tick 边界调用。
    ///
    /// 火把记录按目标表的 `now` 从相对年龄换算回世界时间，再用稳定排序接回
    /// 表里已有记录的后面；同一时刻内的先后不影响任何查询。
    /// 调用方保证表里已经没有 `chunk` 的条目。
    pub fn insert_chunk(&mut self, memory: ChunkRedstone, now: i64) {
        for (pos, signal) in memory.comparator_outputs {
            self.set_comparator_output(pos, signal);
        }
        for (pos, slot) in memory.bookshelf_slots {
            self.set_last_bookshelf_slot(pos, slot);
        }
        for (pos, ticks) in memory.jukebox_playing {
            self.set_jukebox_ticks(pos, ticks);
        }
        for pos in memory.test_blocks_powered {
            self.set_test_block_powered(pos, true);
        }
        for (pos, mask) in memory.crafter_disabled {
            self.set_crafter_disabled(pos, mask);
        }
        for (pos, remaining) in memory.crafter_crafting {
            self.set_crafter_crafting(pos, remaining);
        }
        for (pos, facts) in memory.lecterns {
            self.set_lectern(pos, facts);
        }
        for (pos, age) in memory.torch_toggles {
            self.torch_toggles.push(pos, now.saturating_sub(age));
        }
        // 稳定排序：原有条目在前，放入的在后，整体仍按时刻升序。
        self.torch_toggles
            .records
            .make_contiguous()
            .sort_by_key(|&(_, toggled_at, _)| toggled_at);
    }
}

/// 一个区块的全部红石记忆，按位置排序。火把开关记录存的是相对年龄。
#[derive(Debug, Clone, Default)]
pub struct ChunkRedstone {
    comparator_outputs: Vec<(BlockPos, i32)>,
    bookshelf_slots: Vec<(BlockPos, usize)>,
    jukebox_playing: Vec<(BlockPos, i64)>,
    test_blocks_powered: Vec<BlockPos>,
    crafter_disabled: Vec<(BlockPos, u16)>,
    crafter_crafting: Vec<(BlockPos, i32)>,
    lecterns: Vec<(BlockPos, LecternFacts)>,
    torch_toggles: Vec<(BlockPos, i64)>,
}

impl ChunkRedstone {
    /// 存档编码用：逐项只读遍历建模的红石记忆。
    pub fn archive_entries(&self) -> ArchiveRedstone<'_> {
        ArchiveRedstone {
            comparator_outputs: &self.comparator_outputs,
            bookshelf_slots: &self.bookshelf_slots,
            jukebox_playing: &self.jukebox_playing,
            test_blocks_powered: &self.test_blocks_powered,
            crafter_disabled: &self.crafter_disabled,
            crafter_crafting: &self.crafter_crafting,
            lecterns: &self.lecterns,
        }
    }

    /// 存档解码用：放回盒子的几项红石记忆，火把抖动表官方不存，不在里面。编码按位置二分查找，
    /// 所以放完要排好；同一格有几项时先后不变。
    ///
    /// Put entries read from a save into the box; vanilla does not save torch flicker. Encoding
    /// searches by position, so they are sorted here, keeping the order within one cell.
    pub fn extend_from_archive(&mut self, entries: impl IntoIterator<Item = RedstoneEntry>) {
        for entry in entries {
            self.push_archive_entry(entry);
        }
        self.comparator_outputs.sort_by_key(|(pos, _)| *pos);
        self.bookshelf_slots.sort_by_key(|(pos, _)| *pos);
        self.jukebox_playing.sort_by_key(|(pos, _)| *pos);
        self.test_blocks_powered.sort();
        self.crafter_disabled.sort_by_key(|(pos, _)| *pos);
        self.crafter_crafting.sort_by_key(|(pos, _)| *pos);
        self.lecterns.sort_by_key(|(pos, _)| *pos);
    }

    fn push_archive_entry(&mut self, entry: RedstoneEntry) {
        match entry {
            RedstoneEntry::Comparator { pos, signal } => {
                self.comparator_outputs.push((pos, signal));
            }
            RedstoneEntry::Bookshelf { pos, slot } => {
                self.bookshelf_slots.push((pos, slot));
            }
            RedstoneEntry::Jukebox { pos, ticks } => self.jukebox_playing.push((pos, ticks)),
            RedstoneEntry::TestBlockPowered { pos } => self.test_blocks_powered.push(pos),
            RedstoneEntry::CrafterDisabled { pos, mask } => {
                self.crafter_disabled.push((pos, mask));
            }
            RedstoneEntry::CrafterCrafting { pos, remaining } => {
                self.crafter_crafting.push((pos, remaining));
            }
            RedstoneEntry::Lectern { pos, facts } => self.lecterns.push((pos, facts)),
        }
    }

    /// 盒子里有没有红石记忆。`is_pristine` 用它判断盒子能不能丢掉。
    pub fn is_empty(&self) -> bool {
        self.comparator_outputs.is_empty()
            && self.bookshelf_slots.is_empty()
            && self.jukebox_playing.is_empty()
            && self.test_blocks_powered.is_empty()
            && self.crafter_disabled.is_empty()
            && self.crafter_crafting.is_empty()
            && self.lecterns.is_empty()
            && self.torch_toggles.is_empty()
    }
}

/// [`ChunkRedstone::archive_entries`] 的只读视图，每张表都按位置排好。
/// The read-only view of [`ChunkRedstone::archive_entries`]; every list is sorted by position.
pub struct ArchiveRedstone<'a> {
    pub comparator_outputs: &'a [(BlockPos, i32)],
    pub bookshelf_slots: &'a [(BlockPos, usize)],
    /// 在放的唱片机和 `ticksSinceSongStarted`。
    ///
    /// Playing jukeboxes with `ticksSinceSongStarted`.
    pub jukebox_playing: &'a [(BlockPos, i64)],
    pub test_blocks_powered: &'a [BlockPos],
    pub crafter_disabled: &'a [(BlockPos, u16)],
    pub crafter_crafting: &'a [(BlockPos, i32)],
    pub lecterns: &'a [(BlockPos, LecternFacts)],
}

/// 一条能从方块实体 NBT 还原的红石记忆。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RedstoneEntry {
    Comparator {
        pos: BlockPos,
        signal: i32,
    },
    Bookshelf {
        pos: BlockPos,
        slot: usize,
    },
    /// 读盘时在放的唱片机（`setSongWithoutPlaying`）和 `ticks_since_song_started`。
    ///
    /// A jukebox playing on load (`setSongWithoutPlaying`) with `ticks_since_song_started`.
    Jukebox {
        pos: BlockPos,
        ticks: i64,
    },
    /// `TestBlockEntity.powered` 为真。 / `TestBlockEntity.powered` is true.
    TestBlockPowered {
        pos: BlockPos,
    },
    CrafterDisabled {
        pos: BlockPos,
        mask: u16,
    },
    CrafterCrafting {
        pos: BlockPos,
        remaining: i32,
    },
    Lectern {
        pos: BlockPos,
        facts: LecternFacts,
    },
}

const _: fn() = || {
    fn assert_send_debug<T: Send + fmt::Debug>() {}
    assert_send_debug::<ChunkRedstone>();
};

/// `Player.BedSleepingProblem` 里床的右键会遇到的几种失败原因。
///
/// The bed failures in `Player.BedSleepingProblem` that a right click can hit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BedProblem {
    /// `NOT_POSSIBLE_NOW`：`canSleep = when_dark` 且不是夜里 / 雷暴天。
    NotPossibleNow,
    /// `NOT_SAFE`：附近有会阻止休息的怪物。
    NotSafe,
    /// `TOO_FAR_AWAY`：床不在够得到的范围内。
    TooFarAway,
    /// `OBSTRUCTED`：床头或床尾上方被挡住。
    Obstructed,
    /// `OTHER_PROBLEM`：玩家已经睡着或者不在人世。
    OtherProblem,
}

impl BedProblem {
    /// 官方 `BedSleepingProblem` 挂在玩家快捷栏上方的翻译键。
    ///
    /// The action-bar translation key of official `BedSleepingProblem`.
    pub fn message(self) -> &'static str {
        match self {
            Self::NotPossibleNow => "block.minecraft.bed.no_sleep",
            Self::NotSafe => "block.minecraft.bed.not_safe",
            Self::TooFarAway => "block.minecraft.bed.too_far_away",
            Self::Obstructed => "block.minecraft.bed.obstructed",
            Self::OtherProblem => "block.minecraft.bed.occupied",
        }
    }
}

/// 通过伤害入口判定后，格挡和伤害结算所需的状态。
/// State carried from hit acceptance through blocking and damage settlement.
#[derive(Debug, Clone, Copy)]
pub struct AcceptedHit {
    /// 插件调整后、难度缩放前的伤害。 / Damage after plugins, before difficulty scaling.
    pub raw: f32,
    /// 难度缩放后的伤害。 / Difficulty-scaled damage.
    pub dealt: f32,
    /// 火矢命中前的着火刻数，伤害被拒绝时还原。 / Fire timer to restore if the arrow fails.
    pub previous_fire: Option<i32>,
}

/// 通常伤害当场结算，睡眠者需由世界先执行床的离开动作。
/// Ordinary hits resolve immediately. Sleepers need the world's bed exit first.
pub enum PlayerHit {
    /// 已结算或拒绝。 / Settled or rejected.
    Resolved(PlayerHurtNow),
    /// 在离床后继续结算。 / Continue settlement after dismount.
    Wake {
        bed: BlockPos,
        yaw: f32,
        accepted: AcceptedHit,
        /// 判定命中时（离床之前）已经攒下的游戏事件：受伤借用要为离床重建，
        /// 这些事件跟着这个值走，由世界在离床前先投递。
        ///
        /// Game events already queued while the hit was accepted, before the bed exit:
        /// the hurt borrow is rebuilt for the exit, so they travel with this value and
        /// the world delivers them before leaving the bed.
        game_events: Vec<PendingGameEvent>,
    },
}

/// 玩家受伤结算结果。 / Outcome of player damage settlement.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PlayerHurtNow {
    /// 官方 `hurtServer` 的返回值。
    pub hurt: bool,
    /// 这一下把玩家打死时，`ServerPlayer.die` 要在世界里生成的掉落。
    pub death_drops: Option<PlayerDeathDrops>,
    /// 玩家举盾挡下了这一下、要交给攻击者 `blockedByItem` 的事实；没挡或攻击者
    /// 没有自己的覆写时是 `None`。
    ///
    /// What the attacker's `blockedByItem` needs when the player's raised shield
    /// stopped the blow; `None` when nothing was blocked or the attacker has no override.
    pub blocked: Option<ItemBlocked>,
    /// 受伤 / 死亡 / 停用物品期间攒下的游戏事件（`ENTITY_DAMAGE`、`ENTITY_DIE` 等），
    /// 返回世界后按顺序投递。
    ///
    /// Game events queued during damage/death/item-stop settlement (`ENTITY_DAMAGE`,
    /// `ENTITY_DIE`, etc.), delivered in order once the world borrow returns.
    pub game_events: Vec<PendingGameEvent>,
}

/// 拆分借用路径里暂存的一条游戏事件。
///
/// One game event buffered while the world borrow is split.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PendingGameEvent {
    pub event: crate::game_event::GameEvent,
    pub position: mc_bamboo_core::Vec3,
    pub context: crate::game_event::dispatch::EventContext,
}

impl PlayerHurtNow {
    /// 刚从床上下来的玩家使用站姿尺寸表里的单精度眼高。
    /// A player that just left a bed uses the standing dimensions' float eye height.
    pub fn after_bed_exit(mut self) -> Self {
        if let Some(drops) = &mut self.death_drops {
            drops.eye_height = f64::from(1.62_f32);
        }
        self
    }
}

/// `LivingEntity.blockUsingItem` 交给攻击者 `blockedByItem(blocker, source, amount, full)`
/// 的参数。劫掠兽这类覆写了 `blockedByItem` 的攻击者正在自己的 tick 里，由它读这份
/// 事实落地眩晕或强击退。
///
/// The arguments `LivingEntity.blockUsingItem` passes to the attacker's
/// `blockedByItem(blocker, source, amount, full)`. An attacker that overrides it (a
/// ravager) is mid-tick and applies its stun or strong knockback from these facts.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ItemBlocked {
    /// 举盾的人。 / The blocker.
    pub blocker: crate::entity::EntityUid,
    /// 举盾的人挨打时的位置。 / The blocker's position when hit.
    pub blocker_position: mc_bamboo_core::Vec3,
    /// 这一下的伤害量。 / The blow's damage.
    pub amount: f32,
    /// `blocked >= amount`：整下都挡住了。 / The whole blow was blocked.
    pub full: bool,
}

/// `Player.dropEquipment` + `LivingEntity.dropExperience`：死亡那一刻要生成的物品和经验。
/// 游戏层算好，由 [`crate::World::spawn_player_death_drops`] 在世界里生成。
#[derive(Debug, Clone, PartialEq)]
pub struct PlayerDeathDrops {
    /// 玩家死时的位置（经验球的落点）。
    pub position: mc_bamboo_core::Vec3,
    /// 掉出物品时的眼高。 / Eye height used when dropping inventory.
    pub eye_height: f64,
    /// 按背包顺序掉出的物品，各带 `createItemStackToDrop(stack, true, false)` 从玩家实体
    /// 随机源抽出来的初速度。
    ///
    /// The dropped stacks in inventory order, each with the launch velocity
    /// `createItemStackToDrop(stack, true, false)` drew from the player's entity random.
    pub items: Vec<(mc_bamboo_protocol::item::ItemStack, mc_bamboo_core::Vec3)>,
    /// 经验值，0 表示不掉。
    pub experience: i32,
    /// 有人听掉落时记下死者和致命伤害，生成之前问一次。
    /// The victim and the killing blow, kept when drops are listened for and asked about first.
    pub heard: Option<
        Box<(
            crate::entity::hooks::Subject,
            crate::entity::mob::DamageSource,
        )>,
    >,
}

/// [`Level::monster_prevents_rest`] 的缺省实现，单独拿出来让覆盖它的假世界也能调到。
///
/// The default body of [`Level::monster_prevents_rest`], callable from overrides.
pub fn monster_prevents_rest_in<L: Level + ?Sized>(
    level: &L,
    pos: BlockPos,
    player: [u8; 16],
) -> bool {
    let x = f64::from(pos.x) + 0.5;
    let y = f64::from(pos.y);
    let z = f64::from(pos.z) + 0.5;
    let area = mc_bamboo_core::Aabb::new(x - 8.0, y - 5.0, z - 8.0, x + 8.0, y + 5.0, z + 8.0);
    let mut found = false;
    level.for_each_entity_in(area, &mut |public| {
        if !public.removed
            && let crate::entity::KindPublic::Mob(mob) = &public.kind
            && mob.mob_type.is_monster()
            && (mob.mob_type != crate::entity::mob::MobType::ZombifiedPiglin
                || mob.anger_target == Some(player))
        {
            found = true;
        }
    });
    found
}

/// 致命一击的 `DamageSource`，给 `PLAYER_KILLED_ENTITY` 的 `killing_blow` 谓词用：
/// 伤害类型、直接实体和造成者的类型、`isDirect()`。
///
/// The killing blow's `DamageSource` for the `killing_blow` predicate of
/// `PLAYER_KILLED_ENTITY`: the damage type, the direct and causing entity types and
/// `isDirect()`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct KillingBlow {
    /// 伤害类型，结算进度时在当前世界解析名字。
    /// Damage type whose key is resolved in this world when evaluating advancements.
    pub damage_type: crate::entity::mob::DamageKind,
    /// `getDirectEntity()` 的实体类型（注册表 ID）。
    ///
    /// The entity type (registry id) of `getDirectEntity()`.
    pub direct_type: Option<i32>,
    /// `getEntity()` 的实体类型（注册表 ID）。
    ///
    /// The entity type (registry id) of `getEntity()`.
    pub source_type: Option<i32>,
    /// `isDirect()`：造成者就是直接实体。
    ///
    /// `isDirect()`: the cause is the direct entity.
    pub is_direct: bool,
}

/// `ServerLevel.explode` 的粒子 / 音效参数：`smallExplosionParticles`、`largeExplosionParticles`、
/// `blockParticles` 和 `explosionSound`。`ClientboundExplodePacket` 按 `isSmall()` 挑小 / 大粒子，
/// 其余照抄。
///
/// The particle and sound arguments of `ServerLevel.explode`: `smallExplosionParticles`,
/// `largeExplosionParticles`, `blockParticles` and `explosionSound`. The
/// `ClientboundExplodePacket` picks the small or large particle by `isSmall()` and copies
/// the rest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ExplosionStyle {
    /// `Level.explode` 的缺省（TNT、苦力怕、火球、重生锚……）：`EXPLOSION` /
    /// `EXPLOSION_EMITTER`、`Explosion.DEFAULT_EXPLOSION_BLOCK_PARTICLES`、`entity.generic.explode`。
    ///
    /// The `Level.explode` default (TNT, creepers, fireballs, respawn anchors…): `EXPLOSION` /
    /// `EXPLOSION_EMITTER`, `Explosion.DEFAULT_EXPLOSION_BLOCK_PARTICLES`, `entity.generic.explode`.
    Default,
    /// `WindCharge.explode`（玩家扔的风弹）：`GUST_EMITTER_SMALL` / `GUST_EMITTER_LARGE`、
    /// 空的方块粒子表、`entity.wind_charge.wind_burst`。重锤的风爆附魔也是这一组。
    ///
    /// `WindCharge.explode` (a thrown wind charge): `GUST_EMITTER_SMALL` / `GUST_EMITTER_LARGE`,
    /// no block particles, `entity.wind_charge.wind_burst`. The mace's wind burst uses the same.
    WindCharge,
    /// `BreezeWindCharge.explode` 和 `WindChargedMobEffect.onMobRemoved`：同样的旋风粒子和空表，
    /// 音效是 `entity.breeze.wind_burst`。
    ///
    /// `BreezeWindCharge.explode` and `WindChargedMobEffect.onMobRemoved`: the same gust
    /// particles and empty list, with `entity.breeze.wind_burst`.
    BreezeWindCharge,
}

impl ExplosionStyle {
    /// `smallExplosionParticles` 的粒子类型 ID。 / The small particle type id.
    pub const fn small_particle(self) -> i32 {
        use mc_bamboo_data::registries::particle_type;
        match self {
            Self::Default => particle_type::EXPLOSION,
            Self::WindCharge | Self::BreezeWindCharge => particle_type::GUST_EMITTER_SMALL,
        }
    }

    /// `largeExplosionParticles` 的粒子类型 ID。 / The large particle type id.
    pub const fn large_particle(self) -> i32 {
        use mc_bamboo_data::registries::particle_type;
        match self {
            Self::Default => particle_type::EXPLOSION_EMITTER,
            Self::WindCharge | Self::BreezeWindCharge => particle_type::GUST_EMITTER_LARGE,
        }
    }

    /// `explosionSound` 的注册名。 / The registry name of `explosionSound`.
    pub const fn sound(self) -> &'static str {
        match self {
            Self::Default => "minecraft:entity.generic.explode",
            Self::WindCharge => "minecraft:entity.wind_charge.wind_burst",
            Self::BreezeWindCharge => "minecraft:entity.breeze.wind_burst",
        }
    }

    /// `blockParticles` 是缺省表（真）还是 `WeightedList.of()`（假）。
    ///
    /// Whether `blockParticles` is the default list (true) or `WeightedList.of()` (false).
    pub const fn default_block_particles(self) -> bool {
        matches!(self, Self::Default)
    }
}

/// 发送时按发声点筛听众，客户端收到后跟随实体。转换或移除实体前就要记下编号。
/// Select listeners at the original position and follow the original entity on the client.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EntitySound {
    /// 发声实体的网络编号。 Network id of the source.
    pub entity: EntityUid,
    /// 播放当时的位置。 Position at playback.
    pub origin: mc_bamboo_core::Vec3,
    /// 音效注册表编号。 Registered sound id.
    pub sound: i32,
    /// 音源分类。 Sound category.
    pub source: SoundSource,
    /// 音量。 Volume.
    pub volume: f32,
    /// 音高。 Pitch.
    pub pitch: f32,
    /// 本地已经播放的玩家。 Player who already heard the local sound.
    pub except: Option<EntityUid>,
}

impl EntitySound {
    /// 默认音量和音高，广播给听距内所有玩家。
    /// Unit volume and pitch, audible to every player in range.
    pub fn new(
        entity: EntityUid,
        origin: mc_bamboo_core::Vec3,
        sound: u16,
        source: SoundSource,
    ) -> Self {
        Self {
            entity,
            origin,
            sound: i32::from(sound),
            source,
            volume: 1.0,
            pitch: 1.0,
            except: None,
        }
    }

    /// 记录实体此刻的位置和编号。 Capture the source before it can move or despawn.
    pub fn on(entity: &Entity, sound: u16, source: SoundSource) -> Self {
        Self::new(entity.id, entity.position, sound, source)
    }
}

/// 一次操作留下的、方块以外的结果，由调用方发给玩家。
///
/// The non-block results of one action, handed to the caller for delivery.
#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    /// 骑乘移动中的实体事件，保留与乘客摔落的相对顺序。
    /// Entity events in emission order, interleaved with passenger falls.
    RidingEvents((EntityUid, Vec<crate::entity::mob::MobEvent>)),
    /// 方块层让一个实体骑上了载具（船、矿车把生物拉上去，猪灵骑上去）：`Entity.startRiding`
    /// 的 `ENTITY_MOUNT` 方块层已经发过，剩下的 `START_RIDING_TRIGGER` 交给游戏层，按玩家表
    /// 给载具的间接乘客里每名玩家触发 `started_riding`。
    ///
    /// The block layer put an entity on a vehicle (a boat or minecart picking up a mob, a
    /// piglin mounting): the block layer already posted `Entity.startRiding`'s `ENTITY_MOUNT`,
    /// and the game layer runs the remaining `START_RIDING_TRIGGER` for every player, found in
    /// the player table, among the vehicle's indirect passengers.
    StartedRiding { vehicle: EntityUid },
    /// 生物转化时首乘客是玩家。 / A converting mob carries a player as its first rider.
    TransferPlayerRide {
        player: EntityUid,
        from: EntityUid,
        to: EntityUid,
    },
    /// 骑手的摔落。 / A player's fall propagated from their mount.
    PassengerFall {
        target: EntityUid,
        distance: f64,
        multiplier: f32,
        kind: crate::entity::mob::DamageKind,
    },
    /// 激活铁轨要求游戏层执行矿车命令。 / An activator rail requests a cart command.
    RunMinecartCommand(crate::entity::minecart::CommandActivation),
    /// 末地的一颗末影水晶被打掉（`EndCrystal.onDestroyedBy` → `EnderDragonFight.onCrystalDestroyed`），
    /// 游戏层交给持有龙战的岛。`pos` 是水晶的 `blockPosition()`。
    ///
    /// An end crystal in the end was destroyed; the game layer hands it to the
    /// island holding the dragon fight. `pos` is its `blockPosition()`.
    EndCrystalDestroyed {
        uid: crate::entity::EntityUid,
        uuid: [u8; 16],
        pos: BlockPos,
        /// 水晶这时的精确位置（龙挨的那下爆炸伤害按它算击退方向）。
        ///
        /// The crystal's exact position, the knockback origin of the dragon's hit.
        position: mc_bamboo_core::Vec3,
        /// `source.getEntity() instanceof Player` 时的那名玩家。
        ///
        /// The player when `source.getEntity()` is one.
        attacker: Option<crate::entity::EntityUid>,
    },
    /// 一条末影龙被 `/kill`（`EnderDragon.kill`）：游戏层交给持有龙战的岛，
    /// `updateDragon`（血条进度取 `progress` = 生命 / 最大生命）再 `setDragonKilled`，
    /// 两步都只认这一场的龙。
    ///
    /// An ender dragon was killed by `EnderDragon.kill`; the island holding the
    /// fight runs `updateDragon` (bar progress `progress`) and
    /// `setDragonKilled`, both only for the fight's own dragon.
    EnderDragonKilled {
        uuid: [u8; 16],
        progress: f32,
        /// 龙的自定义名（`hasCustomName` 时血条改名用），没有是 `None`。
        ///
        /// The dragon's custom name, which renames the bar when present.
        name: Option<mc_bamboo_nbt::Tag>,
    },
    /// 末影龙这一刻的 `dragonFight.updateDragon(this)`：游戏层交给持有龙战的岛，是这一场的龙
    /// 才把血条进度设成 `progress`、清零没见到龙的刻数，龙起了名时血条跟着改名。
    ///
    /// The dragon's `dragonFight.updateDragon(this)` this tick: the island
    /// holding the fight sets the bar progress for its own dragon and renames
    /// the bar after a named dragon.
    EnderDragonUpdated {
        uuid: [u8; 16],
        progress: f32,
        /// 龙的自定义名。 / The dragon's custom name.
        name: Option<mc_bamboo_nbt::Tag>,
    },
    /// 末地里有人用末影水晶放下了一颗水晶（`EndCrystalItem.useOn` 末尾的
    /// `EnderDragonFight.tryRespawn`）：游戏层交给持有龙战的岛，看出口门四边是不是都有水晶。
    ///
    /// An end crystal was placed in the end (`EndCrystalItem.useOn` ends with
    /// `EnderDragonFight.tryRespawn`): the island holding the fight checks the
    /// four sides of the exit portal.
    DragonRespawnTry,
    /// 实体在下界传送门里的计时到了（`Entity.handlePortal`）：游戏层解析目的地，把它送去
    /// 另一个维度。`entry` 是它碰到的那格传送门。
    ///
    /// A nether portal timer fired; the game layer resolves the portal the entity touched.
    NetherPortalTransit {
        entity: crate::entity::EntityUid,
        entry: BlockPos,
    },
    /// 游戏层解析实体碰到的折跃门。 / The game layer resolves the gateway the entity touched.
    EndGatewayTransit {
        entity: crate::entity::EntityUid,
        entry: BlockPos,
    },
    /// 实体在末地传送门里的计时到了（`Entity.handlePortal`，等待 0 刻）：游戏层按
    /// `EndPortalBlock.getPortalDestination` 送它去末地的出生平台，或者从末地送回世界出生点。
    ///
    /// An entity's end portal timer fired (`Entity.handlePortal`, no wait):
    /// the game layer sends it to the end platform, or from the end back to
    /// the world spawn (`EndPortalBlock.getPortalDestination`).
    EndPortalTransit { entity: crate::entity::EntityUid },
    /// 落地成功，先给原观察者发放置结果、临时方块和移除包，再处理落地回调。
    /// Send placement, transient block and removal to the old viewers before onLand.
    FallingBlockLanded {
        entity: EntityUid,
        pos: BlockPos,
        state: BlockState,
    },
    /// 带 `TileEntityData` 的下落方块落地放好了方块：游戏层把这一格方块实体
    /// `saveWithoutMetadata` 的结果按顶层键用 `data` 覆盖，再整条 `loadWithComponents`，
    /// 最后 `setChanged`。
    ///
    /// A falling block with `TileEntityData` placed its block: the game layer overwrites
    /// the top-level keys of this cell's `saveWithoutMetadata` with `data`, loads the
    /// whole tag with `loadWithComponents`, then calls `setChanged`.
    FallingBlockData {
        pos: BlockPos,
        data: Box<mc_bamboo_nbt::Tag>,
    },
    /// 动能武器使玩家离开载具。 / Dismount a player struck by a kinetic weapon.
    SpearDismountPlayer { target: EntityUid },
    /// 向正在跟踪的玩家同步实体事件。 / Send an entity event to its viewers.
    EntityEvent { entity: EntityUid, event: u8 },
    /// 离场前还有待发的事件，按发生顺序发完再解除配对。
    /// Deliver outstanding events in order before ending the pairing.
    EndTracking(EntityUid),
    /// `LivingEntity.take(item, amount)`：生物捡起掉落物，发给跟踪这件掉落物的玩家
    /// `take_item_entity`（拾取动画）。
    ///
    /// `LivingEntity.take(item, amount)`: a mob picked up an item; players tracking the
    /// item get `take_item_entity` (the pickup animation).
    TakeItemEntity {
        item: EntityUid,
        taker: EntityUid,
        amount: i32,
    },
    /// `AbstractBoat.tickBubbleColumn`：给跟踪者广播实体事件，并甩下载具的乘客。
    ///
    /// `AbstractBoat.tickBubbleColumn`: broadcast an entity event and eject the
    /// vehicle's passengers.
    BoatBubbleEvent {
        entity: i32,
        event: u8,
        ejected: Vec<i32>,
    },
    /// `ShoulderRidingEntity.setEntityOnShoulder`：把整只鹦鹉的 NBT 存进玩家的
    /// 左 / 右肩膀槽，并把这只鹦鹉从世界移除。游戏层负责改玩家状态和实体表。
    ///
    /// `ShoulderRidingEntity.setEntityOnShoulder`: store the parrot's NBT in the
    /// player's shoulder slot and remove the parrot from the world. The game layer
    /// updates the player state and the entity table.
    PlayerShoulder {
        player: i32,
        tag: mc_bamboo_nbt::Tag,
    },
    /// `levelEvent(2001, pos, state)`。`except_initiator` 表示不用发给发起者，它自己已经预测过了。
    Destroyed {
        pos: BlockPos,
        state: BlockState,
        except_initiator: bool,
    },
    /// 振动飞行粒子：`VibrationParticleOption(BlockPositionSource(pos), travel)`。
    /// 游戏层按位置源补上目标格，广播给 32 格内的玩家。
    VibrationParticle {
        pos: BlockPos,
        x: f64,
        y: f64,
        z: f64,
        travel: i32,
    },
    /// `sendParticles(TrailParticleOption(target, color, duration), x, y, z, 1, 0, 0, 0, 0)`：
    /// 眼眸花只发 32 格，嘎枝之心同时打开两个显示标志，范围 512 格。
    ///
    /// Eyeblossoms use 32 blocks. Creaking hearts set both visibility flags and use 512.
    TrailParticle {
        /// 同时设置 overrideLimiter 与 alwaysShow。 / Set both visibility flags.
        forced: bool,
        position: mc_bamboo_core::Vec3,
        target: mc_bamboo_core::Vec3,
        color: i32,
        duration: i32,
    },
    /// `levelEvent(1502, pos, 0)`：红石火把开关得太频繁，烧坏时冒的那股烟。
    TorchBurnout { pos: BlockPos },
    /// 一次繁殖落地。游戏层按 `lover` 找出求爱者，触发 `BRED_ANIMALS`。海龟、青蛙和嗅探兽
    /// 不当场产幼崽，`child` 是 `None`（官方传 `null`）。
    ///
    /// A breeding landed. The game layer credits the `lover` player's `BRED_ANIMALS`
    /// trigger. Turtles, frogs and sniffers have no calf at this point: their `child` is
    /// `None`, vanilla's `null`.
    BredAnimals {
        father: &'static str,
        mother: &'static str,
        child: Option<&'static str>,
        lover: Option<[u8; 16]>,
        position: mc_bamboo_core::Vec3,
    },
    /// 一次召唤落地了实体：铁 / 雪 / 铜傀儡、凋灵。游戏层按半径给附近玩家触发。
    ///
    /// A golem or wither was summoned. The game layer credits nearby players' triggers.
    SummonedEntity {
        entity: &'static str,
        position: mc_bamboo_core::Vec3,
        radius: f64,
    },
    /// `CelebrateVillagersSurvivedRaid` 生成的烟花火箭。携带构造好的烟花物品（`FIREWORKS`
    /// 组件），只记录、不落地实体（烟花火箭实体另开任务）。
    ///
    /// A firework rocket spawned by `CelebrateVillagersSurvivedRaid`, carrying the built
    /// firework item (`FIREWORKS` component); recorded but not spawned (the entity is a
    /// separate task).
    Firework {
        position: mc_bamboo_core::Vec3,
        item: ItemStack,
    },
    /// 箭击中并杀死了实体：游戏层给射手触发 `KILLED_BY_ARROW`。
    ///
    /// An arrow killed an entity; the game layer credits the shooter's trigger.
    KilledByArrow {
        shooter: Option<[u8; 16]>,
        /// 被击杀的实体类型名字（最多 5 个，超过按 5 计）。
        victims: [&'static str; 5],
        weapon: &'static str,
    },
    /// 合成器合成成功。游戏层按半径给附近玩家触发 `CRAFTER_RECIPE_CRAFTED`。
    ///
    /// A crafter crafted a recipe. The game layer credits nearby players' triggers.
    CrafterCrafted {
        recipe: std::borrow::Cow<'static, str>,
        ingredients: Vec<ItemStack>,
        position: mc_bamboo_core::Vec3,
    },
    /// 信标激活。游戏层给范围内玩家触发 `CONSTRUCT_BEACON`。
    ///
    /// A beacon activated. The game layer credits nearby players with `CONSTRUCT_BEACON`.
    ConstructBeacon {
        target: crate::entity::EntityUid,
        levels: i32,
    },
    /// `ThrownEnderpearl.onHit`：把扔出珍珠的玩家传送到 `position`（珍珠命中前的
    /// `oldPosition()`）。游戏层走正式的 `movement::teleport` 并清下落距离。
    ///
    /// `ThrownEnderpearl.onHit`: teleport the pearl's owner to `position` (the
    /// projectile's `oldPosition()` before impact). The game layer uses the
    /// normal `movement::teleport` and clears fall distance.
    EnderPearlTeleport {
        target: crate::entity::EntityUid,
        position: mc_bamboo_core::Vec3,
    },
    /// 推离变高的碰撞形状，保留玩家速度和朝向。
    /// Lift a player clear of a growing collision shape, preserving velocity and rotation.
    PushPlayerUp {
        target: crate::entity::EntityUid,
        distance: f64,
    },
    /// 空桶舀起了东西。游戏层按 `ItemUtils.createFilledResult` 把 `item` 交还到 `hand`。
    ///
    /// An empty bucket picked something up. The game layer runs `ItemUtils.createFilledResult`
    /// and puts `item` back into `hand`.
    FilledBucket { item: i32, hand: Hand },
    /// 满桶倒成功了。生存模式交还空桶，创造模式交还手里原来的那一堆。
    ///
    /// A full bucket emptied successfully. Survival hands back an empty bucket. Creative hands
    /// back the stack that was already in the hand.
    EmptiedBucket { hand: Hand },
    /// `levelEvent(1505, pos, 15)`：骨粉起作用的粒子，发给附近所有人。
    BoneMealUsed { pos: BlockPos },
    /// 告示牌的内容变了，`SignBlockEntity.markUpdated` 里的 `sendBlockUpdated`：
    /// 方块状态没变，但要把方块和方块实体数据重新发给追踪这个区块的玩家。
    SignChanged { pos: BlockPos },
    /// 上蜡成功的光照效果，`levelEvent(null, 3003, pos, 0)`。
    SignWaxed { pos: BlockPos },
    /// `SignBlock.openTextEdit`：给这名玩家打开编辑器，`player.openTextEdit(sign, slot)`。
    OpenSignEditor { pos: BlockPos, slot: SignTextSlot },
    /// 实体重载的 `playSeededSound`。 Entity overload of `playSeededSound`.
    EntitySound(EntitySound),
    /// `SignBlockEntity.executeClickCommandsIfPresent`：这一面（按玩家的过滤设置）有点击事件。
    /// 游戏层以告示牌为来源跑 `run_command`、打开对话框，或者提示点击动作被禁用。
    ///
    /// `SignBlockEntity.executeClickCommandsIfPresent`: this side (as the player's filtering
    /// setting reads it) has click events. The game layer runs `run_command` with the sign as
    /// the source, opens dialogs, or tells the player click actions are disabled.
    SignClickCommands {
        pos: BlockPos,
        slot: SignTextSlot,
        filtering: bool,
    },
    /// `playSound` / `playSeededSound`：坐标乘 8 截断后发给范围内的玩家。挂在实体上的音效走
    /// [`Effect::EntitySound`]。
    /// Sent to the players in range; sounds attached to an entity use [`Effect::EntitySound`].
    Sound {
        /// `sound_event` 注册表 ID。
        sound: i32,
        source: SoundSource,
        x: f64,
        y: f64,
        z: f64,
        volume: f32,
        pitch: f32,
        /// 官方传的 `except` 是发起这次操作的玩家。
        except_initiator: bool,
        /// 显式给的种子。音符盒用 `Level.random.nextLong()`，其余由网络层另取。
        seed: Option<i64>,
    },
    /// `ServerLevel.explode` 发给范围内玩家的 `ClientboundExplodePacket`。
    /// 游戏层按 `hit_players` 给每名玩家带上自己那份击退向量。
    ///
    /// `ServerLevel.explode` broadcasts `ClientboundExplodePacket` to players in range.
    /// The game layer picks each player's own knockback out of `hit_players`.
    Explode {
        center: mc_bamboo_core::Vec3,
        radius: f32,
        block_count: i32,
        /// 被击退的玩家 `(uid, 击退向量)`，和 `ServerExplosion.getHitPlayers` 对应。
        ///
        /// The knocked-back players `(uid, knockback)`, mirroring `getHitPlayers`.
        hit_players: Vec<(crate::entity::EntityUid, mc_bamboo_core::Vec3)>,
        /// `ServerExplosion.isSmall()`：小爆炸用 `EXPLOSION` 粒子。
        is_small: bool,
        /// `playSound`：来源实体不静音。
        play_sound: bool,
        /// `ServerExplosion.source` 的实体类型：被炸到的玩家 `onExplosionHit(source)` 记下它。
        ///
        /// The entity type of `ServerExplosion.source`, which hit players record through
        /// `onExplosionHit(source)`.
        source_type: Option<i32>,
        /// `ServerLevel.explode` 传进来的小 / 大粒子、音效和方块粒子表，原样写进爆炸包。
        ///
        /// The small / large particles, sound and block particle list handed to
        /// `ServerLevel.explode`, written into the blast packet as they are.
        style: ExplosionStyle,
    },
    /// `levelEvent`：客户端自己放粒子和声音。传播范围是 64 格，坐标是方块整数坐标。
    LevelEvent {
        event: i32,
        pos: BlockPos,
        data: i32,
        except_initiator: bool,
    },
    /// `ServerLevel.globalLevelEvent`：发给全服所有玩家，不看距离；协议包的
    /// `global` 标志为真（客户端无条件播放）。
    ///
    /// `ServerLevel.globalLevelEvent`: sent to every player regardless of distance,
    /// with the `global` flag set so the client plays it unconditionally.
    GlobalLevelEvent {
        event: i32,
        pos: BlockPos,
        data: i32,
    },
    /// `ServerLevel.sendParticles`：一个简单粒子包（幽匿催发体的 `sculk_soul`）。
    /// 游戏层发给 32 格内的玩家。
    ///
    /// A simple `ServerLevel.sendParticles` packet (the catalyst's `sculk_soul`).
    Particles {
        particle: i32,
        position: mc_bamboo_core::Vec3,
        offset: mc_bamboo_core::Vec3,
        speed: f32,
        count: i32,
    },
    /// 带选项的 `ServerLevel.sendParticles`（附魔 `spawn_particles`）：`options` 是类型 ID 加
    /// 官方 `StreamCodec` 写好的选项字节。游戏层发给 32 格内的玩家。
    ///
    /// A `ServerLevel.sendParticles` with options (enchantment `spawn_particles`): `options` is
    /// the type id followed by the option bytes the official `StreamCodec` writes. The game layer
    /// sends it to players within 32 blocks.
    OptionParticles {
        options: Vec<u8>,
        position: mc_bamboo_core::Vec3,
        offset: mc_bamboo_core::Vec3,
        speed: f32,
        count: i32,
    },
    /// 不在注册表里的音效（数据包定义里内联的 `SoundEvent`）：`playSound(null, …)`。网络上
    /// Holder 写 0，再写标识符和可选的固定听距；种子由网络层另取。
    ///
    /// A sound outside the registry (an inline `SoundEvent` in a pack definition):
    /// `playSound(null, …)`. The network holder writes 0, the identifier and the optional fixed
    /// range; the seed is drawn by the network layer.
    InlineSound {
        except_initiator: bool,
        id: String,
        range: Option<f32>,
        source: SoundSource,
        position: mc_bamboo_core::Vec3,
        volume: f32,
        pitch: f32,
    },
    /// 细雪里的雪花粒子：`sendParticles(SNOWFLAKE, ..., 1, 0, 0, 0, x速度, 0.05, z速度,
    /// ALTERNATIVE)`。游戏层发给所在方块中心离粒子不到 32 格的玩家。
    ///
    /// A snowflake in powder snow: `sendParticles(SNOWFLAKE, ..., 1, 0, 0, 0, x speed, 0.05,
    /// z speed, ALTERNATIVE)`, sent to players whose block centre is within 32 blocks.
    Snowflake(crate::entity::powder_snow::Snowflake),
    /// `ServerLevel.sendParticles` 带方块状态的粒子（`BlockParticleOption`，坐垫碎裂的羊毛粒子）。
    /// 游戏层发给 32 格内的玩家。
    ///
    /// A `ServerLevel.sendParticles` with a block-state option (`BlockParticleOption`,
    /// the cushion's wool break particles), sent to players within 32 blocks.
    BlockParticles {
        particle: i32,
        state: crate::BlockState,
        position: mc_bamboo_core::Vec3,
        offset: mc_bamboo_core::Vec3,
        speed: f32,
        count: i32,
    },
    /// 音符盒响了，`NoteBlock.triggerEvent`。`pitch` 是官方的 `getPitchFromNote(note)`，
    /// `seed` 是官方传给 `playSeededSound` 的那个随机数。
    ///
    /// 上面是带 `note_block_sound` 的头颅时，官方播放的是那个音效，不按乐器查表。
    /// 名字在这一次操作的自定义音效表里，[`NoteBlockPlayed::custom`] 是下标。
    NoteBlockPlayed {
        pos: BlockPos,
        instrument: NoteBlockInstrument,
        note: i32,
        pitch: f32,
        seed: i64,
        /// 自定义音效在 [`intern_custom_sound`] 那张表里的下标。`None` 用乐器表。
        custom: Option<u32>,
    },
    /// `ServerLevel.runBlockEvents` 里的 `ClientboundBlockEventPacket`：方块事件处理成功了，
    /// 把这一项发给附近 64 格内的玩家。`block` 是方块的注册表 ID，官方包里的第三个字段。
    BlockEvent {
        pos: BlockPos,
        block: usize,
        param_a: i32,
        param_b: i32,
    },
    /// `levelEvent(1500, pos, data)`：堆肥桶收进一个能堆肥的物品。
    /// `success` 为真时数据是 1（等级升了），否则是 0。客户端自己播粒子和声音。
    ComposterFill { pos: BlockPos, success: bool },
    /// 讲台翻页，`levelEvent(1043, pos, 0)`。客户端自己播翻页的声音。
    ///
    /// `LecternBlock.signalPageChange` emits `levelEvent(1043, pos, 0)`.
    /// The client plays the page-turn sound. Nearby players, including the one
    /// who turned the page, all receive it.
    PageTurned { pos: BlockPos },
    /// 发射器把一件装备写进了这名玩家的物品栏。菜单槽已经改过，调用方发 `container_set_slot`。
    ///
    /// A dispenser wrote equipment into this player's inventory. The menu slot is already
    /// updated. The caller sends `container_set_slot`.
    DispenserEquipped { entity_id: i32, menu_slot: u16 },
    /// 营火上的食物变了，`CampfireBlockEntity.getUpdateTag` 要重新发给客户端。
    ///
    /// Food on a campfire changed. `CampfireBlockEntity.getUpdateTag` has to be sent again.
    CampfireChanged { pos: BlockPos },
    /// 刷怪笼被禁用，给点击的玩家发系统消息。
    ///
    /// Tell the interacting player that spawners are disabled.
    SpawnerDisabled,
    /// 快捷栏上方的提示。`key` 是翻译键，参数是已经序列化好的文本。
    ///
    /// An action-bar message. `key` is the translation key and the arguments are already text.
    Overlay {
        key: &'static str,
        first: Option<&'static str>,
        second: Option<&'static str>,
    },
    /// 数据包里的完整快捷栏文本。 / Full action-bar component from a pack.
    OverlayText(std::sync::Arc<[u8]>),
    /// 有权限的玩家右键了命令方块。客户端自己打开编辑界面，服务端补一份方块实体数据。
    ///
    /// A permitted player used a command block. The client opens the editor; the server sends
    /// the block-entity data.
    OpenCommandBlock { pos: BlockPos },
    /// `StructureBlock.setPlacedBy`：游戏层把发起这次放置的玩家名字记成结构方块的作者。
    ///
    /// `StructureBlock.setPlacedBy`: the game layer records the name of the player who
    /// placed the block as the structure block's author.
    StructureBlockPlaced { pos: BlockPos },
    /// `StructureBlock.neighborChanged`：这一格现在有没有信号，游戏层和方块实体的
    /// `powered` 比较，上升沿按模式触发。
    ///
    /// `StructureBlock.neighborChanged`: whether the cell is powered now. The game layer
    /// compares it with the block entity's `powered` and triggers the mode on a rising
    /// edge.
    StructureBlockSignal { pos: BlockPos, powered: bool },
    /// `TestBlockEntity.log`：消息不空白时记一行日志（消息在游戏层的方块实体里）。
    ///
    /// `TestBlockEntity.log`: log a line when the message is not blank (the message lives
    /// in the game layer's block entity).
    TestBlockLog { pos: BlockPos },
    /// `ConduitBlockEntity.updateAndAttackTarget` 的 `sendBlockUpdated(pos, state, state, 2)`：
    /// 目标引用变了，要把 `getUpdateTag`（`Target`）重新发给追踪这个区块的客户端。
    ///
    /// `sendBlockUpdated(..., 2)` after the conduit's target reference changed:
    /// resend `getUpdateTag` (`Target`) to clients tracking this chunk.
    ConduitChanged { pos: mc_bamboo_core::BlockPos },
    /// 架子 `ShelfBlockEntity.setChanged(event)` 里的 `sendBlockUpdated(pos, state, state, 3)`：
    /// 三格变了，要把 `getUpdateTag`（`Items`）重新发给追踪这个区块的客户端，架子上才画得出来。
    ///
    /// `sendBlockUpdated(pos, state, state, 3)` in `ShelfBlockEntity.setChanged(event)`: the
    /// three slots changed, so clients tracking the chunk get `getUpdateTag` (`Items`) again
    /// and draw the new contents.
    ShelfChanged { pos: mc_bamboo_core::BlockPos },
    /// 精确驱动已在受伤时叫醒玩家，重新统计睡眠人数。
    /// Recount sleepers after a player wakes during an immediate hit.
    UpdateSleepingPlayerList,
    /// 一次生物对玩家的近战伤害。算阶段记意图，同一刻的实体循环里按实体顺序
    /// 调玩家的 `hurtServer`（游戏层接正式入口）。
    HurtPlayer {
        target: EntityUid,
        source: DamageSource,
        amount: f32,
    },
    /// 荆棘一类 `DamageEntity` 落到玩家攻击者身上，这一层又取不到玩家：游戏层先从玩家自己的
    /// 随机源取 `Mth.randomBetween(min, max)`，再按生物打人落地。
    ///
    /// A Thorns-like `DamageEntity` lands on a player attacker this level cannot reach: the
    /// game layer draws `Mth.randomBetween(min, max)` from the player's own random, then lands
    /// it like a mob hit.
    HurtPlayerBetween {
        target: EntityUid,
        source: DamageSource,
        min: f32,
        max: f32,
    },
    /// `ServerLevel.destroyBlockProgress(breaker, pos, progress)`：32 格内、不是 `breaker`
    /// 自己的玩家收到裂纹包。生物破门用它；`progress` 为 -1 时清掉。
    DestroyProgress {
        breaker: i32,
        pos: BlockPos,
        progress: i32,
    },
    /// `Zombie.doHurtTarget` 的着火传染打到玩家：`igniteForTicks(ticks)`。
    IgnitePlayer { target: EntityUid, ticks: i32 },
    /// 闪电命中玩家的火刻更新。 / Fire timer update from a lightning hit on a player.
    LightningFirePlayer { target: EntityUid, bolt: EntityUid },
    /// 药水箭 / 光灵箭命中玩家：`LivingEntity.addEffect`。瞬间效果由游戏层当场结算。
    ///
    /// A tipped or spectral arrow hit a player: `LivingEntity.addEffect`.
    /// The game layer settles instantaneous effects at once.
    PlayerEffect {
        target: EntityUid,
        effect: i32,
        duration: i32,
        amplifier: i32,
        ambient: bool,
        visible: bool,
        show_icon: bool,
        /// `addEffect(effect, source)` 的来源实体。
        ///
        /// The source entity of `addEffect(effect, source)`.
        source: Option<crate::entity::mob::effects::EffectSource>,
    },
    /// `Axolotl.applySupportingEffects(player)`：玩家的再生不到 2400 刻就续上（最多 2400 刻，
    /// 来源是这只美西螈），再去掉挖掘疲劳。要读玩家此刻的效果，由游戏层落地。
    ///
    /// `Axolotl.applySupportingEffects(player)`: top the player's regeneration up when it ends
    /// within 2399 ticks (at most 2400 ticks, sourced from this axolotl), then remove mining
    /// fatigue. It reads the player's current effects, so the game layer lands it.
    AxolotlSupport {
        player: EntityUid,
        axolotl: crate::entity::mob::effects::EffectSource,
    },
    /// 喷溅治疗药水按距离缩放给玩家回血：`LivingEntity.heal(amount)`。
    ///
    /// A splash healing potion heals a player by a distance-scaled amount.
    HealPlayer { target: EntityUid, amount: f32 },
    /// 按给定数量增加玩家的自定义统计。
    /// Increment the player's custom statistic by the given amount.
    AwardCustomStat {
        player: EntityUid,
        stat: i32,
        amount: i32,
    },
    /// `LivingEntity.extinguishFire` 落到一名玩家身上（水瓶溅到）：着火且活着才灭火、
    /// 出灭火声。
    ///
    /// `LivingEntity.extinguishFire` on a player (splashed with water): only a burning,
    /// living player is put out, with the extinguish sound.
    ExtinguishPlayer { target: EntityUid },
    /// `CriteriaTriggers.TARGET_BLOCK_HIT.trigger(player, projectile, location, signal)`：
    /// 玩家的弹射物打中标靶。`position` 是弹射物这一刻的位置。
    ///
    /// `CriteriaTriggers.TARGET_BLOCK_HIT`: a player's projectile hit a target block.
    /// `position` is the projectile's position at the hit.
    TargetBlockHit {
        player: EntityUid,
        projectile: i32,
        position: mc_bamboo_core::Vec3,
        signal: i32,
    },
    /// `ElderGuardian.customServerAiStep`：只给挂上挖掘疲劳的那名玩家发
    /// `GUARDIAN_ELDER_EFFECT` 游戏事件包。
    ///
    /// `ElderGuardian.customServerAiStep`: send the `GUARDIAN_ELDER_EFFECT` game event
    /// packet only to the player who received mining fatigue.
    GuardianElderEffect { target: EntityUid, silent: bool },
    /// 海豚 `DolphinSwimToTreasureGoal` 的定位请求：游戏层在后台线程跑
    /// `findNearestMapStructure(#dolphin_located, origin, 50, false)`，结果填进这只海豚的
    /// [`TreasureSlot`](crate::entity::mob::dolphin::TreasureSlot)。
    ///
    /// A dolphin's `DolphinSwimToTreasureGoal` lookup: the game layer runs
    /// `findNearestMapStructure(#dolphin_located, origin, 50, false)` on a background thread
    /// and fills the dolphin's `TreasureSlot`.
    LocateDolphinTreasure {
        dolphin: EntityUid,
        origin: BlockPos,
    },
    /// `transformBadOmenIntoTrialOmen`：把玩家的不祥之兆换成试炼之兆。游戏层按
    /// `player` 找玩家、移除 `BAD_OMEN`、加上 `TRIAL_OMEN`（时长 `duration`）。
    ///
    /// `transformBadOmenIntoTrialOmen`: replace the player's bad omen with trial omen.
    /// The game layer finds the player by UUID, removes `BAD_OMEN` and adds `TRIAL_OMEN`.
    TrialSpawnerTransformBadOmen { player: [u8; 16], duration: i32 },
    /// `Raider.die`：一名袭击者死亡。游戏层按位置找活跃袭击、把击杀玩家记进
    /// `heroesOfTheVillage`，并从袭击名册里移除这只实体。
    ///
    /// `Raider.die`: a raider died. The game layer finds the active raid at the
    /// position, credits the killing player as a hero and removes the raider.
    RaiderDied {
        uid: i32,
        position: mc_bamboo_core::Vec3,
        killer: Option<[u8; 16]>,
    },
    /// `LivingEntity.die` 里和玩家有关的两处记分：`getKillCredit().awardKillScore`
    /// （`credit` 是最近打过它的玩家）和 `source.getEntity().killedEntity`（`blow` 是
    /// 致命一击来自的玩家）。游戏层给这两名玩家记统计和计分板。
    ///
    /// The two player-related scores in `LivingEntity.die`:
    /// `getKillCredit().awardKillScore` (`credit` is the player who last hurt it) and
    /// `source.getEntity().killedEntity` (`blow` is the player the killing blow came
    /// from). The game layer records stats and scoreboard scores for both.
    KillScore {
        credit: Option<[u8; 16]>,
        blow: Option<EntityUid>,
        /// 死者的实体类型注册表 ID。
        ///
        /// The victim's entity type registry id.
        victim: i32,
        victim_position: mc_bamboo_core::Vec3,
        victim_uuid: [u8; 16],
        /// 致命一击，`PLAYER_KILLED_ENTITY` 的 `killing_blow` 谓词读它。
        ///
        /// The killing blow, read by the `killing_blow` predicate of `PLAYER_KILLED_ENTITY`.
        killing_blow: KillingBlow,
        /// 死者头盔槽的物品（空槽是 `None`）：`PLAYER_KILLED_ENTITY` 的实体谓词判灾厄旗帜
        /// （「自愿流放」）只看这一格，不拷整套装备。
        ///
        /// The victim's head slot (`None` when empty): the entity predicate of
        /// `PLAYER_KILLED_ENTITY` judges the ominous banner (Voluntary Exile) on this slot
        /// alone, so the rest of the equipment is not copied.
        victim_head: Option<ItemStack>,
    },
    /// `Raid.setLeader(wave, raider)`：袭击者捡起灾厄旗帜后登记为这一波的队长。
    ///
    /// `Raid.setLeader(wave, raider)`: a raider picked up the ominous banner and
    /// became this wave's leader.
    RaidSetLeader {
        id: i32,
        wave: i32,
        leader: crate::entity::EntityUid,
    },
    /// 官方 `ServerPlayer.startSleepInBed` 的结果。方块侧已经把床的 `occupied`
    /// 置位（成功时）或没动（失败时），游戏层接着设置玩家睡姿、重生点、提示和包。
    ///
    /// The result of official `ServerPlayer.startSleepInBed`. Block logic has
    /// already set the bed's `occupied` flag on success; the game layer sets
    /// the player's sleeping pose, spawn point, message and packets.
    SleepInBed {
        pos: BlockPos,
        /// `BedRule.canSetSpawn`：普通床为真，草垫为假。
        set_spawn: bool,
        /// `Some` 是失败原因，`None` 是成功入睡。
        problem: Option<BedProblem>,
    },
    /// `RespawnAnchorBlock.useWithoutItem` 在重生锚能用的维度（下界）里给发起的玩家设重生点：
    /// `setRespawnPosition(new RespawnConfig(RespawnData.of(当前维度, pos, 0, 0), false), true)`。
    /// 方块侧已经判断过和玩家原来的重生点不同、放了声音；游戏层改重生点并发
    /// `block.minecraft.set_spawn`。
    ///
    /// `RespawnAnchorBlock.useWithoutItem` where anchors work (the Nether): set the initiating
    /// player's spawn to this anchor in the current dimension, angle 0/0, not forced. Block
    /// logic has already checked it differs from the player's spawn and played the sound;
    /// the game layer stores it and sends `block.minecraft.set_spawn`.
    RespawnAnchorSetSpawn { pos: BlockPos },
    /// 方块 / 实体层对一名玩家的进度触发器调用（`CriteriaTriggers.X.trigger(player, ...)`），
    /// 游戏层按 [`AdvancementEvent`] 拼出事件原文、记进玩家的触发器。
    ///
    /// An advancement trigger call from block or entity logic
    /// (`CriteriaTriggers.X.trigger(player, ...)`); the game layer builds the event from the
    /// [`AdvancementEvent`] and records it for the player.
    Advancement {
        player: EntityUid,
        event: AdvancementEvent,
    },
    /// 生物拾取时投掷者不在本岛，由游戏层在同维度查找玩家。
    /// Resolve a mob pickup's absent thrower among players of the same dimension.
    ResolveThrownPickup {
        thrower: [u8; 16],
        stack: ItemStack,
        entity: (EntityUid, i32),
    },
}

/// [`Effect::Advancement`] 的事件。实体只带 uid 或类型，游戏层自己查描述。
///
/// The events of [`Effect::Advancement`]. Entities travel as uids or types; the game layer
/// looks up their descriptions.
#[derive(Debug, Clone, PartialEq)]
pub enum AdvancementEvent {
    /// `LightningBolt.tick` 闪电消失那一刻的 `LIGHTNING_STRIKE`：闪电位置、引着的格数、
    /// 15 格盒里活着又没被劈过的实体（含玩家）。实体带 `(uid, 实体类型)`：游戏层查不到
    /// 这个实体（比如被劈得转化了）时按类型判。
    ///
    /// `LIGHTNING_STRIKE` as the bolt goes away: its position, the blocks it set on fire
    /// and the living, unstruck entities (players included) in the 15-block box. Entities
    /// are `(uid, entity type)`; the type stands in when the game layer can no longer find
    /// the entity (converted by the strike, say).
    LightningStrike {
        bolt: mc_bamboo_core::Vec3,
        blocks_set_on_fire: i32,
        bystanders: Vec<(EntityUid, i32)>,
    },
    /// `LightningBolt.tick` 的 `CHANNELED_LIGHTNING`：这一刻 3 格盒里被劈的实体（含玩家），
    /// 同样带类型（村民被劈成女巫之后官方仍按村民判）。
    ///
    /// `CHANNELED_LIGHTNING`: the entities (players included) struck in the 3-block box
    /// this tick, with their types too (vanilla still sees a villager after it turns into
    /// a witch).
    ChanneledLightning { struck: Vec<(EntityUid, i32)> },
    /// `CatalystListener.tryAwardItSpreadsAdvancement` 的 `KILL_MOB_NEAR_SCULK_CATALYST`。
    KillMobNearSculkCatalyst { victim_type: i32 },
    /// `VibrationSystem.User.isValidVibration` 的 `AVOID_VIBRATION`。
    AvoidVibration,
    /// `AllayAi.throwItem` 的 `ALLAY_DROP_ITEM_ON_BLOCK`：落点下面那格和扔出的物品。
    ///
    /// `ALLAY_DROP_ITEM_ON_BLOCK` from `AllayAi.throwItem`: the block under the target and
    /// the thrown stack.
    AllayDropItemOnBlock { pos: BlockPos, stack: ItemStack },
    /// `LivingEntity.hurtServer` 末尾的 `PLAYER_HURT_ENTITY`：伤害的造成者是玩家，受伤的是
    /// 这只生物（`(uid, 实体类型)`）。
    ///
    /// `PLAYER_HURT_ENTITY` at the end of `LivingEntity.hurtServer`: a player caused the
    /// damage and this mob (`(uid, entity type)`) took it.
    PlayerHurtEntity {
        victim: (EntityUid, i32),
        hurt: HurtFacts,
    },
    /// `LivingEntity.onItemPickup` 的 `THROWN_ITEM_PICKED_UP_BY_ENTITY`：掉落物的扔出者是
    /// 这名玩家，`entity`（`(uid, 实体类型)`）捡起了它；物品是 `onItemPickup` 那一刻地上那堆。
    ///
    /// `THROWN_ITEM_PICKED_UP_BY_ENTITY` from `LivingEntity.onItemPickup`: this player threw
    /// the item and `entity` (`(uid, entity type)`) picked it up; the stack is the ground
    /// stack as `onItemPickup` sees it.
    ThrownItemPickedUpByEntity {
        stack: ItemStack,
        entity: (EntityUid, i32),
    },
    /// `BrushableBlockEntity.unpackLootTable` 的 `GENERATE_LOOT`：刷子第一次刷到还带着
    /// 战利品表的可疑方块，表名在生成物品之前报。
    ///
    /// `GENERATE_LOOT` from `BrushableBlockEntity.unpackLootTable`: the first stroke on a
    /// suspicious block that still has its loot table, reported before the item is rolled.
    GenerateLoot { loot_table: String },
}

/// 一次受伤交给 `DamagePredicate` 的事实：`hurtServer` 入口的伤害（`dealt`）、盾牌和头盔
/// 之后的伤害（`taken`）、盾牌挡没挡，以及伤害来源（类型、直接实体、造成者）。
///
/// What `DamagePredicate` sees of one hurt: the amount entering `hurtServer` (`dealt`),
/// the amount after the shield and helmet (`taken`), whether a shield blocked, and the
/// damage source (type, direct entity, cause).
#[derive(Debug, Clone, PartialEq)]
pub struct HurtFacts {
    pub blow: KillingBlow,
    /// `getDirectEntity()` 的 uid。
    pub direct: Option<EntityUid>,
    /// `getEntity()` 的 uid。
    pub source: Option<EntityUid>,
    pub dealt: f32,
    pub taken: f32,
    pub blocked: bool,
}

/// 自定义音效的名字。`Effect` 要能按值拷贝，名字放在这里，效果里只留下标。
///
/// 一次结算会把好几个世界的效果拼到一起，这张表不能挂在某一个世界上。
static CUSTOM_SOUNDS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// 记下一个 `SoundEvent.createVariableRangeEvent` 的标识符，返回下标。
pub fn intern_custom_sound(name: &str) -> u32 {
    let mut table = CUSTOM_SOUNDS.lock().expect("custom sound table");
    if let Some(index) = table.iter().position(|existing| existing == name) {
        return u32::try_from(index).expect("custom sound index");
    }
    let index = u32::try_from(table.len()).expect("custom sound index");
    table.push(name.to_owned());
    index
}

/// 按下标取回自定义音效的标识符。
pub fn custom_sound_name(index: u32) -> String {
    CUSTOM_SOUNDS
        .lock()
        .expect("custom sound table")
        .get(index as usize)
        .cloned()
        .expect("custom sound index")
}

/// 核心群系中启用火焰烧尽加成的八项。 / The eight core biomes with increased fire burnout.
pub fn core_fire_burnout(id: i32) -> bool {
    use mc_bamboo_data::registries::biome;
    matches!(
        id,
        biome::BAMBOO_JUNGLE
            | biome::FROZEN_PEAKS
            | biome::JAGGED_PEAKS
            | biome::JUNGLE
            | biome::MANGROVE_SWAMP
            | biome::MUSHROOM_FIELDS
            | biome::SNOWY_SLOPES
            | biome::SWAMP
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 不实现 `LevelTables`、直接实现 `LevelSideState` 也能当 trait 对象用：
    /// 按区块存或者录制读写的实现者走的就是这条路。
    struct NoTables;

    impl LevelSideState for NoTables {
        fn comparator_output(&self, _pos: BlockPos) -> i32 {
            unimplemented!()
        }
        fn set_comparator_output(&mut self, _pos: BlockPos, _signal: i32) {
            unimplemented!()
        }
        fn last_bookshelf_slot(&self, _pos: BlockPos) -> Option<usize> {
            unimplemented!()
        }
        fn set_last_bookshelf_slot(&mut self, _pos: BlockPos, _slot: usize) {
            unimplemented!()
        }
        fn is_jukebox_playing(&self, _pos: BlockPos) -> bool {
            unimplemented!()
        }
        fn set_jukebox_playing(&mut self, _pos: BlockPos, _playing: bool) {
            unimplemented!()
        }
        fn playing_jukeboxes(&self) -> Vec<(BlockPos, i64)> {
            unimplemented!()
        }
        fn set_jukebox_ticks(&mut self, _pos: BlockPos, _ticks: i64) {
            unimplemented!()
        }
        fn is_test_block_powered(&self, _pos: BlockPos) -> bool {
            unimplemented!()
        }
        fn set_test_block_powered(&mut self, _pos: BlockPos, _powered: bool) {
            unimplemented!()
        }
        fn is_test_block_triggered(&self, _pos: BlockPos) -> bool {
            unimplemented!()
        }
        fn set_test_block_triggered(&mut self, _pos: BlockPos, _triggered: bool) {
            unimplemented!()
        }
        fn crafter_disabled(&self, _pos: BlockPos) -> u16 {
            unimplemented!()
        }
        fn set_crafter_disabled(&mut self, _pos: BlockPos, _mask: u16) {
            unimplemented!()
        }
        fn set_crafter_crafting(&mut self, _pos: BlockPos, _remaining: i32) {
            unimplemented!()
        }
        fn crafter_crafting(&self) -> Vec<(BlockPos, i32)> {
            unimplemented!()
        }
        fn crafter_crafting_at(&self, _pos: BlockPos) -> i32 {
            unimplemented!()
        }
        fn forget_block_entity_memory(&mut self, _pos: BlockPos) {
            unimplemented!()
        }
        fn set_pending_lectern(&mut self, _facts: LecternFacts) {
            unimplemented!()
        }
        fn take_pending_lectern(&mut self) -> Option<LecternFacts> {
            unimplemented!()
        }
        fn set_lectern(&mut self, _pos: BlockPos, _facts: LecternFacts) {
            unimplemented!()
        }
        fn lectern(&self, _pos: BlockPos) -> Option<LecternFacts> {
            unimplemented!()
        }
        fn clear_lectern(&mut self, _pos: BlockPos) {
            unimplemented!()
        }
        fn forget_torch_toggles_before(&mut self, _when: i64) {
            unimplemented!()
        }
        fn record_torch_toggle(&mut self, _pos: BlockPos, _when: i64) {
            unimplemented!()
        }
        fn torch_toggle_count(&self, _pos: BlockPos) -> usize {
            unimplemented!()
        }
        fn push_block_event(&mut self, _event: BlockEvent) {
            unimplemented!()
        }
        fn pop_block_event(&mut self) -> Option<BlockEvent> {
            unimplemented!()
        }
        fn block_entity_dyn(&self, _pos: BlockPos) -> Option<&dyn BlockEntity> {
            unimplemented!()
        }
        fn block_entity_sleep_enabled(&self) -> bool {
            unimplemented!()
        }
        fn block_entity_sleep_from(&mut self, _pos: BlockPos, _now: i64) -> Option<i64> {
            unimplemented!()
        }
        fn has_block_entity(&self, _pos: BlockPos) -> bool {
            unimplemented!()
        }
        fn insert_block_entity(&mut self, _entity: Box<dyn BlockEntity>) {
            unimplemented!()
        }
        fn remove_block_entity(&mut self, _pos: BlockPos) -> Option<Box<dyn BlockEntity>> {
            unimplemented!()
        }
        fn take_block_entity_at(&mut self, _pos: BlockPos) -> Option<(u64, Box<dyn BlockEntity>)> {
            unimplemented!()
        }
        fn take_block_entity(&mut self, _pos: BlockPos, _id: u64) -> Option<Box<dyn BlockEntity>> {
            unimplemented!()
        }
        fn put_block_entity(&mut self, _pos: BlockPos, _id: u64, _entity: Box<dyn BlockEntity>) {
            unimplemented!()
        }
        fn is_block_entity_taken(&self, _pos: BlockPos) -> bool {
            unimplemented!()
        }
        fn wake_block_entity(&mut self, _pos: BlockPos) {
            unimplemented!()
        }
        fn schedule_block_entity_wake(&mut self, _pos: BlockPos, _wake_at: Option<i64>) {
            unimplemented!()
        }
        fn set_chunk_block_entity_ticking(&mut self, _chunk: ChunkPos, _ticks: bool) {
            unimplemented!()
        }
        fn sync_block_entity_border(&mut self, _border: BlockBox) {
            unimplemented!()
        }
        fn begin_block_entity_tick(&mut self, _now: i64) {
            unimplemented!()
        }
        fn next_block_entity_ticker(&mut self) -> Option<(BlockPos, u64)> {
            unimplemented!()
        }
        fn end_block_entity_tick(&mut self) {
            unimplemented!()
        }
    }

    /// 两个 trait 都要 dyn 安全：`Level` 的调用方拿的是 trait 对象，
    /// 按区块存或录制读写的实现者可以只实现 `LevelSideState`。
    #[test]
    fn side_state_traits_are_object_safe() {
        fn assert_object_safe(_: &dyn LevelSideState, _: &dyn LevelTables) {}
        let state: &dyn LevelSideState = &NoTables;
        let _ = state as *const dyn LevelSideState;
        let _ = assert_object_safe;
    }

    const CHUNK_A: ChunkPos = ChunkPos::new(0, 0);
    const A1: BlockPos = BlockPos::new(1, 64, 1);
    const A2: BlockPos = BlockPos::new(2, 64, 2);
    const B1: BlockPos = BlockPos::new(20, 64, 1);

    const FACTS: LecternFacts = LecternFacts {
        page: 2,
        page_count: 5,
        has_content: true,
    };

    /// 填满六张表里属于 A1 / B1 的条目，火把记录落在 100 / 101 / 102 刻。
    fn fill(memory: &mut RedstoneMemory) {
        memory.set_comparator_output(A1, 7);
        memory.set_last_bookshelf_slot(A1, 3);
        memory.set_jukebox_playing(A1, true);
        memory.set_crafter_disabled(A1, 0b101);
        memory.set_crafter_crafting(A1, 4);
        memory.set_lectern(A1, FACTS);
        memory.set_comparator_output(B1, 9);
        memory.set_crafter_disabled(B1, 0b11);
        memory.record_torch_toggle(A1, 100);
        memory.record_torch_toggle(B1, 101);
        memory.record_torch_toggle(A1, 102);
    }

    /// 所有能观察到的读，用来比较搬前搬后。倒计时取走后原样放回。
    fn observed(memory: &mut RedstoneMemory, now: i64) -> Vec<String> {
        let countdowns = memory.crafter_crafting();
        let mut out = Vec::new();
        for pos in [A1, A2, B1] {
            out.push(format!(
                "{pos:?}:{}:{}:{}:{}:{}:{}:{}",
                memory.comparator_output(pos),
                memory.last_bookshelf_slot(pos).unwrap_or(usize::MAX),
                memory.is_jukebox_playing(pos),
                memory.crafter_disabled(pos),
                memory.lectern(pos).is_some(),
                memory.torch_toggle_count(pos),
                countdowns.iter().filter(|&&(at, _)| at == pos).count()
            ));
        }
        // `forget_torch_toggles_before` 也依赖时间顺序，搬完以后它仍要按时刻工作。
        memory.forget_torch_toggles_before(now);
        out.push(format!("toggles:{}", memory.torch_toggles.rows().count()));
        out
    }

    /// 拆成两个单元再并回来：所有可读的状态、倒计时顺序、火把抖动表的
    /// （时刻、先后）顺序都和从没拆过逐条相同。
    #[test]
    fn redstone_split_and_absorb_keep_every_observation() {
        let mut reference = RedstoneMemory::default();
        let mut split = RedstoneMemory::default();
        fill(&mut reference);
        fill(&mut split);
        // 同一时刻的开关，先后由入队顺序决定，拆合要保住这个相对顺序。
        split.record_torch_toggle(B1, 101);
        split.record_torch_toggle(A1, 101);
        reference.record_torch_toggle(B1, 101);
        reference.record_torch_toggle(A1, 101);
        let wanted: std::collections::BTreeSet<ChunkPos> = [CHUNK_A].into_iter().collect();
        let unit = split.split_off(&wanted);
        // 拆出去那份只剩 0 号区块的记忆。
        assert_eq!(unit.comparator_output(A1), 7);
        assert_eq!(unit.comparator_output(B1), 0);
        assert_eq!(split.comparator_output(A1), 0);
        assert_eq!(split.comparator_output(B1), 9);
        assert_eq!(unit.torch_toggle_count(A1), 3);
        assert_eq!(split.torch_toggle_count(B1), 2);

        split.absorb(unit);
        let before = observed(&mut reference, 101);
        let after = observed(&mut split, 101);
        assert_eq!(after, before);
        // 火把表的顺序不能变成「按区块再按位置」：和一份不拆的参照逐条比。
        let mut expected = RedstoneMemory::default();
        fill(&mut expected);
        expected.record_torch_toggle(B1, 101);
        expected.record_torch_toggle(A1, 101);
        // 官方的开关表按时刻升序；同一时刻的先后按入队顺序（稳定排序）。
        let mut expected: Vec<_> = expected.torch_toggles.rows().collect();
        expected.sort_by_key(|&(_, when)| when);
        let mut full = RedstoneMemory::default();
        fill(&mut full);
        full.record_torch_toggle(B1, 101);
        full.record_torch_toggle(A1, 101);
        let unit = full.split_off(&wanted);
        full.absorb(unit);
        let full: Vec<_> = full.torch_toggles.rows().collect();
        assert_eq!(full, expected);
        // 对照组：按区块再按位置排出来的顺序确实不同。
        let mut chunked = expected.clone();
        chunked.sort_by_key(|(pos, when)| (pos.chunk(), *pos, *when));
        assert_ne!(full, chunked);
    }

    /// 每一格记着的次数和逐条数出来的一样：随机地记、忘、拆、并、搬走放回之后都是。
    ///
    /// The kept counts equal counting the records, through random recording, forgetting,
    /// splitting, merging and moving chunks out and back.
    #[test]
    fn torch_toggle_counts_agree_with_the_records() {
        let random = crate::random::LegacyRandom::new(20_261_222);
        let cells = [A1, A2, B1];
        let mut memory = RedstoneMemory::default();
        let mut most = 0;
        for now in 0..3_000 {
            for _ in 0..random.next_int(3) {
                memory.record_torch_toggle(cells[random.next_int(3) as usize], now);
            }
            match random.next_int(20) {
                0 => {
                    let mut unit = memory.split_off(&[CHUNK_A].into_iter().collect());
                    unit.record_torch_toggle(A2, now);
                    memory.absorb(unit);
                }
                1 => {
                    let boxed = memory.take_chunk(CHUNK_A, now);
                    assert_eq!(memory.torch_toggle_count(A1), 0);
                    memory.insert_chunk(boxed, now);
                }
                _ => memory.forget_torch_toggles_before(now - 60),
            }
            let rows: Vec<_> = memory.torch_toggles.rows().collect();
            assert!(rows.is_sorted_by_key(|&(_, when)| when));
            for pos in cells {
                let counted = rows.iter().filter(|&&(at, _)| at == pos).count();
                assert_eq!(memory.torch_toggle_count(pos), counted);
                most = most.max(counted);
            }
        }
        assert!(most > 20, "{most}");
    }

    #[test]
    fn taking_a_chunk_leaves_no_trace_and_keeps_other_chunks() {
        let mut memory = RedstoneMemory::default();
        fill(&mut memory);
        let boxed = memory.take_chunk(CHUNK_A, 102);
        assert!(format!("{boxed:?}").contains("ChunkRedstone"));
        assert_eq!(memory.comparator_output(A1), 0);
        assert_eq!(memory.last_bookshelf_slot(A1), None);
        assert!(!memory.is_jukebox_playing(A1));
        assert_eq!(memory.crafter_disabled(A1), 0);
        assert_eq!(memory.lectern(A1), None);
        assert_eq!(memory.torch_toggle_count(A1), 0);
        // 别的区块一点没动。
        assert_eq!(memory.comparator_output(B1), 9);
        assert_eq!(memory.crafter_disabled(B1), 0b11);
        assert_eq!(memory.torch_toggle_count(B1), 1);
        assert_eq!(memory.crafter_crafting().len(), 0);

        memory.insert_chunk(boxed, 102);
        assert_eq!(memory.comparator_output(A1), 7);
        assert_eq!(memory.last_bookshelf_slot(A1), Some(3));
        assert!(memory.is_jukebox_playing(A1));
        assert_eq!(memory.crafter_disabled(A1), 0b101);
        assert_eq!(memory.lectern(A1), Some(FACTS));
        assert_eq!(memory.torch_toggle_count(A1), 2);
        assert_eq!(memory.crafter_crafting(), [(A1, 4)]);
    }

    /// 测试方块的 `powered` 随区块搬走放回、拆开并回，和唱片机互不相干；`triggered` 不存盘，
    /// 搬走就没了。
    ///
    /// A test block's `powered` moves with its chunk and survives split and absorb, independent of
    /// jukeboxes; `triggered` is not saved and is gone after a move.
    #[test]
    fn test_block_flags_move_with_the_chunk_apart_from_jukeboxes() {
        let mut memory = RedstoneMemory::default();
        memory.set_test_block_powered(A1, true);
        memory.set_test_block_triggered(A1, true);
        memory.set_test_block_triggered(B1, true);
        assert!(!memory.is_jukebox_playing(A1));
        memory.set_test_block_powered(A1, false);
        assert!(memory.is_test_block_triggered(A1));
        memory.set_test_block_powered(A1, true);
        assert!(memory.index_covers_tables());

        let unit = memory.split_off(&[CHUNK_A].into_iter().collect());
        assert!(!memory.is_test_block_powered(A1));
        memory.absorb(unit);
        assert!(memory.is_test_block_powered(A1) && memory.is_test_block_triggered(A1));

        let boxed = memory.take_chunk(CHUNK_A, 0);
        assert_eq!(boxed.archive_entries().test_blocks_powered, [A1]);
        assert!(boxed.archive_entries().jukebox_playing.is_empty());
        assert!(!memory.is_test_block_powered(A1));
        memory.insert_chunk(boxed, 0);
        assert!(memory.is_test_block_powered(A1));
        assert!(!memory.is_test_block_triggered(A1));
        assert!(memory.is_test_block_triggered(B1));
        memory.forget_block_entity(A1);
        assert!(!memory.is_test_block_powered(A1));
    }

    #[test]
    fn taking_and_putting_back_keeps_the_same_observations() {
        let mut untouched = RedstoneMemory::default();
        let mut moved = RedstoneMemory::default();
        fill(&mut untouched);
        fill(&mut moved);
        let boxed = moved.take_chunk(CHUNK_A, 102);
        moved.insert_chunk(boxed, 102);
        assert_eq!(observed(&mut untouched, 0), observed(&mut moved, 0));
        assert_eq!(observed(&mut untouched, 101), observed(&mut moved, 101));
        assert_eq!(observed(&mut untouched, 103), observed(&mut moved, 103));
    }

    #[test]
    fn a_box_moves_into_a_new_table_with_a_different_clock() {
        let mut source = RedstoneMemory::default();
        fill(&mut source);
        let boxed = source.take_chunk(CHUNK_A, 102);
        // 火把记录存的是相对年龄：100 -> 2，102 -> 0。
        assert_eq!(boxed.torch_toggles, [(A1, 2), (A1, 0)]);

        // 目标表的时钟晚 900 刻，换算回来的时刻是 995 / 997（加上原有的一条）。
        let mut target = RedstoneMemory::default();
        target.set_comparator_output(A2, 5);
        target.record_torch_toggle(A2, 996);
        target.insert_chunk(boxed, 997);
        assert_eq!(target.comparator_output(A1), 7);
        assert_eq!(target.comparator_output(A2), 5);
        assert_eq!(target.torch_toggle_count(A1), 2);
        assert_eq!(target.torch_toggle_count(A2), 1);
        // `forget_torch_toggles_before` 仍按时刻工作：995 被丢掉，996/997 留着。
        target.forget_torch_toggles_before(996);
        assert_eq!(target.torch_toggle_count(A1), 1);
        assert_eq!(target.torch_toggle_count(A2), 1);
        target.forget_torch_toggles_before(998);
        assert_eq!(target.torch_toggle_count(A1), 0);
        assert_eq!(target.torch_toggle_count(A2), 0);
    }

    #[test]
    fn torch_toggles_move_even_without_any_position_memory() {
        let mut source = RedstoneMemory::default();
        source.record_torch_toggle(A1, 100);
        source.record_torch_toggle(B1, 101);
        let boxed = source.take_chunk(CHUNK_A, 102);
        assert_eq!(boxed.torch_toggles, [(A1, 2)]);
        assert_eq!(source.torch_toggle_count(B1), 1);

        let mut target = RedstoneMemory::default();
        target.insert_chunk(boxed, 200);
        assert_eq!(target.torch_toggle_count(A1), 1);
        // 相对年龄 2 换算到目标时刻就是 198：更早的门限留着它。
        target.forget_torch_toggles_before(198);
        assert_eq!(target.torch_toggle_count(A1), 1);
        target.forget_torch_toggles_before(199);
        assert_eq!(target.torch_toggle_count(A1), 0);
    }

    #[test]
    fn taking_again_finds_nothing_and_index_stays_clean() {
        let mut memory = RedstoneMemory::default();
        fill(&mut memory);
        memory.forget_block_entity(A1);
        assert_eq!(memory.comparator_output(A1), 0);
        assert!(memory.by_chunk.get(&CHUNK_A).is_none_or(HashSet::is_empty));
        let boxed = memory.take_chunk(CHUNK_A, 102);
        assert!(boxed.comparator_outputs.is_empty());
        assert!(
            memory
                .take_chunk(CHUNK_A, 102)
                .comparator_outputs
                .is_empty()
        );
    }

    /// 火把开关记录的随机脚本：每刻按官方火把计划刻的口径先丢掉 60 刻之前的记录、
    /// 再随机记几次开关，观测每格还剩几次（`isToggledTooFrequently` 看的就是它）。
    /// `shift` 给出时第 `mid` 刻后平移 `delta`（`apply` 为假时故意不平移）。
    ///
    /// Random torch-toggle script; observes the per-cell count the burnout
    /// check reads. With `shift`, rebase by `delta` after step `mid` (or
    /// deliberately skip it when `apply` is false).
    fn torch_script(seed: u64, base: i64, shift: Option<(i64, i64, bool)>) -> Vec<Vec<usize>> {
        const TORCHES: [BlockPos; 3] = [
            BlockPos::new(0, 64, 0),
            BlockPos::new(20, 64, 0),
            BlockPos::new(40, 64, 7),
        ];
        let mut state = seed | 1;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let mut memory = RedstoneMemory::default();
        let mut offset = 0;
        let mut out = Vec::new();
        for step in 1..=200_i64 {
            let now = base + offset + step;
            memory.forget_torch_toggles_before(now - 60);
            for _ in 0..next() % 3 {
                let pos = TORCHES[(next() % 3) as usize];
                memory.record_torch_toggle(pos, now);
            }
            out.push(
                TORCHES
                    .iter()
                    .map(|&pos| memory.torch_toggle_count(pos))
                    .collect(),
            );
            if let Some((mid, delta, apply)) = shift
                && step == mid
            {
                if apply {
                    memory.rebase(delta);
                }
                offset = delta;
            }
        }
        out
    }

    /// 红石火把开关记录一类的平移：「第 100 刻后平移 d 再跑」等于「时钟本来就差 d」；
    /// 改坏确认：不平移就会被抓到。
    ///
    /// Torch toggles: shifting mid-run equals a clock that was always d apart;
    /// skipping the shift is caught.
    #[test]
    fn rebasing_torch_toggles_equals_a_clock_that_was_always_apart() {
        let mut caught = false;
        for seed in 1..=30_u64 {
            let base = (seed as i64 * 977) % 5000 - 2500;
            let delta = (seed as i64 * 7919) % 9000 - 4500;
            let apart = torch_script(seed, base + delta, None);
            assert_eq!(
                torch_script(seed, base, Some((100, delta, true))),
                apart,
                "seed {seed} base {base} delta {delta}"
            );
            caught |= torch_script(seed, base, Some((100, delta, false))) != apart;
        }
        assert!(caught, "skipping the torch-toggle rebase went unnoticed");
    }
}
