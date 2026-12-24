//! 世界线程每一刻的耗时直方图。世界线程独占，记录时既不分配内存也不加锁。
//!
//! `Histogram` 的桶是固定数组：0..[`LINEAR_BUCKETS`] 每纳秒一个桶，之上每个 2 的幂
//! 再分 [`SUB_BUCKETS`] 个子桶。分位数返回所在桶的下界，是故意偏保守的估计。

use std::{
    cell::RefCell,
    collections::HashMap,
    env,
    fmt::Write,
    time::{Duration, Instant},
};

use mc_bamboo_core::BlockPos;

use mc_bamboo_blocks::{Observation, Trigger};
use mc_bamboo_core::ChunkPos;

use crate::lag::{LagCost, Named};

/// 环境变量给的是报告间隔的秒数；没设、`0`、负数或解析不了都当成没设置。
const PROFILE_ENV: &str = "BAMBOO_PROFILE";
/// 按区块记三个方块侧阶段的开关；`1` 打开，其余值（含没设）都当成关闭。
const CHUNK_PROFILE_ENV: &str = "BAMBOO_PROFILE_CHUNKS";
/// 多区域 tick 第 2 步的划分 / 越界统计；默认关，`1` 打开，`2` 还打开全量对照。
const PARTITION_ENV: &str = "BAMBOO_PROFILE_PARTITION";
/// 岛的实施计划第 8 步的分区器统计；默认关，`1` 打开，`2` 还打开全量对照。
const ISLAND_ENV: &str = "BAMBOO_PROFILE_ISLANDS";
/// 慢刻明细：一刻（开始迟到 + 主控刻）达到这么多毫秒就打一行这一刻的拆分；`0` 每刻都打。
/// 没设或解析不了就不打。
///
/// Slow tick details: a tick whose start lateness plus master tick reaches
/// this many milliseconds logs one line with its breakdown; `0` logs every
/// tick. Unset or unparsable logs nothing.
const SLOW_ENV: &str = "BAMBOO_PROFILE_SLOW_MS";
/// 相邻两刻的起点理想上相隔 50 ms，和 `world.rs` 里的一刻等长。
const TICK: Duration = Duration::from_millis(50);
/// 0..15 ns 逐纳秒记，小到一次 lap 的耗时也能分辨。
const LINEAR_BUCKETS: usize = 16;
/// 每个 2 的幂内再分 8 份，相对误差不超过 12.5%。
const SUB_BUCKETS: usize = 8;
const SUB_SHIFT: u32 = SUB_BUCKETS.ilog2();
/// 指数从 4 开始，正好接在 0..15 的线性桶后面。
const MIN_EXPONENT: u32 = SUB_SHIFT + 1;
/// 最大的对数区间是 2^47..2^48，约 3 天，比任何一次 tick 都长几个数量级。
const MAX_EXPONENT: u32 = 47;
/// 末尾再多一个桶，装所有不小于 `2^(MAX_EXPONENT + 1)` 的值。
const BUCKETS: usize =
    LINEAR_BUCKETS + (MAX_EXPONENT - MIN_EXPONENT + 1) as usize * SUB_BUCKETS + 1;
const MAX_NANOS: u64 = 1_u64 << (MAX_EXPONENT + 1);

/// 一个桶的下界，用来报分位数。
fn bucket_lower_bound(index: usize) -> u64 {
    if index < LINEAR_BUCKETS {
        return index as u64;
    }
    let within = index - LINEAR_BUCKETS;
    if within == (MAX_EXPONENT - MIN_EXPONENT + 1) as usize * SUB_BUCKETS {
        return MAX_NANOS;
    }
    let exponent = MIN_EXPONENT + (within / SUB_BUCKETS) as u32;
    let sub = (within % SUB_BUCKETS) as u64;
    (1_u64 << exponent) + (sub << (exponent - SUB_SHIFT))
}

/// 纳秒值落在哪个桶。
fn bucket_index(nanos: u64) -> usize {
    if nanos < LINEAR_BUCKETS as u64 {
        return nanos as usize;
    }
    if nanos >= MAX_NANOS {
        return BUCKETS - 1;
    }
    // nanos >= 16，所以最高位至少是 4。
    let exponent = u64::BITS - 1 - nanos.leading_zeros();
    let sub = ((nanos - (1_u64 << exponent)) >> (exponent - SUB_SHIFT)) as usize;
    LINEAR_BUCKETS + (exponent - MIN_EXPONENT) as usize * SUB_BUCKETS + sub
}

/// 固定桶、对数刻度的直方图。也用来记数量，此时值的单位由调用方决定。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Histogram {
    buckets: [u64; BUCKETS],
    count: u64,
    sum: u128,
    max: u64,
}

impl Default for Histogram {
    fn default() -> Self {
        Self {
            buckets: [0; BUCKETS],
            count: 0,
            sum: 0,
            max: 0,
        }
    }
}

impl Histogram {
    /// 记一个数。只做一次下标计算和几次整数加法。
    pub(crate) fn record(&mut self, value: u64) {
        let index = bucket_index(value);
        self.buckets[index] = self.buckets[index].saturating_add(1);
        self.count = self.count.saturating_add(1);
        self.sum = self.sum.saturating_add(u128::from(value));
        self.max = self.max.max(value);
    }

    /// 记一个时长，纳秒超过 u64 时截断。
    fn record_duration(&mut self, value: Duration) {
        self.record(value.as_nanos().min(u128::from(u64::MAX)) as u64);
    }

    pub(crate) fn count(&self) -> u64 {
        self.count
    }

    pub(crate) fn sum(&self) -> u128 {
        self.sum
    }

    pub(crate) fn max(&self) -> u64 {
        self.max
    }

    /// 百分位：返回累计占比首次达到 `percent` 的那个桶的下界。
    /// 分位数因此永远不超过真实值，且不会高于 [`Self::max`]。
    pub(crate) fn percentile(&self, percent: usize) -> u64 {
        if self.count == 0 {
            return 0;
        }
        let rank = (u128::from(self.count) * percent as u128).div_ceil(100);
        let mut seen: u128 = 0;
        for (index, &bucket) in self.buckets.iter().enumerate() {
            seen += u128::from(bucket);
            if seen >= rank {
                return bucket_lower_bound(index).min(self.max);
            }
        }
        self.max
    }

    pub(crate) fn p50(&self) -> u64 {
        self.percentile(50)
    }

    pub(crate) fn p95(&self) -> u64 {
        self.percentile(95)
    }

    pub(crate) fn p99(&self) -> u64 {
        self.percentile(99)
    }

    /// 把另一份直方图并进来，以后多个 region 的报告要合起来看。
    pub(crate) fn merge(&mut self, other: &Self) {
        for (bucket, &value) in self.buckets.iter_mut().zip(&other.buckets) {
            *bucket += value;
        }
        self.count += other.count;
        self.sum += other.sum;
        self.max = self.max.max(other.max);
    }

    pub(crate) fn reset(&mut self) {
        *self = Self::default();
    }
}

/// `World::tick` 的一段。顺序和 `world.rs` 里的调用顺序一致。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Phase {
    Inbox,
    /// Director 的信箱泵和区块交付/收回。和 Inbox 分开以前它算在 Inbox 里。
    Delivery,
    LightUpdates,
    WeatherAndTime,
    /// 第 2 步的划分阶段：串行，只算不用，默认关时不产生耗时。
    Partition,
    ScheduledTicks,
    RandomTicks,
    BlockEvents,
    /// 精确驱动时整个实体阶段；并行驱动时不用。
    Entities,
    /// 并行驱动的算阶段：`compute`，只读方块和实体表。
    EntityCompute,
    /// 并行驱动的落地阶段：`commit`，发布状态并按 uid 升序应用命令。
    EntityCommit,
    BlockEntities,
    PlayerMisc,
    Views,
    BlockChangeBroadcast,
    EntitySyncAndTracking,
    ChunkSending,
    Flush,
    /// tick 末尾的关服检查、名单变更发布等零碎工作。
    TickTail,
    /// 分离驱动下岛在自己的 tick 线程上做本岛玩家的入站请求（`world/island_inbound.rs`）。
    /// 和主控的 `Inbox` 分开记，主控那一段才看得出变短了多少。
    ///
    /// Under the detached drive, an island's own run of its players' inbound
    /// requests on its tick thread (`world/island_inbound.rs`). Kept apart from
    /// the master's `Inbox` so the master's share stays visible.
    IslandInbox,
}

impl Phase {
    const ALL: [Self; 20] = [
        Self::Inbox,
        Self::Delivery,
        Self::LightUpdates,
        Self::WeatherAndTime,
        Self::Partition,
        Self::ScheduledTicks,
        Self::RandomTicks,
        Self::BlockEvents,
        Self::Entities,
        Self::EntityCompute,
        Self::EntityCommit,
        Self::BlockEntities,
        Self::PlayerMisc,
        Self::Views,
        Self::BlockChangeBroadcast,
        Self::EntitySyncAndTracking,
        Self::ChunkSending,
        Self::Flush,
        Self::TickTail,
        Self::IslandInbox,
    ];

    /// 按判别值取回阶段（`ALL` 和声明顺序一致）。
    ///
    /// The phase with discriminant `index` (`ALL` follows declaration order).
    pub(crate) fn from_index(index: u8) -> Option<Self> {
        Self::ALL.get(usize::from(index)).copied()
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Inbox => "inbox",
            Self::Delivery => "delivery",
            Self::LightUpdates => "light_updates",
            Self::WeatherAndTime => "weather_and_time",
            Self::Partition => "partition",
            Self::ScheduledTicks => "scheduled_ticks",
            Self::RandomTicks => "random_ticks",
            Self::BlockEvents => "block_events",
            Self::Entities => "entities",
            Self::EntityCompute => "entity_compute",
            Self::EntityCommit => "entity_commit",
            Self::BlockEntities => "block_entities",
            Self::PlayerMisc => "player_misc",
            Self::Views => "views",
            Self::BlockChangeBroadcast => "block_change_broadcast",
            Self::EntitySyncAndTracking => "entity_sync_and_tracking",
            Self::ChunkSending => "chunk_sending",
            Self::Flush => "flush",
            Self::TickTail => "tick_tail",
            Self::IslandInbox => "island_inbox",
        }
    }
}

/// 一个阶段里更细的一段。和 `Phase` 分开记，父阶段的 `lap` 不受影响：
/// `SubPhase` 的样本是「这一刻里这个子段一共花了多久」，同一刻里可以
/// 多次调用（例如每交付一个区块就记一次），`end_tick` 时合成一条样本。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SubPhase {
    /// `TicketOp` 应用到票表 + `TicketTable::run_updates()`，以及 Director 消费变化列表。
    TicketUpdate,
    /// Director 处理事件、派任务、停放表和信箱泵里不涉及 region 的部分。
    DirectorEvents,
    /// 交付前把光照强行算完。
    DeliveryLightFinish,
    /// 交付：把区块束的世界层（方块、光照、段状态）插进存储层。
    DeliverStorage,
    /// 交付：把区块束里的其它各张表插进 region。
    DeliverTables,
    /// 收回：从存储层取出区块柱（含 3×3 段状态重算）。
    ReclaimStorage,
    /// 收回：从计划刻队列里取出属于这批区块的刻。
    ReclaimTicks,
    /// 收回：从方块实体表取出。
    ReclaimBlockEntities,
    /// 收回：从容器等按方块位置索引的表和红石记忆里取出。
    ReclaimTables,
    /// 收回：从实体表取出。
    ReclaimEntities,
    /// 发区块：编包体（`encode_chunk_body` 及其输入）。
    EncodeBody,
    /// 发区块：拼包头、做完整帧，并放进共享帧。
    MakeFrame,
    /// 发区块：压缩共享帧（在连接任务里，用全局计数器跨线程累计）。
    CompressFrame,
    /// 信箱里剩下的交付/收回按到玩家的距离全量重排。
    MailSort,
    /// 一批交付/收回之后重算 `TickLevels` 的档位集合。
    LevelsUpdate,
    /// 一批收回之后把盒子从信箱交还 Director、按代数整理。
    ReturnBoxes,
    /// Director 确认交付/收回、把盒子放进停放表等事件回执。
    DirectorAck,
    /// 收回的盒子判「原不原样」（逐段比模板）和丢弃。
    PristineCheck,
    /// 存档：每刻判「改过没有」（只读改动集合）。
    StorageDirty,
    /// 存档：给改过的区块拍只读快照。
    StorageSnapshot,
    /// 存档：把快照编成 NBT 字节（世界线程上的编码）。
    StorageEncode,
    /// 追踪同步：玩家之间的配对（`entity_sync::pairing`）。
    PlayerPairing,
    /// 追踪同步：每名玩家的位移、转头、元数据等发给观察者（`entity_sync::send_changes`）。
    PlayerSync,
    /// 追踪同步：非玩家实体的配对和同步（`entity_tracking::sync_with_port`）。
    EntityTrackingSync,
    /// 追踪同步：定位栏（`waypoints::tick`）。
    Waypoints,
}

impl SubPhase {
    const ALL: [Self; 25] = [
        Self::TicketUpdate,
        Self::DirectorEvents,
        Self::DeliveryLightFinish,
        Self::DeliverStorage,
        Self::DeliverTables,
        Self::ReclaimStorage,
        Self::ReclaimTicks,
        Self::ReclaimBlockEntities,
        Self::ReclaimTables,
        Self::ReclaimEntities,
        Self::EncodeBody,
        Self::MakeFrame,
        Self::CompressFrame,
        Self::MailSort,
        Self::LevelsUpdate,
        Self::ReturnBoxes,
        Self::DirectorAck,
        Self::PristineCheck,
        Self::StorageDirty,
        Self::StorageSnapshot,
        Self::StorageEncode,
        Self::PlayerPairing,
        Self::PlayerSync,
        Self::EntityTrackingSync,
        Self::Waypoints,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::TicketUpdate => "ticket_update",
            Self::DirectorEvents => "director_events",
            Self::DeliveryLightFinish => "delivery_light_finish",
            Self::DeliverStorage => "deliver_storage",
            Self::DeliverTables => "deliver_tables",
            Self::ReclaimStorage => "reclaim_storage",
            Self::ReclaimTicks => "reclaim_ticks",
            Self::ReclaimBlockEntities => "reclaim_block_entities",
            Self::ReclaimTables => "reclaim_tables",
            Self::ReclaimEntities => "reclaim_entities",
            Self::EncodeBody => "encode_body",
            Self::MakeFrame => "make_frame",
            Self::CompressFrame => "compress_frame",
            Self::MailSort => "mail_sort",
            Self::LevelsUpdate => "levels_update",
            Self::ReturnBoxes => "return_boxes",
            Self::DirectorAck => "director_ack",
            Self::PristineCheck => "pristine_check",
            Self::StorageDirty => "storage_dirty",
            Self::StorageSnapshot => "storage_snapshot",
            Self::StorageEncode => "storage_encode",
            Self::PlayerPairing => "player_pairing",
            Self::PlayerSync => "player_sync",
            Self::EntityTrackingSync => "entity_tracking_sync",
            Self::Waypoints => "waypoints",
        }
    }
}

/// 不是阶段耗时的那些指标。计数的直方图记的是「每刻多少个」，不是时间。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Metric {
    TickTotal,
    /// 实际开始 − 应该开始。
    TickStartLateness,
    /// 相邻两刻实际起点的间隔和 50ms 网格差多少，只看正常按网格调度的一对。
    TickIntervalDeviation,
    InboundMessages,
    OnlinePlayers,
    DueScheduledTicks,
    Entities,
    ChunksSent,
    /// 这一刻 region 收下的区块数；一个都没收也要记 0。
    ChunksDelivered,
    /// 这一刻 region 交还的区块数；一个都没交还也要记 0。
    ChunksReclaimed,
    /// 这一刻开始时已经加载的区块数；无限模式记 0。
    LoadedChunks,
    /// 这一刻结束时停放表里的区块数。
    ParkedChunks,
    /// 已经交给计算池、还没回来的区块任务数；内联执行器记 0。
    ComputeInFlight,
    /// 宿主手里还没交给计算池的区块任务数；内联执行器记 0。
    ComputeBacklog,
    ChunkLatencyUs,
    FlushBytes,
    /// 这一刻判脏看到的候选区块数（存档路径的开销指标）。
    StorageCandidates,
    /// 这一刻拍的只读快照数。
    StorageSnapshots,
    /// 这一刻交给 IO 线程的区块写请求数（卸载、匀速、强制保存都算）。
    ///
    /// Chunk write requests handed to the IO thread this tick (unload, paced
    /// and forced saves alike).
    StorageWrites,
    /// 这一刻交给 IO 线程的区块写请求的未压缩 NBT 字节数。
    ///
    /// Uncompressed NBT bytes of the chunk write requests handed to IO this tick.
    StorageWriteBytes,
    /// 这一刻实体存盘轮只编实体那一份的区块数。
    ///
    /// Chunks whose entity file alone the entity-save round encoded this tick.
    StorageEntitySnapshots,
    /// 分离驱动（岛的实施计划第 7 步）：主控线程这一刻自己干活的时间（整刻减去等岛交回）。
    MasterBusy,
    /// 分离驱动：岛这一刻在 tick 线程上跑的时间。
    IslandBusy,
    /// 分离驱动：交接本身的耗时（派出到线程开跑，加上岛跑完到主控接着干活）。
    IslandHandoff,
    /// 多岛（第 10 步）：这一刻结束时的岛数（含空的家岛）。
    IslandCount,
    /// 多岛：一次合并的耗时（每次一条样本）。
    IslandMerge,
    /// 多岛：一次拆分的耗时（每次一条样本）。
    IslandSplit,
    /// 多岛：一次拆合从分区器定下到运行时照做等了几刻（每次一条样本）。
    IslandTopologyWait,
    /// 多岛：因为某名玩家跟踪的区块跨了切口而推迟的拆分次数（每推迟一次一条样本）。
    ///
    /// Multi-island: splits postponed because a player's tracked chunks
    /// straddle the cut (one sample per postponement).
    IslandSplitDeferrals,
    /// 多岛：这一刻跨岛搬过去的玩家数。
    IslandCrossings,
    /// 多岛：一条命令把几个岛临时拼成一个的耗时（真的拼了才有一条样本，计划 4.5.1）。
    ///
    /// Multi-island: joining several islands into one for a command (one
    /// sample per command that joined any, plan 4.5.1).
    IslandUnify,
    /// 多岛：命令做完把拼起来的岛按原样拆回去的耗时（真的拼了才有一条样本）。
    ///
    /// Multi-island: splitting the joined islands apart again after the
    /// command (one sample per command that joined any).
    IslandDivide,
    /// 多岛：要看得见全部岛的命令执行本身的耗时，不算拼和拆（每条命令一条样本）。
    ///
    /// Multi-island: running a command that sees every island, joining and
    /// splitting not included (one sample per command).
    IslandWorldCommand,
    /// 多岛：要看得见全部岛的命令动了几个岛（发起人的岛总算一个，全部拼起来的算全部；
    /// 每条命令一条样本）。
    ///
    /// Multi-island: how many islands a command that sees every island acted
    /// on (the sender's always counts, a full join counts all of them; one
    /// sample per command).
    IslandBorrowedIslands,
    /// 多岛：说不清要碰哪些岛、把全部岛拼起来的次数（每次一条样本）。
    ///
    /// Multi-island: full joins because a command's reach is unknown (one
    /// sample each).
    IslandWorldCommandFallbacks,
    /// 多岛：每条 `/gamemode` 动了几个岛（算法同 [`Self::IslandBorrowedIslands`]）。
    ///
    /// Multi-island: islands each `/gamemode` acted on (counted as in
    /// [`Self::IslandBorrowedIslands`]).
    IslandBorrowedGamemode,
    /// 多岛：每条 `/kill` / `/damage` 动了几个岛。
    ///
    /// Multi-island: islands each `/kill` or `/damage` acted on.
    IslandBorrowedHurt,
    /// 多岛：每条 `/effect` 动了几个岛。
    ///
    /// Multi-island: islands each `/effect` acted on.
    IslandBorrowedEffect,
    /// 多岛：每条 `/execute` 动了几个岛。
    ///
    /// Multi-island: islands each `/execute` acted on.
    IslandBorrowedExecute,
    /// 多岛：`/gamemode` 把全部岛拼起来的次数（每次一条样本）。
    ///
    /// Multi-island: full joins by `/gamemode` (one sample each).
    IslandFallbackGamemode,
    /// 多岛：`/kill` / `/damage` 把全部岛拼起来的次数。
    ///
    /// Multi-island: full joins by `/kill` and `/damage`.
    IslandFallbackHurt,
    /// 多岛：`/effect` 把全部岛拼起来的次数。
    ///
    /// Multi-island: full joins by `/effect`.
    IslandFallbackEffect,
    /// 多岛：`/execute` 把全部岛拼起来的次数。
    ///
    /// Multi-island: full joins by `/execute`.
    IslandFallbackExecute,
    /// 混合驱动：岛派出时全部 tick 线程都忙着，从派出到开跑等了多久（每次一条样本）。
    /// 这一段不算交接（`island_handoff` 只记线程空着时的唤醒和交回）。
    ///
    /// Hybrid drive: how long an island dispatched while every tick thread
    /// was busy waited to start (one sample each). Not part of
    /// `island_handoff`, which only covers waking an idle thread and the return.
    IslandQueueWait,
    /// 混合驱动：一个岛落后超过 2 秒、丢掉的欠刻数（每次丢一条样本）。
    ///
    /// Hybrid drive: ticks an island dropped after falling more than 2
    /// seconds behind (one sample per drop).
    IslandDroppedTicks,
    /// Director 线程独占交接：世界线程收回宿主时等待的时长（微秒，每次一条样本）。
    ///
    /// Director-thread exclusive handoff: how long the world thread waited to
    /// recall the host (microseconds, one sample per recall).
    DirectorRecallWaitUs,
    /// 主控这一刻处理入站消息花的时间（`World::process_inbox`，不含同属收包阶段的压测钩子、
    /// 挂票）。分离驱动下交给岛的请求不在这里。
    ///
    /// The master's time on inbound messages this tick (`World::process_inbox`,
    /// without the bench hooks and tickets that share the inbound phase).
    /// Requests handed to islands under the detached drive are not in it.
    InboxMessages,
    /// 刻间一轮请求花的时间，从抽队列到刷出回应（`World::idle_until`，一轮一条样本）。
    ///
    /// One round of requests between ticks, from draining the queues to
    /// flushing the answers (`World::idle_until`, one sample per round).
    BetweenTicks,
    /// 因为落后太多而放弃追赶的次数，只有累计值，没有直方图。
    SkippedCatchUps,
}

impl Metric {
    const ALL: [Self; 48] = [
        Self::TickTotal,
        Self::TickStartLateness,
        Self::TickIntervalDeviation,
        Self::InboundMessages,
        Self::OnlinePlayers,
        Self::DueScheduledTicks,
        Self::Entities,
        Self::ChunksSent,
        Self::ChunksDelivered,
        Self::ChunksReclaimed,
        Self::LoadedChunks,
        Self::ParkedChunks,
        Self::ComputeInFlight,
        Self::ComputeBacklog,
        Self::ChunkLatencyUs,
        Self::FlushBytes,
        Self::StorageCandidates,
        Self::StorageSnapshots,
        Self::StorageWrites,
        Self::StorageWriteBytes,
        Self::StorageEntitySnapshots,
        Self::MasterBusy,
        Self::IslandBusy,
        Self::IslandHandoff,
        Self::IslandCount,
        Self::IslandMerge,
        Self::IslandSplit,
        Self::IslandTopologyWait,
        Self::IslandSplitDeferrals,
        Self::IslandCrossings,
        Self::IslandUnify,
        Self::IslandDivide,
        Self::IslandWorldCommand,
        Self::IslandBorrowedIslands,
        Self::IslandWorldCommandFallbacks,
        Self::IslandBorrowedGamemode,
        Self::IslandBorrowedHurt,
        Self::IslandBorrowedEffect,
        Self::IslandBorrowedExecute,
        Self::IslandFallbackGamemode,
        Self::IslandFallbackHurt,
        Self::IslandFallbackEffect,
        Self::IslandFallbackExecute,
        Self::IslandQueueWait,
        Self::IslandDroppedTicks,
        Self::DirectorRecallWaitUs,
        Self::InboxMessages,
        Self::BetweenTicks,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::TickTotal => "tick_total",
            Self::TickStartLateness => "tick_start_lateness",
            Self::TickIntervalDeviation => "tick_interval_deviation",
            Self::InboundMessages => "inbound_messages",
            Self::OnlinePlayers => "online_players",
            Self::DueScheduledTicks => "due_scheduled_ticks",
            Self::Entities => "entities",
            Self::ChunksSent => "chunks_sent",
            Self::ChunksDelivered => "chunks_delivered",
            Self::ChunksReclaimed => "chunks_reclaimed",
            Self::LoadedChunks => "loaded_chunks",
            Self::ParkedChunks => "parked_chunks",
            Self::ComputeInFlight => "compute_in_flight",
            Self::ComputeBacklog => "compute_backlog",
            Self::ChunkLatencyUs => "chunk_latency_us",
            Self::FlushBytes => "flush_bytes",
            Self::StorageCandidates => "storage_candidates",
            Self::StorageSnapshots => "storage_snapshots",
            Self::StorageWrites => "storage_writes",
            Self::StorageWriteBytes => "storage_write_bytes",
            Self::StorageEntitySnapshots => "storage_entity_snapshots",
            Self::MasterBusy => "master_busy",
            Self::IslandBusy => "island_busy",
            Self::IslandHandoff => "island_handoff",
            Self::IslandCount => "island_count",
            Self::IslandMerge => "island_merge",
            Self::IslandSplit => "island_split",
            Self::IslandTopologyWait => "island_topology_wait",
            Self::IslandSplitDeferrals => "island_split_deferrals",
            Self::IslandCrossings => "island_crossings",
            Self::IslandUnify => "island_unify",
            Self::IslandDivide => "island_divide",
            Self::IslandWorldCommand => "island_world_command",
            Self::IslandBorrowedIslands => "island_borrowed_islands",
            Self::IslandWorldCommandFallbacks => "island_world_command_fallbacks",
            Self::IslandBorrowedGamemode => "island_borrowed_gamemode",
            Self::IslandBorrowedHurt => "island_borrowed_hurt",
            Self::IslandBorrowedEffect => "island_borrowed_effect",
            Self::IslandBorrowedExecute => "island_borrowed_execute",
            Self::IslandFallbackGamemode => "island_fallback_gamemode",
            Self::IslandFallbackHurt => "island_fallback_hurt",
            Self::IslandFallbackEffect => "island_fallback_effect",
            Self::IslandFallbackExecute => "island_fallback_execute",
            Self::IslandQueueWait => "island_queue_wait",
            Self::InboxMessages => "inbox_messages",
            Self::BetweenTicks => "between_ticks",
            Self::IslandDroppedTicks => "island_dropped_ticks",
            Self::DirectorRecallWaitUs => "director_recall_wait_us",
            Self::SkippedCatchUps => "skipped_catch_ups",
        }
    }

    /// 报告里数量的单位；时间的单位单独标 ms。
    fn unit(self) -> &'static str {
        match self {
            Self::OnlinePlayers => "players",
            Self::Entities => "entities",
            Self::InboundMessages => "messages",
            Self::DueScheduledTicks => "ticks",
            Self::ChunksSent
            | Self::ChunksDelivered
            | Self::ChunksReclaimed
            | Self::LoadedChunks
            | Self::ParkedChunks
            | Self::ComputeInFlight
            | Self::ComputeBacklog
            | Self::StorageCandidates
            | Self::StorageSnapshots
            | Self::StorageWrites
            | Self::StorageEntitySnapshots => "chunks",
            Self::ChunkLatencyUs | Self::DirectorRecallWaitUs => "us",
            Self::FlushBytes | Self::StorageWriteBytes => "bytes",
            Self::IslandCount => "islands",
            Self::IslandTopologyWait | Self::IslandDroppedTicks => "ticks",
            Self::IslandBorrowedGamemode
            | Self::IslandBorrowedHurt
            | Self::IslandBorrowedEffect
            | Self::IslandBorrowedExecute => "islands",
            Self::IslandSplitDeferrals
            | Self::IslandBorrowedIslands
            | Self::IslandWorldCommandFallbacks
            | Self::IslandFallbackGamemode
            | Self::IslandFallbackHurt
            | Self::IslandFallbackEffect
            | Self::IslandFallbackExecute => "times",
            Self::IslandCrossings => "players",
            Self::SkippedCatchUps => "times",
            Self::TickTotal
            | Self::TickStartLateness
            | Self::TickIntervalDeviation
            | Self::MasterBusy
            | Self::IslandBusy
            | Self::IslandHandoff
            | Self::IslandMerge
            | Self::IslandSplit
            | Self::IslandUnify
            | Self::IslandDivide
            | Self::IslandWorldCommand
            | Self::IslandQueueWait
            | Self::InboxMessages
            | Self::BetweenTicks => "ms",
        }
    }

    fn is_duration(self) -> bool {
        matches!(
            self,
            Self::TickTotal
                | Self::TickStartLateness
                | Self::TickIntervalDeviation
                | Self::MasterBusy
                | Self::IslandBusy
                | Self::IslandHandoff
                | Self::IslandMerge
                | Self::IslandSplit
                | Self::IslandUnify
                | Self::IslandDivide
                | Self::IslandWorldCommand
                | Self::IslandQueueWait
                | Self::InboxMessages
                | Self::BetweenTicks
        )
    }
}

/// 按区块累计耗时的三个方块侧阶段。和 `Phase` 分开，因为存储按区块索引，
/// 而且只有在 `BAMBOO_PROFILE_CHUNKS=1` 时才累计。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChunkPhase {
    ScheduledTicks,
    BlockEvents,
    BlockEntities,
}

impl ChunkPhase {
    const COUNT: usize = 3;
}

/// 一次触发是哪种方块或流体。 / Which block or fluid a trigger belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum TriggerKind {
    Block(usize),
    Fluid(i32),
}

impl TriggerKind {
    pub(crate) fn name(self) -> Option<&'static str> {
        match self {
            Self::Block(id) => mc_bamboo_data::blocks::BLOCKS
                .get(id)
                .map(|block| block.name),
            Self::Fluid(id) => mc_bamboo_data::registries::fluid::name_of(id),
        }
    }
}

/// 一刻里同一个区块、同一种方块的触发合计；`at` 是其中一个的位置。
/// One chunk's triggers of one block in a tick, summed; `at` is where one of them is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct TriggerCost {
    pub(crate) nanos: u64,
    pub(crate) count: usize,
    pub(crate) at: BlockPos,
}

/// 一刻或几刻各段耗时（纳秒），给「为什么卡」归类用。
/// Phase times of one or more ticks in nanoseconds, to sort lag by kind of work.
#[derive(Clone, Copy, Default)]
pub(crate) struct PhaseTimes {
    phases: [u64; Phase::ALL.len()],
    /// 拍快照和编码存档。 / Snapshotting and encoding saves.
    saving: u64,
    /// 主控收下和交还区块。 / The master taking in and handing back chunks.
    mail: u64,
    /// 数据包函数，含在 `Partition`（岛）或 `Inbox` / `Flush`（主控）里。
    /// Data pack functions, included in `Partition` (islands) or `Inbox` / `Flush` (master).
    functions: u64,
}

impl PhaseTimes {
    pub(crate) fn add(&mut self, other: &Self) {
        for (mine, theirs) in self.phases.iter_mut().zip(&other.phases) {
            *mine += theirs;
        }
        self.saving += other.saving;
        self.mail += other.mail;
        self.functions += other.functions;
    }

    fn sum(&self, phases: &[Phase]) -> u64 {
        phases
            .iter()
            .map(|&phase| self.phases[phase as usize])
            .sum()
    }

    pub(crate) fn entities(&self) -> u64 {
        self.sum(&[Phase::Entities, Phase::EntityCompute, Phase::EntityCommit])
    }

    /// 刻与刻之间做的玩家和控制台请求。 / Player and console requests done between ticks.
    pub(crate) fn add_requests(&mut self, spent: Duration) {
        self.phases[Phase::Inbox as usize] += spent.as_nanos() as u64;
    }

    /// 三个方块侧阶段。 / The three block-side phases.
    pub(crate) fn blocks(&self) -> u64 {
        self.sum(&[
            Phase::ScheduledTicks,
            Phase::BlockEvents,
            Phase::BlockEntities,
        ])
    }

    pub(crate) fn total(&self) -> u64 {
        self.sum(&Phase::ALL)
    }

    /// 齐步时家岛和主控记在同一份里，去掉主控的几段才是岛的。
    /// In lockstep the home island shares its record with the master, whose phases are left out.
    pub(crate) fn island(&self) -> Duration {
        let master = self.sum(&[
            Phase::Inbox,
            Phase::Delivery,
            Phase::WeatherAndTime,
            Phase::Flush,
            Phase::TickTail,
        ]);
        Duration::from_nanos(self.total() - master)
    }

    pub(crate) fn by_cost(&self) -> [(LagCost, u64); 11] {
        // 主控线程上的函数和收发区块都发生在 `Inbox` 一段里。
        // On the master thread functions and chunk mail both happen inside `Inbox`.
        let island = self.sum(&[Phase::Partition]);
        let requests = self.sum(&[
            Phase::Inbox,
            Phase::Flush,
            Phase::IslandInbox,
            Phase::PlayerMisc,
        ]);
        let elsewhere = self.functions.saturating_sub(island);
        [
            (LagCost::Entities, self.entities()),
            (
                LagCost::Redstone,
                self.sum(&[Phase::ScheduledTicks, Phase::BlockEvents]),
            ),
            (LagCost::Machines, self.sum(&[Phase::BlockEntities])),
            (LagCost::Growth, self.sum(&[Phase::RandomTicks])),
            (LagCost::Light, self.sum(&[Phase::LightUpdates])),
            (LagCost::Functions, self.functions),
            (LagCost::Plugins, island.saturating_sub(self.functions)),
            (
                LagCost::Requests,
                requests.saturating_sub(self.mail + elsewhere),
            ),
            (
                LagCost::Sending,
                self.sum(&[
                    Phase::Views,
                    Phase::BlockChangeBroadcast,
                    Phase::EntitySyncAndTracking,
                    Phase::ChunkSending,
                ]),
            ),
            (LagCost::Saving, self.saving),
            (LagCost::Chunks, self.sum(&[Phase::Delivery]) + self.mail),
        ]
    }
}

/// 一次触发的计时状态。三个阶段的驱动循环都发 `TriggerBegin` / `TriggerEnd`，
/// 中间可能有嵌套的方块逻辑，但边界总是成对且按触发顺序到达。
#[derive(Debug)]
struct OpenTrigger {
    pos: BlockPos,
    kind: TriggerKind,
    started: Option<Instant>,
}

/// 三个方块侧阶段里，每个触发按所在区块累计的耗时（纳秒）。
///
/// 开关关闭时这个结构不在热路径上：`RegionLevel::observe` 先判一次布尔值，
/// 不成立就直接返回，不取时钟、不查表、也不分配。
#[derive(Debug, Default)]
struct ChunkTiming {
    /// 当前正在计时的阶段；`None` 表示不在三个阶段里。
    phase: Option<ChunkPhase>,
    open: Option<OpenTrigger>,
    /// 本报告窗口内每个区块累计的纳秒，打完报告清零。
    totals: HashMap<ChunkPos, [u64; ChunkPhase::COUNT]>,
    /// 细看这一刻时（[`Profiler::begin_survey`]）再按方块种类分开记。
    /// Also kept by kind of block during a survey tick ([`Profiler::begin_survey`]).
    survey: Option<HashMap<(ChunkPos, TriggerKind), TriggerCost>>,
}

impl ChunkTiming {
    fn begin_phase(&mut self, phase: ChunkPhase) {
        self.phase = Some(phase);
    }

    fn end_phase(&mut self) {
        self.phase = None;
        // 触发没闭合时丢弃，不能把下一阶段的耗时算到这个区块上。
        self.open = None;
    }

    /// 触发开始。坐标只取触发自己的位置，和触发读写到的其它区块无关。
    fn trigger_begin(&mut self, trigger: Trigger, now: Instant) {
        let Some(_) = self.phase else {
            return;
        };
        let (pos, kind) = match trigger {
            Trigger::ScheduledTick { pos, kind }
            | Trigger::BlockEvent { pos, kind, .. }
            | Trigger::BlockEntityTick { pos, kind } => (pos, TriggerKind::Block(kind)),
            Trigger::ScheduledFluidTick { pos, kind } => (pos, TriggerKind::Fluid(kind)),
        };
        self.open = Some(OpenTrigger {
            pos,
            kind,
            started: Some(now),
        });
    }

    /// 触发结束，把耗时累加到触发所在区块。
    fn trigger_end(&mut self, now: Instant) {
        let Some(phase) = self.phase else {
            return;
        };
        let Some(open) = self.open.take() else {
            return;
        };
        let Some(started) = open.started else {
            return;
        };
        let nanos = now
            .saturating_duration_since(started)
            .as_nanos()
            .min(u128::from(u64::MAX)) as u64;
        let entry = self
            .totals
            .entry(open.pos.chunk())
            .or_insert([0; ChunkPhase::COUNT]);
        entry[phase as usize] = entry[phase as usize].saturating_add(nanos);
        if let Some(survey) = &mut self.survey {
            let cost = survey
                .entry((open.pos.chunk(), open.kind))
                .or_insert(TriggerCost {
                    nanos: 0,
                    count: 0,
                    at: open.pos,
                });
            cost.nanos += nanos;
            cost.count += 1;
        }
    }

    fn reset(&mut self) {
        self.open = None;
        self.phase = None;
        self.totals.clear();
    }
}

/// 世界线程取「现在」的地方。生产环境读单调时钟，测试可以钉死再手动推进，
/// 区块延迟这类墙上时间的指标因此不依赖真实时钟跑多快。
#[derive(Debug, Clone)]
pub(crate) enum Clock {
    Wall,
    /// 固定起点加上可推进的偏移，只给测试用。
    #[cfg(test)]
    Manual {
        origin: Instant,
        offset: Duration,
    },
}

impl Clock {
    pub(crate) fn now(&self) -> Instant {
        match self {
            Self::Wall => Instant::now(),
            #[cfg(test)]
            Self::Manual { origin, offset } => *origin + *offset,
        }
    }

    /// 测试里推进钉死的时钟，生产时钟不受影响。
    #[cfg(test)]
    pub(crate) fn advance(&mut self, by: Duration) {
        if let Self::Manual { offset, .. } = self {
            *offset += by;
        }
    }
}

/// 一组清零的直方图，直接建在堆上。
///
/// 一个直方图有四千来字节，几十个加起来两百多 KB。放在结构体里的话，
/// 调试构建每按值搬一次 `Region` 就在栈上多占一份，测试线程的栈会被撑爆。
fn histograms<const N: usize>() -> Box<[Histogram; N]> {
    vec![Histogram::default(); N]
        .into_boxed_slice()
        .try_into()
        .unwrap_or_else(|_| unreachable!("长度就是 N"))
}

/// 一个 region 的剖析器。所有记录接口都只碰自己的数组，世界线程独占。
pub(crate) struct Profiler {
    phases: Box<[Histogram; Phase::ALL.len()]>,
    metrics: Box<[Histogram; Metric::ALL.len()]>,
    /// 子段的原始耗时样本，tick 结束时归并成「每刻合计」的直方图。
    sub_phases: Box<[Histogram; SubPhase::ALL.len()]>,
    /// 这一刻每个子段累计了多少纳秒；`end_tick` 里每个子段记一条「合计」样本。
    sub_totals: [u64; SubPhase::ALL.len()],
    /// 上一次 [`Self::end_tick`] 清掉 `sub_totals` 前，其中存盘和收发区块的合计。
    /// Saving and chunk mail out of `sub_totals`, from before the last [`Self::end_tick`]
    /// cleared them.
    ended: (u64, u64),
    /// 这一刻数据包函数花的纳秒。 / Nanoseconds of data pack functions this tick.
    functions: u64,
    skipped_catch_ups: u64,
    /// `send_chunks` 这一刻发出的区块数，阶段末尾记一条样本。
    chunks_this_tick: u64,
    /// 上一次 `lap` 或 `begin_tick` 的时刻。
    last_lap: Instant,
    /// 这一刻每个阶段刚记下的耗时（纳秒）；`lap` 顺手写，不额外取时钟。
    phase_durations: [u64; Phase::ALL.len()],
    #[cfg(test)]
    pub(crate) entity_window: Option<(Instant, Instant, bool)>,
    #[cfg(test)]
    pub(crate) melee_preflight: (usize, usize),
    /// 上一次 `lap_sub` 或 `end_sub` 的时刻；只在子段计时期间有效。
    sub_start: Instant,
    /// 正在计时的子段。`None` 表示没有未闭合的子段。
    open_sub: Option<SubPhase>,
    tick_start: Instant,
    /// 上一刻的实际起点。报告和 `begin_tick` 之间不分家，所以也在这里。
    previous_tick_start: Option<Instant>,
    ticks: u64,
    /// 这一段报告里 `tick_total > 50 ms` 的刻数（标量，不从直方图近似）。
    /// 供 D0 真实负载基准算「超期刻占比」：`ticks_over_50ms / ticks`。
    ///
    /// Count of ticks with `tick_total > 50 ms` in this report period (an exact
    /// scalar, not a histogram approximation). For the D0 load benchmark's
    /// "fraction of over-budget ticks": `ticks_over_50ms / ticks`.
    ticks_over_50ms: u64,
    /// 世界线程取「现在」的地方；测试可以钉死并推进。
    clock: Clock,
    /// 没设环境变量时是 `None`：只累计、不打印。
    report_interval: Option<Duration>,
    last_report: Instant,
    /// 按区块的三个方块侧阶段耗时；默认关闭。
    /// `RefCell` 让 `Level::observe(&self)` 能累计，运行时只有世界线程碰它。
    chunk_timing: RefCell<ChunkTiming>,
    /// 开关单独存一份：关着时 `observe` 只要一次布尔判断，不碰 `RefCell`。
    chunk_timing_on: bool,
    /// 第 2 步的划分 / 越界统计；默认不挂。
    partition: Option<RefCell<crate::partition_stats::PartitionStats>>,
    /// 单独存一份开关：`RegionLevel::observe` 每次只判这个布尔值。
    partition_on: bool,
    /// 每刻全量对照（默认关，`BAMBOO_PROFILE_PARTITION=2` 打开）。
    partition_verify: bool,
    /// 第 8 步的分区器统计；默认不挂。十几个直方图有几十 KB，放在堆上（见 [`histograms`]），
    /// 否则调试构建按值搬 `Region` 时测试线程的栈会被撑爆。
    /// Boxed: a dozen histograms are tens of KB (see [`histograms`]); inline
    /// they overflow test-thread stacks when debug builds move a `Region`.
    islands: Option<Box<RefCell<crate::island_partition_stats::IslandPartitionStats>>>,
    /// 单独存一份开关：关着时 `pump` 只判这个布尔值。
    islands_on: bool,
    /// 岛划分每刻全量对照（`BAMBOO_PROFILE_ISLANDS=2`）。
    islands_verify: bool,
    /// 混合驱动下每个岛在这一段报告里跑完的刻（主控在岛落座时记，岛不在手里也记得到）。
    ///
    /// Under the hybrid drive, the ticks each island finished in this report
    /// period (recorded by the master as islands are seated, so islands that
    /// are away still count).
    island_runs: std::collections::BTreeMap<u32, IslandRuns>,
    /// 接在报告末尾的几行（混合驱动下主控写的每个岛一行），打完报告清空。
    ///
    /// Lines appended to the next report (one per island, written by the
    /// master under the hybrid drive); cleared once reported.
    appendix: String,
    /// 慢刻明细的门槛（`BAMBOO_PROFILE_SLOW_MS`）；`None` 时下面几项都不记。
    ///
    /// The slow tick threshold (`BAMBOO_PROFILE_SLOW_MS`); with `None` the
    /// fields below record nothing.
    slow: Option<Duration>,
    /// 慢刻明细：这一刻开始时迟到多久、等岛多久、这一刻落座的岛各跑了多久和各阶段耗时。
    ///
    /// Slow tick details: this tick's start lateness, island wait, and the
    /// islands seated this tick with their busy time and phase times.
    slow_tick: Box<SlowTick>,
    /// 按插件装载序，每个慢回调统计窗记一条：窗里抽中回调的自身耗时之和，即每刻耗时的估算
    /// 平均（见 `mc_bamboo_plugin` 的 `slow` 模块）。没装插件时为空。
    ///
    /// Per plugin in load order, one sample per slow callback window: the window's sampled
    /// exclusive callback time, the estimated mean per tick. Empty without plugins.
    plugin_windows: Vec<(Box<str>, Histogram, [u64; 2])>,
}

/// 慢刻明细里一刻的记录。
///
/// One tick's record for the slow tick details.
#[derive(Default)]
struct SlowTick {
    /// 开服以来的主控刻数（不随报告清零）。
    /// Master ticks since start (not cleared by reports).
    seq: u64,
    lateness: Duration,
    island_wait: Duration,
    /// 这一刻记进来的收回 Director 等待（微秒）之和。
    /// The Director recall waits (microseconds) recorded this tick, summed.
    recall_us: u64,
    islands: Vec<(u32, u64, [u64; Phase::ALL.len()])>,
}

impl Profiler {
    fn series_index(series: Series) -> (bool, usize) {
        match series {
            Series::Phase(phase) => (false, phase as usize),
            Series::Metric(metric) => (true, metric as usize),
        }
    }

    fn with_report_interval(interval: Option<Duration>) -> Self {
        Self::with_clock(interval, Clock::Wall)
    }

    fn with_clock(interval: Option<Duration>, clock: Clock) -> Self {
        let now = clock.now();
        Self {
            phases: histograms(),
            metrics: histograms(),
            sub_phases: histograms(),
            sub_totals: [0; SubPhase::ALL.len()],
            ended: (0, 0),
            functions: 0,
            skipped_catch_ups: 0,
            chunks_this_tick: 0,
            last_lap: now,
            phase_durations: [0; Phase::ALL.len()],
            #[cfg(test)]
            entity_window: None,
            #[cfg(test)]
            melee_preflight: (0, 0),
            sub_start: now,
            open_sub: None,
            tick_start: now,
            previous_tick_start: None,
            ticks: 0,
            ticks_over_50ms: 0,
            clock,
            report_interval: interval,
            last_report: now,
            chunk_timing: RefCell::new(ChunkTiming::default()),
            chunk_timing_on: false,
            partition: None,
            partition_on: false,
            partition_verify: false,
            islands: None,
            islands_on: false,
            islands_verify: false,
            island_runs: std::collections::BTreeMap::new(),
            appendix: String::new(),
            slow: None,
            slow_tick: Box::default(),
            plugin_windows: Vec::new(),
        }
    }
}

impl Default for Profiler {
    fn default() -> Self {
        Self::with_report_interval(None)
    }
}

/// 一个岛在一段报告里跑完的刻：每刻的耗时和丢掉的刻数。
///
/// The ticks one island finished in a report period: the time of each and
/// the ticks it dropped.
#[derive(Default)]
pub(crate) struct IslandRuns {
    pub(crate) busy: Box<Histogram>,
    pub(crate) dropped: u64,
}

/// 取单个直方图时用的键：要么是阶段耗时，要么是别的指标。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Series {
    Phase(Phase),
    Metric(Metric),
}

/// 读环境变量。按区块统计只在显式设 `1` 时打开。
fn chunk_profile_from_env() -> bool {
    env::var(CHUNK_PROFILE_ENV).is_ok_and(|value| value.trim() == "1")
}

/// 读第 2 步的开关。`1` 打开统计，`2` 还打开每刻全量对照。
fn partition_verify_from_env() -> Option<bool> {
    match env::var(PARTITION_ENV).ok()?.trim() {
        "1" => Some(false),
        "2" => Some(true),
        _ => None,
    }
}

/// 读第 8 步的开关。`1` 打开统计，`2` 还打开每刻全量对照。
fn island_verify_from_env() -> Option<bool> {
    match env::var(ISLAND_ENV).ok()?.trim() {
        "1" => Some(false),
        "2" => Some(true),
        _ => None,
    }
}

/// 读慢刻明细的门槛。
/// Read the slow tick threshold.
fn slow_from_env() -> Option<Duration> {
    let millis: f64 = env::var(SLOW_ENV).ok()?.trim().parse().ok()?;
    (millis.is_finite() && millis >= 0.0).then(|| Duration::from_secs_f64(millis / 1000.0))
}

/// 读环境变量，构造剖析器。世界创建时调用一次。
fn report_interval_from_env() -> Option<Duration> {
    let value = env::var(PROFILE_ENV).ok()?;
    let seconds: f64 = value.trim().parse().ok()?;
    if !seconds.is_finite() || seconds <= 0.0 {
        return None;
    }
    Some(Duration::from_secs_f64(seconds))
}

impl Profiler {
    /// 世界创建时读一次 `BAMBOO_PROFILE`。`World::new` 及其几个入口都会走到这里。
    pub(crate) fn on_world_start(&mut self) {
        self.report_interval = report_interval_from_env();
        if self.report_interval.is_some() {
            // 编进了 `scope-profile` 特性时，报告末尾带上作用域的累计表（独占时间）；没编进去
            // 时这一句是空操作。
            // With the `scope-profile` feature compiled in, reports end with the
            // cumulative scope table (exclusive time); a no-op otherwise.
            mc_bamboo_core::scope_profile::reset();
        }
        self.slow = slow_from_env();
        self.chunk_timing_on = chunk_profile_from_env();
        if let Some(verify) = partition_verify_from_env() {
            self.partition = Some(RefCell::new(
                crate::partition_stats::PartitionStats::default(),
            ));
            self.partition_on = true;
            self.partition_verify = verify;
        } else {
            self.partition = None;
            self.partition_on = false;
            self.partition_verify = false;
        }
        if let Some(verify) = island_verify_from_env() {
            self.islands = Some(Box::new(RefCell::new(
                crate::island_partition_stats::IslandPartitionStats::default(),
            )));
            self.islands_on = true;
            self.islands_verify = verify;
        } else {
            self.islands = None;
            self.islands_on = false;
            self.islands_verify = false;
        }
        self.last_report = self.clock.now();
    }

    /// 岛拆分时给新岛的剖析器：报告间隔、时钟和各项统计开关照抄，样本从零开始
    /// （岛的实施计划第 2 节第 26 行：每岛一份）。
    ///
    /// The profiler for a newly split island: same report interval, clock and
    /// switches, empty samples (one per island).
    pub(crate) fn fresh_like(&self) -> Self {
        let mut out = Self::with_clock(self.report_interval, self.clock.clone());
        out.chunk_timing_on = self.chunk_timing_on;
        out.slow = self.slow;
        if self.partition_on {
            out.partition = Some(RefCell::new(
                crate::partition_stats::PartitionStats::default(),
            ));
            out.partition_on = true;
            out.partition_verify = self.partition_verify;
        }
        if self.islands_on {
            out.islands = Some(Box::new(RefCell::new(
                crate::island_partition_stats::IslandPartitionStats::default(),
            )));
            out.islands_on = true;
            out.islands_verify = self.islands_verify;
        }
        out
    }

    /// 按区块统计开着没有。方块逻辑的 `observe` 每次触发都先问它。
    #[inline]
    pub(crate) fn chunk_timing_enabled(&self) -> bool {
        self.chunk_timing_on
    }

    /// 第 2 步统计开着没有。`RegionLevel::observe` 关着时只看这一个布尔值。
    #[inline]
    pub(crate) fn partition_enabled(&self) -> bool {
        self.partition_on
    }

    /// 全量对照开着没有。世界创建时读一次。
    pub(crate) fn partition_verify(&self) -> bool {
        self.partition_verify
    }

    /// 第 8 步统计开着没有。关着时分区器不建表、不读环境变量。
    #[inline]
    pub(crate) fn islands_enabled(&self) -> bool {
        self.islands_on
    }

    /// 岛划分的全量对照开着没有。
    pub(crate) fn islands_verify(&self) -> bool {
        self.islands_verify
    }

    /// 第 8 步统计对象的可变引用，宿主在每刻收尾时写。
    pub(crate) fn island_stats_mut(
        &mut self,
    ) -> Option<&mut crate::island_partition_stats::IslandPartitionStats> {
        self.islands.as_mut().map(|cell| cell.get_mut())
    }

    /// 方块逻辑报告的读写 / 触发边界。`Observation` 的其余变体直接返回。
    #[inline]
    pub(crate) fn observe_partition(
        &self,
        event: Observation<'_>,
        partitions: &[crate::region::partition::Partition],
    ) {
        if let Some(stats) = &self.partition {
            stats
                .borrow_mut()
                .observe(event, partitions, self.clock.now());
        }
    }

    /// 统计对象的可变引用，给世界循环在划分阶段和 tick 结束时用。
    pub(crate) fn partition_stats_mut(
        &mut self,
    ) -> Option<&mut crate::partition_stats::PartitionStats> {
        self.partition.as_mut().map(|cell| cell.get_mut())
    }

    /// 进入三个方块侧阶段之一；退出时再调 `end_chunk_phase`。
    pub(crate) fn begin_chunk_phase(&self, phase: ChunkPhase) {
        if self.chunk_timing_on {
            self.chunk_timing.borrow_mut().begin_phase(phase);
        }
    }

    pub(crate) fn end_chunk_phase(&self) {
        if self.chunk_timing_on {
            self.chunk_timing.borrow_mut().end_phase();
        }
    }

    /// 三个方块侧阶段之一开始 / 结束：让越界统计按触发边界配对。
    pub(crate) fn begin_partition_phase(&self) {
        if let Some(stats) = &self.partition {
            stats.borrow_mut().begin_phase();
        }
    }

    pub(crate) fn end_partition_phase(&self) {
        if let Some(stats) = &self.partition {
            stats.borrow_mut().end_phase();
        }
    }

    /// 方块逻辑报告的触发边界。`Observation::TriggerBegin` / `TriggerEnd`。
    #[inline]
    pub(crate) fn observe_trigger(&self, event: Observation<'_>) {
        if !self.chunk_timing_on {
            return;
        }
        // 只要触发边界；其它观察事件不取时钟、不碰累计表。
        let trigger = match event {
            Observation::TriggerBegin(trigger) => Some(trigger),
            Observation::TriggerEnd => None,
            _ => return,
        };
        let now = self.clock.now();
        let mut timing = self.chunk_timing.borrow_mut();
        match trigger {
            Some(trigger) => timing.trigger_begin(trigger, now),
            None => timing.trigger_end(now),
        }
    }

    /// 世界线程统一的「现在」。区块入队等事件用这个值打时间戳。
    pub(crate) fn now(&self) -> Instant {
        self.clock.now()
    }

    /// 钉死时钟的剖析器，让墙上时间的测试不依赖真实时钟跑多快。
    #[cfg(test)]
    pub(crate) fn with_manual_clock() -> Self {
        Self::with_clock(
            None,
            Clock::Manual {
                origin: Instant::now(),
                offset: Duration::ZERO,
            },
        )
    }

    /// 只推进钉死的时钟。
    #[cfg(test)]
    pub(crate) fn advance_clock(&mut self, by: Duration) {
        self.clock.advance(by);
    }

    fn histogram_mut(&mut self, series: Series) -> &mut Histogram {
        let (is_metric, index) = Self::series_index(series);
        if is_metric {
            &mut self.metrics[index]
        } else {
            &mut self.phases[index]
        }
    }

    /// 取单个直方图的只读引用，测试和以后的汇总用。
    pub(crate) fn histogram(&self, series: Series) -> &Histogram {
        let (is_metric, index) = Self::series_index(series);
        if is_metric {
            &self.metrics[index]
        } else {
            &self.phases[index]
        }
    }

    /// 取一个子段的「每刻合计」直方图。
    #[cfg(test)]
    pub(crate) fn sub_histogram(&self, sub: SubPhase) -> &Histogram {
        &self.sub_phases[sub as usize]
    }

    /// 某个数量指标至今记了多少条样本（测试用）。
    ///
    /// How many samples a metric has taken so far (for tests).
    #[cfg(test)]
    pub(crate) fn count_of(&self, metric: Metric) -> u64 {
        self.histogram(Series::Metric(metric)).count()
    }

    /// 这一刻开始。提前返回也不会留下脏状态：下一刻会重新设 `last_lap`，
    /// 也不会把被跳过阶段的耗时算到下一刻。
    pub(crate) fn begin_tick(&mut self) {
        let now = self.clock.now();
        self.tick_start = now;
        self.last_lap = now;
        self.phase_durations = [0; Phase::ALL.len()];
    }

    /// 分离驱动的岛在 tick 线程上开跑：从现在起计 `lap`，上一次跑的阶段耗时清零
    /// （之前那段，主控收包、交接，不归任何阶段，交接本身另记 `island_handoff`）。
    ///
    /// A detached island starts on its tick thread: `lap` timing restarts
    /// from now and the phase times of its last run are cleared (the time
    /// before, the master's inbound and the hand-over, is no phase; the
    /// hand-over goes to `island_handoff`).
    pub(crate) fn begin_island_run(&mut self) {
        self.restart_lap();
        self.phase_durations = [0; Phase::ALL.len()];
    }

    /// 记下「从上一次 lap 到现在」的耗时，归到 `phase`。hot path 上只做一次
    /// 取时钟、一次时长换算和一次直方图记录。
    pub(crate) fn lap(&mut self, phase: Phase) {
        let now = self.clock.now();
        let nanos = now
            .saturating_duration_since(self.last_lap)
            .as_nanos()
            .min(u128::from(u64::MAX)) as u64;
        self.phases[phase as usize].record(nanos);
        self.phase_durations[phase as usize] = nanos;
        self.last_lap = now;
        crate::island_beacon::mark(phase);
        // 惰性字段：缺省不输出；打开 trace 后逐段看到岛这一刻跑完了哪一段。
        // Lazy field: off by default; at trace this shows each finished phase
        // of an island tick. The field value is only computed when enabled.
        tracing::trace!(phase = phase.name(), "island tick phase finished");
    }

    /// 从现在起重新计 `lap`，之前这段不归任何阶段。分离驱动的岛在 tick 线程上开跑、
    /// 主控接回岛时用：交接本身记在 `island_handoff`，不混进相邻的阶段。
    ///
    /// Restart `lap` timing from now; the time since the last lap goes to no
    /// phase. Used when a detached island starts on its tick thread and when
    /// the master takes it back: the hand-over itself goes to `island_handoff`.
    pub(crate) fn restart_lap(&mut self) {
        self.last_lap = self.clock.now();
    }

    /// 直接给一个阶段记一条样本。分离驱动下主控的 Director 推进和岛并行，没有可以
    /// `lap` 的连续时间段，量好的耗时这样记进 `delivery`。
    ///
    /// Record one sample for a phase directly. Under the detached drive the
    /// master's Director step runs beside the island, so its measured time is
    /// recorded into `delivery` this way instead of by `lap`.
    pub(crate) fn record_phase(&mut self, phase: Phase, nanos: u64) {
        self.phases[phase as usize].record(nanos);
        self.phase_durations[phase as usize] = nanos;
    }

    /// 这一刻从 `begin_tick` 到现在的时长。
    pub(crate) fn tick_elapsed(&self) -> Duration {
        self.clock.now().saturating_duration_since(self.tick_start)
    }

    /// 记一个时长指标。
    pub(crate) fn record_duration(&mut self, metric: Metric, value: Duration) {
        self.histogram_mut(Series::Metric(metric))
            .record_duration(value);
    }

    /// 这一刻三个方块侧阶段各花了多少纳秒（划分统计用它算尾段占比）。
    pub(crate) fn three_phase_nanos_this_tick(&self) -> u64 {
        [
            Phase::ScheduledTicks,
            Phase::BlockEvents,
            Phase::BlockEntities,
        ]
        .iter()
        .map(|&phase| self.phase_durations[phase as usize])
        .fold(0_u64, u64::saturating_add)
    }

    /// 测量用：最近一刻某个阶段的耗时（纳秒）。
    ///
    /// For measurements: one phase's time in the latest tick, in nanoseconds.
    #[cfg(test)]
    pub(crate) fn phase_nanos_this_tick(&self, phase: Phase) -> u64 {
        self.phase_durations[phase as usize]
    }

    /// 这一刻所有阶段的耗时之和，用来算划分阶段占一刻的百分比。
    pub(crate) fn all_phase_nanos_this_tick(&self) -> u64 {
        self.phase_durations
            .iter()
            .fold(0_u64, |sum, &nanos| sum.saturating_add(nanos))
    }

    /// 开始给一个子段计时。子段不能嵌套；调用方保证 `lap_sub` 和 `end_sub` 成对。
    /// 这段耗时只会记到子段里，父阶段的 `lap` 照常用它自己的 `last_lap`，两者互不影响。
    pub(crate) fn start_sub(&mut self, sub: SubPhase) {
        debug_assert!(self.open_sub.is_none(), "子段不能嵌套");
        self.sub_start = self.clock.now();
        self.open_sub = Some(sub);
    }

    /// 结束当前子段，把耗时累加到这一刻的子段合计里。故意吞掉未配对的调用：
    /// 剖析器是观测设施，客户端输入不该让它把世界线程搞崩。
    pub(crate) fn end_sub(&mut self) {
        let Some(sub) = self.open_sub.take() else {
            return;
        };
        let index = sub as usize;
        let elapsed = self
            .clock
            .now()
            .saturating_duration_since(self.sub_start)
            .as_nanos()
            .min(u128::from(u64::MAX)) as u64;
        self.sub_totals[index] = self.sub_totals[index].saturating_add(elapsed);
    }

    /// 把 `master`（主控的剖析器）这一刻累计的子段耗时并进来，并清掉它的。
    /// 每刻 `end_tick` 之前调一次，报告里的子段就是「岛 + 主控」的合计。
    ///
    /// Fold the sub-phase time `master` (the master's profiler) accumulated
    /// this tick into this one and clear it. Called once per tick before
    /// `end_tick`, so the report's sub-phases are island + master.
    pub(crate) fn absorb_sub_totals(&mut self, master: &mut Self) {
        master.end_sub();
        for (mine, theirs) in self.sub_totals.iter_mut().zip(master.sub_totals.iter_mut()) {
            *mine = mine.saturating_add(std::mem::take(theirs));
        }
    }

    /// 量一个闭区间：`start_sub` + `end_sub` 的简写。
    pub(crate) fn time_sub<T>(&mut self, sub: SubPhase, work: impl FnOnce() -> T) -> T {
        self.start_sub(sub);
        let result = work();
        self.end_sub();
        result
    }

    /// 实际开始 − 应该开始。`schedule` 提供的 `expected` 可能晚于 `actual`（提前醒了），
    /// 此时记 0；`skipped` 表示上一刻结束时放弃过追赶。
    ///
    /// `catch_up` 是这一刻有没有在追赶（上一刻没睡、连续跑）。刻间隔偏差只统计
    /// 「上一刻和这一刻都按 50ms 网格正常调度」的相邻对：追赶中的刻之间不睡，
    /// 间隔由 tick 耗时而不是调度精度决定，混进来会把指标撑成几十毫秒。
    /// 追赶结束后的第一对也不记，因为它的前一刻没有按网格睡。
    pub(crate) fn begin_scheduled_tick(
        &mut self,
        expected: Instant,
        actual: Instant,
        skipped: bool,
        catch_up: bool,
    ) {
        self.slow_tick.lateness = actual.saturating_duration_since(expected);
        self.histogram_mut(Series::Metric(Metric::TickStartLateness))
            .record_duration(actual.saturating_duration_since(expected));
        if skipped {
            self.skipped_catch_ups = self.skipped_catch_ups.saturating_add(1);
        }
        if !catch_up
            && !skipped
            && let Some(previous) = self.previous_tick_start
        {
            let interval = actual.saturating_duration_since(previous);
            let deviation = interval.abs_diff(TICK);
            self.histogram_mut(Series::Metric(Metric::TickIntervalDeviation))
                .record_duration(deviation);
        }
        // 追赶中的刻不能当下一对的基准；放弃追赶后重新按网格起步，也不接着上一次比。
        self.previous_tick_start = (!catch_up && !skipped).then_some(actual);
    }

    /// 记一个数量指标。`SkippedCatchUps` 只有累计值，不进直方图。
    pub(crate) fn record(&mut self, metric: Metric, value: u64) {
        if metric == Metric::DirectorRecallWaitUs {
            self.slow_tick.recall_us = self.slow_tick.recall_us.saturating_add(value);
        }
        if metric == Metric::SkippedCatchUps {
            self.skipped_catch_ups = self.skipped_catch_ups.saturating_add(value);
        } else {
            self.histogram_mut(Series::Metric(metric)).record(value);
        }
    }

    /// 记一个区块从进入待发送集合到写进出站缓冲的墙上延迟，单位微秒。
    pub(crate) fn record_chunk_latency(&mut self, entered: Instant, sent: Instant) {
        let micros = sent
            .saturating_duration_since(entered)
            .as_micros()
            .min(u128::from(u64::MAX)) as u64;
        self.histogram_mut(Series::Metric(Metric::ChunkLatencyUs))
            .record(micros);
        self.chunks_this_tick = self.chunks_this_tick.saturating_add(1);
    }

    /// 一笔「每刻发出的区块数」样本。即使这一刻一个区块都没发也要记 0。
    pub(crate) fn finish_chunk_sending(&mut self) {
        let chunks = self.chunks_this_tick;
        self.histogram_mut(Series::Metric(Metric::ChunksSent))
            .record(chunks);
        self.chunks_this_tick = 0;
    }

    /// 这一刻结束时 [`Self::end_tick`] 会不会打报告。混合驱动下主控先把各岛的样本并进来。
    ///
    /// Whether [`Self::end_tick`] will report at the end of this tick. Under
    /// the hybrid drive the master folds the islands' samples in first.
    pub(crate) fn report_due(&self) -> bool {
        self.report_interval
            .is_some_and(|interval| self.clock.now().duration_since(self.last_report) >= interval)
    }

    /// 上次报告到现在的时长。
    ///
    /// The time since the last report.
    pub(crate) fn since_report(&self) -> Duration {
        self.clock.now().saturating_duration_since(self.last_report)
    }

    /// 混合驱动：岛 `id` 跑完一刻，耗时 `busy`（也记进合计的 `island_busy`）。
    ///
    /// Hybrid drive: island `id` finished a tick taking `busy` (also counted
    /// in the overall `island_busy`).
    pub(crate) fn record_island_run(&mut self, id: u32, busy: Duration) {
        self.record_duration(Metric::IslandBusy, busy);
        self.island_runs
            .entry(id)
            .or_default()
            .busy
            .record_duration(busy);
    }

    /// 慢刻明细：岛 `id` 这一刻落座，跑了 `busy`，各阶段耗时在它自己的剖析器 `island` 里。
    ///
    /// Slow tick details: island `id` was seated this tick after running
    /// `busy`; its phase times are in its own profiler `island`.
    pub(crate) fn note_island_run(&mut self, id: u32, busy: Duration, island: &Self) {
        if self.slow.is_some() {
            let nanos = busy.as_nanos().min(u128::from(u64::MAX)) as u64;
            self.slow_tick
                .islands
                .push((id, nanos, island.phase_durations));
        }
    }

    /// 慢刻明细：主控这一刻等岛交回等了多久。
    ///
    /// Slow tick details: how long the master waited for islands this tick.
    pub(crate) fn note_island_wait(&mut self, wait: Duration) {
        self.slow_tick.island_wait = wait;
    }

    /// 混合驱动：岛 `id` 落后太多，丢掉 `ticks` 刻（也记进合计的 `island_dropped_ticks`）。
    ///
    /// Hybrid drive: island `id` fell too far behind and dropped `ticks`
    /// (also counted in the overall `island_dropped_ticks`).
    pub(crate) fn record_island_dropped(&mut self, id: u32, ticks: u64) {
        self.record(Metric::IslandDroppedTicks, ticks);
        let runs = self.island_runs.entry(id).or_default();
        runs.dropped = runs.dropped.saturating_add(ticks);
    }

    /// 这一段报告里各岛跑完的刻。
    ///
    /// The ticks each island finished in this report period.
    pub(crate) fn island_runs(&self) -> &std::collections::BTreeMap<u32, IslandRuns> {
        &self.island_runs
    }

    /// 给下一份报告末尾接一段文字。
    ///
    /// Append text to the end of the next report.
    /// 记插件 `index` 一个统计窗的估算（纳秒/刻）。第一次见到这个插件时建它的直方图。
    ///
    /// Record one window's estimate (nanoseconds per tick) for plugin `index`, creating its
    /// histogram the first time.
    pub(crate) fn record_plugin_window(&mut self, index: usize, id: &str, nanos: u64) {
        if self.plugin_windows.len() <= index {
            self.plugin_windows
                .resize_with(index + 1, || (Box::from(""), Histogram::default(), [0; 2]));
        }
        let (name, histogram, last) = &mut self.plugin_windows[index];
        if name.is_empty() {
            *name = Box::from(id);
        }
        histogram.record(nanos);
        *last = [last[1], nanos];
    }

    #[cfg(test)]
    pub(crate) fn plugin_window(&self, index: usize) -> Option<&Histogram> {
        self.plugin_windows
            .get(index)
            .map(|(_, histogram, _)| histogram)
    }

    /// 最近两个统计窗里各插件每刻大约花多久，多的在前。每刻只调一次的，一个窗里可能一次都没抽中，
    /// 两个窗平均才不会时有时无。
    ///
    /// Roughly what each plugin takes per tick over the latest two windows, largest first. With one
    /// call per tick a window may hold no sampled call at all; two of them keep the name from
    /// coming and going.
    pub(crate) fn plugin_estimates(&self) -> Vec<Named> {
        let mut list: Vec<Named> = self
            .plugin_windows
            .iter()
            .map(|(name, _, last)| Named {
                name: name.to_string(),
                ms: (last[0] + last[1]) as f64 * 0.5e-6,
            })
            .filter(|plugin| plugin.ms >= 1.0)
            .collect();
        list.sort_by(|a, b| b.ms.total_cmp(&a.ms));
        list
    }

    /// 这一刻起再按方块种类和位置记三个方块侧阶段，到 [`Self::end_survey`] 为止。
    /// From here to [`Self::end_survey`], also time the block phases by block and place.
    pub(crate) fn begin_survey(&mut self) {
        self.chunk_timing.get_mut().survey = Some(HashMap::new());
        self.chunk_timing_on = true;
    }

    pub(crate) fn end_survey(&mut self) -> HashMap<(ChunkPos, TriggerKind), TriggerCost> {
        self.chunk_timing_on = chunk_profile_from_env();
        let timing = self.chunk_timing.get_mut();
        if !self.chunk_timing_on {
            timing.totals.clear();
        }
        timing.survey.take().unwrap_or_default()
    }

    /// 记下这一刻数据包函数花了多久。 / Note how long this tick's data pack functions took.
    pub(crate) fn note_functions(&mut self, spent: Duration) {
        self.functions = spent.as_nanos().min(u128::from(u64::MAX)) as u64;
    }

    fn sub_sums(&self) -> (u64, u64) {
        let sum = |subs: &[SubPhase]| {
            subs.iter()
                .map(|&sub| self.sub_totals[sub as usize])
                .fold(0, u64::saturating_add)
        };
        (
            sum(&[SubPhase::StorageSnapshot, SubPhase::StorageEncode]),
            sum(&[
                SubPhase::DeliveryLightFinish,
                SubPhase::DeliverStorage,
                SubPhase::DeliverTables,
                SubPhase::ReclaimStorage,
                SubPhase::ReclaimTicks,
                SubPhase::ReclaimBlockEntities,
                SubPhase::ReclaimTables,
                SubPhase::ReclaimEntities,
                SubPhase::MailSort,
                SubPhase::LevelsUpdate,
                SubPhase::ReturnBoxes,
            ]),
        )
    }

    /// 刚跑完的岛这一刻各段花了多久。要在子段并进主控之前取。
    /// Where an island's tick just went. Take it before its sub-phases join the master's.
    pub(crate) fn times_this_tick(&self) -> PhaseTimes {
        PhaseTimes {
            phases: self.phase_durations,
            saving: self.sub_sums().0,
            mail: 0,
            functions: self.functions,
        }
    }

    /// 主控刚结束的那一刻各段花了多久。 / Where the master tick that just ended went.
    pub(crate) fn times_of_ended_tick(&self) -> PhaseTimes {
        PhaseTimes {
            phases: self.phase_durations,
            saving: self.ended.0,
            mail: self.ended.1,
            functions: self.functions,
        }
    }

    pub(crate) fn append_to_report(&mut self, text: &str) {
        self.appendix.push_str(text);
    }

    /// tick 结束：记总耗时，到点就打一份报告并清零。
    pub(crate) fn end_tick(&mut self) -> Duration {
        let now = self.clock.now();
        let elapsed = now.saturating_duration_since(self.tick_start);
        self.histogram_mut(Series::Metric(Metric::TickTotal))
            .record_duration(elapsed);
        // D0 真实负载基准：精确累计超过 50 ms 预算的刻数（只有标量计数，不改行为）。
        // D0 load benchmark: exact count of ticks over the 50 ms budget
        // (a scalar only; no behaviour change).
        if elapsed > Duration::from_millis(50) {
            self.ticks_over_50ms = self.ticks_over_50ms.saturating_add(1);
        }
        self.slow_tick.seq = self.slow_tick.seq.wrapping_add(1);
        if let Some(threshold) = self.slow {
            self.log_slow_tick(threshold, elapsed);
        }
        // 连接在别的任务里压缩共享帧，取走这段时间的累计增量记进 `compress_frame`。
        // 统计口径按世界线程的 tick 边界切分，和连接任务的唤醒时刻可能差一刻。
        // 先写进 `sub_totals`，和下面的其它子段一起只记一条样本。
        let (_calls, nanos) = crate::outgoing::take_compression_cost();
        self.sub_totals[SubPhase::CompressFrame as usize] = nanos;
        self.sub_totals[SubPhase::PristineCheck as usize] = crate::region::take_pristine_cost();
        // 这一刻调用过的每个子段记一条「合计」样本；没调用的记 0，
        // 这样所有子段的样本数都和 tick 数相同，均值可以直接和父阶段比。
        for (index, total) in self.sub_totals.iter().enumerate() {
            self.sub_phases[index].record(*total);
        }
        self.ended = self.sub_sums();
        self.sub_totals = [0; SubPhase::ALL.len()];
        self.open_sub = None;
        self.ticks = self.ticks.saturating_add(1);
        if let Some(interval) = self.report_interval
            && now.duration_since(self.last_report) >= interval
        {
            tracing::info!("{}", self.report());
            let scopes = mc_bamboo_core::scope_profile::snapshot();
            if !scopes.is_empty() {
                let mut text = String::from("scopes (cumulative, exclusive):");
                for row in scopes {
                    let _ = write!(
                        text,
                        "\n  scope {} calls={} nanos={}",
                        row.name, row.calls, row.nanos
                    );
                }
                tracing::info!("{text}");
            }
            self.reset_samples();
            self.last_report = now;
        }
        elapsed
    }

    /// 一刻（开始迟到 + 主控刻）达到门槛就打一行拆分：主控的各阶段、这一刻的子段合计
    /// （含落座的岛的）、每个落座的岛跑了多久和它的各阶段。不到 0.05 ms 的项不写。
    /// 要在 `end_tick` 清子段之前调。
    ///
    /// Log one breakdown line when a tick (start lateness plus master tick)
    /// reaches the threshold: the master's phases, this tick's sub-phase
    /// totals (seated islands included), and each seated island's busy time
    /// and phases. Items under 0.05 ms are left out. Call before `end_tick`
    /// clears the sub-phases.
    fn log_slow_tick(&mut self, threshold: Duration, elapsed: Duration) {
        let tick = &mut *self.slow_tick;
        let islands = std::mem::take(&mut tick.islands);
        let recall_us = std::mem::take(&mut tick.recall_us);
        if tick.lateness + elapsed < threshold {
            tick.islands = islands;
            tick.islands.clear();
            return;
        }
        const SHOWN: u64 = 50_000;
        let ms = |nanos: u64| nanos as f64 / 1e6;
        let mut line = format!(
            "slow tick {}: total={:.2} late={:.2} wait={:.2} recall={:.2} |",
            tick.seq,
            elapsed.as_secs_f64() * 1e3,
            tick.lateness.as_secs_f64() * 1e3,
            tick.island_wait.as_secs_f64() * 1e3,
            recall_us as f64 / 1e3,
        );
        for (phase, &nanos) in Phase::ALL.iter().zip(&self.phase_durations) {
            if nanos >= SHOWN {
                let _ = write!(line, " {}={:.2}", phase.name(), ms(nanos));
            }
        }
        line.push_str(" | sub");
        for (sub, &nanos) in SubPhase::ALL.iter().zip(&self.sub_totals) {
            if nanos >= SHOWN {
                let _ = write!(line, " {}={:.2}", sub.name(), ms(nanos));
            }
        }
        for (id, busy, phases) in &islands {
            let _ = write!(line, " | island {id} busy={:.2}", ms(*busy));
            for (phase, &nanos) in Phase::ALL.iter().zip(phases) {
                if nanos >= SHOWN {
                    let _ = write!(line, " {}={:.2}", phase.name(), ms(nanos));
                }
            }
        }
        tracing::info!("{line}");
        let tick = &mut *self.slow_tick;
        tick.islands = islands;
        tick.islands.clear();
    }

    fn phase_line(out: &mut String, name: &str, histogram: &Histogram) {
        let _ = writeln!(
            out,
            "  {:<24} count={:<8} mean={:>9.3} p50={:>9.3} p95={:>9.3} p99={:>9.3} max={:>9.3}",
            name,
            histogram.count(),
            millis(histogram.sum(), histogram.count()),
            nanos_to_millis(histogram.p50()),
            nanos_to_millis(histogram.p95()),
            nanos_to_millis(histogram.p99()),
            nanos_to_millis(histogram.max()),
        );
    }

    fn metric_line(out: &mut String, metric: Metric, histogram: &Histogram) {
        let (mean, p50, p95, p99, max) = if metric.is_duration() {
            (
                millis(histogram.sum(), histogram.count()),
                nanos_to_millis(histogram.p50()),
                nanos_to_millis(histogram.p95()),
                nanos_to_millis(histogram.p99()),
                nanos_to_millis(histogram.max()),
            )
        } else {
            // 数量指标原样报，不换算成毫秒。
            let as_f64 = |value: u64| value as f64;
            (
                mean_count(histogram.sum(), histogram.count()),
                as_f64(histogram.p50()),
                as_f64(histogram.p95()),
                as_f64(histogram.p99()),
                as_f64(histogram.max()),
            )
        };
        let _ = writeln!(
            out,
            "  {:<24} samples={:<8} mean={mean:>9.3} p50={p50:>9.3} p95={p95:>9.3} p99={p99:>9.3} max={max:>9.3} unit={}",
            metric.name(),
            histogram.count(),
            metric.unit(),
        );
    }

    /// 一份多行报告：阶段按平均耗时降序，之后是总耗时、调度偏差和各计数指标。
    pub(crate) fn report(&self) -> String {
        let mut out = format!(
            "tick profile: {} ticks over {:.2} s, phase times in ms\nphases (by mean):\n",
            self.ticks,
            self.since_report().as_secs_f64()
        );
        let mut phases: Vec<(Phase, &Histogram)> = Phase::ALL
            .iter()
            .map(|&phase| (phase, self.histogram(Series::Phase(phase))))
            .collect();
        phases.sort_by(|a, b| {
            mean_nanos(b.1)
                .cmp(&mean_nanos(a.1))
                .then_with(|| a.0.cmp(&b.0))
        });
        for (phase, histogram) in phases {
            Self::phase_line(&mut out, phase.name(), histogram);
        }
        out.push_str("metrics (times in ms; count histograms are per tick, otherwise per item):\n");
        for metric in Metric::ALL {
            Self::metric_line(&mut out, metric, self.histogram(Series::Metric(metric)));
        }
        out.push_str("sub-phases (per tick total, ms; same histogram format as phases):\n");
        for sub in SubPhase::ALL {
            Self::phase_line(&mut out, sub.name(), &self.sub_phases[sub as usize]);
        }
        let _ = writeln!(
            out,
            "  {:<24} total={:<8} unit={}",
            Metric::SkippedCatchUps.name(),
            self.skipped_catch_ups,
            Metric::SkippedCatchUps.unit(),
        );
        // D0：`tick_total > 50 ms` 的刻数；占比 = 本数 / 报告头的刻数。
        // D0: count of ticks with `tick_total > 50 ms`; fraction = this / header ticks.
        let _ = writeln!(
            out,
            "  {:<24} total={:<8} unit=ticks",
            "ticks_over_50ms", self.ticks_over_50ms
        );
        if let Some(stats) = &self.partition {
            out.push_str(&stats.borrow().report());
        }
        if let Some(stats) = &self.islands {
            out.push_str(&stats.borrow().report());
        }
        if !self.plugin_windows.is_empty() {
            let _ = writeln!(
                out,
                "plugin callbacks (estimated ms per tick; one sample per {}-tick window, 1 in {} calls timed):",
                mc_bamboo_plugin::SLOW_WINDOW,
                mc_bamboo_plugin::TIMING_SAMPLE,
            );
            for (name, histogram, _) in &self.plugin_windows {
                if !name.is_empty() {
                    Self::phase_line(&mut out, name, histogram);
                }
            }
        }
        out.push_str(&self.appendix);
        if self.chunk_timing_on {
            let timing = self.chunk_timing.borrow();
            // 按区块的三阶段累计耗时（纳秒）。一行一个区块，离线脚本据此算
            // 忙区块、切比雪夫 ≤2 的连通单元和最大的单元占比。
            let mut chunks: Vec<_> = timing.totals.iter().collect();
            chunks.sort_unstable_by_key(|(pos, _)| (pos.x, pos.z));
            let _ = writeln!(
                out,
                "chunk-phases (ns per chunk; scheduled_ticks block_events block_entities):"
            );
            for (pos, totals) in chunks {
                let _ = writeln!(
                    out,
                    "  chunk {} {} {} {} {}",
                    pos.x,
                    pos.z,
                    totals[ChunkPhase::ScheduledTicks as usize],
                    totals[ChunkPhase::BlockEvents as usize],
                    totals[ChunkPhase::BlockEntities as usize],
                );
            }
        }
        out.pop();
        out
    }

    /// 把另一个 region 的样本并进来：混合驱动下主控打报告前并各岛的，岛合并时吸收方并
    /// 被吸收方的。
    ///
    /// Fold another region's samples in: the master folds every island's in
    /// before a report under the hybrid drive, and a merge folds the absorbed
    /// island's into the absorber's.
    pub(crate) fn merge(&mut self, other: &Self) {
        for (histogram, source) in self.phases.iter_mut().zip(other.phases.iter()) {
            histogram.merge(source);
        }
        for (histogram, source) in self.metrics.iter_mut().zip(other.metrics.iter()) {
            histogram.merge(source);
        }
        for (histogram, source) in self.sub_phases.iter_mut().zip(other.sub_phases.iter()) {
            histogram.merge(source);
        }
        let other_timing = other.chunk_timing.borrow();
        let mut mine = self.chunk_timing.borrow_mut();
        for (&pos, totals) in &other_timing.totals {
            let entry = mine.totals.entry(pos).or_insert([0; ChunkPhase::COUNT]);
            for (slot, value) in entry.iter_mut().zip(totals) {
                *slot = slot.saturating_add(*value);
            }
        }
        for (index, (name, histogram, _)) in other.plugin_windows.iter().enumerate() {
            if name.is_empty() {
                continue;
            }
            if self.plugin_windows.len() <= index {
                self.plugin_windows
                    .resize_with(index + 1, || (Box::from(""), Histogram::default(), [0; 2]));
            }
            let (mine, sum, _) = &mut self.plugin_windows[index];
            if mine.is_empty() {
                *mine = name.clone();
            }
            sum.merge(histogram);
        }
        self.skipped_catch_ups = self
            .skipped_catch_ups
            .saturating_add(other.skipped_catch_ups);
        self.ticks_over_50ms = self.ticks_over_50ms.saturating_add(other.ticks_over_50ms);
        self.ticks = self.ticks.saturating_add(other.ticks);
    }

    /// 打印之后清零，只清样本，不动环境变量和报告时刻。
    pub(crate) fn reset_samples(&mut self) {
        for histogram in self.phases.iter_mut() {
            histogram.reset();
        }
        for histogram in self.metrics.iter_mut() {
            histogram.reset();
        }
        for histogram in self.sub_phases.iter_mut() {
            histogram.reset();
        }
        self.sub_totals = [0; SubPhase::ALL.len()];
        self.phase_durations = [0; Phase::ALL.len()];
        self.open_sub = None;
        self.chunk_timing.borrow_mut().reset();
        if let Some(stats) = &self.partition {
            stats.borrow_mut().reset();
        }
        if let Some(stats) = &self.islands {
            stats.borrow_mut().reset();
        }
        for (_, histogram, _) in &mut self.plugin_windows {
            histogram.reset();
        }
        self.skipped_catch_ups = 0;
        self.ticks_over_50ms = 0;
        self.chunks_this_tick = 0;
        self.ticks = 0;
        self.island_runs.clear();
        self.appendix.clear();
        // 清零后不再有「上一刻」可比，第一刻和报告之间的间隔不算样本。
        self.previous_tick_start = None;
    }
}

fn mean_nanos(histogram: &Histogram) -> u128 {
    if histogram.count() == 0 {
        0
    } else {
        histogram.sum() / u128::from(histogram.count())
    }
}

fn nanos_to_millis(nanos: u64) -> f64 {
    nanos as f64 / 1_000_000.0
}

fn millis(sum: u128, count: u64) -> f64 {
    nanos_to_millis((sum.min(u128::from(u64::MAX))) as u64) / count.max(1) as f64
}

fn mean_count(sum: u128, count: u64) -> f64 {
    sum.min(u128::from(u64::MAX)) as f64 / count.max(1) as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    const TICK_FOR_TEST: Duration = Duration::from_millis(50);

    #[test]
    fn bucket_bounds_are_monotonic_and_cover_the_range() {
        assert_eq!(bucket_index(0), 0);
        assert_eq!(bucket_index(15), 15);
        assert_eq!(bucket_index(16), LINEAR_BUCKETS);
        assert_eq!(bucket_index(u64::MAX), BUCKETS - 1);
        for index in 1..BUCKETS {
            assert!(
                bucket_lower_bound(index) > bucket_lower_bound(index - 1),
                "bucket {index}"
            );
        }
        for value in [
            0,
            1,
            7,
            8,
            9,
            15,
            16,
            17,
            1_000_000,
            1_u64 << MAX_EXPONENT,
            u64::MAX / 2,
            u64::MAX,
        ] {
            let index = bucket_index(value);
            assert!(bucket_lower_bound(index) <= value, "{value}");
        }
    }

    #[test]
    fn histogram_matches_exact_statistics() {
        let values = [0_u64, 1, 2, 3, 4, 5, 6, 7, 8, 9, 15, 16, 100, 1_000_000];
        let mut histogram = Histogram::default();
        for value in values {
            histogram.record(value);
        }
        assert_eq!(histogram.count(), values.len() as u64);
        assert_eq!(histogram.sum(), values.iter().map(|&v| u128::from(v)).sum());
        assert_eq!(histogram.max(), 1_000_000);
    }

    /// 100 个值：0..99 纳秒。p50/p95/p99 分别落在 50、95、99 所在的桶里。
    #[test]
    fn percentiles_land_in_the_expected_buckets() {
        let mut histogram = Histogram::default();
        for value in 0..100_u64 {
            histogram.record(value);
        }
        for (percentile, expected) in [(50, 50_u64), (95, 95), (99, 99)] {
            let lower = bucket_lower_bound(bucket_index(expected));
            let got = histogram.percentile(percentile);
            assert!(
                got == lower,
                "p{percentile}: {got} 应该在 {expected} 所在的桶 {lower}"
            );
            assert!(got <= expected);
            assert!(got > expected - expected / 8 - 1);
        }
        assert_eq!(histogram.p50(), histogram.percentile(50));
        assert_eq!(histogram.p95(), histogram.percentile(95));
        assert_eq!(histogram.p99(), histogram.percentile(99));
        assert_eq!(Histogram::default().p99(), 0);
    }

    #[test]
    fn merge_adds_up_and_reset_clears() {
        let mut left = Histogram::default();
        left.record(10);
        left.record(1_000);
        let mut right = Histogram::default();
        right.record(20);
        right.record(5_000);
        right.record(5_000);

        left.merge(&right);
        assert_eq!(left.count(), 5);
        assert_eq!(left.sum(), 10 + 1_000 + 20 + 5_000 + 5_000);
        assert_eq!(left.max(), 5_000);
        // 合并后中位数是第 3 小值 1000，必须落在它所在的桶里。
        assert_eq!(left.p50(), bucket_lower_bound(bucket_index(1_000)));
        left.reset();
        assert_eq!(left, Histogram::default());
        assert_eq!(left.count(), 0);
        assert_eq!(left.p99(), 0);
    }

    #[test]
    fn lap_charges_time_to_the_named_phase() {
        // 用可控假时钟推进，不靠真实睡眠，断言精确耗时。
        // Advance a manual clock instead of sleeping so assertions are exact.
        let mut profiler = Profiler::with_manual_clock();
        profiler.begin_tick();
        for phase in Phase::ALL {
            profiler.advance_clock(Duration::from_micros(50));
            profiler.lap(phase);
        }
        profiler.end_tick();
        for phase in Phase::ALL {
            let hist = profiler.histogram(Series::Phase(phase));
            assert_eq!(hist.count(), 1, "{}", phase.name());
            assert_eq!(hist.sum(), 50_000, "{}", phase.name());
        }
        let total = profiler.histogram(Series::Metric(Metric::TickTotal));
        assert_eq!(total.count(), 1);
        assert_eq!(total.sum(), 50_000 * Phase::ALL.len() as u128);
    }

    #[test]
    fn sub_phase_totals_are_per_tick_and_do_not_move_the_parent_lap() {
        let mut profiler = Profiler::with_manual_clock();
        profiler.begin_tick();
        for sub in [SubPhase::DeliverStorage, SubPhase::DeliverStorage] {
            profiler.start_sub(sub);
            profiler.advance_clock(Duration::from_micros(50));
            profiler.end_sub();
        }
        profiler.lap(Phase::Delivery);
        profiler.end_tick();
        assert_eq!(
            profiler.sub_histogram(SubPhase::DeliverStorage).count(),
            1,
            "一刻一条合计样本"
        );
        let first_total = profiler.sub_histogram(SubPhase::DeliverStorage).sum();
        assert_eq!(first_total, 100_000, "两次调用都算进去了");
        assert_eq!(
            profiler.sub_histogram(SubPhase::EncodeBody).count(),
            1,
            "没调用的子段也记 0"
        );
        assert_eq!(profiler.sub_histogram(SubPhase::EncodeBody).sum(), 0);
        let delivery = profiler.histogram(Series::Phase(Phase::Delivery));
        assert_eq!(delivery.count(), 1);
        assert_eq!(delivery.sum(), 100_000, "父阶段 lap 不受子段影响");
        profiler.end_tick();
        assert_eq!(
            profiler.sub_histogram(SubPhase::DeliverStorage).count(),
            2,
            "下一刻没调用的合计是 0，但样本还在"
        );
        assert_eq!(
            profiler.sub_histogram(SubPhase::DeliverStorage).sum(),
            first_total,
            "第二刻没调用，合计样本是 0"
        );
        profiler.reset_samples();
        assert_eq!(profiler.sub_histogram(SubPhase::DeliverStorage).count(), 0);
    }

    #[test]
    fn an_abandoned_tick_does_not_poison_the_next_one() {
        let mut profiler = Profiler::with_manual_clock();
        profiler.begin_tick();
        profiler.advance_clock(Duration::from_millis(2));
        // 模拟 process_inbox 提前返回：没有 lap、没有 end_tick。
        profiler.begin_tick();
        profiler.advance_clock(Duration::from_micros(100));
        profiler.lap(Phase::Inbox);
        profiler.end_tick();
        let inbox = profiler.histogram(Series::Phase(Phase::Inbox));
        assert_eq!(inbox.count(), 1);
        assert_eq!(inbox.sum(), 100_000, "废弃的那一刻不能污染下一刻的耗时");
        assert_eq!(
            profiler
                .histogram(Series::Phase(Phase::LightUpdates))
                .count(),
            0
        );
        let total = profiler.histogram(Series::Metric(Metric::TickTotal));
        assert_eq!(total.count(), 1);
        assert_eq!(total.sum(), 100_000);
    }

    #[test]
    fn report_lists_every_phase_and_metric_in_order() {
        let mut profiler = Profiler::with_report_interval(None);
        profiler.begin_tick();
        profiler.record(Metric::OnlinePlayers, 2);
        profiler.begin_scheduled_tick(Instant::now(), Instant::now(), true, false);
        profiler.lap(Phase::Inbox);
        profiler.end_tick();
        let report = profiler.report();
        for phase in Phase::ALL {
            assert!(report.contains(phase.name()), "{}", phase.name());
        }
        for metric in Metric::ALL {
            assert!(report.contains(metric.name()), "{}", metric.name());
        }
        assert!(report.contains(Metric::SkippedCatchUps.name()));
        assert!(report.contains("mean=") && report.contains("p99=") && report.contains("max="));
        let phases_at = report.find("phases (by mean):").unwrap();
        let first = report.find(Phase::Inbox.name()).unwrap();
        assert!(phases_at < first);
        assert_eq!(
            report.lines().count(),
            // 头两行、阶段、一行小标题、指标、`skipped_catch_ups`、`ticks_over_50ms`、子段和小标题。
            // Two header lines, phases, a heading, metrics, `skipped_catch_ups`,
            // `ticks_over_50ms`, then the sub-phases and their heading.
            2 + Phase::ALL.len() + 1 + Metric::ALL.len() + 1 + 1 + SubPhase::ALL.len() + 1
        );
        assert!(report.contains("ticks_over_50ms"));
    }

    #[test]
    fn scheduled_tick_records_lateness_and_skipped_catch_ups() {
        let start = Instant::now();
        let mut profiler = Profiler::with_report_interval(None);
        profiler.begin_scheduled_tick(start, start + Duration::from_millis(3), true, false);
        profiler.begin_scheduled_tick(start + TICK_FOR_TEST, start, false, false);
        let lateness = profiler.histogram(Series::Metric(Metric::TickStartLateness));
        assert_eq!(lateness.count(), 2);
        assert_eq!(lateness.sum(), 3_000_000);
        assert_eq!(lateness.max(), 3_000_000);
        assert!(profiler.report().contains("total=1"));
    }

    #[test]
    fn interval_deviation_uses_only_regular_grid_pairs() {
        let start = Instant::now();
        let mut profiler = Profiler::with_report_interval(None);
        let deviation = |profiler: &Profiler| {
            profiler
                .histogram(Series::Metric(Metric::TickIntervalDeviation))
                .clone()
        };

        // 第一刻没有「上一刻」可比；第二刻和第三刻都稳定晚 4ms，间隔正好 50ms。
        profiler.begin_scheduled_tick(start, start + Duration::from_millis(4), false, false);
        assert_eq!(deviation(&profiler).count(), 0);
        profiler.begin_scheduled_tick(
            start + TICK_FOR_TEST,
            start + TICK_FOR_TEST + Duration::from_millis(4),
            false,
            false,
        );
        let first = deviation(&profiler);
        assert_eq!(first.count(), 1);
        assert_eq!(first.sum(), 0, "稳定的 4ms 起点偏差不是刻间隔抖动");

        // 第四刻醒来早了 1ms，和上一刻相隔 45ms，偏差 5ms。
        profiler.begin_scheduled_tick(
            start + 2 * TICK_FOR_TEST,
            start + 2 * TICK_FOR_TEST - Duration::from_millis(1),
            false,
            false,
        );
        let second = deviation(&profiler);
        assert_eq!(second.count(), 2);
        assert_eq!(second.sum(), 5_000_000);
        assert_eq!(second.max(), 5_000_000);

        // 追赶中的刻不记样本，也不能当下一对的基准。
        profiler.begin_scheduled_tick(
            start + 3 * TICK_FOR_TEST,
            start + 3 * TICK_FOR_TEST + Duration::from_millis(20),
            false,
            true,
        );
        assert_eq!(deviation(&profiler).count(), 2);
        profiler.begin_scheduled_tick(
            start + 4 * TICK_FOR_TEST,
            start + 4 * TICK_FOR_TEST - Duration::from_millis(1),
            false,
            false,
        );
        assert_eq!(deviation(&profiler).count(), 2, "追赶后的第一对也不记");
        // 恢复网格后再记一对：这一刻比上一刻正好晚 50ms。
        profiler.begin_scheduled_tick(
            start + 5 * TICK_FOR_TEST,
            start + 5 * TICK_FOR_TEST - Duration::from_millis(1),
            false,
            false,
        );
        let resumed = deviation(&profiler);
        assert_eq!(resumed.count(), 3);
        assert_eq!(resumed.sum(), 5_000_000);
    }

    #[test]
    fn chunk_latency_uses_the_injected_clock() {
        let mut profiler = Profiler::with_manual_clock();
        let entered = profiler.now();
        profiler.advance_clock(Duration::from_millis(3));
        profiler.record_chunk_latency(entered, profiler.now());
        let latency = profiler.histogram(Series::Metric(Metric::ChunkLatencyUs));
        assert_eq!(latency.count(), 1);
        assert_eq!(latency.sum(), 3_000);
        assert_eq!(latency.max(), 3_000);
        profiler.finish_chunk_sending();
        assert_eq!(
            profiler.histogram(Series::Metric(Metric::ChunksSent)).sum(),
            1
        );
    }

    #[test]
    fn profiler_merge_adds_both_regions() {
        let mut left = Profiler::with_report_interval(None);
        left.begin_tick();
        left.record(Metric::OnlinePlayers, 3);
        left.lap(Phase::Inbox);
        left.end_tick();
        let mut right = Profiler::with_report_interval(None);
        right.begin_tick();
        right.record(Metric::OnlinePlayers, 5);
        right.lap(Phase::Inbox);
        right.end_tick();

        left.merge(&right);
        assert_eq!(left.histogram(Series::Phase(Phase::Inbox)).count(), 2);
        assert_eq!(left.histogram(Series::Metric(Metric::TickTotal)).count(), 2);
        assert_eq!(
            left.histogram(Series::Metric(Metric::OnlinePlayers)).sum(),
            8
        );
        assert!(left.report().contains("2 ticks"));
    }

    #[test]
    fn plugin_windows_are_reported_merged_and_reset_by_load_index() {
        let mut island = Profiler::default();
        island.record_plugin_window(1, "guard", 3_000_000);
        island.record_plugin_window(1, "guard", 1_000_000);
        let [guard] = &island.plugin_estimates()[..] else {
            panic!("只有 guard 花了时间");
        };
        assert_eq!((guard.name.as_str(), guard.ms), ("guard", 2.0));
        let mut master = Profiler::default();
        master.record_plugin_window(0, "warp", 0);
        master.merge(&island);
        let guard = master.plugin_window(1).unwrap();
        assert_eq!((guard.count(), guard.sum()), (2, 4_000_000));
        assert_eq!(master.plugin_window(0).unwrap().count(), 1);
        let report = master.report();
        assert!(
            report
                .contains("plugin callbacks (estimated ms per tick; one sample per 32-tick window")
        );
        assert!(report.contains("  guard  "), "{report}");
        assert!(report.contains("  warp  "), "{report}");
        master.reset_samples();
        assert_eq!(master.plugin_window(1).unwrap().count(), 0);
        assert!(
            Profiler::default()
                .report()
                .find("plugin callbacks")
                .is_none()
        );
    }

    #[test]
    fn reset_samples_keeps_the_interval() {
        let mut profiler = Profiler::with_report_interval(Some(Duration::from_secs(60)));
        profiler.begin_tick();
        profiler.end_tick();
        profiler.reset_samples();
        assert_eq!(profiler.report_interval, Some(Duration::from_secs(60)));
        assert!(profiler.report().contains("0 ticks"));
    }

    #[test]
    fn chunk_timing_is_off_by_default_and_accumulates_only_inside_a_phase() {
        let mut profiler = Profiler::with_manual_clock();
        assert!(!profiler.chunk_timing_enabled());
        let trigger = |pos| Observation::TriggerBegin(Trigger::BlockEntityTick { pos, kind: 0 });
        let pos = BlockPos::new(20, 64, 36);
        // 关着的时候连时钟都不该取：报告里仍然没有按区块那一段。
        profiler.observe_trigger(trigger(pos));
        profiler.observe_trigger(Observation::TriggerEnd);
        assert!(!profiler.report().contains("chunk-phases"));

        profiler.chunk_timing_on = true;
        profiler.begin_tick();
        // 阶段之外的触发不记。
        profiler.observe_trigger(trigger(pos));
        profiler.advance_clock(Duration::from_micros(50));
        profiler.observe_trigger(Observation::TriggerEnd);

        profiler.begin_chunk_phase(ChunkPhase::BlockEntities);
        profiler.observe_trigger(trigger(pos));
        profiler.advance_clock(Duration::from_micros(30));
        profiler.observe_trigger(Observation::TriggerEnd);
        profiler.end_chunk_phase();

        profiler.begin_chunk_phase(ChunkPhase::ScheduledTicks);
        // 没闭合的触发不能漏到下一阶段。
        profiler.observe_trigger(trigger(pos));
        profiler.advance_clock(Duration::from_micros(70));
        profiler.end_chunk_phase();

        let totals = *profiler
            .chunk_timing
            .borrow()
            .totals
            .get(&pos.chunk())
            .unwrap();
        assert_eq!(totals[ChunkPhase::ScheduledTicks as usize], 0);
        assert_eq!(totals[ChunkPhase::BlockEvents as usize], 0);
        assert_eq!(totals[ChunkPhase::BlockEntities as usize], 30_000);
        let report = profiler.report();
        assert!(report.contains("chunk 1 2 0 0 30000"), "{report}");

        profiler.reset_samples();
        assert!(profiler.chunk_timing.borrow().totals.is_empty());
    }

    #[test]
    fn chunk_timing_units_are_listed_in_the_report_header() {
        let mut profiler = Profiler::with_manual_clock();
        profiler.chunk_timing_on = true;
        let report = profiler.report();
        assert!(report.contains("scheduled_ticks block_events block_entities"));
    }
}
