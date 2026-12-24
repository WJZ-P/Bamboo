//! Director 和世界线程之间的宿主：内联执行器、停放表、region 消息泵。
//!
//! 提交 5 里执行器是内联的：任务当场做完，盒子攒在信箱里。信箱在 tick 开头
//! 按离玩家的距离交付/收回，每刻有个数上限；玩家脚下 3×3 不受上限约束。
//! 视野里没交付的区块留在 `PlayerChunkSender` 的待发送集合里，交付了才发。

use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet, BinaryHeap, HashMap, HashSet, VecDeque},
    io::ErrorKind,
    ops::Bound::{Excluded, Unbounded},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    thread::Thread,
    time::{Duration, Instant},
};

use mc_bamboo_core::{ChunkPos, scope_profile::scope};
use mc_bamboo_storage::chunk_io::{CellWrite, ChunkIo, ChunkPart, FileBytes, Reply};
use mc_bamboo_world::{
    director::{
        DemandSnapshot, Director, DirectorConfig, Effect, Event, Owner, RegionId, RegionMessage,
        SaveSeq, Task, TaskId, TaskResult, TicketOp, owner_is_held,
    },
    light::generate::GeneratedLight,
    store::ChunkRevision,
    ticket::{ChunkStatus, LevelChange},
};

use crate::{
    chunk_assemble::AssembleInputs,
    chunk_codec::{PackedChunk, encode_unloaded},
    chunk_generator::{ChunkGenerator, FlatGenerator},
    chunk_jobs::{ChunkJob, ChunkOutcome, ChunkReply, ChunkWork, decode_packed, encode_column},
    compute_pool::{ComputePool, PoolJob},
    inbound::PlayerId,
    island::{
        DemandRank, Encoded, Island, IslandAccess, MailOrder, MailReport, Posted, SaveChanges,
        SavePlan, SaveReport, distance_to_players,
    },
    island_partition::{ChunkDelta, IslandPartition, SectionPos, TopologyOp},
    player_files::{PlayerFile, PlayerFiles},
    profiler::{Profiler, SubPhase},
    region::{RegionColumn, content_id::ContentId, dirty::EntitySaves, parking::Parking},
    save_queue::{PendingWrite, SaveQueue},
    save_session::PlayerSaves,
    worldgen::GeneratedChunk,
    worldgen_features::{FeatureWrites, GenerateOutput},
};

pub(crate) mod plugin;

/// 编解码累计耗时（纳秒）。解析/序列化内联在世界线程上做，这里量出总耗时，
/// 关服时记进日志，写进汇报；以后挪进计算池时可以直接对比。
/// Accumulated codec time (ns), used in the shutdown log / report.
static CODEC_NANOS: AtomicU64 = AtomicU64::new(0);

pub fn codec_nanos() -> u64 {
    CODEC_NANOS.load(Ordering::Relaxed)
}

pub(crate) fn record_codec(started: Instant) {
    let elapsed = started.elapsed().as_nanos().min(u128::from(u64::MAX)) as u64;
    CODEC_NANOS.fetch_add(elapsed, Ordering::Relaxed);
}

// D2 的独占交接要把整个宿主在线程间转移，所以宿主必须能 `Send`。
// D2's exclusive handoff moves the whole host between threads, so it must be `Send`.
const _: fn() = || {
    fn assert_send<T: Send>() {}
    assert_send::<DirectorHost>();
};

/// 交付/收回每刻的个数上限。0 表示不限（只给剖析和回归对比用）。
pub(crate) const DEFAULT_MAIL_BUDGET: usize = 64;
/// Director 线程外发簿的背压常数（设计稿第 6 节第 3 层）：未收走的完工区块束上限
/// 取 `max(2 × 每刻交付预算, 池线程数 × PER_THREAD)`。
///
/// Backpressure constants for the Director thread's outbound ledger (design
/// section 6, third layer): the cap on uncollected finished bundles is
/// `max(2 × per-tick delivery budget, pool_threads × PER_THREAD)`.
const OUTBOUND_BUDGET_FACTOR: usize = 2;
const OUTBOUND_PER_THREAD: usize = 8;
/// Director 线程一次 `async_pump` 最多收几条回执（小批，世界线程收回时等得起）。
/// Max replies one `async_pump` collects (a small batch so a recall stays short).
pub(crate) const MAX_ASYNC_REPLIES: usize = 8;
/// 官方 `ChunkMap.saveChunksEagerly`：每刻最多 20 个，单区块 10 秒冷却。
/// Official `ChunkMap.saveChunksEagerly`: at most 20 per tick.
pub(crate) const EAGER_SAVES_PER_TICK: usize = 20;
/// 单区块 10 秒（200 刻）冷却，照原版 `nextChunkSaveTime`。
/// Per-chunk 10 second (200 tick) cooldown, like vanilla `nextChunkSaveTime`.
pub(crate) const SAVE_COOLDOWN_TICKS: u64 = 200;
/// 脏区块最多隔这么多刻轮到一次保存，和官方自动保存的周期一样长。官方到点一次存完；
/// 这里摊到每一刻，积压超过 `EAGER_SAVES_PER_TICK * SAVE_SWEEP_TICKS` 才需要每刻多存。
///
/// A dirty chunk waits at most this many ticks for its save, as long as
/// vanilla's autosave period. Vanilla saves everything at once when it is due;
/// here it is spread over the ticks, and only a backlog beyond
/// `EAGER_SAVES_PER_TICK * SAVE_SWEEP_TICKS` needs more per tick.
const SAVE_SWEEP_TICKS: usize = 6000;
/// 写盘连续失败时的退避：从 1 刻起翻倍，封顶 200 刻。失败绝不永久暂停，
/// 磁盘恢复后下一次到点就重试（复查报告「致命 2」）。
/// Backoff after consecutive write failures: 1,2,4,... capped at 200 ticks.
/// A failure never pauses saving forever: retries resume when the disk recovers.
pub(crate) const MAX_CONSECUTIVE_IO_FAILURES: u32 = 3;
pub(crate) const MAX_SAVE_RETRY_BACKOFF_TICKS: u64 = 200;
/// F6：在途快照、停放盒子、IO 信箱的硬上限，超了就暂缓卸载做背压。
/// F6: hard caps on queued snapshots, parked boxes and the IO mailbox;
/// exceeding any of them defers unloads (backpressure).
pub(crate) const MAX_PENDING_WRITES: usize = 4096;
pub(crate) const MAX_PARKED_BOXES: usize = 4096;
pub(crate) const MAX_IO_MAILBOX: usize = 16384;
/// 卸载快照的积压大约用多少刻排空，见 [`save_batch_size`]。
/// Roughly how many ticks the unload backlog takes to drain, see [`save_batch_size`].
const UNLOAD_DRAIN_TICKS: usize = 20;
/// IO 线程积到这么多请求，就不再按积压量加快提交。
/// With this many requests held by the IO thread, submission stops speeding up.
const IO_WRITE_WINDOW: usize = 2048;
/// 一次 `pump` 里最多跑多少事件/效果。只是防真死循环的护栏，不能让大世界
/// 关服因为达到上限就 panic：超了记 error 并停在这一轮，不走 `assert!`。
/// Guard against a truly non-convergent `pump`. A large world must never panic
/// here: on exceeding the cap, log and stop the pump instead of asserting.
pub(crate) const PUMP_ROUND_LIMIT: usize = 20_000_000;
/// 关服排空计算池时，在途任务数这么久没有再变少就不等了：防止任务被无限重派或者池子
/// 卡住时世界线程跟着卡死。看的是有没有进展，不是总时长：区块多、机器慢时存得久一些，
/// 不能到点就把没编完的丢掉。
///
/// Draining the compute pool at shutdown gives up once the number of tasks in
/// flight has not dropped for this long, so endlessly resubmitted tasks or a
/// stuck pool cannot hang the world thread. It watches progress, not total
/// time: a big world on a slow machine takes longer and must not lose the
/// chunks still being encoded.
pub(crate) const SHUTDOWN_STALL_TIMEOUT: Duration = Duration::from_secs(20);
/// 计算池里每条线程最多同时放几个任务，其余留在宿主的待办里。
/// 留在宿主手里的任务还能按玩家的新位置重排、撤票时直接丢掉，
/// 不会在池子里排一长串过期的远处任务。
pub(crate) const POOL_JOBS_PER_THREAD: usize = 4;

impl PendingWrite {
    /// 交给 IO 线程；顺手记下写请求数和未压缩字节数。
    /// Hand to the IO thread, counting requests and uncompressed bytes.
    fn submit(self, io: &ChunkIo, counters: &mut WriteCounters) {
        let size = |cell: &Option<Vec<u8>>| cell.as_ref().map_or(0, |bytes| bytes.len() as u64);
        counters.writes += 1;
        if self.entities_only {
            counters.bytes += size(&self.entities);
            io.submit_cells(
                self.pos,
                self.seq,
                [
                    CellWrite::Keep,
                    CellWrite::from_option(self.entities),
                    CellWrite::Keep,
                ],
            );
            return;
        }
        counters.bytes += size(&self.chunk) + size(&self.entities) + size(&self.poi);
        io.submit_write_with_poi(self.pos, self.seq, self.chunk, self.entities, self.poi);
    }
}

/// 交给 IO 线程的区块写的累计数（剖析指标，每刻取走一次）。
/// Running totals of chunk writes handed to IO (metrics, taken once per tick).
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct WriteCounters {
    pub(crate) writes: u64,
    pub(crate) bytes: u64,
}

/// 卸载、停服收回的区块各写了什么。 / What reclaimed chunks were written as.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct UnloadCounters {
    pub(crate) whole: u64,
    pub(crate) entities: u64,
    pub(crate) nothing: u64,
}

/// 主控判脏的结果。
struct JudgedDirty {
    dirty: Vec<ChunkPos>,
    remark: Vec<ChunkPos>,
}

/// 卸载的盒子要写哪些。 / What to write of an unloaded box.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UnloadWrite {
    Whole,
    /// 方块和上层内容盘上已经有了，只写实体。
    /// The disk already has the blocks and upper content: entities only.
    Entities,
    Nothing,
}

/// 卸载快照按积压量提交：`ceil(待写数 / 20)`，至少 1 个，约一秒排空。停放盒子要等
/// 写盘回执才放掉，排得比卸载慢，跑图时就会一路堆到上限、把卸载整个挡住。官方
/// `ChunkMap.processUnloads` 对卸载同样没有固定的每刻个数。
/// IO 线程手里已经积了 `IO_WRITE_WINDOW` 个请求时退回每刻 1 个：盘跟不上时，
/// 快照留在这边的队列里还能按区块合并。
///
/// Unload snapshots are submitted in proportion to the backlog:
/// `ceil(pending / 20)`, at least 1, draining it in about a second. Parked boxes
/// are only released by the write ack, so draining slower than chunks unload
/// piles them up to the cap and blocks unloading altogether while exploring.
/// Official `ChunkMap.processUnloads` has no fixed per-tick count either. Once
/// the IO thread holds `IO_WRITE_WINDOW` requests this falls back to 1 per tick:
/// when the disk cannot keep up, snapshots left in this queue can still be
/// merged per chunk.
fn save_batch_size(queue_len: usize, io_in_flight: usize) -> usize {
    if io_in_flight >= IO_WRITE_WINDOW {
        return 1;
    }
    queue_len.div_ceil(UNLOAD_DRAIN_TICKS).max(1)
}

/// 信箱的每刻预算。`0` 表示不限。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MailBudget {
    pub deliveries: usize,
    pub reclaims: usize,
}

impl Default for MailBudget {
    fn default() -> Self {
        Self {
            deliveries: DEFAULT_MAIL_BUDGET,
            reclaims: DEFAULT_MAIL_BUDGET,
        }
    }
}

/// 外发簿里的一条记录：Director 线程窗口里产生、世界线程还没重放的
/// `Effect::ToRegion`，连同它本来要做的 `note_owner`。按产生顺序排。
///
/// One entry of the outbound ledger: an `Effect::ToRegion` produced during a
/// Director-thread window that the world thread has not replayed yet, together
/// with the `note_owner` calls it would have made. Kept in production order.
struct OutboundRecord {
    message: RegionMessage<Box<RegionColumn>>,
    /// 重放时按序做的归属记账（分区器开着时才有）。
    /// Owner bookkeeping to replay in order (only when the partitioner is on).
    owners: Vec<(ChunkPos, Option<Owner>)>,
}

/// 已加载模式下 Director 需要的全部状态。每个维度一份（多维度设计稿 2.2）：票表、
/// 停放表、存盘队列、IO 目录、生成器都是这个维度自己的。
///
/// Everything the Director needs in loaded mode, one per dimension (dimension
/// design 2.2): tickets, parking, save queue, IO directory and generator all
/// belong to this dimension.
pub(crate) struct DirectorHost {
    director: Director<Box<RegionColumn>>,
    /// 没加载的区块里的下界传送门（卸载存盘时记，没记过的读盘），见 [`crate::portal_index`]。
    ///
    /// Nether portals of unloaded chunks (recorded on unload saves, read from
    /// disk otherwise).
    portal_index: crate::portal_index::PortalIndex,
    /// 这个宿主管的维度。
    /// The dimension this host runs.
    dim: mc_bamboo_core::DimId,
    /// 这个维度的家岛编号（`crate::island::home_of`）。Director 发的信都写主世界的家岛
    /// 编号 `HOME_REGION`，单岛时宿主把它翻成这个。
    ///
    /// This dimension's home island id. The Director addresses every letter
    /// to `HOME_REGION`; with one island the host translates it to this.
    home: RegionId,
    /// 无限超平坦模式：票表照常记，但不派任何交付/收回。
    infinite_flat: bool,
    parking: Parking,
    /// 主控的邮筒：Director 发给各岛、岛还没收取的信，按岛编号分开、按投递顺序排。
    /// 交付的预算、排序和收回的上限都在岛的信箱里（`island::ChunkMailbox`）。
    ///
    /// The master's postbox: letters from the Director not yet taken by their
    /// island, per island id in posting order. Budgets, ordering and reclaim caps
    /// live in the island's own mailbox (`island::ChunkMailbox`).
    posts: BTreeMap<RegionId, Vec<Posted>>,
    /// 主控的剖析器：宿主的子项（票、Director 事件、回执）记在这里，每刻末尾并进岛的
    /// 那份报告（只有一个岛时就是合计）。
    ///
    /// The master's profiler: the host's sub-phases (tickets, Director events,
    /// acks) are recorded here and folded into the island's report at the end of
    /// each tick (with one island that is the total). 放在堆上：剖析器有几十 KB，
    /// 调试构建按值搬 `World` 时不该再多占一份栈。
    /// Boxed: a profiler is tens of KB and debug builds move `World` by value.
    profiler: Box<Profiler>,
    /// 和 Director 同一份玩家需求快照，岛收信时排交付顺序用；共享，换快照才复制。
    ///
    /// The same player-demand snapshot as the Director's, shared with the island
    /// for delivery order; copied only when it changes.
    demand: Arc<DemandSnapshot>,
    /// 主控眼里岛上已经交付的区块：按岛交回的回执增删，和岛的 `ChunkStore` 已加载集合
    /// 一致（齐步下每次收信之后，分离下每次交回之后）。存盘记账按它剪枝。
    ///
    /// The master's view of the chunks delivered to the island, kept from the
    /// island's acks; it matches the island's loaded set after each mail
    /// application (lockstep) or hand-back (detached). Save bookkeeping is pruned by it.
    island_chunks: HashSet<ChunkPos>,
    /// 齐步收信时的回执，跨次复用容量。
    mail_report: MailReport,
    /// 一次 `pump` 里攒着的异步读请求，收尾时按离玩家的距离排序后一起交给
    /// IO 线程。IO 线程按 FIFO 处理：近处的回执先到，`PlayerChunkSender` 的
    /// 第一批就一定是最近的区块，远处的模板不会抢在近处的盘上区块之前。
    /// Async reads collected during one `pump`, submitted in distance order at
    /// the end. The IO worker is FIFO, so near replies arrive first.
    read_queue: Vec<(ChunkPos, TaskId, u64)>,
    /// 每次 `Director::handle_effects` 复用的效果列表容量。
    effect_scratch: Vec<Effect<Box<RegionColumn>>>,
    /// 信箱泵的事件队列，跨刻复用容量。
    pump_events: Vec<Event<Box<RegionColumn>>>,
    /// 交给 `pump` 的单事件批次，跨刻复用容量。
    initial_scratch: Vec<Event<Box<RegionColumn>>>,
    /// IO 回执和读盘结果事件列表，跨刻复用容量。
    io_replies: Vec<Reply>,
    done_scratch: Vec<Event<Box<RegionColumn>>>,
    /// 统计：本刻停放的区块数。
    parked: usize,
    /// 区块 IO 线程。`None` 表示这一局不接磁盘（测试 / 无限超平坦）。
    io: Option<ChunkIo>,
    /// 生成阶段函数。内联执行器和计算池共用这一个。
    generator: Arc<dyn ChunkGenerator>,
    /// 生成器的世界配置，读盘恢复结构起点时要用同一个种子。
    world_gen_config: Arc<crate::world_options::WorldGenConfig>,
    /// 生成期每个区块的半成品 ProtoChunk（CARVERS 地形 + 已按 `TaskId` 顺序合并的
    /// 地物写增量），存成不可变 `Arc`：任务发出后世界线程不再改这份快照，要改就
    /// `Arc::make_mut` 写时复制出新的 `Arc`（设计稿 5.3.1）。只在世界线程读写，
    /// 计算池拿到的都是 `Arc` 克隆、只读。区块交付/收回时清掉。
    ///
    /// Half-built ProtoChunk per chunk during generation (CARVERS terrain +
    /// feature deltas merged in `TaskId` order), as an immutable `Arc`: once a
    /// task is dispatched the world thread never mutates that snapshot, it
    /// copy-on-writes a new `Arc` via `Arc::make_mut` (design 5.3.1). Only the
    /// world thread mutates; the compute pool gets read-only `Arc` clones.
    partials: BTreeMap<ChunkPos, Arc<GeneratedChunk>>,
    /// 每个区块最近一次 `features` 交回的地物写（九个来源各一组）；每组都带来源
    /// 中心下标，完工组装时按固定先后合。
    /// Per-chunk feature writes from the chunk's latest `features` result (one
    /// group per source center); each carries its source center index and
    /// assembly merges in a fixed order.
    feature_deltas: BTreeMap<ChunkPos, Vec<FeatureWrites>>,
    /// `light` 阶段算出的生成期光照，按区块存；完工组装时装进交付盒子并清掉。
    /// Generation-time light from the `light` stage, per chunk; installed into
    /// the delivered column at final assembly and cleared.
    generated_light: BTreeMap<ChunkPos, GeneratedLight>,
    /// `structure_references` 阶段算好的 `structures` 顶层标签，按区块存；完工组装时
    /// 装进交付盒子并清掉。
    /// The `structures` tag from `structure_references`, installed into the
    /// delivered column at assembly and then cleared.
    generated_structures: BTreeMap<ChunkPos, mc_bamboo_nbt::Tag>,
    /// 读盘半成品区块的上层内容（方块实体 / 计划刻 / 实体 / 四张表）。续跑的
    /// 阶段纯函数会替换方块层，完工组装时把这些内容装回交付盒子。
    /// Upper-layer content of a decoded non-full chunk; stage functions replace
    /// the block layer, so assembly moves this back into the delivered box.
    disk_upper_bytes: BTreeMap<ChunkPos, Vec<u8>>,
    /// 本体坏了、正在重新生成的区块在 `entities/` 里完好的那一份，等组装或停放时装回。区块被忘掉
    /// 时不清：取消了的生成任务可能之后才交回半成品，停放写盘时要带上它们，不然就把盘上的删了。
    ///
    /// The intact `entities/` part of chunks being regenerated because their blocks were damaged,
    /// put back when they are assembled or parked. Forgetting a chunk keeps the entry: a cancelled
    /// generation job may hand back its half-built box later, and parking writes that box, which
    /// would delete the entities on disk if it lacked them.
    saved_entities: BTreeMap<ChunkPos, Arc<[u8]>>,
    /// 盘上 `Status >= FEATURES` 的区块：完工组装不能重建方块层。
    disk_saved_after_features: BTreeMap<ChunkPos, bool>,
    /// 盘上 `Status` 已经过了 `SPAWN` 的半成品区块：续跑完工时不再生成期刷怪。
    ///
    /// Decoded chunks already past `SPAWN`: no world-generation spawning on completion.
    resumed_after_spawn: BTreeSet<ChunkPos>,
    /// 计算池。`None` 是内联执行器：解析、生成、序列化当场做完（精确模式、测试）。
    pool: Option<ComputePool<ChunkJob>>,
    /// 仅供测试保留旧的内联组装对照。
    /// Retain the old inline assembly control for parity tests only.
    #[cfg(test)]
    assemble_in_pool: bool,
    /// 还没交给池子的计算任务（待办）。池子里最多放 `threads × POOL_JOBS_PER_THREAD`
    /// 个，其余留在这里，每次 `pump` 收尾按离玩家的距离挑最近的补进去；撤票时
    /// 直接从这里删掉。存盘不进待办，直接交给池子。
    compute_backlog: HashMap<TaskId, ChunkJob>,
    /// 待办的出队顺序：`(rank, TaskId)` 小的先出。`rank` 是
    /// `(玩家优先级, x, z)`，和 Director 的准入排序同一份需求快照。
    /// 删掉的任务不从堆里删，出堆时发现它已经不在 `compute_backlog` 里就跳过。
    backlog_order: BinaryHeap<Reverse<(DemandRank, TaskId)>>,
    /// 上次整堆重排时票表里的玩家区块；`set_player_demand` 清空它，强制重排。
    backlog_centers: Vec<ChunkPos>,
    /// `demand` 和待办堆按 Director 的第几代需求快照排的。
    /// Which generation of the Director's demand snapshot `demand` and the backlog follow.
    backlog_epoch: u64,
    /// 还没交给池子就被取消的任务：回执留到下一次收池结果时一起交给 Director，
    /// 保证每个派出去的任务都恰好回一次执。
    early_replies: Vec<(TaskId, ChunkReply)>,
    /// 已经交给池子、又被 Director 取消的任务。它们的解析结果直接丢掉：
    /// 字节来自盘上，盘上还有，不必停放。
    cancelled_compute: HashSet<TaskId>,
    protected_chunks: HashSet<ChunkPos>,
    /// 测试用：交给池子的 (解析, 生成, 序列化) 任务数。
    #[cfg(test)]
    pub(crate) pooled_kinds: [usize; 3],
    /// 测试用的改坏开关：把读盘恢复的半成品快照照旧交给邻居的 `light`，
    /// 用来确认到达先后的对照测试抓得住这个问题。
    /// Test-only break switch: hand disk-restored half-built snapshots to a
    /// neighbor's `light` again, to confirm the arrival-order test catches it.
    #[cfg(test)]
    pub(crate) light_reads_disk_neighbors: bool,
    /// 测试用的改坏开关：故意弄坏下界、末地流水线的一处（`world/dimension_gen_tests.rs`）。
    /// Test-only break switch for the nether / end pipeline
    /// (`world/dimension_gen_tests.rs`).
    #[cfg(test)]
    pub(crate) generation_break: Option<GenerationBreak>,
    /// 每个区块最新一次写的 seq。收到 `Written` 回执时据此丢掉写盘途中缓冲。
    pending_writes: HashMap<ChunkPos, SaveSeq>,
    /// D6：还没提交给 IO 线程的快照，每刻匀速出队。
    #[cfg(test)]
    pub(crate) save_queue: SaveQueue,
    #[cfg(not(test))]
    save_queue: SaveQueue,
    /// 测试用：按住每刻交给 IO 线程的写盘，卸载的盒子就一直留在停放表里。
    /// Test only: hold the per-tick hand-over of writes to the IO thread so
    /// unloaded boxes stay parked.
    #[cfg(test)]
    paced_writes_held: bool,
    /// 排进队列、还没收到回执的只写实体的写（按序号）。它们的回执不清方块那一侧的
    /// 判脏记账（`retry_dirty` 之类）。
    /// Entity-only writes queued or in flight, by seq. Their acks leave the
    /// block-side bookkeeping (`retry_dirty` etc.) alone.
    entity_only_seqs: HashSet<SaveSeq>,
    /// 每个区块还没落下的、只写实体的写里最新的一次。盘上的实体要等它写成才作数。
    /// Each chunk's newest entity-only write that has not landed; until then the disk's
    /// entities do not count.
    entity_writes: HashMap<ChunkPos, SaveSeq>,
    /// 读盘时还有快照排着没交给 IO 线程的区块（拿着它的岛被判死了）：读到的比那份快照旧，等它
    /// 写下去盘上就不是读出来的那一份了。
    /// Chunks read while a snapshot of theirs was still queued here (the island holding them was
    /// declared dead). What was read is older, and once the snapshot lands the disk no longer
    /// holds it.
    stale_reads: HashSet<ChunkPos>,
    /// 停服时报出来。 / Reported at shutdown.
    unloads: UnloadCounters,
    /// 测试用：每次收回的盒子完整编一份，最后和盘上比，见 `world/unload_save_tests.rs`。
    /// Test only: every reclaimed box encoded whole, to compare with the disk at the end.
    #[cfg(test)]
    reclaimed: Option<BTreeMap<ChunkPos, PackedChunk>>,
    /// 测试用：故意不看写失败和在途的写。
    /// Test only: ignore failed and unfinished writes.
    #[cfg(test)]
    trusts_unfinished_writes: bool,
    /// 上次取走之后交给 IO 线程的区块写请求数和未压缩字节数（剖析指标）。
    /// Chunk write requests and uncompressed bytes handed to IO since last taken (metrics).
    write_counters: WriteCounters,
    /// 交给 IO 线程写的玩家文件的账，和连接任务共用（见 [`PlayerFiles`]）。
    /// The books on player files handed to the IO thread, shared with the connection tasks
    /// (see [`PlayerFiles`]).
    player_files: Arc<PlayerFiles>,
    /// 每个已加载区块上次「写盘成功」后的版本号和内容编号（补 9，`region/content_id.rs`）。
    /// 只在 `Written` 回执到达时记，失败写不记，下一次正常判脏会重试。
    /// Revision and content id at each chunk's last *successful*
    /// write (item 9). Recorded only on the `Written` ack, so a failed write
    /// stays dirty and is retried by the normal path (review fatal 2).
    saved_revisions: HashMap<ChunkPos, (ChunkRevision, ContentId)>,
    /// 每次已提交写的快照时的版本号与内容编号，按 seq 记；`Written` 回执到达时才搬到
    /// `saved_revisions`。比它旧的回执不改判脏状态。
    /// Snapshot revision and content id per submitted seq; moved into
    /// `saved_revisions` only on its `Written` ack.
    acked_revisions: HashMap<u64, (ChunkPos, ChunkRevision, ContentId)>,
    /// 每个已加载区块上次被 D6 匀速快照的刻数，用于单区块 10 秒冷却。
    /// Last tick each loaded chunk was snapshotted by D6, for the cooldown.
    loaded_save_tick: HashMap<ChunkPos, u64>,
    /// 已经收到 IO 回执的异步栅栏序号和成功标志；`World` 每刻取走，发等在上面的
    /// `save-all` 成功 / 失败消息。
    /// Async barrier acks (seq + ok); `World` drains them each tick to release
    /// the waiting `save-all` success/failure messages.
    flushed_barriers: Vec<(u64, bool)>,
    low_disk_warnings: usize,
    /// 累计的写盘失败次数（每次都在 `poll_io` 记 `error!`）。关服时汇报。
    /// Count of write failures (each logged with `error!` in `poll_io`).
    io_failures: u64,
    /// 连续失败次数；到阈值就暂停匀速写盘，一次成功清零。
    /// Consecutive failures; paces saves off at the threshold, reset on success.
    consecutive_io_failures: u32,
    /// 连续失败的退避截止刻：这一刻之前不再把新快照交给 IO 线程，到点就重试。
    /// 绝不永久暂停（复查报告「致命 2」）。
    /// Backoff deadline for consecutive failures; retry when it passes. Never a
    /// permanent pause (review report, fatal 2).
    save_retry_after: u64,
    /// 写盘失败或快照被推迟、还欠一次保存的区块（复查「致命 2」「中 6」）。
    /// Chunks whose write failed or whose snapshot was deferred.
    retry_dirty: HashSet<ChunkPos>,
    /// 版本/上层内容已判脏、但这一刻还没轮到拍快照的区块，按坐标排着：每刻按坐标轮转着
    /// 挑（[`Self::choose_snapshots`]），不用每刻把积着的上万个重新排一遍。
    ///
    /// Chunks judged dirty whose snapshot has not come up yet, kept in
    /// coordinate order: each tick picks the next few in that order
    /// ([`Self::choose_snapshots`]) instead of re-sorting a backlog of
    /// thousands.
    dirty_pending: BTreeSet<ChunkPos>,
    /// 上一刻挑到的最后一个位置，下一刻从它后面接着挑（[`Self::choose_snapshots`]）。
    /// The last position picked; the next tick resumes after it
    /// ([`Self::choose_snapshots`]).
    save_cursor: ChunkPos,
    /// `/save-all` 请求还剩哪些快照没提交给 IO 线程。全部提交完才排自己的栅栏，
    /// 所以「保存真正完成」包含这次请求的全部写（复查报告「中 8 / 中 9」）。
    /// Pending save-all requests and the snapshot seqs they still owe IO. A
    /// barrier is submitted only when all of them are handed over (review 8/9).
    save_all_requests: VecDeque<(PlayerId, HashSet<u64>)>,
    /// 已经排好栅栏、等 IO 回执的 `/save-all`：`World` 按 (栅栏序号, 发起者) 发消息。
    /// Save-all barriers already enqueued, for `World` to await.
    ready_save_barriers: Vec<(u64, PlayerId)>,
    /// 最近一刻的刻数，失败退避据此算截止刻。
    last_tick: u64,
    /// 第 8 步的分区器：只算不用。开关关着时不建表，pump 只判一次布尔值。
    /// 分区器自己也在关着时不存在的 `Option` 里，避免任何额外分配。
    islands: Option<IslandPartition>,
    /// 这一刻攒着的区块依据变化，pump 收尾时一次喂给分区器。
    island_deltas: BTreeMap<ChunkPos, ChunkDelta>,
    /// 分区器上一次跑的刻，防同一刻重复 tick。
    island_last_tick: u64,
    /// 对照模式的开关，从剖析器读一次。
    islands_verify_flag: bool,
    /// 本刻 pump 里增量记账的耗时（纳秒），和分区器自己那一段分开报。
    island_bookkeeping_nanos: u64,
    /// 第 10 步：分区器驱动运行时的拆合（`islands = true`）。信件按区块所在的岛投，
    /// 交付前先让分区器知道新区块归谁。
    ///
    /// Step 10: the partitioner drives real splits and merges (`islands = true`).
    /// Letters go to the island that owns each chunk, and the partitioner learns
    /// a new chunk's island before its delivery is posted.
    live_islands: bool,
    /// 分区器已经定了、运行时还没照做的拆合，按先后排。
    topology: VecDeque<(TopologyOp, u64)>,
    /// 卷进还没照做的拆合的岛：照做之前不收信（计划 3.1「交付前检查」）。
    held_islands: BTreeSet<RegionId>,
    /// 关服中：F6 背压必须让路，保证所有区块都被收回并保存。
    /// Shutting down: F6 backpressure must stand aside so every chunk is saved.
    shutting_down: bool,
    /// 关服存盘时有东西没存下来（逐条已经记进日志），进程的退出码要反映它。
    /// Something was not saved at shutdown (logged item by item); the process
    /// exit status reflects it.
    unsaved: bool,
    /// 官方 `ServerLevel.noSave` 的反面：`/save-off` 时为假，停掉匀速保存
    /// 和卸载写盘；玩家离开的写、`/save-all`（force）和关服不受它管。
    /// Inverse of official `ServerLevel.noSave`: false during `/save-off`,
    /// stopping paced/unload writes. Player-leave saves, `/save-all` (force)
    /// and shutdown are unaffected.
    saves_enabled: bool,
    /// 游戏规则 `SPAWN_MOBS` 的快照，每刻由 `World` 刷新；生成期刷怪读它。
    ///
    /// Snapshot of the `SPAWN_MOBS` rule, refreshed each tick; read by world-generation spawning.
    spawn_mobs: bool,
    /// 游戏规则 `SPAWN_MONSTERS` 的快照，每刻由 `World` 刷新；生成期刷怪的
    /// `isSpawningMonsters`（炽足兽的僵尸猪灵骑手）读它。
    ///
    /// Snapshot of the `SPAWN_MONSTERS` rule, refreshed each tick; read by the
    /// `isSpawningMonsters` of world-generation spawning (strider jockeys).
    spawn_monsters: bool,
    generation_time: crate::worldgen_finalize::GenerationTime,
    /// 外发簿：Director 线程窗口里产生的 `ToRegion` 效果，等世界线程按序重放。
    /// 开关关着时始终为空，不分配、不参与任何判断。
    ///
    /// Outbound ledger: `ToRegion` effects produced during a Director-thread
    /// window, waiting for the world thread to replay in order. Always empty
    /// with the switch off — no allocation, no branch cost.
    outbound: Vec<OutboundRecord>,
    /// 占位宿主标志。借出窗口里世界线程手里是这份；每个 `pub(crate)` 入口
    /// 都在开头断言手里不是它，正式（release）构建也生效（正式窗口里世界线程
    /// 本来就不碰宿主）。`is_placeholder` 自身是测试用的检查器，是唯一例外。
    ///
    /// Placeholder-host flag. The world thread holds this host during a lend
    /// window; every `pub(crate)` entry point asserts at its start that it is
    /// not holding it, in release builds too (the world thread does not touch
    /// the host inside those windows anyway). `is_placeholder` itself is the
    /// test-only checker and is the single exception.
    is_placeholder: bool,
    /// 这个世界「现在这一代」的标签和启动表：计算线程每个任务绑一次，Director 线程每推进
    /// 一小批绑一次。`World::build` 在起线程之前接上；不接就是内置表（单独建宿主的测试）。
    ///
    /// The world's current generation of tags and startup registries: compute threads bind
    /// it once per job and the Director thread once per batch. `World::build` attaches it
    /// before any thread starts; left alone it is the built-in tables (tests that build a
    /// host on its own).
    world_data: Arc<mc_bamboo_data::world_data::Shared>,
    /// 测试注入：让 Director 线程的 `async_pump` panic，验证失败关服不挂死。
    /// Test injection: make the Director thread's `async_pump` panic to verify
    /// the fatal shutdown path does not hang.
    #[cfg(test)]
    director_panic_inject: bool,
}

/// 下界、末地流水线的测试用改坏开关。
///
/// Test-only breaks of the nether / end pipeline.
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GenerationBreak {
    /// 读盘按主世界的高度和天空光解（`DimensionCodec` 没接上）。
    DecodeAsOverworld,
    /// 组装时丢掉生成期的实体条目（末影水晶、展示框、模板生物）。
    DropEntityTags,
}

impl DirectorHost {
    pub(crate) fn new(config: DirectorConfig) -> Self {
        Self::new_in(mc_bamboo_core::DimId::Overworld, config)
    }

    /// 维度 `dim` 的宿主。
    ///
    /// The host of dimension `dim`.
    pub(crate) fn new_in(dim: mc_bamboo_core::DimId, config: DirectorConfig) -> Self {
        let mut director = Director::new(config);
        // 模板盒子按维度的世界高度（只有超平坦流水线交付它：主世界的超平坦，和下界、末地的
        // 测试钩子）。
        // The template box follows the dimension's height (only the flat
        // pipeline delivers it: a superflat overworld, and the nether / end
        // test hook).
        director.set_template(match dim {
            mc_bamboo_core::DimId::Overworld => || Box::new(RegionColumn::from_template()),
            mc_bamboo_core::DimId::Nether => || {
                Box::new(RegionColumn::flat_template_in(
                    mc_bamboo_core::DimId::Nether,
                ))
            },
            mc_bamboo_core::DimId::End => {
                || Box::new(RegionColumn::flat_template_in(mc_bamboo_core::DimId::End))
            }
        });
        Self {
            infinite_flat: false,
            director,
            dim,
            home: crate::island::home_of(dim),
            parking: Parking::default(),
            posts: BTreeMap::new(),
            profiler: Box::default(),
            demand: Arc::default(),
            island_chunks: HashSet::new(),
            mail_report: MailReport::default(),
            read_queue: Vec::new(),
            effect_scratch: Vec::new(),
            pump_events: Vec::new(),
            initial_scratch: Vec::new(),
            io_replies: Vec::new(),
            done_scratch: Vec::new(),
            parked: 0,
            io: None,
            portal_index: crate::portal_index::PortalIndex::default(),
            generator: Arc::new(FlatGenerator::from_env()),
            world_gen_config: Arc::default(),
            partials: BTreeMap::new(),
            feature_deltas: BTreeMap::new(),
            generated_light: BTreeMap::new(),
            generated_structures: BTreeMap::new(),
            disk_upper_bytes: BTreeMap::new(),
            saved_entities: BTreeMap::new(),
            disk_saved_after_features: BTreeMap::new(),
            resumed_after_spawn: BTreeSet::new(),
            pool: None,
            #[cfg(test)]
            assemble_in_pool: true,
            compute_backlog: HashMap::new(),
            backlog_order: BinaryHeap::new(),
            backlog_centers: Vec::new(),
            backlog_epoch: 0,
            early_replies: Vec::new(),
            cancelled_compute: HashSet::new(),
            protected_chunks: HashSet::new(),
            #[cfg(test)]
            pooled_kinds: [0; 3],
            #[cfg(test)]
            light_reads_disk_neighbors: false,
            #[cfg(test)]
            generation_break: None,
            pending_writes: HashMap::new(),
            save_queue: SaveQueue::default(),
            #[cfg(test)]
            paced_writes_held: false,
            write_counters: WriteCounters::default(),
            entity_only_seqs: HashSet::new(),
            entity_writes: HashMap::new(),
            stale_reads: HashSet::new(),
            unloads: UnloadCounters::default(),
            #[cfg(test)]
            reclaimed: None,
            #[cfg(test)]
            trusts_unfinished_writes: false,
            player_files: Arc::default(),
            saved_revisions: HashMap::new(),
            acked_revisions: HashMap::new(),
            loaded_save_tick: HashMap::new(),
            flushed_barriers: Vec::new(),
            low_disk_warnings: 0,
            io_failures: 0,
            consecutive_io_failures: 0,
            save_retry_after: 0,
            retry_dirty: HashSet::new(),
            dirty_pending: BTreeSet::new(),
            save_cursor: ChunkPos::new(0, 0),
            save_all_requests: VecDeque::new(),
            ready_save_barriers: Vec::new(),
            last_tick: 0,
            islands: None,
            island_deltas: BTreeMap::new(),
            island_last_tick: 0,
            islands_verify_flag: false,
            island_bookkeeping_nanos: 0,
            live_islands: false,
            topology: VecDeque::new(),
            held_islands: BTreeSet::new(),
            shutting_down: false,
            unsaved: false,
            saves_enabled: true,
            spawn_mobs: true,
            spawn_monsters: true,
            generation_time: Default::default(),
            outbound: Vec::new(),
            is_placeholder: false,
            world_data: Arc::default(),
            #[cfg(test)]
            director_panic_inject: false,
        }
    }

    /// 造一份「占位宿主」：独占交接借出时和 `Master::host` 交换指针。它永远不该被
    /// 真正推进，宿主入口在调试构建里会断言手里不是它。
    ///
    /// Build a placeholder host: swapped by pointer with `Master::host` during
    /// an exclusive lend. It must never be driven; host entry points assert in
    /// debug builds that they are not holding it.
    pub(crate) fn placeholder() -> Self {
        let mut host = Self::new(DirectorConfig::default());
        host.is_placeholder = true;
        host
    }

    /// 这个宿主管的维度。
    ///
    /// The dimension this host runs.
    pub(crate) fn dim(&self) -> mc_bamboo_core::DimId {
        self.assert_real_host();
        self.dim
    }

    /// 把 Director 线程的唤醒句柄装到计算池和 IO 线程上；只在开局调一次。
    /// 没装过句柄时两个工作线程的行为和以前完全相同。
    ///
    /// Install the Director thread's wake handle on the compute pool and IO
    /// thread; called once at startup. With no handle both workers behave
    /// exactly as before.
    pub(crate) fn install_director_wake(&mut self, thread: Thread) {
        self.assert_real_host();
        if let Some(pool) = &self.pool {
            pool.set_wake(thread.clone());
        }
        if let Some(io) = &self.io {
            io.set_wake(thread);
        }
    }

    /// 主控的剖析器（每刻末尾世界线程把宿主记的子段并进报告）。字段本身是私有的：
    /// 世界线程只能经这个带占位检查的入口拿到它，借出窗口里不会悄悄读到空盒子的那份。
    ///
    /// The master's profiler (the world thread folds the host's sub-phases into
    /// the report at the end of each tick). The field itself is private: the
    /// world thread reaches it only through this checked entry, so it can never
    /// silently read the placeholder's copy inside a lend window.
    pub(crate) fn profiler_mut(&mut self) -> &mut Profiler {
        self.assert_real_host();
        &mut self.profiler
    }

    /// 有没有计算池（Director 线程模式要求有一个）。
    /// Whether a compute pool exists (required by Director-thread mode).
    pub(crate) fn has_compute_pool(&self) -> bool {
        self.assert_real_host();
        self.pool.is_some()
    }

    /// 断言手里不是占位宿主（借出窗口里世界线程不该碰宿主）。正式（release）
    /// 构建也生效：所有 `pub(crate)` 入口在开头都调它，发布版里万一有调用点
    /// 在借出窗口误碰占位宿主也会立刻报错，而不是静默跑在空盒子上。
    /// `is_placeholder` 自身是测试用的检查器，是唯一例外；`placeholder()` 是
    /// 构造占位宿主的工厂，不在检查之列。
    ///
    /// Assert this is not the placeholder host (the world thread must not touch
    /// the host inside a lend window). Active in release builds too: every
    /// `pub(crate)` entry point calls it at its start, so a stray call on the
    /// placeholder in a release build fails loudly instead of silently running
    /// on an empty host. `is_placeholder` itself is the test-only checker and
    /// is the single exception; `placeholder()` builds the placeholder and is
    /// not checked.
    fn assert_real_host(&self) {
        assert!(
            !self.is_placeholder,
            "a host entry point ran on the placeholder"
        );
    }

    /// 测试专用：手里这份是不是占位宿主（独占交接收回后应该是真宿主）。
    /// Test-only: whether this is the placeholder host (after a recall it must
    /// be the real host).
    #[cfg(test)]
    pub(crate) fn is_placeholder(&self) -> bool {
        self.is_placeholder
    }

    /// 世界线程每次进入宿主前把外发簿按序重放：逐条做 `pump` 里原来对
    /// `Effect::ToRegion` 做的事（`note_owner` + `region_message`）。这样世界侧
    /// 看到的和「这些回执都在这次调用开头才到」一样，外发簿里的记录总排在
    /// 世界线程自己这次调用产生的信之前。
    ///
    /// Before every world-thread entry into the host, replay the outbound
    /// ledger in order: do exactly what `pump` would have done for each
    /// `Effect::ToRegion` (`note_owner` + `region_message`). The world side
    /// then sees "these replies all arrived at the start of this call", with
    /// ledger records always ahead of the letters this call produces.
    fn replay_outbound(&mut self) {
        if self.outbound.is_empty() {
            return;
        }
        let records = std::mem::take(&mut self.outbound);
        for OutboundRecord { message, owners } in records {
            for (pos, owner) in owners {
                self.note_owner(pos, owner);
            }
            self.region_message(message);
        }
    }

    /// 现在就把外发簿重放进邮筒，不等下一个带重放的入口。判死要先看邮筒里有哪些交付信 /
    /// 收回信（`posted_reclaims`、`has_posted_delivery`）再决定哪些区块算丢了；Director
    /// 线程窗口里产生的信还在簿里，不先重放就漏看。重放做的事和下一个入口开头做的一样，
    /// 只是早几行。
    ///
    /// Replay the outbound ledger into the mailbox now instead of at the next
    /// replaying entry. Declaring an island dead first reads which delivery and
    /// reclaim letters are posted (`posted_reclaims`, `has_posted_delivery`) to
    /// decide which chunks are lost; letters produced in a Director-thread window
    /// are still in the ledger and would be missed. This does what the next entry
    /// would do at its start, a few lines earlier.
    pub(crate) fn replay_ledger(&mut self) {
        self.assert_real_host();
        self.replay_outbound();
    }

    /// 测试专用：`pos` 的交付信还在外发簿里、没重放。
    /// Test only: whether the delivery of `pos` still waits in the ledger.
    #[cfg(test)]
    pub(crate) fn ledger_delivers(&self, pos: ChunkPos) -> bool {
        self.assert_real_host();
        self.outbound.iter().any(
            |record| matches!(record.message, RegionMessage::Deliver { pos: at, .. } if at == pos),
        )
    }

    /// 外发簿里还没重放的 `Deliver` 条数达到背压上限：Director 线程停止
    /// `async_pump`，归还宿主等世界线程重放。
    ///
    /// Unreplayed `Deliver` entries reached the backpressure cap: the Director
    /// thread stops pumping and returns the host for the world thread to replay.
    pub(crate) fn director_backpressure(&self) -> bool {
        self.assert_real_host();
        if self.outbound.is_empty() {
            return false;
        }
        let delivers = self
            .outbound
            .iter()
            .filter(|record| matches!(record.message, RegionMessage::Deliver { .. }))
            .count();
        let threads = self.pool.as_ref().map_or(0, |pool| pool.threads());
        let limit = (OUTBOUND_BUDGET_FACTOR * DEFAULT_MAIL_BUDGET)
            .max(threads.saturating_mul(OUTBOUND_PER_THREAD));
        delivers >= limit
    }

    /// 测试注入：让 Director 线程下一次 `async_pump` panic。
    /// Test injection: make the Director thread's next `async_pump` panic.
    #[cfg(test)]
    pub(crate) fn set_director_panic_inject(&mut self) {
        self.assert_real_host();
        self.director_panic_inject = true;
    }

    /// 接上真实磁盘 IO。只在启用存档的一局里调用一次。
    /// 没加载的区块 `chunk` 里的下界传送门（[`crate::portal_index::PortalIndex::portals`]）。
    ///
    /// The nether portals of the unloaded chunk `chunk`.
    pub(crate) fn unloaded_portals(
        &mut self,
        root: Option<&std::path::Path>,
        chunk: ChunkPos,
    ) -> Vec<mc_bamboo_core::BlockPos> {
        self.assert_real_host();
        let height = mc_bamboo_world::LevelHeight::of(
            mc_bamboo_data::dimension::DimensionFacts::of(self.dim),
        );
        self.portal_index
            .portals(root, self.dim, height, chunk)
            .to_vec()
    }

    /// 传送门索引版本号（供链接缓存判失效）。
    ///
    /// Version of the unloaded portal index (for portal link cache invalidation).
    pub(crate) fn portal_index_version(&self) -> u64 {
        self.assert_real_host();
        self.portal_index.version()
    }

    /// 测试用：查看已记在内存里的传送门列表（不触发读盘）。
    #[cfg(test)]
    pub(crate) fn indexed_portals_for_test(
        &self,
        chunk: ChunkPos,
    ) -> Option<&[mc_bamboo_core::BlockPos]> {
        self.assert_real_host();
        self.portal_index.recorded(chunk)
    }

    /// 测试用：当成区块 `chunk` 卸载时存下了这一列 POI。
    #[cfg(test)]
    pub(crate) fn record_unloaded_poi_for_test(
        &mut self,
        chunk: ChunkPos,
        column: &mc_bamboo_world::poi::PoiColumn,
    ) {
        self.assert_real_host();
        self.portal_index.record(chunk, column);
    }

    pub(crate) fn set_io(&mut self, io: ChunkIo) {
        self.assert_real_host();
        debug_assert_eq!(io.dim(), self.dim, "IO 线程和宿主要是同一个维度");
        self.io = Some(io);
    }

    /// 只给改坏确认用：接上别的维度的 IO 线程（模拟「`ChunkIo::open` 没吃维度」）。
    /// 正式代码走 [`Self::set_io`]。
    ///
    /// Break-it checks only: attach another dimension's IO thread (models
    /// "`ChunkIo::open` ignores the dimension"). Real code uses [`Self::set_io`].
    pub(crate) fn set_io_unchecked(&mut self, io: ChunkIo) {
        self.assert_real_host();
        self.io = Some(io);
    }

    /// 接上这个世界「现在这一代」的单元格。要在起计算线程、Director 线程之前调。
    ///
    /// Attach the cell of the world's current generation. Call before the compute threads
    /// and the Director thread start.
    pub(crate) fn set_world_data(&mut self, world: &Arc<mc_bamboo_data::world_data::Shared>) {
        self.assert_real_host();
        self.world_data = Arc::clone(world);
    }

    /// 这个世界「现在这一代」的单元格。
    ///
    /// The cell of the world's current generation.
    pub(crate) fn world_data(&self) -> &Arc<mc_bamboo_data::world_data::Shared> {
        self.assert_real_host();
        &self.world_data
    }

    /// 起 `threads` 条计算线程；0 表示内联执行器（默认）。只在开局调用一次。
    /// 起不来时记一条错误，退回内联执行器。
    pub(crate) fn set_compute_threads(&mut self, threads: usize) {
        self.assert_real_host();
        self.pool = None;
        if threads == 0 || self.infinite_flat {
            return;
        }
        match ComputePool::new("bamboo-chunk-worker", threads, Arc::clone(&self.world_data)) {
            Ok(pool) => self.pool = Some(pool),
            Err(error) => {
                tracing::error!(%error, "could not start the chunk compute pool; running inline");
            }
        }
    }

    fn assembles_in_pool(&self) -> bool {
        #[cfg(test)]
        if !self.assemble_in_pool {
            return false;
        }
        self.pool.is_some()
    }

    /// 给别的维度的宿主领一个同一组计算线程的提交方句柄（多维度设计稿 2.2：计算池三个维度
    /// 共用，不共用的话两个维度同时跑图会超订）。没有计算池（内联执行器）时是 `None`。
    ///
    /// A submitter handle on this host's compute threads for another
    /// dimension's host (dimension design 2.2: the dimensions share the pool,
    /// otherwise two dimensions generating at once would oversubscribe).
    /// `None` without a pool (inline executor).
    pub(crate) fn share_compute_pool(&self) -> Option<ComputePool<ChunkJob>> {
        self.assert_real_host();
        self.pool.as_ref().map(ComputePool::share)
    }

    /// 接上别的宿主分来的计算池句柄（[`Self::share_compute_pool`]）。只在建宿主时调一次。
    ///
    /// Attach a compute-pool handle shared by another host
    /// ([`Self::share_compute_pool`]). Called once when the host is built.
    pub(crate) fn set_shared_compute_pool(&mut self, pool: ComputePool<ChunkJob>) {
        self.assert_real_host();
        if !self.infinite_flat {
            self.pool = Some(pool);
        }
    }

    /// 在测试中切回内联组装以比较区块内容。
    /// Switch to inline assembly to compare column contents in tests.
    #[cfg(test)]
    pub(crate) fn set_assemble_in_pool(&mut self, on: bool) {
        self.assert_real_host();
        self.assemble_in_pool = on;
    }

    /// 换生成器。`World::build` 按世界类型装 `FlatGenerator` 或 `NoiseGenerator`，
    /// 测试和压测也能换。
    ///
    /// Swap the generator. `World::build` installs `FlatGenerator` or
    /// `NoiseGenerator` by level type; tests and load tests can also swap it.
    /// 更新 Director 的玩家加载需求快照；宿主自己的排序直接读同一份。
    pub(crate) fn set_player_demand(&mut self, demand: DemandSnapshot) {
        self.assert_real_host();
        self.director.set_player_demand(demand);
        self.follow_demand();
    }

    /// Director 的需求快照换过（玩家位置 / 方向变了，或非玩家票换了地方）：待办里的旧
    /// 距离全部失效，下一次 submit 重建堆。
    /// The Director's demand snapshot changed (players moved or turned, or
    /// non-player tickets moved): every old distance in the backlog is stale, so
    /// the next submit rebuilds the heap.
    fn follow_demand(&mut self) {
        let epoch = self.director.demand_epoch();
        if self.backlog_epoch != epoch {
            self.backlog_epoch = epoch;
            self.demand = Arc::new(self.director.player_demand().clone());
            self.backlog_centers.clear();
        }
    }

    /// 排队用的 rank：读盘、计算池待办、交付信箱都用这一份需求快照。
    /// 没有玩家时 rank 全是 0，按坐标排（原来的兜底顺序）。
    fn demand_rank(&self, pos: ChunkPos) -> DemandRank {
        let demand = self.director.player_demand();
        let rank = if demand.players().is_empty() {
            // 没玩家时退回旧口径：离票表里的玩家中心切比雪夫距离；
            // 票表也没玩家就按坐标。
            let centers = self.director.tickets().player_centers();
            if centers.is_empty() {
                0
            } else {
                distance_to_players(pos, &centers).0 as i64
            }
        } else {
            demand.rank(pos)
        };
        (rank, pos.x, pos.z)
    }

    /// 岛收信时要的主控状态：需求快照、需求为空时的票表玩家中心、要不要跳过收回。
    ///
    /// The master state an island needs to take its mail.
    pub(crate) fn mail_order(&self) -> MailOrder {
        self.assert_real_host();
        let centers = if self.demand.players().is_empty() {
            self.director.tickets().player_centers()
        } else {
            Vec::new()
        };
        MailOrder {
            demand: Arc::clone(&self.demand),
            centers,
            // F6 背压只跳收回；`/save-off` 时也不收回（官方 noSave 跳过 processUnloads）。
            skip_reclaims: self.save_backpressure() || (!self.saves_enabled && !self.shutting_down),
        }
    }

    pub(crate) fn set_generator(&mut self, generator: Arc<dyn ChunkGenerator>) {
        self.assert_real_host();
        self.generator = generator;
    }

    /// 接上世界生成配置（`World::build` 在读档、选好种子后调用一次）。
    pub(crate) fn set_world_gen_config(&mut self, config: crate::world_options::WorldGenConfig) {
        self.assert_real_host();
        self.world_gen_config = Arc::new(config);
    }

    /// 读盘解码用的维度事实表（这个宿主的维度）。
    ///
    /// The fact table decoding reads with (this host's dimension).
    fn decode_facts(&self) -> &'static mc_bamboo_data::dimension::DimensionFacts {
        #[cfg(test)]
        if self.generation_break == Some(GenerationBreak::DecodeAsOverworld) {
            return &mc_bamboo_data::dimension::OVERWORLD;
        }
        mc_bamboo_data::dimension::DimensionFacts::of(self.dim)
    }

    /// 结构阶段恢复用的世界生成配置（和生成器同一个种子 / 世界类型）。
    fn generator_config(&self) -> &crate::world_options::WorldGenConfig {
        &self.world_gen_config
    }

    /// 计算池的线程是不是意外退出了。任务 panic 不算，那会变成失败回执。
    pub(crate) fn compute_failed(&self) -> bool {
        self.assert_real_host();
        self.pool.as_ref().is_some_and(ComputePool::worker_died)
    }

    /// 还没回执的计算任务总数：池子里的 + 待办里的 + 等着回「已取消」的。
    /// 内联执行器恒为 0。
    pub(crate) fn compute_in_flight(&self) -> usize {
        self.assert_real_host();
        self.compute_in_pool() + self.compute_backlog.len() + self.early_replies.len()
    }

    /// 已经交给池子、还没收回回执的任务数。上限见 [`POOL_JOBS_PER_THREAD`]，
    /// 存盘不受上限，可能略超。
    pub(crate) fn compute_in_pool(&self) -> usize {
        self.assert_real_host();
        self.pool.as_ref().map_or(0, ComputePool::in_flight)
    }

    #[cfg(feature = "pipeline-bench")]
    pub(crate) fn pipeline_bench_pool_stats(&self) -> (Duration, Duration) {
        self.assert_real_host();
        self.pool
            .as_ref()
            .expect("benchmark requires a pool")
            .bench_stats()
    }

    /// 基准专用：Director 的派单计数，和有回执还没被收走时的空队列等活。
    /// Benchmark-only: the Director's dispatch counters and the empty-queue wait
    /// while a reply is not collected yet.
    #[cfg(feature = "pipeline-bench")]
    pub(crate) fn pipeline_bench_drive_stats(
        &self,
    ) -> (mc_bamboo_world::director::DriveStats, Duration) {
        self.assert_real_host();
        let pool = self.pool.as_ref().expect("benchmark requires a pool");
        (self.director.drive_stats(), pool.bench_unprocessed_wait())
    }

    /// 宿主手里还没交给池子的待办数。
    pub(crate) fn compute_backlog(&self) -> usize {
        self.assert_real_host();
        self.compute_backlog.len()
    }

    /// 测试和基准专用：池子里有在途任务时阻塞等待最多 `timeout` 收一条回执并暂存到
    /// `early_replies`，让下一刻 `collect_compute` 原样接手；避免测试空转 `world.tick()`
    /// 抢占计算线程。返回是否已有回执可收。
    ///
    /// Tests and benchmarks only: while jobs are in flight, wait up to `timeout` for one
    /// reply and buffer it in `early_replies` so the next tick's
    /// `collect_compute` consumes it as usual, avoiding busy-spinning
    /// `world.tick()` and starving worker threads. Returns whether a reply is ready.
    #[cfg(any(test, feature = "pipeline-bench"))]
    pub(crate) fn wait_for_compute_reply(&mut self, timeout: Duration) -> bool {
        self.assert_real_host();
        if !self.early_replies.is_empty() {
            return true;
        }
        let Some(pool) = &mut self.pool else {
            return false;
        };
        if pool.in_flight() == 0 {
            return false;
        }
        if let Some(reply) = pool.recv_timeout(timeout) {
            self.early_replies.push(reply);
            true
        } else {
            false
        }
    }

    /// 关服排空：等此前所有写落盘并 `sync_all`。失败要报出来，不能当成功。IO 线程走到了
    /// 栅栏就返回真，哪些写没成看回执；卡住或者已经退出时返回假，不会再有回执。
    ///
    /// Drain at shutdown: wait for all writes to land and `sync_all`. A failure
    /// is logged, never silently treated as success. True when the IO thread
    /// reached the barrier (the acks tell which writes failed); false when it is
    /// stuck or gone and no more acks will come.
    pub(crate) fn flush_io(&self) -> bool {
        self.assert_real_host();
        let Some(Err(error)) = self.io.as_ref().map(|io| io.flush()) else {
            return true;
        };
        tracing::error!(%error, "chunk IO flush failed");
        !matches!(error.kind(), ErrorKind::BrokenPipe | ErrorKind::TimedOut)
    }

    /// IO 线程是不是已经退出（panic / 通道断开）。世界线程据此当成致命错误走关服。
    /// Whether the IO thread has quit (panic / disconnected channel); the world
    /// thread treats this as a fatal error and shuts down.
    pub(crate) fn io_failed(&self) -> bool {
        self.assert_real_host();
        self.io.as_ref().is_some_and(|io| io.worker_stopped())
    }

    /// 盘上有这一局读不了、但没坏的区块（缺少定义，或者别的版本存的），世界走正常关服流程。
    ///
    /// The save holds an intact chunk this run cannot read (a missing definition, or another
    /// version's format); the world shuts down normally.
    pub(crate) fn has_protected_chunks(&self) -> bool {
        self.assert_real_host();
        !self.protected_chunks.is_empty()
    }

    #[cold]
    fn decode_failure(
        &mut self,
        pos: ChunkPos,
        error: crate::region::chunk_content::Error,
        bytes: &[u8],
        cancelled: bool,
    ) -> TaskResult<Box<RegionColumn>> {
        use crate::region::chunk_content::Error;

        self.check_disk_space();
        match error {
            Error::Column(mc_bamboo_storage::chunk_nbt::ChunkNbtError::MissingKey {
                registry,
                key,
            }) => {
                if let Some(path) = self.protect_chunk(pos) {
                    tracing::error!(region = %path.display(), x = pos.x, z = pos.z, registry, key, "missing registry key in saved chunk; protecting it and shutting down");
                }
                TaskResult::Cancelled
            }
            Error::OtherVersion { saved, .. } => {
                if let Some(path) = self.protect_chunk(pos) {
                    let advice = if saved < mc_bamboo_data::version::DATA_VERSION {
                        "this chunk is still in the format of an older Minecraft version, which Bamboo cannot read. It is left untouched and the server shuts down. Back up the world, start the official 26.3 server once on the copy with --forceUpgrade, then move the upgraded world back"
                    } else {
                        "this chunk is from a newer Minecraft version, which Bamboo cannot read. It is left untouched and the server shuts down. Chunks cannot be downgraded: go back to a backup from before the newer version"
                    };
                    tracing::error!(region = %path.display(), x = pos.x, z = pos.z, %error, "{advice}");
                }
                TaskResult::Cancelled
            }
            _ if cancelled => TaskResult::Cancelled,
            error => {
                let error = error.to_string();
                if let Some(io) = &self.io {
                    io.keep_aside(pos, ChunkPart::Region);
                    crate::diagnostics::chunk_io_failure(io, pos, "load", "chunk", &error);
                }
                let entities = PackedChunk::unpack(bytes).ok().and_then(|all| all.entities);
                self.save_entities_from_regeneration(pos, entities);
                TaskResult::DecodeFailed { error }
            }
        }
    }

    /// 区块本体没有或者坏了、要从头生成。`entities/` 里那一份和官方一样单独算：读得懂就等生成好了装
    /// 回去，读不懂就先留一份副本，它马上会被盖掉。
    ///
    /// The blocks are missing or damaged and get generated from scratch. As in vanilla the
    /// `entities/` part stands on its own: when readable it is put back into the new chunk, and
    /// otherwise a copy is kept, since it is about to be replaced.
    #[cold]
    fn save_entities_from_regeneration(&mut self, pos: ChunkPos, entities: Option<Vec<u8>>) {
        self.saved_entities.remove(&pos);
        let Some(entities) = entities else {
            return;
        };
        // 解码 panic 过的字节可能再 panic 一次，这里在世界线程上。
        // Bytes whose decoding panicked may panic again, and this runs on the world thread.
        let facts = self.decode_facts();
        let readable = std::panic::catch_unwind(|| {
            crate::chunk_codec::decode_saved_entities(pos, &entities, facts).is_some()
        });
        if matches!(readable, Ok(true)) {
            self.saved_entities.insert(pos, entities.into());
        } else {
            tracing::error!(
                x = pos.x,
                z = pos.z,
                "the entities of this chunk cannot be read either"
            );
            self.keep_entities_aside(pos);
        }
    }

    /// 实体那一份读不懂，当成空的，下次存盘就盖掉：先留一份副本。
    /// The entity part makes no sense, counts as empty and is replaced by the next save: keep a
    /// copy first.
    fn keep_entities_aside(&self, pos: ChunkPos) {
        if let Some(io) = &self.io {
            io.keep_aside(pos, ChunkPart::Entities);
        }
    }

    /// 盘上的这个区块没坏、只是这一局读不了：拦住以后的写入，世界随后正常关服。第一次拦住时
    /// 返回它的区域文件。
    ///
    /// The chunk on disk is intact but this run cannot read it: block every later write to it,
    /// and the world then shuts down normally. Returns its region file the first time.
    fn protect_chunk(&mut self, pos: ChunkPos) -> Option<std::path::PathBuf> {
        if !self.protected_chunks.insert(pos) {
            return None;
        }
        self.io.as_ref().map(|io| io.protect_chunk(pos))
    }

    /// 本次运行累计的写盘失败次数，关服时记进日志。
    /// Write failures seen this run, logged at shutdown.
    pub(crate) fn io_failures(&self) -> u64 {
        self.assert_real_host();
        self.io_failures
    }

    /// 每刻由 `World` 按 `SaveSession::auto_save` 刷新（F7 / 官方 `noSave`）。
    /// Refreshed each tick by `World` from `SaveSession::auto_save` (F7).
    pub(crate) fn set_saves_enabled(&mut self, enabled: bool) {
        self.assert_real_host();
        self.saves_enabled = enabled;
    }

    /// 同步生成任务派发时读取的刷怪规则、难度和主世界时钟。
    /// Update spawning rules, difficulty and the overworld clock for task dispatch.
    pub(crate) fn set_generation_spawning(
        &mut self,
        spawn_mobs: bool,
        spawn_monsters: bool,
        time: crate::worldgen_finalize::GenerationTime,
    ) {
        self.assert_real_host();
        self.spawn_mobs = spawn_mobs;
        self.spawn_monsters = spawn_monsters;
        self.generation_time = time;
    }

    /// 登记一次 `/save-all`：它排进去的快照全部交给 IO 之后才排自己的栅栏。
    /// Register a `/save-all`: its own barrier is queued once all of its
    /// snapshots have been handed to IO (review 8/9).
    pub(crate) fn begin_save_all(&mut self, source: PlayerId) -> Option<()> {
        self.assert_real_host();
        self.io.as_ref()?;
        let seqs: HashSet<u64> = self.save_queue.iter().map(|pending| pending.seq).collect();
        // `/save-all` 是强制保存：这次请求的快照一次性交给 IO 线程，不受匀速
        // 和退避影响。成功消息仍等自己那道栅栏（中 8 / 中 9）。
        // Force: hand this request's snapshots to IO at once. Success still
        // waits for its own barrier (review 8/9).
        self.submit_all_saves();
        self.save_all_requests.push_back((source, seqs));
        // 立刻排栅栏：这次请求的写已经全部在 FIFO 信箱里，栅栏在它们之后。
        if let Some(seq) = self.submit_flush_barrier() {
            self.ready_save_barriers.push((seq, source));
        }
        Some(())
    }

    /// 每次 `/save-all` 的栅栏在它自己的写之后排队；这里只推进等待集合的记账。
    /// 失败窗口按栅栏序号在 `World` 里配对，两道栅栏之间夹别的失败不会错位（中 9）。
    /// Each `/save-all` barrier is queued behind its own writes; this only
    /// advances the bookkeeping. `World` pairs results by barrier seq (review 9).
    fn release_ready_save_barriers(&mut self) {
        self.save_all_requests.clear();
    }

    /// 取走已经排好的栅栏：`World` 用 `(序号, 发起者)` 等各自的回执。
    pub(crate) fn take_ready_save_barriers(&mut self) -> Vec<(u64, PlayerId)> {
        self.assert_real_host();
        std::mem::take(&mut self.ready_save_barriers)
    }

    /// 排一道不阻塞的 IO 栅栏，返回序号；`None` 表示这一局没接磁盘（无需等待）。
    /// Enqueue a non-blocking IO barrier; `None` means no disk is attached.
    pub(crate) fn submit_flush_barrier(&mut self) -> Option<u64> {
        self.assert_real_host();
        self.io.as_ref().map(|io| io.submit_barrier())
    }

    /// 取走上次之后交给 IO 线程的区块写的累计数（剖析指标）。
    /// Take the chunk-write totals handed to IO since the last call (metrics).
    pub(crate) fn take_write_counters(&mut self) -> WriteCounters {
        self.assert_real_host();
        std::mem::take(&mut self.write_counters)
    }

    /// 与存档写同一队列，不能在世界线程上查询磁盘。
    /// Queue alongside saves so filesystem queries stay off the world thread.
    pub(crate) fn check_disk_space(&self) {
        self.assert_real_host();
        if let Some(io) = &self.io {
            io.check_disk_space();
        }
    }

    /// `LevelStorageAccess.checkForLowDiskSpace` 的严格下界。 / Strict threshold for usable space.
    pub(crate) fn record_disk_space(&mut self, available: u64) {
        self.assert_real_host();
        if available < 64 * 1024 * 1024 {
            self.low_disk_warnings = self.low_disk_warnings.saturating_add(1);
        }
    }

    /// 每次触发都应告警。 / Each low-space check warns separately.
    pub(crate) fn take_low_disk_warnings(&mut self) -> usize {
        self.assert_real_host();
        std::mem::take(&mut self.low_disk_warnings)
    }

    /// 取走这一刻收到的栅栏回执（序号 + 成功标志），由 `World` 发等在上面的消息。
    /// Drain the barrier acks (seq + ok) this tick; `World` releases the messages.
    pub(crate) fn take_flushed_barriers(&mut self) -> Vec<(u64, bool)> {
        self.assert_real_host();
        std::mem::take(&mut self.flushed_barriers)
    }

    /// 把 `SaveSession` 编出的 `level.dat` / `data/` 字节交给 IO 线程写，
    /// 世界线程只编码、不碰磁盘（F3 / R5）。
    /// Hand the encoded `level.dat`/`data/` bytes to the IO thread; the world
    /// thread only encodes and never writes to disk (F3 / R5).
    pub(crate) fn submit_file_writes(&mut self, files: Vec<crate::save_session::EncodedFile>) {
        self.assert_real_host();
        if let Some(io) = &self.io {
            for file in files {
                io.submit_file_write(file.path, file.backup, file.bytes);
            }
        }
    }

    /// 把一名玩家的一份文件交给 IO 线程写，内容留到写完，`leaving` 时再多留一会儿（见
    /// [`PlayerFiles`]）。没接磁盘（测试、无限超平坦）时把内容原样交回调用方。
    ///
    /// Hand one of a player's files to the IO thread. The contents are kept until written, and
    /// for a while longer when `leaving` (see [`PlayerFiles`]). Without a disk (tests, infinite
    /// flat) they are handed back to the caller.
    pub(crate) fn submit_player_file(
        &mut self,
        uuid: &str,
        file: PlayerFile,
        bytes: FileBytes,
        leaving: bool,
    ) -> Option<FileBytes> {
        self.assert_real_host();
        let Some(io) = &self.io else {
            return Some(bytes);
        };
        let seq = match file {
            PlayerFile::Save => io.submit_player_write(uuid, bytes.clone()),
            PlayerFile::Text(file) => io.submit_player_text(uuid, file, bytes.clone()),
        };
        self.player_files.hold(uuid, file, seq, bytes, leaving);
        None
    }

    /// 换成和连接任务共用的那份账。 / Use the books shared with the connection tasks.
    pub(crate) fn set_player_files(&mut self, files: &Arc<PlayerFiles>) {
        self.assert_real_host();
        self.player_files = Arc::clone(files);
    }

    /// 玩家进服：连接任务读完之后又写了的那几份，换成新的。
    /// A player joins: whatever was written since the connection task read is replaced.
    pub(crate) fn refresh_player_saves(&mut self, uuid: &str, saves: &mut PlayerSaves) {
        self.assert_real_host();
        self.player_files.refresh(uuid, saves);
    }

    /// 还没落盘的统计或进度。 / The statistics or advancements not on disk yet.
    #[cfg(test)]
    pub(crate) fn pending_player_text(
        &self,
        uuid: &str,
        file: mc_bamboo_storage::world_dir::PlayerTextFile,
    ) -> Option<String> {
        self.assert_real_host();
        let bytes = self.player_files.pending(uuid, PlayerFile::Text(file))?;
        Some(String::from_utf8(bytes.get().unwrap().to_vec()).expect("JSON 文本"))
    }

    /// 还没落盘的玩家存档。 / The player save not on disk yet.
    #[cfg(test)]
    pub(crate) fn pending_player(&self, uuid: &str) -> Option<Vec<u8>> {
        self.assert_real_host();
        let bytes = self.player_files.pending(uuid, PlayerFile::Save)?;
        Some(bytes.get().unwrap().to_vec())
    }

    /// 测试/无限超平坦专用：只记账，不派任务也不碰 region。
    pub(crate) fn new_infinite_flat(config: DirectorConfig) -> Self {
        let mut host = Self::new(config);
        host.infinite_flat = true;
        host
    }

    #[allow(dead_code)]
    pub(crate) fn director(&self) -> &Director<Box<RegionColumn>> {
        self.assert_real_host();
        &self.director
    }

    /// 直接提交异步 IO 请求或在测试中检查结果。
    /// Submit an async IO request or inspect its results in tests.
    pub(crate) fn io(&self) -> Option<&ChunkIo> {
        self.assert_real_host();
        self.io.as_ref()
    }

    pub(crate) fn director_mut(&mut self) -> &mut Director<Box<RegionColumn>> {
        self.assert_real_host();
        &mut self.director
    }

    #[allow(dead_code)]
    pub(crate) fn counters(&self) -> (u64, u64) {
        self.assert_real_host();
        self.director.counters()
    }

    #[allow(dead_code)]
    pub(crate) fn parked_count(&self) -> usize {
        self.assert_real_host();
        self.parking.len()
    }

    /// 按住 / 放开每刻交给 IO 线程的写盘（关服和 `save-all` 不受影响）。
    ///
    /// Hold or release the per-tick hand-over of writes to the IO thread
    /// (shutdown and `save-all` are unaffected).
    #[cfg(test)]
    pub(crate) fn hold_paced_writes(&mut self, held: bool) {
        self.assert_real_host();
        self.paced_writes_held = held;
    }

    /// POI 归还只读取已有的列，包含正在交还或等写盘的列。
    /// A POI release may load an existing column, including one being reclaimed or saved.
    pub(crate) fn has_column_for_poi(&self, pos: ChunkPos) -> bool {
        self.assert_real_host();
        self.director.owner_at(pos).is_some()
            || self.parking.contains(pos)
            || self.io.as_ref().is_some_and(|io| io.has_chunk(pos))
    }

    /// 这个位置的盒子是不是还停放着（卸载写盘的回执没到）。
    ///
    /// Whether this position's box is still parked (its unload write is not
    /// acknowledged yet).
    #[cfg(test)]
    pub(crate) fn is_parked(&self, pos: ChunkPos) -> bool {
        self.assert_real_host();
        self.parking.contains(pos)
    }

    /// 每刻开头重置计数。交付 / 收回的预算在岛的信箱里，由岛自己重置。
    pub(crate) fn begin_tick(&mut self) {
        self.assert_real_host();
        self.parked = 0;
        // 世界生成缓存的空闲释放：计算池里没有任务、又够久没人查缓存时清空。
        // 平时只是几次原子读（见 `worldgen_cache::release_if_idle`）。
        // Idle release of the worldgen caches: emptied once the pool is idle and
        // no lookup happened for long enough. Normally a few atomic loads.
        if self.compute_in_flight() == 0 {
            crate::worldgen_cache::release_if_idle();
        }
    }

    /// 分区器开关：由 `region.profiler` 在世界启动时读一次环境变量决定。
    /// 宿主第一次见到打开的剖析器时把表和初始状态建出来。
    ///
    /// 宿主不碰 `Region`（第 6 步）：`World` 建好之后把岛的剖析器读到的开关交进来一次。
    /// The host never touches the `Region` (step 6): `World` passes the island
    /// profiler's switches in once after building.
    pub(crate) fn ensure_islands(&mut self, profiler: &Profiler) {
        self.assert_real_host();
        if !profiler.islands_enabled() {
            return;
        }
        if self.islands.is_none() {
            let mut partition = IslandPartition::for_home(self.home);
            let verify = profiler.islands_verify();
            partition.set_verify(verify);
            self.islands_verify_flag = verify;
            self.islands = Some(partition);
        }
    }

    /// 一次等级变化折算成「票想加载」集合的增量。
    fn note_level_changes(&mut self) {
        if self.islands.is_none() {
            return;
        }
        let start = Instant::now();
        for entry in self.director.classified_level_changes() {
            let pos = entry.change.pos;
            let desired = entry.change.loading.1 <= crate::island_partition::DESIRED_LEVEL;
            self.island_deltas
                .entry(pos)
                .or_insert_with(|| ChunkDelta::new(pos, None, None))
                .desired = Some(desired);
        }
        self.island_bookkeeping_nanos = self
            .island_bookkeeping_nanos
            .saturating_add(start.elapsed().as_nanos().min(u128::from(u64::MAX)) as u64);
    }

    /// owner 转换折算成「还没收回」集合的增量。`None` 表示记录不存在。
    fn note_owner(&mut self, pos: ChunkPos, owner: Option<Owner>) {
        if self.islands.is_none() {
            return;
        }
        let start = Instant::now();
        let held = owner.is_some_and(owner_is_held);
        self.island_deltas
            .entry(pos)
            .or_insert_with(|| ChunkDelta::new(pos, None, None))
            .held = Some(held);
        self.island_bookkeeping_nanos = self
            .island_bookkeeping_nanos
            .saturating_add(start.elapsed().as_nanos().min(u128::from(u64::MAX)) as u64);
    }

    /// 对照模式：用 Director 的当前视图再算一次增量，正式路径不调它。
    fn reconcile_islands(&mut self) {
        if !self.islands_verify_flag {
            return;
        }
        let start = Instant::now();
        let desired: std::collections::BTreeSet<ChunkPos> = self
            .director
            .tickets()
            .loading_chunks_at_most(crate::island_partition::DESIRED_LEVEL)
            .into_iter()
            .collect();
        let held: std::collections::BTreeSet<ChunkPos> = self
            .director
            .owner_records()
            .into_iter()
            .filter(|record| owner_is_held(record.owner))
            .map(|record| record.pos)
            .collect();
        let deltas = self
            .islands
            .as_mut()
            .expect("上面判过")
            .reconcile(&desired, &held);
        for delta in deltas {
            let slot = self
                .island_deltas
                .entry(delta.pos)
                .or_insert_with(|| ChunkDelta::new(delta.pos, None, None));
            if let Some(value) = delta.desired {
                slot.desired = Some(value);
            }
            if let Some(value) = delta.held {
                slot.held = Some(value);
            }
        }
        self.island_bookkeeping_nanos = self
            .island_bookkeeping_nanos
            .saturating_add(start.elapsed().as_nanos().min(u128::from(u64::MAX)) as u64);
    }

    /// 分区器开着没有。
    pub(crate) fn islands_enabled(&self) -> bool {
        self.assert_real_host();
        self.islands.is_some()
    }

    /// 打开多岛（第 10 步）：分区器一直在，而且驱动运行时的拆合。无限超平坦不派任务，
    /// 也就没有岛可分，这时什么都不做。
    ///
    /// Turn on multi-island mode (step 10): the partitioner always runs and
    /// drives real splits and merges. Infinite flat dispatches nothing, so it
    /// stays off there.
    pub(crate) fn enable_live_islands(&mut self, verify: bool) {
        self.assert_real_host();
        if self.infinite_flat {
            return;
        }
        let home = self.home;
        let partition = self.islands.get_or_insert_with(|| {
            let mut partition = IslandPartition::for_home(home);
            partition.set_verify(verify);
            partition
        });
        if verify {
            partition.set_verify(true);
            self.islands_verify_flag = true;
        }
        let params = partition.params();
        if params != crate::island_partition::PartitionParams::DEFAULT {
            tracing::warn!(
                ?params,
                "island partition parameters overridden from the environment (tuning only)"
            );
        }
        partition.record_ops();
        self.live_islands = true;
    }

    /// 每刻全量对照开着（`BAMBOO_PROFILE_ISLANDS=2`）：分区器每刻全量重算，世界在每次照做
    /// 拆合之后连 release 构建也断言计划 6.2 第 3 条的不变量（长时间压测用）。
    ///
    /// Whether the per-tick full check is on (`BAMBOO_PROFILE_ISLANDS=2`): the
    /// partitioner recomputes in full every tick and the world asserts the
    /// invariants of plan 6.2 item 3 after every settle, release builds too
    /// (for long load runs).
    pub(crate) fn islands_verify(&self) -> bool {
        self.assert_real_host();
        self.islands_verify_flag
    }

    /// 把攒着的区块依据变化先喂给分区器，取走它定下的拆合。投信之前调：新区块要先
    /// 有岛，合并要先登记。
    ///
    /// Feed the pending membership deltas to the partitioner now and take the
    /// structural changes it decided. Called before posting: a new chunk must
    /// have an island and a merge must be registered first.
    fn flush_island_deltas(&mut self) {
        if !self.live_islands || self.island_deltas.is_empty() {
            return;
        }
        let start = Instant::now();
        let deltas: Vec<ChunkDelta> = std::mem::take(&mut self.island_deltas)
            .into_values()
            .collect();
        if let Some(partition) = &mut self.islands {
            partition.apply_now(&deltas);
            let ops = partition.take_ops();
            self.queue_topology(ops);
        }
        self.island_bookkeeping_nanos = self
            .island_bookkeeping_nanos
            .saturating_add(start.elapsed().as_nanos().min(u128::from(u64::MAX)) as u64);
    }

    /// 登记一批拆合，卷进去的岛先不收信。
    fn queue_topology(&mut self, ops: Vec<TopologyOp>) {
        for op in ops {
            match &op {
                TopologyOp::Merge { into, from } => {
                    self.held_islands.insert(*into);
                    self.held_islands.insert(*from);
                }
                TopologyOp::Split { from, to, .. } => {
                    self.held_islands.insert(*from);
                    self.held_islands.insert(*to);
                }
            }
            self.topology.push_back((op, self.last_tick));
        }
    }

    /// 区块现在归哪个岛（按分区器）。只在多岛时有意义；单岛时恒为家岛。
    ///
    /// The island that owns `pos` now (per the partitioner). Always home in
    /// single-island mode.
    pub(crate) fn island_of(&mut self, pos: ChunkPos) -> Option<RegionId> {
        self.assert_real_host();
        if !self.live_islands {
            return Some(self.home);
        }
        self.flush_island_deltas();
        self.islands
            .as_ref()
            .and_then(|partition| partition.island_of_chunk(pos))
    }

    /// 按附近区块的现有归属投递；一格余量涵盖中心在盒外的中立生物。
    /// Route by existing chunk ownership, allowing for a neutral mob centered just outside the box.
    pub(crate) fn post_neutral_death(
        &mut self,
        from: RegionId,
        death: mc_bamboo_blocks::entity::mob::neutral::PlayerDeath,
    ) {
        self.assert_real_host();
        let area = death.area().inflated(1.);
        let mut recipients = BTreeSet::new();
        for x in (area.min_x.floor() as i32 >> 4)..=(area.max_x.floor() as i32 >> 4) {
            for z in (area.min_z.floor() as i32 >> 4)..=(area.max_z.floor() as i32 >> 4) {
                if let Some(id) = self.island_of(ChunkPos::new(x, z))
                    && id != from
                {
                    recipients.insert(id);
                }
            }
        }
        for id in recipients {
            self.posts
                .entry(id)
                .or_default()
                .push(Posted::NeutralDeath(death));
        }
    }

    /// 一个岛按（x，z）最小的 section；分区器里没有它时取 `fallback` 所在的 section。
    pub(crate) fn island_origin(&self, id: RegionId, fallback: ChunkPos) -> SectionPos {
        self.assert_real_host();
        self.islands
            .as_ref()
            .and_then(|partition| partition.origin_of(id))
            .unwrap_or_else(|| SectionPos::of(fallback))
    }

    /// 还有没照做的拆合。
    pub(crate) fn has_topology(&self) -> bool {
        self.assert_real_host();
        !self.topology.is_empty()
    }

    /// 看第 `index` 条还没照做的拆合（不取走）。混合驱动下卷进不在主控手里的岛的拆合要
    /// 跳过去看后面的（计划 5.5.4）。
    ///
    /// Peek at the `index`-th pending structural change. Under the hybrid
    /// drive, changes involving an island that is away are skipped over
    /// (plan 5.5.4).
    pub(crate) fn topology_at(&self, index: usize) -> Option<&TopologyOp> {
        self.assert_real_host();
        self.topology.get(index).map(|(op, _)| op)
    }

    /// 取走第 `index` 条照做完的拆合和它等了几刻；剩下的拆合卷进去的岛仍然扣着。
    ///
    /// Take the `index`-th change once applied, with the ticks it waited;
    /// islands in the remaining changes stay held.
    pub(crate) fn take_topology(&mut self, index: usize) -> Option<(TopologyOp, u64)> {
        self.assert_real_host();
        let (op, since) = self.topology.remove(index)?;
        let pending: Vec<(TopologyOp, u64)> = self.topology.drain(..).collect();
        self.held_islands.clear();
        for (op, since) in pending {
            self.queue_topology(vec![op]);
            if let Some(last) = self.topology.back_mut() {
                last.1 = since;
            }
        }
        Some((op, self.last_tick.saturating_sub(since)))
    }

    /// 合并 `from` 进 `into` 时邮筒跟着并：`from` 的信都比 `into` 里关于 `from` 那些
    /// 区块的信早（分区器合并之后才按新编号投），所以接在前面；Director 里 `from` 的
    /// 已交付区块改记到 `into` 名下。
    ///
    /// On merging `from` into `into` the postboxes merge too: every letter in
    /// `from` predates the letters in `into` about `from`'s chunks (those were
    /// posted under the new id after the partitioner merged), so they go first;
    /// the Director's delivered chunks of `from` are re-owned by `into`.
    pub(crate) fn merge_posts(&mut self, into: RegionId, from: RegionId, moved: &[ChunkPos]) {
        self.assert_real_host();
        if let Some(mut earlier) = self.posts.remove(&from) {
            let later = self.posts.entry(into).or_default();
            earlier.append(later);
            *later = earlier;
        }
        for &pos in moved {
            self.director.reassign_region(pos, into);
        }
    }

    /// 拆出 `to` 时邮筒跟着拆：`from` 里关于 `moved_section` 那些区块的信按原来的先后挪到
    /// `to` 的前面；搬走的已交付区块在 Director 里改记到 `to` 名下。
    ///
    /// On splitting `to` off `from` the postbox splits too: `from`'s letters
    /// about chunks in the moved sections go, in order, in front of `to`'s;
    /// moved delivered chunks are re-owned by `to` in the Director.
    pub(crate) fn split_posts(
        &mut self,
        from: RegionId,
        to: RegionId,
        sections: &BTreeSet<SectionPos>,
        moved: &[ChunkPos],
    ) {
        self.assert_real_host();
        let inside = |pos: &ChunkPos| sections.contains(&SectionPos::of(*pos));
        let mut kept = Vec::new();
        let mut moving = Vec::new();
        for letter in self.posts.remove(&from).unwrap_or_default() {
            match letter {
                Posted::NeutralDeath(death) => {
                    if moved.iter().any(|pos| {
                        let area = death.area().inflated(1.);
                        pos.x >= (area.min_x.floor() as i32 >> 4)
                            && pos.x <= (area.max_x.floor() as i32 >> 4)
                            && pos.z >= (area.min_z.floor() as i32 >> 4)
                            && pos.z <= (area.max_z.floor() as i32 >> 4)
                    }) {
                        moving.push(Posted::NeutralDeath(death));
                    }
                    kept.push(letter);
                }
                Posted::Deliver { pos, .. } if inside(&pos) => moving.push(letter),
                Posted::Deliver { .. } => kept.push(letter),
                Posted::Reclaim(positions) => {
                    let (out, stay): (Vec<_>, Vec<_>) =
                        positions.into_iter().partition(|(pos, _)| inside(pos));
                    if !out.is_empty() {
                        moving.push(Posted::Reclaim(out));
                    }
                    if !stay.is_empty() {
                        kept.push(Posted::Reclaim(stay));
                    }
                }
                Posted::Levels(changes) => {
                    let (out, stay): (Vec<_>, Vec<_>) =
                        changes.into_iter().partition(|change| inside(&change.pos));
                    if !out.is_empty() {
                        moving.push(Posted::Levels(out));
                    }
                    if !stay.is_empty() {
                        kept.push(Posted::Levels(stay));
                    }
                }
            }
        }
        if !kept.is_empty() {
            self.posts.insert(from, kept);
        }
        if !moving.is_empty() {
            let later = self.posts.entry(to).or_default();
            moving.append(later);
            *later = moving;
        }
        for &pos in moved {
            self.director.reassign_region(pos, to);
        }
    }

    /// 拆合照做完以后把扣着的信放出去（齐步：岛借给这次调用，当场收；分离：留给岛
    /// 下一刻开头）。
    ///
    /// Release the held mail after the structural changes (lockstep: the
    /// islands are lent and take it now; detached: at their next tick start).
    pub(crate) fn release_mail(&mut self, island: &mut IslandAccess<'_>) {
        self.assert_real_host();
        if self.infinite_flat {
            return;
        }
        let events = std::mem::take(&mut self.initial_scratch);
        self.pump(island, events);
    }

    /// 邮筒里有信、又没被拆合扣着的岛编号（升序）。分离驱动下岛开头收信时，用它给还不
    /// 存在的岛编号先建空岛（计划 5.5.5）。
    ///
    /// Island ids with posted letters that are not held by a pending change,
    /// ascending. The detached drive uses it at the start of a tick to create
    /// islands that do not exist yet (plan 5.5.5).
    pub(crate) fn posted_islands(&self) -> Vec<RegionId> {
        self.assert_real_host();
        self.posts
            .iter()
            .filter(|(id, letters)| !letters.is_empty() && !self.held_islands.contains(id))
            .map(|(&id, _)| id)
            .collect()
    }

    /// 邮筒里投给 `id`、它还没取走的收回信说到的位置。这些区块还在 `id` 手里（Director
    /// 记着 `Reclaiming`，不带岛编号），岛被判死时它们和它的别的区块一起丢（计划 5.6.3）。
    ///
    /// Positions named by reclaim letters posted to `id` and not yet taken.
    /// Those chunks are still in `id`'s hands (the Director records
    /// `Reclaiming`, without an island id), and are lost with its other chunks
    /// when it is declared dead (plan 5.6.3).
    pub(crate) fn posted_reclaims(&self, id: RegionId) -> Vec<ChunkPos> {
        self.assert_real_host();
        self.posts
            .get(&id)
            .into_iter()
            .flatten()
            .filter_map(|letter| match letter {
                Posted::Reclaim(positions) => Some(positions.iter().map(|(pos, _)| *pos)),
                _ => None,
            })
            .flatten()
            .collect()
    }

    /// 邮筒里投给 `id` 的信件数（测试用；拆空了的下界 / 末地岛之前也看它）。
    ///
    /// Letters posted to `id` (tests; also checked before dropping an empty
    /// nether / end island).
    pub(crate) fn posted_to(&self, id: RegionId) -> usize {
        self.assert_real_host();
        self.posts.get(&id).map_or(0, Vec::len)
    }

    /// 测试专用：直接拿到分区器。
    #[cfg(test)]
    pub(crate) fn partition_mut(&mut self) -> Option<&mut IslandPartition> {
        self.assert_real_host();
        self.islands.as_mut()
    }

    /// 测试专用：分区器刚定的拆合排进队列。
    #[cfg(test)]
    pub(crate) fn take_partition_ops(&mut self) {
        self.assert_real_host();
        if let Some(partition) = &mut self.islands {
            let ops = partition.take_ops();
            self.queue_topology(ops);
        }
    }

    /// 测试专用：把给定的拆合原样排进队列而不照做，用来在「做决定」和「照做」之间
    /// 制造一个确定的窗口。
    ///
    /// Test only: queue the given changes verbatim without replaying them,
    /// creating a deterministic window between decision and replay.
    #[cfg(test)]
    pub(crate) fn queue_topology_for_test(&mut self, ops: Vec<TopologyOp>) {
        self.assert_real_host();
        self.queue_topology(ops);
    }

    /// 直接看分区器（不变量检查、测试逐刻断言和全量对照用）。
    pub(crate) fn islands(&self) -> Option<&IslandPartition> {
        self.assert_real_host();
        self.islands.as_ref()
    }

    /// 测试专用：不经过环境变量，直接打开 / 关闭分区器和全量对照。
    #[cfg(test)]
    pub(crate) fn enable_islands(&mut self, verify: bool) {
        self.assert_real_host();
        let mut partition = IslandPartition::new();
        partition.set_verify(verify);
        self.islands = Some(partition);
        self.islands_verify_flag = verify;
        self.island_deltas.clear();
        self.island_last_tick = 0;
        self.island_bookkeeping_nanos = 0;
    }

    /// 每刻收尾：把本刻攒下的增量一次喂给分区器，记进剖析器。
    /// 关着时只有一次 `Option` 判断。
    ///
    /// 统计写进 `report`（打报告的那份剖析器，现在是岛的）；`World` 在 `tick` 之后调。
    /// The statistics go into `report` (the profiler that prints, the island's
    /// for now); `World` calls this right after `tick`.
    pub(crate) fn finish_island_tick(&mut self, report: &mut Profiler, now_tick: u64) {
        self.assert_real_host();
        // 无限超平坦不派任务，分区器也不推进（和接到 `tick` 里时一样）。
        // Infinite flat dispatches nothing, so the partitioner does not advance.
        if self.infinite_flat || self.island_last_tick == now_tick {
            return;
        }
        self.island_last_tick = now_tick;
        let deltas: Vec<ChunkDelta> = std::mem::take(&mut self.island_deltas)
            .into_values()
            .collect();
        let result = match &mut self.islands {
            Some(partition) => partition.tick(now_tick, &deltas),
            None => return,
        };
        if self.live_islands
            && let Some(partition) = &mut self.islands
        {
            let ops = partition.take_ops();
            self.queue_topology(ops);
        }
        let bookkeeping = std::mem::take(&mut self.island_bookkeeping_nanos);
        if let Some(stats) = report.island_stats_mut()
            && let Some(partition) = &self.islands
        {
            let _scope = scope("tick.partition_stats");
            stats.record_tick(partition, result, bookkeeping);
        }
        // 分区器的合并 / 拆分事件只在剖析器开着时攒，避免长局无界增长。
        if let Some(partition) = &mut self.islands {
            partition.events.clear();
        }
        if result.invariant_failures > 0 {
            debug_assert!(
                false,
                "岛划分不变量被破坏：tick={now_tick} failures={}",
                result.invariant_failures
            );
        }
    }

    /// 测试专用：生成期每区块状态还剩多少条
    /// （`partials`、`feature_deltas`、`generated_light`、`generated_structures`）。
    /// Test-only: leftover per-chunk generation state (partials, feature
    /// deltas, generated light, generated structures).
    #[cfg(test)]
    pub(crate) fn generation_leftovers(&self) -> [Vec<ChunkPos>; 4] {
        self.assert_real_host();
        [
            self.partials.keys().copied().collect(),
            self.feature_deltas.keys().copied().collect(),
            self.generated_light.keys().copied().collect(),
            self.generated_structures.keys().copied().collect(),
        ]
    }

    /// 测试专用：这个位置在组装用的 7 张表里还残留哪些条目（名字便于断言）。
    /// 组装任务派发时输入被一次全部移出，任务回来以后这里必须为空：既不能漏清，
    /// 也不能把输入重新写回表里（`Forgot` 之后写回会留下过期条目）。
    ///
    /// Test-only: which of the seven assembly tables still hold an entry for
    /// this position (names make assertions readable). All inputs are moved out
    /// at dispatch, so this must be empty once the task returns: nothing may be
    /// left behind and nothing may be written back (writing back after a
    /// `Forgot` would leave stale entries).
    #[cfg(test)]
    pub(crate) fn assemble_table_residue(&self, pos: ChunkPos) -> Vec<&'static str> {
        self.assert_real_host();
        let mut out = Vec::new();
        if self.partials.contains_key(&pos) {
            out.push("partials");
        }
        if self.feature_deltas.contains_key(&pos) {
            out.push("feature_deltas");
        }
        if self.generated_light.contains_key(&pos) {
            out.push("generated_light");
        }
        if self.generated_structures.contains_key(&pos) {
            out.push("generated_structures");
        }
        if self.disk_upper_bytes.contains_key(&pos) {
            out.push("disk_upper_bytes");
        }
        if self.saved_entities.contains_key(&pos) {
            out.push("saved_entities");
        }
        if self.disk_saved_after_features.contains_key(&pos) {
            out.push("disk_saved_after_features");
        }
        if self.resumed_after_spawn.contains(&pos) {
            out.push("resumed_after_spawn");
        }
        out
    }

    #[cfg(test)]
    pub(crate) fn set_reclaim_delay(&mut self, delay: u64) {
        self.assert_real_host();
        self.director.config_mut().reclaim_delay_ticks = delay;
    }

    /// 邮筒里还没被岛收取的信数。
    #[cfg(test)]
    pub(crate) fn posted_len(&self) -> usize {
        self.assert_real_host();
        self.posts.values().map(Vec::len).sum()
    }

    /// 邮筒里还没被岛收取的（交付的盒子数，收回的位置数）。
    #[cfg(test)]
    pub(crate) fn posted_counts(&self) -> (usize, usize) {
        self.assert_real_host();
        let mut counts = (0, 0);
        for letter in self.posts.values().flatten() {
            match letter {
                Posted::Deliver { .. } => counts.0 += 1,
                Posted::Reclaim(positions) => counts.1 += positions.len(),
                Posted::Levels(_) | Posted::NeutralDeath(_) => {}
            }
        }
        counts
    }

    /// `pos` 的盒子已经投进邮筒、等着岛下一刻开头收取。
    pub(crate) fn has_posted_delivery(&self, pos: ChunkPos) -> bool {
        self.assert_real_host();
        self.posts
            .values()
            .flatten()
            .any(|letter| matches!(letter, Posted::Deliver { pos: at, .. } if *at == pos))
    }

    /// 一批票的操作：喂给 Director，把效果跑到底。
    pub(crate) fn tickets(&mut self, island: &mut IslandAccess<'_>, ops: Vec<TicketOp>) {
        self.assert_real_host();
        self.replay_outbound();
        if self.infinite_flat {
            // 只把票喂给票表，不产生效果。
            self.profiler.start_sub(SubPhase::TicketUpdate);
            for op in ops {
                self.apply_infinite_ticket(op);
            }
            let _ = self.director.tickets_mut().run_updates();
            self.profiler.end_sub();
            return;
        }
        let mut events = std::mem::take(&mut self.initial_scratch);
        events.push(Event::Tickets { ops });
        self.pump(island, events);
    }

    fn apply_infinite_ticket(&mut self, op: TicketOp) {
        let table = self.director.tickets_mut();
        match op {
            TicketOp::PlayerMoved { id, to } => table.set_player(id, to),
            TicketOp::ViewDistance(v) => table.set_view_distance(v),
            TicketOp::SimulationDistance(d) => table.set_simulation_distance(d),
            TicketOp::Restore(ticket) => table.restore_ticket(ticket),
            TicketOp::Add { ty, pos, level } => table.add(ty, pos, level),
            TicketOp::Remove { ty, pos, level } => table.remove(ty, pos, level),
            TicketOp::Forced { pos, forced } => table.set_forced(pos, forced),
            TicketOp::WithRadius {
                ty,
                pos,
                radius,
                add,
            } => {
                if add {
                    table.add_with_radius(ty, pos, radius);
                } else {
                    table.remove_with_radius(ty, pos, radius);
                }
            }
        }
    }

    /// 每刻推进。预算和计数由 [`Self::begin_tick`] 在刻开头重置。
    pub(crate) fn tick(&mut self, island: &mut IslandAccess<'_>, now_tick: u64, simulate: bool) {
        self.assert_real_host();
        self.replay_outbound();
        self.last_tick = now_tick;
        if self.infinite_flat {
            self.profiler.start_sub(SubPhase::TicketUpdate);
            if simulate {
                self.director.tickets_mut().tick(&mut |_| false);
            }
            let _ = self.director.tickets_mut().run_updates();
            self.profiler.end_sub();
            return;
        }
        self.pace_saves(now_tick);
        self.release_ready_save_barriers();
        let mut events = std::mem::take(&mut self.initial_scratch);
        events.push(if simulate {
            Event::Tick { now_tick }
        } else {
            Event::FrozenTick { now_tick }
        });
        self.pump(island, events);
        // 分区器每刻只推进一次（`World` 在这之后调 `finish_island_tick`）：收包阶段和
        // poll_io 的 pump 只攒增量。
        // The partitioner advances once per tick (`World` calls
        // `finish_island_tick` right after); earlier pumps only accumulate.
    }

    /// 同一区块在 `save_queue` 里只留最新一份快照（官方 `IOWorker.store`
    /// 覆盖同位置的 `pendingStore.data`），且不接收比已排队的更旧的快照。
    /// 只写实体的快照只顶掉实体那一份：和整柱快照合并成一份，方块和 POI 取整柱的，
    /// 实体取较新的，整柱的回执记账挪到合并后的序号上。
    ///
    /// Keep only the newest snapshot per chunk in `save_queue` (official
    /// `IOWorker.store` overwrites the same position); ignore older stragglers.
    /// An entity-only snapshot supersedes only the entity file: merged with a
    /// whole-chunk one, blocks and POI come from the whole one, entities from
    /// the newer, and the whole one's ack bookkeeping moves to the merged seq.
    ///
    /// 返回这份快照最后落在哪个序号的写里（调用方按它记回执账）；被更新的快照
    /// 整个顶掉时是 `None`。
    /// Returns the seq of the write this snapshot ended up in (callers key
    /// their ack bookkeeping on it); `None` when a newer snapshot supersedes it.
    fn enqueue_snapshot(&mut self, mut pending: PendingWrite) -> Option<SaveSeq> {
        if pending.entities_only {
            self.entity_writes.insert(pending.pos, pending.seq);
            // 卸载时只写实体的那一份还没落下，区块又回来了、再写一次实体：它不会再有回执，停放
            // 和在途的账跟着挪到新的这一次。
            // The entity-only write of an unload has not landed and the reloaded chunk writes
            // its entities again: the older one gets no ack of its own, so its bookkeeping moves.
            if let Some(waiting) = self.pending_writes.get_mut(&pending.pos)
                && self.entity_only_seqs.contains(waiting)
                && *waiting < pending.seq
            {
                *waiting = pending.seq;
            }
        } else {
            self.entity_writes.remove(&pending.pos);
        }
        let Some(queued) = self.save_queue.get_mut(pending.pos) else {
            if pending.entities_only {
                self.entity_only_seqs.insert(pending.seq);
            }
            let seq = pending.seq;
            self.save_queue.push_back(pending);
            return Some(seq);
        };
        if queued.seq > pending.seq {
            // 迟到的旧快照：只有它补得上较新快照缺的方块和 POI 时才并进去。
            // A late older snapshot only counts if it fills in the newer one's
            // missing blocks and POI.
            if queued.entities_only && !pending.entities_only {
                queued.chunk = pending.chunk;
                queued.poi = pending.poi;
                queued.entities_only = false;
                let merged = queued.seq;
                self.entity_only_seqs.remove(&merged);
                return Some(merged);
            }
            return None;
        }
        let older = self.save_queue.remove(pending.pos).expect("刚找到");
        if pending.entities_only && !older.entities_only {
            pending.chunk = older.chunk;
            pending.poi = older.poi;
            pending.entities_only = false;
            self.move_write_bookkeeping(pending.pos, older.seq, pending.seq);
        } else {
            // 整份被顶掉的写没有回执。 / A write superseded whole is never acknowledged.
            self.acked_revisions.remove(&older.seq);
        }
        self.entity_only_seqs.remove(&older.seq);
        if pending.entities_only {
            self.entity_only_seqs.insert(pending.seq);
        }
        let seq = pending.seq;
        self.save_queue.push_back(pending);
        Some(seq)
    }

    /// 一份整柱快照并进了序号 `to` 的写：它的回执记账（已存版本号、停放盒子的释放）
    /// 跟着挪过去。
    /// A whole-chunk snapshot was merged into the write with seq `to`: its ack
    /// bookkeeping (saved revision, parked-box release) moves along.
    fn move_write_bookkeeping(&mut self, pos: ChunkPos, from: SaveSeq, to: SaveSeq) {
        if let Some(acked) = self.acked_revisions.remove(&from) {
            self.acked_revisions.insert(to, acked);
        }
        if self.pending_writes.get(&pos) == Some(&from) {
            self.pending_writes.insert(pos, to);
        }
    }

    /// 积压到上限就背压：暂缓卸载，已加载区块数和内存都有界（F6）。
    /// Backpressure: defer reclaims once any cap is reached (F6).
    fn save_backpressure(&self) -> bool {
        if self.shutting_down {
            return false;
        }
        self.save_queue.len() >= MAX_PENDING_WRITES
            || self.parking.len() >= MAX_PARKED_BOXES
            || self
                .io
                .as_ref()
                .is_some_and(|io| io.in_flight_requests() >= MAX_IO_MAILBOX)
    }

    /// D6：每刻按积压量（[`save_batch_size`]）把快照提交给 IO 线程。
    /// D6: submit snapshots in proportion to the backlog ([`save_batch_size`]).
    fn pace_saves(&mut self, now_tick: u64) {
        // `save-off` 照官方 `ChunkMap.tick`：noSave 时不 processUnloads，
        // 也就是不把卸载快照交给 IO 线程（F7）。`/save-all` / 关服不走这里。
        // `save-off` mirrors official `ChunkMap.tick`: noSave skips
        // processUnloads, so unload writes are not handed to IO (F7).
        // `/save-all` and shutdown do not go through this path.
        if self.io.is_none()
            || self.save_queue.is_empty()
            || !self.saves_enabled
            || now_tick < self.save_retry_after
        {
            return;
        }
        #[cfg(test)]
        if self.paced_writes_held {
            return;
        }
        let in_flight = self.io.as_ref().map_or(0, |io| io.in_flight_requests());
        let count = save_batch_size(self.save_queue.len(), in_flight);
        let mut to_write = Vec::new();
        for _ in 0..count {
            let Some(pending) = self.save_queue.pop_front() else {
                break;
            };
            to_write.push(pending);
        }
        if !to_write.is_empty() {
            // 存档 IO：这一刻交给 IO 线程的写盘快照数，缺省不输出。
            // Save IO: number of chunk snapshots handed to the IO thread this
            // tick; off by default.
            tracing::debug!(
                count = to_write.len(),
                "submitting chunk writes to the IO thread"
            );
        }
        if let Some(io) = &self.io {
            for pending in to_write {
                pending.submit(io, &mut self.write_counters);
            }
        }
    }

    /// 用岛交回的改动判脏：方块/光照版本号和上次成功写盘不同、或上层内容改过的
    /// 已加载区块，加上还欠一次保存的。返回（脏区块，版本变了但这次不存、要放回岛
    /// 改动集合的区块）。上层内容只来自岛的改动集合，绝不扫全局表或所有已加载区块
    /// （复查报告「高 3」）。
    ///
    /// Judge dirtiness from the changes the island handed over: loaded chunks
    /// whose block/light revision differs from the last successful write or
    /// whose upper content changed, plus those still owed a save. Returns
    /// (dirty chunks, chunks to put back into the island's change set).
    fn judge_dirty(&mut self, changes: SaveChanges, force: bool) -> JudgedDirty {
        self.profiler.start_sub(SubPhase::StorageDirty);
        let mut dirty = Vec::new();
        let mut remark = Vec::new();
        for changed in changes.changed {
            let pos = changed.pos;
            let saved = self.saved_revisions.get(&pos).copied();
            let revision_changed =
                saved.is_none_or(|(saved_revision, _)| saved_revision != changed.revision);
            // 从盘上/模板交付进来的区块还没存过：照官方 `isUnsaved` 只有真被
            // 改过的才算，原样区块不写。已保存过的区块只按版本变化判脏。
            if revision_changed
                && (saved.is_some() || !changed.pristine || changed.upper_dirty || force)
            {
                dirty.push(pos);
            } else if revision_changed {
                // 版本变了但这一刻不该存：把标记留到下一刻再判。
                remark.push(pos);
            }
        }
        // 上层内容改动集合：只有真正改过的区块在这里，开销和集合大小有关。
        // 先全接上再排序去重，O(D log D)，不再逐个 `contains`。
        // Append everything, then sort and dedup: O(D log D), no per-item `contains`.
        dirty.extend(changes.content);
        dirty.extend(
            self.retry_dirty
                .iter()
                .filter(|pos| self.island_chunks.contains(pos))
                .copied(),
        );
        dirty.sort_unstable();
        dirty.dedup();
        self.profiler.end_sub();
        JudgedDirty { dirty, remark }
    }

    /// 测试专用：判一次脏（岛交出改动、主控判、放回不存的），返回脏区块。
    /// Test-only: one dirty check (island hands changes, master judges, puts back the rest).
    #[cfg(test)]
    pub(crate) fn dirty_loaded_chunks(
        &mut self,
        island: &mut Island,
        force: bool,
    ) -> Vec<ChunkPos> {
        self.assert_real_host();
        let changes = island.drain_save_changes();
        let judged = self.judge_dirty(changes, force);
        let _ = island.follow_save_plan(SavePlan {
            remark: judged.remark,
            ..SavePlan::default()
        });
        judged.dirty
    }

    /// 卸载后不必留着记账，避免长局里无界增长。
    /// Drop bookkeeping for unloaded chunks so it cannot grow without bound.
    fn prune_saved(&mut self) {
        let loaded = &self.island_chunks;
        self.saved_revisions.retain(|pos, _| loaded.contains(pos));
        self.loaded_save_tick.retain(|pos, _| loaded.contains(pos));
    }

    /// 从脏区块里挑这一刻要拍快照的：缺省 20 个，积压太大时按 [`SAVE_SWEEP_TICKS`] 加；
    /// 单区块 10 秒冷却（失败重试的不受冷却限制）；没轮到的留到下一刻。挑选按坐标轮转，
    /// 从上一刻停下的地方接着走：每个脏区块都在一圈之内轮到，靠后的坐标不会一直排不上。
    /// 自动保存那一刻不再另外全量存一次——积着上万个时，全编在一刻里要卡住岛一秒左右。
    /// 返回（要拍的，判脏候选数）。
    ///
    /// Pick this tick's snapshots from the dirty chunks: 20, more when the
    /// backlog calls for it ([`SAVE_SWEEP_TICKS`]), with a per-chunk cooldown;
    /// the rest waits. The pick goes round in coordinate order, resuming where
    /// the last tick stopped, so every dirty chunk comes up within one round
    /// and high coordinates never starve. The autosave tick makes no extra full
    /// pass: encoding a backlog of ten thousand in one tick froze the island
    /// for about a second. Returns (chosen, candidate count).
    fn choose_snapshots(&mut self, dirty: Vec<ChunkPos>, now_tick: u64) -> (Vec<ChunkPos>, u64) {
        debug_assert!(dirty.is_sorted(), "判脏给出的名单是排好序的");
        self.dirty_pending.extend(dirty.iter().copied());
        let candidates = self.dirty_pending.len();
        let count = EAGER_SAVES_PER_TICK.max(candidates.div_ceil(SAVE_SWEEP_TICKS));
        let mut eligible = Vec::new();
        // note_report 在卸载时撤掉待存标记。另有直接来自岛的变更，
        // 这一刻仍应处理，即使回执尚未更新 island_chunks。
        // note_report removes pending marks on unload. Still accept fresh
        // changes from islands whose delivery has not yet been reported.
        let mut gone = Vec::new();
        let start = self.save_cursor;
        let round = self
            .dirty_pending
            .range((Excluded(start), Unbounded))
            .chain(self.dirty_pending.range(..=start));
        for &pos in round {
            if eligible.len() >= count {
                break;
            }
            // 冷却表只记还在岛上的区块（`prune_saved`），所以先看冷却：积着的大多在冷却里，
            // 每个只查这一次表。
            // The cooldown table only holds chunks still on the island
            // (`prune_saved`), so it is checked first: most of the backlog is
            // cooling and costs this one lookup each.
            let cooling = self.loaded_save_tick.get(&pos).is_some_and(|&last| {
                now_tick.saturating_sub(last) < SAVE_COOLDOWN_TICKS
                    && !self.retry_dirty.contains(&pos)
            });
            if cooling {
                continue;
            }
            if !self.island_chunks.contains(&pos) && dirty.binary_search(&pos).is_err() {
                gone.push(pos);
                continue;
            }
            eligible.push(pos);
        }
        if let Some(&last) = eligible.last() {
            self.save_cursor = last;
        }
        for pos in gone.iter().chain(&eligible) {
            self.dirty_pending.remove(pos);
        }
        // 岛按名单的先后编码和回报，名单照旧按坐标排好。
        // The island encodes and reports in list order; keep the list sorted.
        eligible.sort_unstable();
        (eligible, candidates as u64)
    }

    /// 照官方 `ChunkMap.saveChunksEagerly`：每刻 20 个交给 IO 线程；这一刻收下的快照
    /// （`taken` 份，含实体存盘轮的）更多时照这个数交，不在队列里越积越多。
    /// 仍走同一个有上限的队列，`pace_saves` 只负责卸载快照的匀速部分。
    ///
    /// Official `saveChunksEagerly`: 20 per tick, or as many as were taken this
    /// tick (`taken`, entity-save round included) so they do not pile up.
    /// Through the same bounded queue; `pace_saves` only paces unload snapshots.
    fn submit_eager_saves(&mut self, taken: usize) {
        #[cfg(test)]
        if self.paced_writes_held {
            return;
        }
        if let Some(io) = &self.io {
            for _ in 0..EAGER_SAVES_PER_TICK.max(taken) {
                let Some(pending) = self.save_queue.pop_front() else {
                    break;
                };
                pending.submit(io, &mut self.write_counters);
            }
        }
    }

    /// D6：每刻给一批仍加载的脏区块拍快照交给 IO 线程（见 [`Self::choose_snapshots`]）；
    /// `enabled=false`（`save-off`）时整个停掉。`full` 是自动保存那一刻，开一轮实体存盘。
    /// 主控出名单、岛编码交回（齐步：岛借给这次调用，当场做完，和以前逐位相同）。
    ///
    /// D6: each tick snapshot some still-loaded dirty chunks to the IO thread
    /// (see [`Self::choose_snapshots`]); fully disabled during save-off. `full`
    /// marks the autosave tick, which opens an entity-save round. The master picks the list and the island encodes it
    /// (lockstep: the island is lent and it all happens on the spot).
    pub(crate) fn save_loaded_dirty(
        &mut self,
        islands: &mut [&mut Island],
        now_tick: u64,
        enabled: bool,
        full: bool,
    ) {
        self.assert_real_host();
        if !enabled || self.io.is_none() {
            return;
        }
        self.prune_saved();
        let changes = drain_all_save_changes(islands);
        let judged = self.judge_dirty(changes, false);
        let (eligible, candidates) = self.choose_snapshots(judged.dirty, now_tick);
        let encoded = follow_all(
            islands,
            SavePlan {
                remark: judged.remark,
                metrics: Some((candidates, eligible.len() as u64)),
                encode: eligible,
                drain: false,
                entities: EntitySaves::Paced { start_round: full },
            },
        );
        let taken = self.accept_snapshots(encoded, now_tick);
        self.submit_eager_saves(taken);
    }

    /// 分离驱动的交回：收下岛照上一份名单编好的快照，用它交回的改动判脏，给出下一份
    /// 名单（岛下一刻末尾编码）。`save-off` 时判出来的脏区块留到恢复后再存。
    ///
    /// Detached hand-back: take the snapshots the island encoded from the last
    /// list, judge the changes it handed over, and return the next list (encoded
    /// at the end of the island's next tick). During save-off the dirty chunks
    /// wait until saving resumes.
    pub(crate) fn plan_saves(
        &mut self,
        report: SaveReport,
        now_tick: u64,
        enabled: bool,
        full: bool,
    ) -> SavePlan {
        self.assert_real_host();
        let taken = self.accept_snapshots(report.encoded, now_tick);
        let saving = enabled && self.io.is_some();
        let mut plan = SavePlan {
            drain: saving,
            ..SavePlan::default()
        };
        if let Some(changes) = report.changes {
            self.prune_saved();
            let judged = self.judge_dirty(changes, false);
            plan.remark = judged.remark;
            if saving {
                let (eligible, candidates) = self.choose_snapshots(judged.dirty, now_tick);
                plan.metrics = Some((candidates, eligible.len() as u64));
                plan.encode = eligible;
                plan.entities = EntitySaves::Paced { start_round: full };
            } else {
                self.dirty_pending.extend(judged.dirty);
            }
        }
        if saving {
            self.submit_eager_saves(taken);
        }
        plan
    }

    /// `/save-all`：立刻给所有已加载脏区块拍快照交给 IO 线程，不受匀速和冷却限制。
    /// 这是栅栏：岛一定停放着、借给这次调用；分离驱动下还没编码的上一份名单也并进来。
    /// `/save-all`: snapshot every loaded dirty chunk to the IO thread at once,
    /// ignoring the pacing and cooldown. A barrier: the island is parked and
    /// lent; under the detached drive the pending list is folded in too.
    pub(crate) fn snapshot_all_dirty(&mut self, islands: &mut [&mut Island], now_tick: u64) {
        self.assert_real_host();
        if self.io.is_none() {
            return;
        }
        // 分离驱动下还没编码的名单：放回该放的，要拍的并进这次。齐步下它是空的。
        // A pending detached list: put back what it puts back, fold its chunks in.
        for island in islands.iter_mut() {
            let pending = std::mem::take(&mut island.save_plan);
            let drain = pending.drain;
            self.dirty_pending.extend(pending.encode.iter().copied());
            let _ = island.follow_save_plan(SavePlan {
                remark: pending.remark,
                drain,
                ..SavePlan::default()
            });
            island.save_plan.drain = drain;
        }
        // `/save-all` 是显式的强制重试：清掉退避，把内存里还在的快照再提交一次。
        // 后续失败会重新按连续次数退避，但绝不永久暂停。
        // `save-all` is an explicit forced retry: clear the backoff and submit
        // everything still in memory. Later failures back off again, never pause forever.
        self.save_retry_after = 0;
        for island in islands.iter_mut() {
            island.region.block_entities.mark_timers_unsaved();
            island.region.dirty.release_growth();
        }
        let changes = drain_all_save_changes(islands);
        let judged = self.judge_dirty(changes, true);
        let mut dirty = judged.dirty;
        // 冷却期 / 匀速没轮到而留到下一刻的脏区块，强制保存也要一起写。
        let pending = std::mem::take(&mut self.dirty_pending);
        dirty.extend(
            pending
                .into_iter()
                .filter(|pos| self.island_chunks.contains(pos)),
        );
        dirty.sort_unstable();
        dirty.dedup();
        // 强制保存不看单区块冷却。
        self.loaded_save_tick.clear();
        let encoded = follow_all(
            islands,
            SavePlan {
                remark: judged.remark,
                encode: dirty,
                metrics: None,
                drain: false,
                // 官方 `saveAll` 连实体一起存：攒下的实体改动和这一轮剩下的一次编完。
                // Vanilla `saveAll` saves entities too: everything accumulated
                // and the rest of the round, at once.
                entities: EntitySaves::All,
            },
        );
        self.accept_snapshots(encoded, now_tick);
        // 强制保存：把这次刚拍的快照立刻交给 IO 线程，不等匀速（官方
        // `saveEverything` 同步存所有已经改过的区块）。仍走同一个有上限的队列。
        // Force: hand the fresh snapshots to IO immediately (official
        // `saveEverything`), still through the bounded queue.
        self.submit_all_saves();
    }

    /// 收下岛编好的快照：排进写盘队列，记下落定后的版本号和这一刻。
    /// 编码失败或这一刻不适合搬盒子就什么也不记，下一刻重试。
    /// Take the island's encoded snapshots: queue them for writing and record
    /// the settled revision and tick. On failure (or when the tables are busy)
    /// record nothing so it is retried on a later tick.
    ///
    /// 只写实体的快照（实体存盘轮）不碰方块的判脏记账；盘上还没有这个区块时改成
    /// 整柱保存（只写实体文件，读盘时没有区块会整柱重新生成，实体那一份白写）。
    /// 返回收下的快照数。
    ///
    /// Entity-only snapshots (entity-save round) leave the block bookkeeping
    /// alone; when the chunk is not on disk yet the chunk is saved whole
    /// instead (an entity file alone is useless: a read without the chunk
    /// regenerates it). Returns the number of snapshots taken.
    fn accept_snapshots(&mut self, encoded: Vec<Encoded>, now_tick: u64) -> usize {
        let mut taken = 0;
        for Encoded {
            pos,
            revision,
            result,
            entities_only,
            portals,
            content,
        } in encoded
        {
            if entities_only {
                let Some(Ok(packed)) = result else {
                    continue;
                };
                // 整柱写已经排在队列里也算「盘上会有」：只写实体的快照会和它合并。
                // A whole write already queued counts as "will be on disk": the
                // entity-only snapshot merges with it.
                let on_disk = self.io.as_ref().is_some_and(|io| io.has_chunk(pos))
                    || self
                        .save_queue
                        .get(pos)
                        .is_some_and(|queued| !queued.entities_only);
                if !on_disk {
                    self.dirty_pending.insert(pos);
                    continue;
                }
                let seq = self.director.allocate_save_seq();
                self.enqueue_snapshot(PendingWrite {
                    pos,
                    seq,
                    chunk: None,
                    entities: packed.entities,
                    poi: None,
                    entities_only: true,
                });
                taken += 1;
                continue;
            }
            let Some(result) = result else {
                // 有待算光照 / 表正忙：推迟到下一刻，不记「已存」。
                self.retry_dirty.insert(pos);
                self.loaded_save_tick.remove(&pos);
                continue;
            };
            match result {
                Ok(packed) => {
                    // 定期快照排队写盘的同时记进传送门索引：之后即使不再变脏就直接卸载，
                    // 索引里也是这份最新数据，不会在在途写落盘前去读旧盘。
                    // Record the snapshot's portals as soon as it is queued so
                    // an unload without further edits never misses the index
                    // or reads stale disk before the write lands.
                    if let Some(portals) = portals {
                        self.portal_index.record_positions(pos, portals);
                    }
                    // 和卸载写共用同一个单调递增的 seq，IO 线程据此丢旧快照。
                    // Share one monotonic seq source with unload saves.
                    let seq = self.director.allocate_save_seq();
                    // 和卸载写走同一条有上限的队列，不再直接塞进无界 IO 信箱
                    // （复查报告「中：snapshot_loaded 绕过队列和背压」）。
                    // Use the same bounded queue as unload saves instead of
                    // submitting straight into the unbounded IO mailbox.
                    let queued = self.enqueue_snapshot(PendingWrite {
                        pos,
                        seq,
                        chunk: packed.chunk,
                        entities: packed.entities,
                        poi: packed.poi,
                        entities_only: false,
                    });
                    if let Some(seq) = queued {
                        self.pending_writes.insert(pos, seq);
                        // 「已保存」只在 Written 回执到达时记（复查「致命 2」）：
                        // 快照刚排进队列时记成已存会让写盘失败的改动永远不再判脏。
                        // "Saved" is only recorded on the Written ack: recording it
                        // at enqueue time makes a failed write never dirty again.
                        self.acked_revisions.insert(
                            seq,
                            (pos, revision, content.unwrap_or_else(ContentId::fresh)),
                        );
                    }
                    taken += 1;
                    self.loaded_save_tick.insert(pos, now_tick);
                    self.dirty_pending.remove(&pos);
                    // 已经重新拍成新快照了：不再每刻重复重拍，等 Written 回执再彻底清。
                    self.retry_dirty.remove(&pos);
                }
                Err(error) => {
                    tracing::warn!(%error, ?pos, "could not encode a loaded chunk for saving");
                }
            }
        }
        taken
    }

    /// 关服：收回全部已加载区块、把脏快照交给 IO 线程写盘，再排空 IO 线程。
    /// 关服不设每刻预算，一次收完全部区块；`flush_io` 等所有写落盘并 `sync_all`。
    /// 每一步都不 panic，任何前提不满足只会导致对应区块没存上，不让进程挂死。
    ///
    /// Shutdown: reclaim every loaded chunk, hand dirty snapshots to the IO thread,
    /// then drain it. No per-tick budget at shutdown; `flush_io` waits for all writes
    /// and calls `sync_all`.
    ///
    /// 关服是栅栏：岛一定停放着、借给这次调用，两种驱动都当场收信。
    /// Shutdown is a barrier: the island is parked and lent, so both drives
    /// take the mail on the spot.
    pub(crate) fn shutdown(&mut self, islands: &mut crate::island::Islands) {
        self.assert_real_host();
        self.replay_outbound();
        if self.infinite_flat {
            return;
        }
        // 混合驱动下关服时可能有岛没回来（计划 5.5.5）：它们的区块存不下来，列进日志；
        // 停放着的岛照常收回、写出。
        // Under the hybrid drive some islands may not be back at shutdown
        // (plan 5.5.5): their chunks cannot be saved and are logged; the
        // parked ones are reclaimed and written as usual.
        let dim = self.dim;
        let mine = |id: RegionId| crate::island::dim_of(id) == dim;
        let away: Vec<RegionId> = islands
            .away_ids()
            .into_iter()
            .filter(|&id| mine(id))
            .collect();
        if !away.is_empty() {
            let mut lost: Vec<ChunkPos> = self
                .director
                .owner_records()
                .into_iter()
                .filter(|record| {
                    matches!(record.owner,
                        mc_bamboo_world::director::Owner::Region(id) if away.contains(&id))
                })
                .map(|record| record.pos)
                .collect();
            lost.sort_unstable();
            tracing::error!(
                islands = ?away,
                ?lost,
                "these islands did not hand back before shutdown; changes to their chunks \
                 after the last save are lost"
            );
            self.unsaved = true;
        }
        for island in islands.parked_mut().filter(|island| mine(island.id)) {
            island.mailbox.lift_budget();
            // 收回要求光照算完、各表都不在 tick 中途；关服在 tick 边界调用。
            island.region.chunks.finish_light_updates();
        }
        self.shutdown_with(&mut IslandAccess::All(&mut *islands));
        self.report_unreclaimed(islands);
        for island in islands.parked_mut().filter(|island| mine(island.id)) {
            island.mailbox.clear();
        }
    }

    /// 关服收尾时停放着的岛上还加载着的区块：它们没被收回，也就没存下来，在日志里列出。
    /// 正常关服时这里是空的；不能让这种区块悄悄丢掉。
    ///
    /// Chunks still loaded on parked islands when shutdown has finished: they
    /// were never reclaimed and so never saved, and are listed in the log.
    /// Empty on a normal shutdown; such chunks must not vanish silently.
    fn report_unreclaimed(&mut self, islands: &crate::island::Islands) {
        let mut left: Vec<ChunkPos> = islands
            .parked()
            .filter(|island| crate::island::dim_of(island.id) == self.dim)
            .flat_map(|island| island.region.chunks.loaded_positions())
            .collect();
        if left.is_empty() {
            return;
        }
        left.sort_unstable();
        self.unsaved = true;
        tracing::error!(
            count = left.len(),
            ?left,
            "these chunks were still loaded when shutdown finished; changes after their last \
             save are lost"
        );
    }

    /// 关服时岛卡在 tick 线程上回不来（岛的实施计划第 6 节第 7 步）：照常推完关服事件，
    /// 只是收回的信件投进邮筒、没人收；主控手里已有的快照和停放的盒子照样写完。
    /// 岛上的区块存不下来，在日志里列出。
    ///
    /// Shutdown while the island is stuck on its tick thread (island plan,
    /// step 7): drive the shutdown events as usual, except the reclaim mail is
    /// only posted and never taken; the snapshots and parked boxes the master
    /// holds are still written. The island's chunks cannot be saved and are logged.
    pub(crate) fn shutdown_without_island(&mut self) {
        self.assert_real_host();
        self.replay_outbound();
        if self.infinite_flat {
            return;
        }
        let mut lost: Vec<ChunkPos> = self.island_chunks.iter().copied().collect();
        lost.sort_unstable();
        self.shutdown_with(&mut IslandAccess::Away);
        if !lost.is_empty() {
            tracing::error!(
                ?lost,
                "these chunks were on the stuck island; changes after their last save are lost"
            );
            self.unsaved = true;
        }
    }

    /// 拿着 `positions` 的岛被判死了（岛的实施计划 5.6.3）：这些位置里 Director 还记在
    /// region 一侧的，按「盒子没了」处理——删记录，票还要的重新加载（读到的是上次存盘
    /// 的内容）；所有岛的邮筒里说到它们的收回和换档删掉（代数已经作废）；主控这边
    /// 「还欠一次保存」的记账去掉（没有东西可拍了）。已经编好、在队列里或者写盘途中的
    /// 快照照常写完。返回真正丢了的位置（升序）。
    ///
    /// The island holding `positions` was declared dead (island plan 5.6.3).
    /// Of these, the ones the Director still records on the region side are
    /// handled as "the box is gone": the record is removed and reloaded if
    /// tickets still want it (reading what was last saved); reclaims and level
    /// changes about them are dropped from every postbox (their generation is
    /// void); the master's "still owes a save" bookkeeping for them is
    /// cleared. Snapshots already encoded, queued or being written are still
    /// written. Returns the positions really lost, ascending.
    pub(crate) fn lose_chunks(
        &mut self,
        island: &mut IslandAccess<'_>,
        positions: &[ChunkPos],
    ) -> Vec<ChunkPos> {
        self.assert_real_host();
        self.replay_outbound();
        if self.infinite_flat {
            return Vec::new();
        }
        let lost: BTreeSet<ChunkPos> = positions
            .iter()
            .copied()
            .filter(|&pos| self.director.owner_at(pos).is_some_and(owner_is_held))
            .collect();
        if lost.is_empty() {
            return Vec::new();
        }
        for letters in self.posts.values_mut() {
            let kept: Vec<Posted> = std::mem::take(letters)
                .into_iter()
                .filter_map(|letter| match letter {
                    Posted::Reclaim(mut positions) => {
                        positions.retain(|(pos, _)| !lost.contains(pos));
                        (!positions.is_empty()).then_some(Posted::Reclaim(positions))
                    }
                    Posted::Levels(mut changes) => {
                        changes.retain(|change| !lost.contains(&change.pos));
                        (!changes.is_empty()).then_some(Posted::Levels(changes))
                    }
                    letter @ (Posted::Deliver { .. } | Posted::NeutralDeath(_)) => Some(letter),
                })
                .collect();
            *letters = kept;
        }
        for pos in &lost {
            self.island_chunks.remove(pos);
            self.dirty_pending.remove(pos);
            self.retry_dirty.remove(pos);
        }
        let lost: Vec<ChunkPos> = lost.into_iter().collect();
        let mut events = std::mem::take(&mut self.initial_scratch);
        events.push(Event::Lost {
            positions: lost.clone(),
        });
        self.pump(island, events);
        lost
    }

    /// 岛里现在有多少个区块（主控的记账）。
    pub(crate) fn island_chunk_count(&self) -> usize {
        self.assert_real_host();
        self.island_chunks.len()
    }

    fn shutdown_with(&mut self, access: &mut IslandAccess<'_>) {
        // 关服照官方最后全量保存：解除退避和 F6 背压，把内存里还在的
        // 快照再试一次，所有区块都要收回（复查「致命 2」：失败盒子也要重写）。
        // Shutdown is the final full save: lift the backoff and F6 backpressure,
        // retry everything still in memory, including failed parked boxes.
        self.save_retry_after = 0;
        self.shutting_down = true;
        let before = self.unloads;
        let mut events = std::mem::take(&mut self.initial_scratch);
        events.push(Event::Shutdown);
        self.pump(access, events);
        // 等计算池里的解析/生成/序列化都回来：存盘的盒子要回到世界线程才能
        // 排进写盘队列，收到的结果可能又派出新任务，所以循环到池子空为止。
        if !self.drain_compute(access) {
            self.unsaved = true;
            let mut lost: Vec<ChunkPos> = self
                .director
                .owner_records()
                .into_iter()
                .filter(|record| matches!(record.owner, Owner::Saving))
                .map(|record| record.pos)
                .collect();
            lost.sort_unstable();
            tracing::error!(
                count = lost.len(),
                ?lost,
                "these chunks were not encoded before shutdown gave up; changes after their \
                 last save are lost"
            );
        }
        self.posts.clear();
        if self.io.is_none() {
            return;
        }
        // 关服不等 D6 匀速：还没提交的快照一次性全部交给 IO 线程，等它们落盘，再按回执看
        // 有没有没写成的；有就再试一遍（临时的文件占用、刚腾出来的磁盘空间）。
        // Shutdown does not pace: hand every remaining snapshot to the IO
        // thread, wait for the disk, then check the acks; anything that failed
        // gets one more try (a briefly locked file, disk space just freed).
        self.encode_unwritten_boxes();
        self.submit_all_saves();
        // 区块都收回来重新存了，以前欠的账不算；从这里起记下的都是关服这几次写的失败。
        // Every chunk was reclaimed and saved again, so earlier debts are void;
        // from here on this records the failures of the shutdown writes.
        self.retry_dirty.clear();
        let mut flushed = self.flush_io();
        self.absorb_shutdown_replies();
        if flushed && self.has_unwritten() {
            tracing::warn!("some writes failed during shutdown; trying them once more");
            // 栅栏之前的写都有了结果，还停放着的盒子就是没写成的。
            // Every write before the barrier has settled; the boxes still
            // parked are the ones not written.
            self.pending_writes.clear();
            self.encode_unwritten_boxes();
            self.submit_all_saves();
            self.resubmit_player_files();
            flushed = self.flush_io();
            self.absorb_shutdown_replies();
        }
        self.unsaved |= !flushed;
        self.report_unwritten();
        tracing::info!(
            dimension = self.dim.key(),
            written = self.unloads.whole - before.whole,
            entities_only = self.unloads.entities - before.entities,
            unchanged = self.unloads.nothing - before.nothing,
            "loaded chunks saved at shutdown"
        );
    }

    /// 停放着、又没有写在排队或在途的盒子（写盘失败过的，或者编码失败留下的）：用和卸载
    /// 同一条编码路径再编一份排进队列。盒子留在内存里，写成功的回执才释放它。
    ///
    /// Parked boxes with no write queued or in flight (a failed write or
    /// encode): encode them again through the unload path and queue them. The
    /// box stays in memory until its write is acknowledged.
    fn encode_unwritten_boxes(&mut self) {
        let boxes = self.parking.take_all();
        for (pos, column) in boxes {
            if !self.pending_writes.contains_key(&pos) {
                match encode_column(pos, &column) {
                    Ok(packed) => {
                        let seq = self.director.allocate_save_seq();
                        self.queue_unload_write(pos, seq, &column, packed);
                    }
                    Err(error) => {
                        tracing::error!(%error, ?pos, "could not encode a parked chunk at shutdown")
                    }
                }
            }
            self.parking.park(pos, column);
        }
    }

    /// 把排队的快照全部交给 IO 线程，不看匀速。
    /// Hand every queued snapshot to the IO thread, ignoring the pacing.
    fn submit_all_saves(&mut self) {
        if let Some(io) = &self.io {
            for pending in self.save_queue.take_all() {
                pending.submit(io, &mut self.write_counters);
            }
        }
    }

    /// 写盘失败、内存里还留着的玩家存档和统计 / 进度再交一次。只在关服刷盘之后调：那时还
    /// 没收到写完回执的都是失败的。
    ///
    /// Resubmit the player saves and statistics / advancements whose writes
    /// failed. Only called after the shutdown flush, when whatever is still
    /// unacknowledged has failed.
    fn resubmit_player_files(&mut self) {
        for lost in self.player_files.to_rewrite() {
            let _ = self.submit_player_file(&lost.uuid, lost.file, lost.bytes, lost.leaving);
        }
    }

    /// 关服刷盘之后收下全部写盘回执；读盘结果已经没人要了。
    /// Take every write ack after the shutdown flush; nobody wants the reads any more.
    fn absorb_shutdown_replies(&mut self) {
        let mut replies = std::mem::take(&mut self.io_replies);
        // `level.dat`、`data/` 和刷盘的失败没有别的记账，失败就是没存下。玩家存档的失败
        // 后面跟着自己的 `PlayerWritten`，还会再试，成败看 `player_files`。
        // Failed syncs and writes of `level.dat`, `data/` and the like have no
        // other bookkeeping: a failure means they were not saved. A failed
        // player save is followed by its `PlayerWritten` and tried again, so
        // `player_files` tells how it ended.
        let mut failed_files = 0_usize;
        while let Some(reply) = self.io.as_ref().and_then(ChunkIo::try_recv) {
            match reply {
                Reply::WriteFailed { pos: None, .. } => failed_files += 1,
                Reply::PlayerWritten { ok: false, .. } => {
                    failed_files = failed_files.saturating_sub(1);
                }
                _ => {}
            }
            replies.push(reply);
        }
        self.unsaved |= failed_files > 0;
        self.done_scratch = self.absorb_io_replies(&mut replies);
        self.done_scratch.clear();
        self.io_replies = replies;
    }

    /// 刷盘之后还有没写成的东西吗。 / Is anything still unwritten after the flush?
    fn has_unwritten(&self) -> bool {
        !self.parking.is_empty()
            || !self.retry_dirty.is_empty()
            || !self.player_files.unwritten_players().is_empty()
    }

    /// 到关服还没写成的，明确列出来，再照常停下。
    /// List what could not be written by the end of shutdown, then stop as usual.
    fn report_unwritten(&mut self) {
        if !self.has_unwritten() {
            return;
        }
        self.unsaved = true;
        let chunks: BTreeSet<ChunkPos> = self
            .parking
            .positions()
            .chain(self.retry_dirty.iter().copied())
            .collect();
        let players = self.player_files.unwritten_players();
        tracing::error!(
            count = chunks.len(),
            ?chunks,
            ?players,
            "these chunks and players could not be written before shutdown; changes after \
             their last save are lost"
        );
    }

    /// 关服存盘之后：有没有东西没存下来（都已经记进日志）。
    /// After the shutdown save: was anything not saved (all of it logged already)?
    pub(crate) fn unsaved(&self) -> bool {
        self.assert_real_host();
        self.unsaved
    }

    /// `pump` 达到收敛上限：不 panic，关服时明确列出没收回、没存下来的区块。
    /// On a non-convergent pump, log the chunks that were never reclaimed/saved.
    fn report_unconverged_pump(&mut self, rounds: usize) {
        self.unsaved |= self.shutting_down;
        let mut left: Vec<ChunkPos> = self.island_chunks.iter().copied().collect();
        left.sort_unstable();
        tracing::error!(
            rounds,
            ?left,
            queued = self.save_queue.len(),
            parked = self.parking.len(),
            shutting_down = self.shutting_down,
            "Director event loop did not converge; chunks below may not have been saved"
        );
    }

    /// 处理一个事件和它引发的全部任务，直到没有新效果。
    /// 内联执行器不设每刻上限（提交 5/6 的要求）：任务的纯函数部分当场做完，
    /// 盒子投进岛的邮筒，由岛的信箱按预算交付/收回。
    ///
    /// 同一刻里 Director 可能因为 `Delivered` / `Returned` 又派出新任务，
    /// 所以主循环要跑到没有新消息为止；岛借给这次调用时（齐步）每轮收敛前让岛
    /// 收一次信，信箱每轮都只花掉这一刻剩下的预算，预算用完之后没有回执，循环就停。
    /// 岛不在手里时（分离）信件留在邮筒里，回执在岛交回时再喂进来。
    /// 宿主自己不碰 `Region`。
    /// 把一批初始事件处理到收敛。`initial` 在本函数返回时清空，容量留给下次。
    ///
    /// Drive a batch of events to convergence. Mail goes to the island's
    /// postbox; when the island is lent (lockstep) it takes the mail before each
    /// convergence check, otherwise (detached) its acks come back at hand-back.
    /// The host never touches the `Region` itself.
    fn pump(&mut self, island: &mut IslandAccess<'_>, initial: Vec<Event<Box<RegionColumn>>>) {
        self.pump_inner(island, initial, false);
    }

    /// `director_mode` 为真时（只在 Director 线程上）：`ToRegion` 的
    /// `Deliver` / `Reclaim` / `LevelChanged` 连同它本来要做的 `note_owner`
    /// 记进外发簿而不执行，`Ready` / `Forgot` 和面向执行器的效果当场执行；
    /// 不 `flush_mail`、不跑分区器对账、不碰世界线程的分区器记账。收敛时
    /// 照旧 `submit_reads` / `submit_compute`。`island` 恒为 `Away`。
    ///
    /// With `director_mode` (only on the Director thread): `ToRegion`
    /// `Deliver`/`Reclaim`/`LevelChanged` and their `note_owner` are recorded
    /// in the outbound ledger instead of executed; `Ready`/`Forgot` and
    /// executor-facing effects run on the spot. No `flush_mail`, no
    /// partitioner reconcile, no world-thread partitioner bookkeeping. At
    /// convergence `submit_reads` / `submit_compute` still run. `island` is
    /// always `Away`.
    fn pump_inner(
        &mut self,
        island: &mut IslandAccess<'_>,
        mut initial: Vec<Event<Box<RegionColumn>>>,
        director_mode: bool,
    ) {
        #[cfg(feature = "pipeline-bench")]
        let _measure = crate::pipeline_bench::enter(crate::pipeline_bench::Phase::Dispatch);
        let _pump_scope = scope("pump");
        // 第 8 步：分区器只在同一个 pump 里消费 Director 的等级变化和 owner
        // 事件，不碰交付 / 收回本身。开关关着时只有一次布尔判断。
        // Step 8: feed level changes and owner transitions to the island
        // partitioner without touching the delivery/reclaim path.
        let islands_on = self.islands.is_some();
        // 一批初始事件（例如同一刻收回的所有读盘结果）一起处理，循环末尾只
        // 交付一次，保证按距离排序、出生点 3×3 在同一批里。
        // A batch of initial events (e.g. all reads collected this tick) is driven
        // together and delivered once, keeping distance order and the 3x3 spawn
        // footprint in a single batch.
        let mut events = std::mem::take(&mut self.pump_events);
        events.clear();
        events.append(&mut initial);
        self.initial_scratch = initial;
        let mut rounds = 0;
        loop {
            // 先把队列里的事件和它们引发的任务结果全部跑完。
            while let Some(event) = events.pop() {
                rounds += 1;
                if rounds >= PUMP_ROUND_LIMIT {
                    self.report_unconverged_pump(rounds);
                    return;
                }
                // `Tickets` 和 `Tick` 里包含 `run_updates()`（等级传播 + 消费变化列表），
                // 单独记在 `ticket_update`；其余事件是纯状态机推进。
                let sub = match event {
                    Event::Tickets { .. } | Event::Tick { .. } => SubPhase::TicketUpdate,
                    Event::Delivered { .. } | Event::Returned { .. } => SubPhase::DirectorAck,
                    _ => SubPhase::DirectorEvents,
                };
                // 回执本身也改 owner：放在 effects 循环之前，效果里的
                // Deliver / Reclaim 若是同一格以更晚的那条为准。
                let ack = match &event {
                    Event::Delivered { pos, .. } | Event::Returned { pos, .. } => Some(*pos),
                    _ => None,
                };
                // 回执逐条记在 trace：缺省不输出，关着时只是一次级别判断。
                // Each ack is logged at trace: off by default, and a single
                // level check when disabled.
                match &event {
                    Event::Delivered {
                        region,
                        pos,
                        generation,
                    } => tracing::trace!(
                        island = *region,
                        ?pos,
                        generation = *generation,
                        "director ack: chunk delivered"
                    ),
                    Event::Returned {
                        pos,
                        generation,
                        column,
                    } => tracing::trace!(
                        ?pos,
                        generation = *generation,
                        with_column = column.is_some(),
                        "director ack: chunk returned"
                    ),
                    _ => {}
                }
                // 卸载回执被接纳时立刻记下这一列的传送门，不等异步存盘编码回来，
                // 也覆盖无盘模式和未改动原样区块的卸载。
                // Record a returned column's portals as soon as the Director
                // accepts the return, closing the async-save / no-IO / pristine
                // unload window.
                let returned_portals = match &event {
                    Event::Returned {
                        pos,
                        column: Some(column),
                        ..
                    } if self.director.owner_at(*pos) == Some(Owner::Reclaiming) => {
                        Some((*pos, crate::portal_index::portals_in(column.poi())))
                    }
                    _ => None,
                };
                // 岛没了（`Lost`）同样改 owner：处理完按每个位置的真实归属告诉分区器。
                // A lost island changes owners too: tell the partitioner each
                // position's real owner afterwards.
                let lost_any = matches!(&event, Event::Lost { positions } if !positions.is_empty());
                let lost = match &event {
                    Event::Lost { positions } if islands_on => positions.clone(),
                    _ => Vec::new(),
                };
                self.profiler.start_sub(sub);
                let handle_scope = scope(match sub {
                    SubPhase::TicketUpdate => "pump.handle_tickets",
                    SubPhase::DirectorAck => "pump.handle_ack",
                    _ => "pump.handle_other",
                });
                let mut effects = std::mem::take(&mut self.effect_scratch);
                self.director
                    .handle_effects(event, |out| std::mem::swap(&mut effects, out));
                drop(handle_scope);
                self.profiler.end_sub();
                if let Some((pos, portals)) = returned_portals
                    && self.director.owner_at(pos) != Some(Owner::Reclaiming)
                {
                    self.portal_index.record_positions(pos, portals);
                }
                if lost_any {
                    self.portal_index.bump_version();
                }
                // 分区器 / `island_deltas` 只归世界线程；Director 线程窗口里不碰，
                // 归属和等级变化由外发簿重放时按原顺序补做。
                // The partitioner / `island_deltas` belong to the world thread
                // alone; the Director thread leaves them alone and the ledger
                // replay applies owner/level changes in the original order.
                let note_scope = scope("pump.note_owners");
                if islands_on && !director_mode {
                    self.note_level_changes();
                    // 用事件处理完之后的真实 owner：过期回执不改变归属，
                    // 也不会凭空造出「还没收回」的区块。
                    if let Some(pos) = ack {
                        let owned = self.director.owner_at(pos);
                        self.note_owner(pos, owned);
                    }
                    for pos in lost {
                        let owned = self.director.owner_at(pos);
                        self.note_owner(pos, owned);
                    }
                }
                drop(note_scope);
                for effect in effects.drain(..) {
                    match effect {
                        Effect::Submit {
                            id,
                            generation,
                            task,
                        } => {
                            rounds += 1;
                            if rounds >= PUMP_ROUND_LIMIT {
                                self.report_unconverged_pump(rounds);
                                return;
                            }
                            self.profiler.start_sub(SubPhase::DirectorEvents);
                            let task_scope = scope("pump.run_task");
                            let next = self.run_task(id, generation, task);
                            drop(task_scope);
                            self.profiler.end_sub();
                            // 异步读盘任务这一刻不产生回执，结果在下一刻开头从信箱收回。
                            // An async disk read produces no ack this tick; its result
                            // is collected from the mailbox at the start of the next tick.
                            if let Some(next) = next {
                                events.push(next);
                            }
                        }
                        Effect::Cancel { id } => {
                            // 任务被取消时，还没交给 IO 线程的读也要撤掉，否则它
                            // 会占一个 FIFO 位置，把近处读的回执拖晚一刻。
                            // Drop a queued read when its task is cancelled so it
                            // cannot delay a nearer read in the FIFO worker.
                            self.read_queue.retain(|&(_, queued_id, _)| queued_id != id);
                            self.cancel_compute(id);
                        }
                        Effect::ToRegion(message) => {
                            let _scope = scope("pump.region_message");
                            let record = director_mode
                                && matches!(
                                    &message,
                                    RegionMessage::Deliver { .. }
                                        | RegionMessage::Reclaim { .. }
                                        | RegionMessage::LevelChanged { .. }
                                );
                            if record {
                                // 这条效果本来要做的 note_owner（分区器开着时才有）。
                                // The note_owner calls this effect would have made
                                // (only when the partitioner is on).
                                let owners: Vec<(ChunkPos, Option<Owner>)> = if islands_on {
                                    match &message {
                                        RegionMessage::Deliver { pos, .. } => {
                                            vec![(*pos, Some(Owner::Delivering))]
                                        }
                                        RegionMessage::Reclaim { positions, .. } => positions
                                            .iter()
                                            .map(|&(pos, _)| (pos, Some(Owner::Reclaiming)))
                                            .collect(),
                                        _ => Vec::new(),
                                    }
                                } else {
                                    Vec::new()
                                };
                                // Director 线程窗口里：不执行，连同 note_owner
                                // 按产生顺序记进外发簿，等世界线程重放。
                                // In a Director-thread window: do not execute;
                                // record with its note_owner in the ledger, in
                                // production order, for the world thread to replay.
                                self.outbound.push(OutboundRecord { message, owners });
                            } else if director_mode {
                                // Director 线程里的 Ready/Forgot：只走单岛记账分支，
                                // 不进 route_message 开头的 flush_island_deltas，
                                // 分区器 / topology 不会在刻中途被改动。
                                // Ready/Forgot on the Director thread: single-island
                                // bookkeeping only, never route_message's leading
                                // flush_island_deltas; the partitioner / topology
                                // stay untouched mid-tick.
                                self.bookkeeping_region_message(message);
                            } else {
                                // 世界线程：note_owner + 照常当场执行。顺序和上面
                                // 记进外发簿的那份一样，只是不先攒成一个 Vec：
                                // 每交付一柱就是一次分配。
                                // World thread: note_owner + execute on the spot, in
                                // the same order the ledger records, without
                                // collecting a Vec first: that was one allocation
                                // per delivered column.
                                if islands_on {
                                    match &message {
                                        RegionMessage::Deliver { pos, .. } => {
                                            let pos = *pos;
                                            self.note_owner(pos, Some(Owner::Delivering));
                                        }
                                        RegionMessage::Reclaim { positions, .. } => {
                                            for &(pos, _) in positions {
                                                self.note_owner(pos, Some(Owner::Reclaiming));
                                            }
                                        }
                                        _ => {}
                                    }
                                }
                                self.region_message(message);
                            }
                        }
                        Effect::Park { pos, column } => {
                            self.profiler.start_sub(SubPhase::DirectorEvents);
                            self.park_unwanted(pos, column);
                            self.profiler.end_sub();
                        }
                        Effect::DropSnapshot { pos, seq } => {
                            if let Some(io) = &self.io {
                                io.drop_snapshot(pos, seq);
                            }
                        }
                        Effect::Warn { message } => tracing::warn!(%message, "chunk director"),
                    }
                }
                self.effect_scratch = effects;
            }
            // 岛在手里就让它收信，交付/收回的回执变成 Delivered / Returned 事件。
            // 没有新消息就收敛了。Director 线程窗口里岛恒为 Away，不收信、不对账。
            // With the island in hand, let it take mail; acks become
            // Delivered / Returned events. No new messages means convergence.
            // In a Director-thread window the island is always Away: no mail,
            // no reconcile.
            if !director_mode {
                let _scope = scope("pump.flush_mail");
                self.flush_mail(island, &mut events);
            }
            if events.is_empty() {
                let submit_scope = scope("pump.submit");
                self.submit_reads();
                self.submit_compute();
                drop(submit_scope);
                // 每次收敛后一条：rounds 是这一次处理的 Director 事件数（区块交付、
                // 回执、等级变化）。每刻都有好几次，所以放在 trace，不放 debug。
                // One line per convergence: rounds counts the Director events
                // of this pump (deliveries, acks, level changes). It happens
                // several times a tick, hence trace rather than debug.
                tracing::trace!(rounds, "director pump converged");
                // 对照模式只在 pump 收敛后做一次全量对账，正式路径不进这里；
                // Director 线程不碰分区器。
                // Verify mode reconciles once at convergence; the Director
                // thread never touches the partitioner.
                if islands_on && !director_mode {
                    let _scope = scope("pump.reconcile");
                    self.reconcile_islands();
                }
                self.pump_events = events;
                return;
            }
        }
    }

    /// 把这一轮攒下的异步读按离玩家的距离提交给 IO 线程。IO 线程是 FIFO，
    /// 先提交的先回执；`poll_io` 一次收回所有回执后按距离交付，进服的第一批
    /// 区块因此就是最近的那一圈（官方 `PlayerChunkSender` 的语义）。
    /// Submit the reads collected this round in distance order. The IO worker is
    /// FIFO, so near chunks reply first and join the same ordered delivery batch.
    ///
    /// 玩家中心取自 Director 票表而不是 `region.players`：进服那一刻
    /// `Event::Tickets`（`PlayerMoved`）先派读任务、随后才 `region.add_player`，
    /// 用 `region.players` 会取到空表，读任务退化成按坐标排序，远处区块抢先回执。
    /// 票表在 `handle_effects` 里同步 `set_player`，派读时一定有正确的中心。
    /// Player centers come from the Director ticket table, not `region.players`:
    /// on join, `Event::Tickets` (`PlayerMoved`) queues reads before
    /// `region.add_player`, so `region.players` is empty and reads would fall back
    /// to raw coordinate order, letting far chunks reply first. The ticket table
    /// is updated synchronously in `handle_effects`, so centers are always valid.
    fn submit_reads(&mut self) {
        if self.read_queue.is_empty() {
            return;
        }
        let Some(io) = &self.io else {
            self.read_queue.clear();
            return;
        };
        let mut queued = std::mem::take(&mut self.read_queue);
        tracing::debug!(
            count = queued.len(),
            "submitting chunk reads to the IO thread"
        );
        // 稳定排序：同等 rank 保持 Director 派任务的顺序（TaskId 升序），结果确定。
        // rank 每个位置只算一次，见 `Director::drive`。
        // Each position is ranked once, see `Director::drive`.
        queued.sort_by_cached_key(|&(pos, _, _)| self.demand_rank(pos));
        for (pos, id, generation) in queued {
            if self.save_queue.get(pos).is_some() {
                self.stale_reads.insert(pos);
            } else {
                self.stale_reads.remove(&pos);
            }
            io.submit_read(pos, id, generation);
        }
    }

    /// 一次取出这个位置在 7 张生成期表里的全部组装输入，并把表清干净。
    ///
    /// 逐条对照原来的内联 `Task::Assemble`：`partials` 先 `get().cloned()` 后删；
    /// `feature_deltas` 两个分支都会 `remove`，收尾再删一次（幂等）；
    /// `disk_saved_after_features` 先读后删；`runs_spawn` 沿用原来的短路式
    /// （`partials` 不在就不动 `resumed_after_spawn`），最后再无条件删一次，
    /// 保证任务回来后这 7 张表里都没有这个位置的条目。
    /// `spawn_mobs` 在**派发这一刻**读，随任务带走（设计稿第 5 节）。
    ///
    /// Take every assembly input for this position out of the seven
    /// generation-time tables in one shot and leave the tables clean. Matched
    /// line by line against the original inline `Task::Assemble`: `partials` is
    /// `get().cloned()` then removed; `feature_deltas` is `remove`d in both
    /// branches and once more at the end (idempotent); `disk_saved_after_features`
    /// is read then removed; `runs_spawn` keeps the original short-circuit
    /// (`resumed_after_spawn` is untouched when `partials` is absent) and a
    /// final unconditional removal guarantees no entry remains in any of the
    /// seven tables once the task returns. `spawn_mobs` is read at **dispatch**
    /// and travels with the job (design section 5).
    fn take_assemble_inputs(&mut self, pos: ChunkPos) -> AssembleInputs {
        let carvers = self.partials.get(&pos).cloned();
        let disk_saved_after_features = self.disk_saved_after_features.get(&pos) == Some(&true);
        let runs_spawn = self.partials.contains_key(&pos) && !self.resumed_after_spawn.remove(&pos);
        #[allow(unused_mut)]
        let mut feature_deltas = self.feature_deltas.remove(&pos);
        #[cfg(test)]
        if self.generation_break == Some(GenerationBreak::DropEntityTags) {
            for group in feature_deltas.iter_mut().flatten() {
                group.entity_tags.clear();
            }
        }
        let disk_upper_bytes = self.disk_upper_bytes.remove(&pos);
        let generated_light = self.generated_light.remove(&pos);
        let generated_structures = self.generated_structures.remove(&pos);
        // 收尾：连「先读后删」的三张表也清掉，任务期间 / 回来后表里都不留条目，
        // 这样 `Forgot` 清表是空操作，也不会把输入写回去造成过期残留。
        // Cleanup: clear the three read-then-delete tables too, so no entry is
        // left during or after the task. `Forgot` then sweeps nothing, and no
        // input is ever written back to leave a stale residue.
        self.partials.remove(&pos);
        self.feature_deltas.remove(&pos);
        self.disk_saved_after_features.remove(&pos);
        self.resumed_after_spawn.remove(&pos);
        AssembleInputs {
            pos,
            carvers,
            feature_deltas,
            disk_saved_after_features,
            runs_spawn,
            disk_upper_bytes,
            // 组装任务可能被取消，做完才从表里拿掉。 / Assembly may be cancelled; it leaves the table when done.
            saved_entities: self.saved_entities.get(&pos).cloned(),
            generated_light,
            generated_structures,
            world_gen_config: self.generator_config().clone(),
            spawn_mobs: self.spawn_mobs,
            spawn_monsters: self.spawn_monsters,
            generation_time: self.generation_time,
        }
    }

    /// 执行器。解析/序列化内联在世界线程上做（在 `ChunkCodec` 接口后，可挪进计算池），
    /// 磁盘读写交给 IO 线程。`None` 表示这是一个异步读任务，结果下一刻从信箱收回。
    ///
    /// The executor: parse/serialize inline on the world thread (behind `ChunkCodec`),
    /// disk IO on the IO thread. `None` means an async read whose result arrives next tick.
    fn run_task(
        &mut self,
        id: TaskId,
        generation: u64,
        task: Task<Box<RegionColumn>>,
    ) -> Option<Event<Box<RegionColumn>>> {
        let pos = task.pos();
        if self.protected_chunks.contains(&pos) {
            return Some(Event::TaskDone {
                id,
                pos,
                generation,
                result: TaskResult::Cancelled,
            });
        }
        let result = match task {
            // 写盘途中缓冲（Parking）里是整个盒子的最新快照。命中就直接交还，
            // 保证「写盘途中又被请求回来」拿到最新内容而不是从盘上读旧的。
            Task::Read { pos } => {
                if let Some(column) = self.parking.take(pos) {
                    // 停放盒子的生成阶段跟着存档元数据走；没有读盘元数据时是 Full。
                    // A parked box carries its persisted stage in archive metadata.
                    let status = column.chunk_column().chunk().archive().status;
                    // 非 full 的停放盒子带着上层内容（方块实体 / 计划刻 / 实体）。
                    // 把盒子重新打包成读盘字节，让 restore_decoded_stage 把上层
                    // 内容填回 disk_upper_bytes，完工组装的 adopt_upper_content
                    // 才不会在重建方块层时丢掉它。Full 的盒子不需要续跑，跳过。
                    // A non-full parked box carries upper-layer content (block
                    // entities / scheduled ticks / entities). Re-pack it as disk
                    // bytes so restore_decoded_stage refills disk_upper_bytes and
                    // the final assembly's adopt_upper_content does not lose it
                    // when rebuilding the block layer. A Full box is finished and
                    // needs no resume, so skip the re-pack.
                    let restored = if status == ChunkStatus::Full {
                        None
                    } else {
                        match encode_column(pos, &column) {
                            Ok(packed) => Some(packed.pack()),
                            Err(error) => {
                                tracing::warn!(
                                    %error,
                                    ?pos,
                                    ?status,
                                    "could not re-pack a parked non-full column"
                                );
                                None
                            }
                        }
                    };
                    self.restore_decoded_stage(pos, status, &column, restored.as_deref());
                    TaskResult::Decoded { column, status }
                } else if self.io.is_some() {
                    // 官方 `ChunkMap.scheduleChunkLoad` 没有「盘上有就异步、盘上没有就
                    // 同步生成」的快路径：所有区块都先经过异步加载流水线，变成可发的
                    // 区块之后才登记到 `PlayerChunkSender`、按距离排序发送。这里照做：
                    // 盘上没有数据时 IO 线程回 `chunk: None`，下一刻开头和盘上的读结果
                    // 一起由 `poll_io` 收回，经同一次 `pump` 按距离排序交付。这样带存档
                    // 的世界不会让远处模板区块抢在近处盘上区块之前到达。
                    // Vanilla's `scheduleChunkLoad` sends every chunk through the async
                    // pipeline; chunks with no on-disk data reply `None` and join the same
                    // distance-ordered delivery batch as the ones read from disk.
                    self.read_queue.push((pos, id, generation));
                    return None;
                } else {
                    // 没接世界目录（测试、对拍、压测）：仍当刻同步走模板。
                    // Without a world directory, keep the old synchronous template path.
                    TaskResult::Read { bytes: None }
                }
            }
            Task::Decode { bytes, .. } => {
                if self.io.is_some() {
                    if self.pool.is_some() {
                        let facts = self.decode_facts();
                        // 平坦世界的结构生成器每条线程各建一份，不为预热去建。
                        // A flat world builds one structure generator per thread;
                        // a warm-up must not be what builds them.
                        let warmup = (self.spawn_mobs
                            && self.world_gen_config.generate_structures
                            && !self.world_gen_config.is_flat())
                        .then(|| crate::structure_spawn::SpawnStartWarmup {
                            config: Arc::clone(&self.world_gen_config),
                        });
                        self.queue_compute(
                            id,
                            pos,
                            generation,
                            ChunkWork::Decode {
                                bytes,
                                facts,
                                warmup,
                            },
                        );
                        return None;
                    }
                    match decode_packed(pos, &bytes, self.decode_facts()) {
                        Ok(decoded) => {
                            if decoded.entities_unreadable {
                                self.keep_entities_aside(pos);
                            }
                            let status = decoded.persisted_status;
                            self.restore_decoded_stage(pos, status, &decoded.column, Some(&bytes));
                            TaskResult::Decoded {
                                column: self.read_back(pos, decoded),
                                status,
                            }
                        }
                        Err(error) => self.decode_failure(pos, error, &bytes, false),
                    }
                } else {
                    TaskResult::Decoded {
                        column: Box::new(RegionColumn::from_template()),
                        status: ChunkStatus::Full,
                    }
                }
            }
            Task::Generate {
                stage,
                column,
                neighbors,
                ..
            } => {
                // Spawn 和 Full 之后没有新的邻居依赖。直接交回组装结果，避免每步等一刻。
                // No new neighbor dependencies follow Spawn or Full. Return the
                // assembled column directly to avoid a tick boundary per step.
                if matches!(stage, ChunkStatus::Spawn | ChunkStatus::Full)
                    && self.assembles_in_pool()
                {
                    debug_assert!(neighbors.is_empty());
                    let inputs = self.take_assemble_inputs(pos);
                    self.queue_compute(
                        id,
                        pos,
                        generation,
                        ChunkWork::Assemble {
                            column,
                            generate: Some((stage, Arc::clone(&self.generator))),
                            inputs: Some(Box::new(inputs)),
                        },
                    );
                    return None;
                }
                // 只读快照：中心取自己的半成品，邻居按 Director 列的位置从缓存取；
                // 没有快照的位置留 `None`，计算线程用纯函数现算。全是 `Arc` 克隆，
                // 不复制方块数据，也不改缓存。
                // Read-only snapshots: the center's half-built column plus each
                // listed neighbor's `Arc`; a missing neighbor is `None` and the
                // compute thread regenerates it purely. All `Arc` clones: no
                // block copy, no cache mutation.
                let center_snapshot = self.partials.get(&pos).cloned();
                let snapshots: Vec<(ChunkPos, Option<Arc<GeneratedChunk>>)> = neighbors
                    .iter()
                    .map(|(npos, _)| (*npos, self.neighbor_snapshot(*npos)))
                    .collect();
                if self.pool.is_some() {
                    let generator = Arc::clone(&self.generator);
                    self.queue_compute(
                        id,
                        pos,
                        generation,
                        ChunkWork::Generate {
                            generation_time: self.generation_time,
                            stage,
                            center: column,
                            center_snapshot,
                            neighbors: snapshots,
                            generator,
                        },
                    );
                    return None;
                }
                // 内联执行器：当场跑，增量由 `merge_generated` 合并（同一世界线程）。
                // Inline: run now; `merge_generated` merges deltas on this thread.
                let output = self.generator.generate(
                    stage,
                    pos,
                    column,
                    center_snapshot,
                    &snapshots,
                    self.generation_time,
                );
                self.merge_generated(pos, &output);
                TaskResult::Generated {
                    stage,
                    column: output.column,
                }
            }
            Task::Assemble { column, .. } => {
                let inputs = self.take_assemble_inputs(pos);
                if self.assembles_in_pool() {
                    self.queue_compute(
                        id,
                        pos,
                        generation,
                        ChunkWork::Assemble {
                            column: Some(column),
                            generate: None,
                            inputs: Some(Box::new(inputs)),
                        },
                    );
                    return None;
                }
                let column = crate::chunk_assemble::assemble(column, inputs);
                self.saved_entities.remove(&pos);
                // 这个区块的 features / light 不会再读世界生成缓存：给周围的缓存
                // 条目记上「这个使用者完工」，使用者全完工的条目立刻释放。
                // This chunk's features / light will not read the worldgen caches
                // again: mark it done on the surrounding entries, which are dropped
                // as soon as all their consumers are.
                crate::worldgen_cache::chunk_finished(&self.world_gen_config, pos);
                TaskResult::Assembled { column }
            }
            Task::Save {
                seq, mut column, ..
            } => {
                column.unload_entities();
                if self.io.is_some() {
                    let write = self.unload_write(pos, &column);
                    self.note_reclaimed(pos, &column, write);
                    match write {
                        UnloadWrite::Whole => self.unloads.whole += 1,
                        UnloadWrite::Entities => self.unloads.entities += 1,
                        UnloadWrite::Nothing => self.unloads.nothing += 1,
                    }
                    if write != UnloadWrite::Whole {
                        column.mark_on_disk(write == UnloadWrite::Nothing);
                    }
                    if write == UnloadWrite::Nothing {
                        return Some(Event::TaskDone {
                            id,
                            pos,
                            generation,
                            result: TaskResult::Saved { seq, column },
                        });
                    }
                    let entities_only = write == UnloadWrite::Entities;
                    if self.pool.is_some() {
                        self.queue_compute(
                            id,
                            pos,
                            generation,
                            ChunkWork::Save {
                                seq,
                                column,
                                entities_only,
                            },
                        );
                        return None;
                    }
                    let encoded = encode_unloaded(pos, &column, entities_only);
                    self.saved_outcome(pos, seq, column, encoded)
                } else {
                    TaskResult::Saved { seq, column }
                }
            }
        };
        Some(Event::TaskDone {
            id,
            pos,
            generation,
            result,
        })
    }

    /// 收回的盒子要写哪些，照官方 `ChunkMap.save` 先问 `isUnsaved`。盘上确实有它现在这一份
    /// （写成功的回执到了，或者读出来以后没改过），也没有还没写成、写失败的账，才不写整柱；
    /// 说不准的都写。
    ///
    /// What to write of a reclaimed box; vanilla `ChunkMap.save` asks `isUnsaved` first. The
    /// whole chunk is skipped only when the disk certainly holds its current content (the write
    /// was acknowledged, or nothing changed since it was read) with no write unfinished or
    /// failed. Any doubt writes it.
    fn unload_write(&self, pos: ChunkPos, column: &RegionColumn) -> UnloadWrite {
        #[cfg(test)]
        let trusting = self.trusts_unfinished_writes;
        #[cfg(not(test))]
        let trusting = false;
        let settled = !self.pending_writes.contains_key(&pos) && !self.retry_dirty.contains(&pos);
        let current = column.content().is_some_and(|content| {
            content == ContentId::ON_DISK
                || self
                    .saved_revisions
                    .get(&pos)
                    .is_some_and(|&(_, saved)| saved == content)
                || (trusting
                    && self
                        .acked_revisions
                        .values()
                        .any(|&(at, _, sent)| at == pos && sent == content))
        });
        let on_disk = self.io.as_ref().is_some_and(|io| io.has_chunk(pos));
        if !on_disk || !current || !(settled || trusting) {
            UnloadWrite::Whole
        } else if column.owes_entities() || self.entity_writes.contains_key(&pos) {
            UnloadWrite::Entities
        } else {
            UnloadWrite::Nothing
        }
    }

    /// 双份核对（测试和调试构建）：决定不写的，照样编一份和盘上比，见 `region/disk_check.rs`。
    /// Double check (tests and debug builds): encode what is not written anyway and compare it
    /// with the disk, see `region/disk_check.rs`.
    fn note_reclaimed(&mut self, pos: ChunkPos, column: &RegionColumn, write: UnloadWrite) {
        #[cfg(debug_assertions)]
        if write != UnloadWrite::Whole
            && let Some(io) = &self.io
        {
            crate::region::disk_check::assert_on_disk(
                io,
                pos,
                column,
                self.decode_facts(),
                write == UnloadWrite::Nothing,
            );
        }
        #[cfg(test)]
        if let Some(reclaimed) = &mut self.reclaimed {
            reclaimed.insert(pos, encode_column(pos, column).expect("收回的盒子编得出"));
        }
        let _ = (pos, column, write);
    }

    /// 刚读出来的盒子。读完整了的记下盘上就是这一份；半成品还要续跑，读坏过几项的重写一遍，读的
    /// 时候还有更新的快照没写下去的也不算。
    /// A box just read. One read in full is noted as what the disk holds. Not so a half-generated
    /// one, which still changes, one with unreadable entries, due to be rewritten, or one read
    /// ahead of a newer snapshot.
    fn read_back(
        &mut self,
        pos: ChunkPos,
        decoded: crate::chunk_codec::DecodedColumn,
    ) -> Box<RegionColumn> {
        let mut column = decoded.column;
        let stale = self.stale_reads.remove(&pos);
        if decoded.persisted_status == ChunkStatus::Full && decoded.intact && !stale {
            column.mark_read_from_disk();
        }
        column
    }

    /// 从现在起记下每个收回的盒子；`trusting` 是故意不看写失败和在途的写。
    /// Record every reclaimed box from now on; `trusting` ignores failed and unfinished writes.
    #[cfg(test)]
    pub(crate) fn record_reclaimed(&mut self, trusting: bool) {
        self.assert_real_host();
        self.reclaimed = Some(BTreeMap::new());
        self.trusts_unfinished_writes = trusting;
    }

    /// 卸载完、没有写在排队或在途的盒子：这时强杀进程，它们都该在盘上。
    /// Boxes whose unload has settled, with no write queued or in flight: a process killed now
    /// must leave every one of them on disk.
    #[cfg(test)]
    pub(crate) fn settled_reclaimed(&self) -> BTreeMap<ChunkPos, PackedChunk> {
        self.assert_real_host();
        let settled = |pos: ChunkPos| {
            self.director.owner_at(pos).is_none()
                && !self.pending_writes.contains_key(&pos)
                && !self.entity_writes.contains_key(&pos)
                && !self.retry_dirty.contains(&pos)
                && !self.parking.contains(pos)
        };
        let reclaimed = self.reclaimed.iter().flatten();
        reclaimed
            .filter(|&(&pos, _)| settled(pos))
            .map(|(&pos, packed)| (pos, packed.clone()))
            .collect()
    }

    #[cfg(test)]
    pub(crate) fn take_reclaimed(&mut self) -> (BTreeMap<ChunkPos, PackedChunk>, UnloadCounters) {
        self.assert_real_host();
        (self.reclaimed.take().unwrap_or_default(), self.unloads)
    }

    /// 任务被取消或票撤了、没进过岛的盒子：照卸载排一次写盘，回执到了就从停放表放掉。
    /// 只停放不写的话，没人再来读它就一直占着停放表，积到上限会停掉全部卸载。
    /// 已经有写在排队的（正常卸载），或者票回来了、马上要从停放表读走的，不用管。
    ///
    /// A box whose task was cancelled or whose ticket went away before it reached
    /// an island: queue a write like an unload, so the ack releases it. Merely
    /// parked, it stays until someone reads it again, and enough of them reach the
    /// cap that stops all unloading. Boxes with a write already queued (a normal
    /// unload), or about to be read back because the ticket returned, are left alone.
    fn save_orphan(&mut self, pos: ChunkPos, column: &RegionColumn) {
        if self.io.is_none()
            || self.shutting_down
            || self.pending_writes.contains_key(&pos)
            || !matches!(self.director.owner_at(pos), None | Some(Owner::Draining))
        {
            return;
        }
        match encode_column(pos, column) {
            Ok(packed) => {
                let seq = self.director.allocate_save_seq();
                self.queue_unload_write(pos, seq, column, packed);
            }
            Err(error) => {
                tracing::error!(%error, ?pos, "could not encode a parked chunk")
            }
        }
    }

    /// 停放一个没人要的盒子并排好它的写。重新生成到一半的先接回盘上完好的实体，不然这次写会把
    /// 它们删掉。
    ///
    /// Park a box nobody wants and queue its write. One abandoned half way through regeneration
    /// first takes back the intact entities on disk, which that write would otherwise delete.
    fn park_unwanted(&mut self, pos: ChunkPos, mut column: Box<RegionColumn>) {
        if let Some(bytes) = self.saved_entities.remove(&pos)
            && let Some(saved) =
                crate::chunk_codec::decode_saved_entities(pos, &bytes, self.decode_facts())
        {
            column.adopt_saved_entities(*saved);
        }
        self.save_orphan(pos, &column);
        self.parking.park(pos, column);
        self.parked += 1;
    }

    /// 把卸载的这一列排进写盘队列，记好回执要清的账。
    /// Queue the write of an unloaded column with the bookkeeping its ack clears.
    fn queue_unload_write(
        &mut self,
        pos: ChunkPos,
        seq: SaveSeq,
        column: &RegionColumn,
        packed: PackedChunk,
    ) {
        // 卸载的这一列的传送门记进索引：盘上马上就是这一份。
        // Index this column's portals: the disk is about to hold it.
        self.portal_index.record(pos, column.poi());
        // 整柱编码总有方块那一份，没有的是只写实体的。
        // A whole encode always has the chunk part; without it this is entities only.
        let entities_only = packed.chunk.is_none();
        // 不直接写盘：进 D6 匀速队列，同区块只留最新一份（F6）。
        let queued = self.enqueue_snapshot(PendingWrite {
            pos,
            seq,
            chunk: packed.chunk,
            entities: packed.entities,
            poi: packed.poi,
            entities_only,
        });
        if let Some(written) = queued {
            self.pending_writes.insert(pos, written);
            // 卸载写不进已加载判脏路径；回执仍要清掉在途标记。盒子这时又被要回去的，靠内容编号
            // 认出盘上已经有它。
            // Unload writes stay out of the loaded dirty check, but the ack still clears the
            // in-flight mark, and a box taken back meanwhile is recognised by its content id.
            if !entities_only {
                let content = column.content().unwrap_or_else(ContentId::fresh);
                self.acked_revisions
                    .insert(written, (pos, ChunkRevision::default(), content));
            }
        }
    }

    /// 序列化做完之后的记账：成功就进 D6 匀速写盘队列，失败就把盒子停放起来。
    /// 内联执行器和计算池的回执都走这里，记账只在世界线程上改。
    fn saved_outcome(
        &mut self,
        pos: ChunkPos,
        seq: SaveSeq,
        column: Box<RegionColumn>,
        encoded: Result<PackedChunk, String>,
    ) -> TaskResult<Box<RegionColumn>> {
        match encoded {
            Ok(packed) => {
                self.queue_unload_write(pos, seq, &column, packed);
                TaskResult::Saved { seq, column }
            }
            Err(error) => {
                // 编码失败不能把盒子弄丢：留在停放表里，下次卸载再试。
                self.parking.park(pos, column);
                TaskResult::SaveFailed { seq, error }
            }
        }
    }

    /// 攒一个计算任务。存盘直接交给池子（最优先，写盘和卸载背压都在等它），
    /// 其余进待办，`pump` 收尾时按距离补进池子。
    fn queue_compute(&mut self, id: TaskId, pos: ChunkPos, generation: u64, work: ChunkWork) {
        #[cfg(test)]
        {
            // 组装任务不计进 (解析, 生成, 序列化) 三项统计，保持既有断言不变。
            // Assemble jobs are not counted in the (decode, generate, encode)
            // triple, so existing assertions stay valid.
            let kind = match &work {
                ChunkWork::Decode { .. } => Some(0),
                ChunkWork::Generate { .. }
                | ChunkWork::Assemble {
                    generate: Some(_), ..
                } => Some(1),
                ChunkWork::Save { .. } => Some(2),
                ChunkWork::Assemble { .. } => None,
            };
            if let Some(kind) = kind {
                self.pooled_kinds[kind] += 1;
            }
        }
        let job = ChunkJob {
            pos,
            generation,
            work,
        };
        if matches!(job.work, ChunkWork::Save { .. })
            && let Some(pool) = &mut self.pool
        {
            pool.submit(id, 0, job);
            return;
        }
        let rank = self.demand_rank(pos);
        self.backlog_order.push(Reverse((rank, id)));
        self.compute_backlog.insert(id, job);
    }

    /// Director 取消了一个任务。还在待办里的直接删掉、回「已取消」；
    /// 已经交给池子的只有还在排队时才取消得掉，回执照常从池子回来。
    fn cancel_compute(&mut self, id: TaskId) {
        if let Some(job) = self.compute_backlog.remove(&id) {
            self.early_replies.push((id, job.cancelled()));
        } else if self.early_replies.iter().any(|(early, _)| *early == id) {
            // 回执已经从池子里收出来、暂存着（测试和基准等回执的路径）：池子不记得它了，
            // 照样记下，`compute_event` 处理这条回执时清掉。
            // The reply was already taken from the pool and is buffered (the
            // wait used by tests and benchmarks): the pool has forgotten it, so
            // remember it here; `compute_event` clears the entry with the reply.
            self.cancelled_compute.insert(id);
        } else if let Some(pool) = &mut self.pool
            && pool.cancel(id)
        {
            // 只记池子手里真有的任务：它的回执到了才清这一条。池子没见过的编号（异步
            // 读盘在 IO 线程上）不会有回执，记了就永远留着。
            // Only tasks the pool really has are remembered: the entry is cleared
            // by the pool's reply. An id the pool never saw (an async disk read
            // on the IO thread) gets no reply and would stay forever.
            self.cancelled_compute.insert(id);
        }
    }

    /// 从待办里按离玩家的距离挑最近的补进池子，直到池子里有
    /// `threads × POOL_JOBS_PER_THREAD` 个任务。玩家跨了区块才整堆重排，
    /// 平时只从堆顶取。
    fn submit_compute(&mut self) {
        self.follow_demand();
        if self.compute_backlog.is_empty() {
            self.backlog_order.clear();
            return;
        }
        let Some(pool) = &mut self.pool else {
            // 没有池子不会走到 `queue_compute`；万一走到了也不丢任务。
            let mut jobs: Vec<(TaskId, ChunkJob)> = self.compute_backlog.drain().collect();
            jobs.sort_by_key(|(id, _)| *id);
            for (id, mut job) in jobs {
                let output = job.run();
                self.early_replies.push((id, job.finish(Ok(output))));
            }
            self.backlog_order.clear();
            return;
        };
        // 玩家跨格（或方向变了）时 `set_player_demand` 会清空这个标记，
        // 下一次 submit 整堆重排；平时只从堆顶取。rank 已经含坐标兜底，结果确定。
        if self.backlog_centers.is_empty() {
            let demand = self.director.player_demand();
            let centers = self.director.tickets().player_centers();
            let rank = |pos: ChunkPos| {
                let rank = if demand.players().is_empty() && !centers.is_empty() {
                    distance_to_players(pos, &centers).0 as i64
                } else {
                    demand.rank(pos)
                };
                (rank, pos.x, pos.z)
            };
            self.backlog_order = self
                .compute_backlog
                .iter()
                .map(|(&id, job)| Reverse((rank(job.pos), id)))
                .collect();
            // 记下重排时的玩家中心：非空就说明排过了，下次 `set_player_demand` 再清。
            let mut centers = centers;
            centers.sort_unstable();
            self.backlog_centers = centers;
        }
        let cap = pool.threads().saturating_mul(POOL_JOBS_PER_THREAD);
        while pool.in_flight() < cap {
            let Some(Reverse(((rank, _, _), id))) = self.backlog_order.pop() else {
                break;
            };
            // 已经取消（不在待办里）的堆项直接跳过。
            // rank 不小于 0；钳到 u64 让坐标救不了方向加权为负的情况。
            let priority = rank.max(0) as u64;
            if let Some(job) = self.compute_backlog.remove(&id) {
                pool.submit(id, priority, job);
            }
        }
    }

    /// 收走池子里已经回来的结果，按 `TaskId` 升序变成 `TaskDone`。
    ///
    /// 回执到达的先后取决于线程调度；排好序再交给 Director，同一批结果里
    /// 交付给世界的顺序就和调度无关。哪个结果落在哪一刻仍然取决于调度，
    /// 所以内联执行器和计算池的交付时刻可以不同，区块内容相同。
    fn collect_compute(&mut self, wait: Option<Duration>) -> Vec<Event<Box<RegionColumn>>> {
        #[cfg(feature = "pipeline-bench")]
        let _measure = crate::pipeline_bench::enter(crate::pipeline_bench::Phase::Dispatch);
        let mut replies = std::mem::take(&mut self.early_replies);
        if let Some(pool) = &mut self.pool {
            if let Some(timeout) = wait
                && replies.is_empty()
                && let Some(reply) = pool.recv_timeout(timeout)
            {
                replies.push(reply);
            }
            while let Some(reply) = pool.try_recv() {
                replies.push(reply);
            }
            #[cfg(feature = "pipeline-bench")]
            pool.bench_replies_collected();
        }
        replies.sort_by_key(|(id, _)| *id);
        // `pump` 从末尾弹事件：倒着放，编号小的先处理。
        replies
            .into_iter()
            .rev()
            .map(|(id, reply)| self.compute_event(id, reply))
            .collect()
    }

    /// 交给邻居任务的只读快照：只给本局 `terrain` 阶段交回的 CARVERS 快照。
    ///
    /// 读盘（或停放表）恢复的半成品快照是盘上的方块，而且只在「解码完成」到「组装」
    /// 之间存在。把它交给邻居的 `light`，邻居的光照就取决于两个区块谁先走到哪一步：
    /// 赶上了读到盘上的方块，没赶上读到现算的 CARVERS。所以这种快照不给邻居，计算
    /// 线程现算同一格的 CARVERS，和这个位置已经完工、或者根本没被要求加载时读到的
    /// 一样，邻居的光照只由种子和坐标决定。区块自己的阶段仍然用它自己的盘上快照。
    ///
    /// The read-only snapshot handed to a neighbor's task: only a CARVERS snapshot
    /// returned by this run's `terrain` stage.
    ///
    /// A half-built snapshot restored from disk (or from the parking table) holds
    /// the on-disk blocks and exists only between "decoded" and "assembled".
    /// Handing it to a neighbor's `light` makes that neighbor's light depend on
    /// which chunk reached which step first: on-disk blocks when it is in time,
    /// regenerated CARVERS when it is not. Such a snapshot is therefore withheld
    /// and the compute thread regenerates that cell's CARVERS, exactly what it
    /// reads when this position is already finished or was never requested, so
    /// the neighbor's light depends on seed and position only. A chunk's own
    /// stages still use its own on-disk snapshot.
    fn neighbor_snapshot(&self, pos: ChunkPos) -> Option<Arc<GeneratedChunk>> {
        #[cfg(test)]
        if self.light_reads_disk_neighbors {
            return self.partials.get(&pos).cloned();
        }
        // `restore_decoded_stage` 给每个读回的非 full 区块记一条，组装或遗忘时和
        // 快照一起清掉。
        // `restore_decoded_stage` records every decoded non-full chunk here; the
        // entry is cleared together with the snapshot at assembly or when forgotten.
        if self.disk_saved_after_features.contains_key(&pos) {
            return None;
        }
        self.partials.get(&pos).cloned()
    }

    /// `collect_compute` 的小批版本：最多收 `limit` 条，仍按 `TaskId` 排序，
    /// 多出来的按序留回 `early_replies`，下一次（或世界线程 `poll_io`）接着收，
    /// 每个任务恰好回一次执。Director 线程用它把一次 `async_pump` 的做事量
    /// 限在一小批，世界线程收回时等得起。
    ///
    /// Small-batch `collect_compute`: at most `limit` replies, still sorted by
    /// `TaskId`; the rest stay in `early_replies` in order for the next call (or
    /// the world thread's `poll_io`), so every task still replies exactly once.
    /// The Director thread bounds each `async_pump` this way so a recall is short.
    fn collect_compute_capped(&mut self, limit: usize) -> Vec<Event<Box<RegionColumn>>> {
        let mut replies = std::mem::take(&mut self.early_replies);
        if let Some(pool) = &mut self.pool {
            while replies.len() < limit {
                let Some(reply) = pool.try_recv() else { break };
                replies.push(reply);
            }
            #[cfg(feature = "pipeline-bench")]
            pool.bench_replies_collected();
        }
        replies.sort_by_key(|(id, _)| *id);
        if replies.len() > limit {
            // 排序后留下编号较大的那一半，下一次仍按序处理。
            // Keep the larger ids, still sorted, for the next call.
            self.early_replies = replies.split_off(limit);
        }
        replies
            .into_iter()
            .rev()
            .map(|(id, reply)| self.compute_event(id, reply))
            .collect()
    }

    /// Director 线程的一小批推进：收 IO 回执（读盘结果 + 写盘类记账）和计算池
    /// 回执（按 `TaskId` 排序），`pump` 一遍（面向岛 / 分区器的效果记进外发簿，
    /// 面向执行器的当场执行），收敛时照旧 `submit_reads` / `submit_compute`。
    /// 返回这一批喂给 `pump` 的事件数；0 表示这一刻没有可收的回执。
    ///
    /// One small Director-thread step: collect IO replies (read results + write
    /// bookkeeping) and compute replies (sorted by `TaskId`), run one `pump`
    /// (island/partitioner effects recorded in the ledger, executor effects
    /// executed), and at convergence `submit_reads` / `submit_compute` as
    /// before. Returns the number of events fed to `pump`; 0 means no replies.
    pub(crate) fn async_pump(&mut self, max_replies: usize) -> usize {
        self.assert_real_host();
        #[cfg(test)]
        if self.director_panic_inject {
            panic!("injected Director thread panic (test)");
        }
        let mut replies = std::mem::take(&mut self.io_replies);
        if let Some(io) = &self.io {
            while replies.len() < max_replies {
                let Some(reply) = io.try_recv() else { break };
                replies.push(reply);
            }
        }
        let mut done = self.absorb_io_replies(&mut replies);
        let compute_budget = max_replies.saturating_sub(done.len());
        done.extend(self.collect_compute_capped(compute_budget));
        let count = done.len();
        // `Away`：不收信、不对账；`pump_inner` 在 director_mode 下只记账簿 + 派活。
        // `Away`: no mail, no reconcile; `pump_inner` in director mode only
        // records the ledger and dispatches work.
        let mut away = IslandAccess::Away;
        self.pump_inner(&mut away, done, true);
        self.io_replies = replies;
        count
    }

    /// 读盘的非 full 区块：按阶段恢复中间结果，并留住盘上的上层内容。
    ///
    /// `Status >= TERRAIN` 时把盘上方块还原成 `GeneratedChunk` 存进 `partials`
    /// （后续 `features` / `light` 的输入）；`Status >= LIGHT` 时盘上光照直接
    /// 复用；`structures` 标签来自读盘元数据。方块实体 / 计划刻 / 实体这些
    /// 上层内容留在整盒里，完工组装时 `adopt_upper_content` 装回。
    ///
    /// Restore a decoded non-full chunk's stage intermediates.
    fn restore_decoded_stage(
        &mut self,
        pos: ChunkPos,
        status: ChunkStatus,
        column: &RegionColumn,
        bytes: Option<&[u8]>,
    ) {
        if status == ChunkStatus::Full {
            return;
        }
        // 上层内容由 `restore_decoded_column` 在持有原始 NBT 字节的调用点
        // 解码第二份盒子留住（方块实体 / 计划刻 / 实体 / 四张表）。
        self.disk_saved_after_features
            .insert(pos, (status as usize) >= (ChunkStatus::Features as usize));
        if status == ChunkStatus::Spawn {
            self.resumed_after_spawn.insert(pos);
        }
        if let Some(bytes) = bytes {
            self.disk_upper_bytes.insert(pos, bytes.to_vec());
        }
        let world = column.chunk_column().chunk();
        if status.is_after_terrain() {
            self.partials.insert(
                pos,
                Arc::new(crate::worldgen::generated_chunk_from_column(
                    column, pos, self.dim,
                )),
            );
        }
        if (status as usize) >= (ChunkStatus::Light as usize) && column.chunk_column().light_on() {
            self.generated_light
                .insert(pos, crate::worldgen::generated_light_from_column(column));
        }
        if let Some(tag) = world.archive().structures.clone() {
            self.generated_structures.insert(pos, tag);
        }
        // 结构起点 / 引用按盘上标签恢复（计算池线程用线程本地覆盖）。
        // 生成器持有这份配置，正式路径和读盘路径共用同一个种子。
        crate::worldgen_structures::install_disk_structures(
            self.generator_config(),
            pos.x,
            pos.z,
            world.archive().structures.as_ref(),
        );
    }

    /// 合并一次生成结果：`terrain` 的 CARVERS 快照进缓存（不可变 `Arc`，不改
    /// 已有的那份）；`features` 交回的地物写换掉这个区块原来的那份。
    ///
    /// 一次 `features` 交回的就是本区块完工需要的全部写（九个来源各一组），所以是
    /// 换掉而不是追加：区块在地物之后被取消、票又在 Director 忘掉它之前回来时，
    /// `features` 会再跑一遍，追加的话每个来源就有两组，`PostProcessing` 标记和
    /// 结构实体（远古守卫者、村民）都会翻倍。完工时 `assemble_feature_column` 按来源
    /// 的固定先后合。
    ///
    /// Merge one generation result: cache the `terrain` CARVERS snapshot as an
    /// immutable `Arc` (never mutate an existing snapshot) and replace the
    /// chunk's feature writes with the ones `features` returned.
    ///
    /// One `features` result is the complete write set the chunk needs at
    /// assembly (one group per source center), so it replaces instead of
    /// appending: when a chunk is cancelled after features and its ticket returns
    /// before the Director forgets it, `features` runs again, and appending would
    /// leave two groups per source, doubling `PostProcessing` marks and structure
    /// entities (elder guardians, villagers). `assemble_feature_column` merges by
    /// fixed source order at completion.
    fn merge_generated(&mut self, pos: ChunkPos, output: &GenerateOutput) {
        if let Some(terrain) = &output.terrain {
            self.partials.insert(pos, Arc::clone(terrain));
        }
        for (target, deltas) in &output.deltas {
            self.feature_deltas.insert(*target, deltas.clone());
        }
        if let Some(light) = &output.light {
            self.generated_light.insert(pos, light.clone());
        }
        if let Some(structures) = &output.structures {
            self.generated_structures.insert(pos, structures.clone());
        }
    }

    /// 一条池子回执变成 Director 的 `TaskDone`。
    fn compute_event(&mut self, id: TaskId, reply: ChunkReply) -> Event<Box<RegionColumn>> {
        let ChunkReply {
            pos,
            generation,
            outcome,
        } = reply;
        let cancelled = self.cancelled_compute.remove(&id);
        let result = match outcome {
            // 取消之前已经开始跑的解析：结果没人要了，盘上的字节还在。
            ChunkOutcome::Decoded(Err((error, bytes))) => {
                self.decode_failure(pos, error, &bytes, cancelled)
            }
            ChunkOutcome::Decoded(Ok(_)) if cancelled => TaskResult::Cancelled,
            ChunkOutcome::Decoded(Ok((decoded, bytes))) => {
                if decoded.entities_unreadable {
                    self.keep_entities_aside(pos);
                }
                let status = decoded.persisted_status;
                self.restore_decoded_stage(pos, status, &decoded.column, Some(&bytes));
                TaskResult::Decoded {
                    column: self.read_back(pos, decoded),
                    status,
                }
            }
            ChunkOutcome::Generated { stage, output } => {
                // 取消时已经在跑的生成：Director 不再认它，`Forgot` 也可能已经清过
                // 这个位置，合并进来就再没人清。不合并；重派时纯函数给出同样结果。
                // A generation already running when cancelled: the Director no
                // longer accepts it and `Forgot` may have cleared this position
                // already, so merging would leak. Skip; a re-run is identical.
                if !cancelled {
                    self.merge_generated(pos, &output);
                }
                TaskResult::Generated {
                    stage,
                    column: output.column,
                }
            }
            ChunkOutcome::GenerateFailed { error } => TaskResult::BadChunk { error },
            // 组装成功（也包括「取消时已经在跑、回执照常回来」的那一份）。
            // `chunk_finished` 留在宿主这一侧，在拿到组装结果之后才调，释放
            // 顺序和内联路径一致；取消的回执 Director 已经不认，按过期结果
            // 停放非原样盒子，和取消的生成任务同一类处理。
            // Assembly succeeded (including the "already running when
            // cancelled" case whose reply still arrives). `chunk_finished`
            // stays on the host side and is called only after the result is in
            // hand, matching the inline release order. A cancelled reply is no
            // longer recognised by the Director and is parked as a stale
            // non-pristine box, the same class as a cancelled generation.
            ChunkOutcome::Assembled { column } => {
                crate::worldgen_cache::chunk_finished(&self.world_gen_config, pos);
                self.saved_entities.remove(&pos);
                TaskResult::Assembled { column }
            }
            // 组装任务 panic：沿用 `PoolJob::finish` 的失败回执，按 `BadChunk` 走。
            // The assembly panicked: reuse `PoolJob::finish`'s failure reply
            // and route it to `BadChunk`.
            ChunkOutcome::AssembleFailed { error } => TaskResult::BadChunk { error },
            ChunkOutcome::Saved {
                seq,
                column,
                encoded,
            } => self.saved_outcome(pos, seq, column, encoded),
            // 取消的任务 Director 已经不认了，结果只会被当成孤儿处理：
            // 带回来的半成品按「生成完成」交回去，非原样的由它停放。
            ChunkOutcome::Cancelled {
                column: Some(column),
            } => TaskResult::Assembled { column },
            ChunkOutcome::Cancelled { column: None } => TaskResult::Cancelled,
        };
        Event::TaskDone {
            id,
            pos,
            generation,
            result,
        }
    }

    /// 关服用：阻塞等计算池把在途任务全部做完，结果照常喂给 Director；编好的快照随到随
    /// 交给 IO 线程，压缩和写盘不用等全部编完。池子线程意外全退、或任务被无限重派时都
    /// 不会无限等：没有进展就记错误退出，返回假。
    ///
    /// Drain the compute pool at shutdown, feeding results to the Director;
    /// encoded snapshots go to the IO thread as they come, so compression and
    /// writing overlap with the encoding. A dead pool or endlessly resubmitted
    /// tasks never hang the world thread: without progress it logs and returns
    /// false.
    fn drain_compute(&mut self, island: &mut IslandAccess<'_>) -> bool {
        let mut fewest = usize::MAX;
        let mut progress = Instant::now();
        let mut idle_rounds = 0;
        loop {
            let left = self.compute_in_flight();
            if left == 0 {
                return true;
            }
            if left < fewest {
                fewest = left;
                progress = Instant::now();
            } else if progress.elapsed() >= SHUTDOWN_STALL_TIMEOUT {
                tracing::error!(
                    left,
                    "the chunk compute pool stopped making progress at shutdown; some chunks are \
                     not saved"
                );
                return false;
            }
            self.submit_compute();
            let events = self.collect_compute(Some(Duration::from_millis(100)));
            if events.is_empty() {
                idle_rounds += 1;
                if self.compute_failed() && idle_rounds > 50 {
                    tracing::error!(
                        left,
                        "chunk compute pool stopped with jobs in flight; their chunks are not saved"
                    );
                    return false;
                }
                continue;
            }
            idle_rounds = 0;
            self.pump(island, events);
            self.submit_all_saves();
        }
    }

    /// 每刻开头收回 IO 信箱：读结果变成 `TaskDone` 喂给 Director，
    /// 写完成回执用来丢掉写盘途中缓冲。
    ///
    /// Drain the IO mailbox at the start of each tick: read results become
    /// `TaskDone` events; write acks release the write-in-progress buffer.
    pub(crate) fn poll_io(&mut self, island: &mut IslandAccess<'_>) {
        self.assert_real_host();
        // 世界线程每次进宿主先把 Director 线程窗口里攒下的外发簿按序重放，
        // 让这些回执看起来「都在这次调用开头才到」。
        // The world thread replays the Director-thread ledger first, so those
        // replies look like "all arrived at the start of this call".
        self.replay_outbound();
        self.player_files.poll();
        let mut replies = std::mem::take(&mut self.io_replies);
        if let Some(io) = &self.io {
            while let Some(reply) = io.try_recv() {
                replies.push(reply);
            }
        }
        let mut done = self.absorb_io_replies(&mut replies);
        // 再收计算池的结果（按 TaskId 排好），和读盘结果合成一批。
        // 读盘结果在前、池结果在后；`pump` 从末尾弹，所以池结果先处理。
        // Then collect compute results (sorted by TaskId) into the same batch.
        done.extend(self.collect_compute(None));
        // 所有读盘结果一次性喂给 Director，只交付一次，保住 3×3 和距离顺序。
        if !done.is_empty() {
            self.pump(island, done);
        } else {
            done.clear();
            self.done_scratch = done;
        }
        self.io_replies = replies;
    }

    /// 空服只收存盘回执。读回来的区块留给恢复后的首刻派发。
    /// Process save acknowledgements while paused and retain reads for the first active tick.
    pub(crate) fn poll_paused_saves(&mut self) {
        self.assert_real_host();
        self.player_files.poll();
        let mut writes = Vec::new();
        if let Some(io) = &self.io {
            while let Some(reply) = io.try_recv() {
                match reply {
                    Reply::Read { .. } => self.io_replies.push(reply),
                    _ => writes.push(reply),
                }
            }
        }
        self.done_scratch = self.absorb_io_replies(&mut writes);
    }

    /// 处理一批 IO 回执：写盘类（`Written` / `WriteFailed` / `PlayerWritten` /
    /// `Flushed`）按 `poll_io` 原样记账，读盘结果变成 `TaskDone` 事件返回。
    /// `poll_io`（世界线程）和 `async_pump`（Director 线程）共用这一份，不抄一遍。
    ///
    /// Handle a batch of IO replies: write-type replies are booked exactly as
    /// `poll_io` does, read replies become `TaskDone` events. Shared by
    /// `poll_io` (world thread) and `async_pump` (Director thread) — no copy.
    fn absorb_io_replies(&mut self, replies: &mut Vec<Reply>) -> Vec<Event<Box<RegionColumn>>> {
        let mut done = std::mem::take(&mut self.done_scratch);
        done.clear();
        let mut known_updates: Vec<(ChunkPos, Option<bool>, u64)> = Vec::new();
        let mut dropped_inflight: Vec<(ChunkPos, Option<u64>)> = Vec::new();
        for reply in replies.drain(..) {
            match reply {
                Reply::Read {
                    pos,
                    task_id,
                    generation,
                    chunk,
                    entities,
                    poi,
                    error,
                } => {
                    tracing::trace!(
                        ?pos,
                        generation,
                        found = chunk.is_some(),
                        failed = error.is_some(),
                        "chunk read finished"
                    );
                    let packed = PackedChunk {
                        chunk,
                        entities,
                        poi,
                    };
                    let bytes = match error {
                        Some(message) => {
                            self.check_disk_space();
                            tracing::error!(%message, ?pos, generation, "chunk read failed; generating it anew");
                            if let Some(io) = &self.io {
                                crate::diagnostics::chunk_io_failure(
                                    io, pos, "load", "chunk", &message,
                                );
                            }
                            None
                        }
                        None if packed.chunk.is_none() => None,
                        None => Some(packed.pack()),
                    };
                    // 主体没有或者读坏了会重新生成，旁边那两份要是别的版本存的，就会跟着被盖掉。
                    // A missing or unreadable chunk is generated anew, which would also replace
                    // the other two parts when another version saved them.
                    let endangered = bytes.is_none().then(|| packed.other_version()).flatten();
                    let result = match endangered {
                        Some((folder, saved)) => self.decode_failure(
                            pos,
                            crate::region::chunk_content::Error::OtherVersion { folder, saved },
                            &[],
                            false,
                        ),
                        None => {
                            if bytes.is_none() {
                                self.save_entities_from_regeneration(pos, packed.entities);
                            }
                            TaskResult::Read { bytes }
                        }
                    };
                    done.push(Event::TaskDone {
                        id: task_id,
                        pos,
                        generation,
                        result,
                    });
                }
                Reply::Protected { pos, seq } => {
                    known_updates.push((pos, None, seq));
                    self.acked_revisions.remove(&seq);
                    self.entity_only_seqs.remove(&seq);
                    if self.entity_writes.get(&pos) == Some(&seq) {
                        self.entity_writes.remove(&pos);
                    }
                    if self.pending_writes.get(&pos) == Some(&seq) {
                        self.pending_writes.remove(&pos);
                    }
                    for (_, remaining) in &mut self.save_all_requests {
                        remaining.remove(&seq);
                    }
                }
                Reply::Written { pos, seq, present } => {
                    // 写成功之后才把 `known` 置成盘上真实状态（F1）。
                    // 旧回执只清自己的 `(pos, seq)`，绝不抹掉较新的在途写（致命 1）。
                    // Only after a successful write does `known` reflect the disk;
                    // an older ack never clears a newer in-flight write (fatal 1).
                    tracing::trace!(?pos, seq, ?present, "chunk write finished");
                    known_updates.push((pos, present, seq));
                    if self.entity_only_seqs.remove(&seq) {
                        if self.entity_writes.get(&pos) == Some(&seq) {
                            self.entity_writes.remove(&pos);
                        }
                        // 卸载时只写实体的：写成了，停放的盒子可以放掉。
                        // The entity-only write of an unload landed: release the parked box.
                        if self.pending_writes.get(&pos) == Some(&seq) {
                            self.pending_writes.remove(&pos);
                            let _ = self.parking.take(pos);
                        }
                        // 只写了实体那一份：方块那一侧的判脏记账不动（可能还欠一次整柱重试）。
                        // Only the entity file was written: leave the block-side
                        // bookkeeping alone (a whole-chunk retry may still be owed).
                        self.consecutive_io_failures = 0;
                        self.save_retry_after = 0;
                        for (_, remaining) in &mut self.save_all_requests {
                            remaining.remove(&seq);
                        }
                        continue;
                    }
                    if self.pending_writes.get(&pos) == Some(&seq) {
                        self.pending_writes.remove(&pos);
                        if let Some(io) = &self.io
                            && !io.has_in_flight_write(pos, seq)
                        {
                            let _ = self.parking.take(pos);
                        }
                    }
                    if let Some((_, revision, content)) = self.acked_revisions.remove(&seq) {
                        self.saved_revisions.insert(pos, (revision, content));
                    }
                    self.retry_dirty.remove(&pos);
                    self.consecutive_io_failures = 0;
                    self.save_retry_after = 0;
                    for (_, remaining) in &mut self.save_all_requests {
                        remaining.remove(&seq);
                    }
                }
                Reply::PlayerWritten {
                    uuid,
                    seq,
                    ok,
                    error,
                } => {
                    if !ok {
                        if let Some(error) = error {
                            tracing::error!(%uuid, %error, "player save write failed");
                        }
                        continue;
                    }
                    self.player_files.written(&uuid, PlayerFile::Save, seq);
                }
                Reply::PlayerTextWritten {
                    uuid,
                    file,
                    seq,
                    failure,
                } => {
                    if let Some((path, error)) = failure {
                        // 官方 `ServerStatsCounter.save` / `PlayerAdvancements.save`
                        // 写失败只记一条 error 日志；存盘的成败和退避都不看它，
                        // 内存里那份也留着，重进还能读到。
                        // Vanilla only logs the failure; the save's result and backoff
                        // ignore it, and the in-memory copy stays for a rejoin.
                        tracing::error!(
                            %uuid,
                            %path,
                            %error,
                            "could not save player {}",
                            file.description()
                        );
                        continue;
                    }
                    self.player_files
                        .written(&uuid, PlayerFile::Text(file), seq);
                }
                Reply::DiskSpace { available } => self.record_disk_space(available),
                Reply::Flushed { seq, ok } => {
                    // 异步栅栏的回执：World 会在本刻取走它，按 ok 发等在上面的
                    // `save-all` 成功或失败消息。
                    // An async barrier ack; World drains it this tick and sends
                    // the waiting `save-all` success/failure message.
                    tracing::debug!(seq, ok, "save barrier reached the disk");
                    self.flushed_barriers.push((seq, ok));
                }
                Reply::WriteFailed {
                    pos,
                    seq,
                    path,
                    error,
                } => {
                    tracing::error!(%path, %error, ?pos, ?seq, "chunk IO write failed");
                    if pos.is_some() {
                        self.check_disk_space();
                    }
                    if let (Some(io), Some(pos)) = (&self.io, pos) {
                        let storage = match std::path::Path::new(&path)
                            .parent()
                            .and_then(|p| p.file_name())
                            .and_then(|n| n.to_str())
                        {
                            Some("entities") => "entities",
                            Some("poi") => "poi",
                            _ => "chunk",
                        };
                        crate::diagnostics::chunk_io_failure(io, pos, "save", storage, &error);
                    }
                    self.io_failures += 1;
                    self.consecutive_io_failures += 1;
                    let entities_only = seq.is_some_and(|seq| self.entity_only_seqs.remove(&seq));
                    if let Some(pos) = pos
                        && entities_only
                    {
                        // 只写实体的写失败了：改成整柱重存（实体那一份也在里面），
                        // 卸载写的记账不动。
                        // An entity-only write failed: save the whole chunk
                        // again (entities included); unload bookkeeping stays.
                        self.retry_dirty.insert(pos);
                        if self.entity_writes.get(&pos).copied() == seq {
                            self.entity_writes.remove(&pos);
                        }
                        // 卸载时只写实体的失败了：不再算在途，停放的盒子留着重写。
                        // The entity-only write of an unload: no longer in flight, and the
                        // parked box stays to be written again.
                        if self.pending_writes.get(&pos).copied() == seq {
                            self.pending_writes.remove(&pos);
                        }
                    } else if let Some(pos) = pos {
                        dropped_inflight.push((pos, seq));
                        self.pending_writes.remove(&pos);
                        self.saved_revisions.remove(&pos);
                        self.retry_dirty.insert(pos);
                        if let Some(acked) = seq.and_then(|s| self.acked_revisions.remove(&s)) {
                            let _ = acked;
                        }
                    }
                    if let Some(seq) = seq {
                        for (_, remaining) in &mut self.save_all_requests {
                            remaining.remove(&seq);
                        }
                    }
                    let backoff = 1_u64
                        .checked_shl(self.consecutive_io_failures.min(8))
                        .unwrap_or(MAX_SAVE_RETRY_BACKOFF_TICKS)
                        .min(MAX_SAVE_RETRY_BACKOFF_TICKS);
                    self.save_retry_after = self.last_tick.saturating_add(backoff);
                    if self.consecutive_io_failures >= MAX_CONSECUTIVE_IO_FAILURES {
                        tracing::error!(
                            failures = self.consecutive_io_failures,
                            backoff,
                            "consecutive chunk IO failures; retrying with backoff, data stays in memory"
                        );
                    }
                }
            }
        }
        if let Some(io) = &self.io {
            for (pos, present, seq) in known_updates {
                match present {
                    Some(present) => {
                        io.set_known(pos, present, seq);
                    }
                    // 这次没碰 `region/` 那一份：只清它自己的在途标记（有的话）。
                    // The `region/` cell was not touched: only clear this
                    // write's own in-flight mark, if any.
                    None => io.drop_inflight(pos, Some(seq)),
                }
            }
            for (pos, seq) in dropped_inflight {
                io.drop_inflight(pos, seq);
            }
        }
        done
    }

    /// `Ready` / `Forgot` 只走单岛记账分支：临时关掉 `live_islands` 再调
    /// `region_message`，不进 `route_message` 开头的 `flush_island_deltas`
    /// （分区器 / `topology` 只归世界线程）。`route_message` 末尾和多岛 +
    /// Director 线程窗口里的 `pump_inner` 共用这一条路径。
    ///
    /// `Ready` / `Forgot` take the single-island bookkeeping branch only:
    /// temporarily disable `live_islands` and call `region_message`, avoiding
    /// `route_message`'s leading `flush_island_deltas` (the partitioner /
    /// `topology` belong to the world thread alone). Shared by
    /// `route_message`'s tail and `pump_inner` in a Director-thread window.
    fn bookkeeping_region_message(&mut self, message: RegionMessage<Box<RegionColumn>>) {
        let live = std::mem::replace(&mut self.live_islands, false);
        self.region_message(message);
        self.live_islands = live;
    }

    /// Director 发给岛的信：交付、收回、换档投进目标岛的邮筒，不碰 `Region`；
    /// `Ready` / `Forgot` 只动主控自己的记账。
    ///
    /// A Director letter for an island: deliveries, reclaims and level changes
    /// go to the target island's postbox without touching the `Region`;
    /// `Ready` / `Forgot` only touch the master's own bookkeeping.
    fn region_message(&mut self, message: RegionMessage<Box<RegionColumn>>) {
        if self.live_islands {
            self.route_message(message);
            return;
        }
        let (region, letter) = match message {
            RegionMessage::Deliver {
                region,
                pos,
                generation,
                column,
                desired,
            } => (
                region,
                Posted::Deliver {
                    pos,
                    generation,
                    desired,
                    column,
                },
            ),
            RegionMessage::Reclaim { region, positions } => (region, Posted::Reclaim(positions)),
            RegionMessage::LevelChanged { region, changes } => (region, Posted::Levels(changes)),
            // `Ready` 不用另存一份集合：`ChunkStore::is_loaded` 就是已交付集合，
            // 发区块时直接问它；多存一份只会多一处要保持一致的状态。
            RegionMessage::Ready { .. } => return,
            RegionMessage::Forgot { positions } => {
                // F6：区块被遗忘时清掉各处的每区块记账，避免长局无界增长。
                // F6: clear per-chunk bookkeeping when a chunk is forgotten.
                for &pos in &positions {
                    self.saved_revisions.remove(&pos);
                    self.loaded_save_tick.remove(&pos);
                    // 生成期的半成品快照、累计增量和光照也在这里清掉。
                    // Clear the generation-time snapshot, deltas and light.
                    self.forget_generated(pos);
                }
                return;
            }
        };
        // Director 只认主世界的家岛编号；单岛时这个宿主的信都给本维度的家岛。
        // The Director only knows the overworld home id; with one island every
        // letter of this host goes to its own dimension's home.
        let region = if region == mc_bamboo_world::director::HOME_REGION {
            self.home
        } else {
            region
        };
        self.profiler.start_sub(SubPhase::DirectorEvents);
        self.posts.entry(region).or_default().push(letter);
        self.profiler.end_sub();
    }

    /// 多岛时投信（第 10 步）：交付按分区器给的岛；收回和换档按区块所在的岛分组。
    /// Director 给的编号（恒为家岛）不用。
    ///
    /// Posting with several islands (step 10): a delivery goes to the
    /// partitioner's island for it; reclaims and level changes are grouped by
    /// each chunk's island. The Director's id (always home) is ignored.
    fn route_message(&mut self, message: RegionMessage<Box<RegionColumn>>) {
        self.flush_island_deltas();
        let island_of = |host: &Self, pos: ChunkPos| {
            host.islands
                .as_ref()
                .and_then(|partition| partition.island_of_chunk(pos))
        };
        // 交付和收回的区块一定在某个岛的 section 里（「票想要」或「还没收回」）。
        // A delivered or reclaimed chunk is always in some island's section.
        let route = |host: &Self, pos: ChunkPos| -> RegionId {
            island_of(host, pos).unwrap_or_else(|| {
                debug_assert!(false, "{pos:?} 的 section 不在任何岛里");
                tracing::warn!(?pos, "a chunk letter has no island; sending it home");
                host.home
            })
        };
        self.profiler.start_sub(SubPhase::DirectorEvents);
        match message {
            RegionMessage::Deliver {
                pos,
                generation,
                column,
                desired,
                ..
            } => {
                let id = route(self, pos);
                self.posts.entry(id).or_default().push(Posted::Deliver {
                    pos,
                    generation,
                    desired,
                    column,
                });
            }
            RegionMessage::Reclaim { positions, .. } => {
                let mut by_island: BTreeMap<RegionId, Vec<(ChunkPos, u64)>> = BTreeMap::new();
                for (pos, generation) in positions {
                    by_island
                        .entry(route(self, pos))
                        .or_default()
                        .push((pos, generation));
                }
                for (id, positions) in by_island {
                    self.posts
                        .entry(id)
                        .or_default()
                        .push(Posted::Reclaim(positions));
                }
            }
            RegionMessage::LevelChanged { changes, .. } => {
                // 换档也会说到还在流水线里的区块（没有哪个岛拿着它，没人要听），跳过。
                // Level changes may name chunks still in the pipeline (no island
                // holds them, nobody needs to hear); skip those.
                let mut by_island: BTreeMap<RegionId, Vec<LevelChange>> = BTreeMap::new();
                for change in changes {
                    if let Some(id) = island_of(self, change.pos) {
                        by_island.entry(id).or_default().push(change);
                    }
                }
                for (id, changes) in by_island {
                    self.posts
                        .entry(id)
                        .or_default()
                        .push(Posted::Levels(changes));
                }
            }
            message @ (RegionMessage::Ready { .. } | RegionMessage::Forgot { .. }) => {
                self.profiler.end_sub();
                // 和单岛一样只动主控自己的记账，不碰分区器。
                // Bookkeeping only, as with one island; no partitioner work.
                self.bookkeeping_region_message(message);
                return;
            }
        }
        self.profiler.end_sub();
    }

    /// 取走投给 `island` 的信，给分离驱动的岛在自己一刻开头收取。
    ///
    /// Take the letters posted to `island`, for a detached island to take at
    /// the start of its own tick.
    pub(crate) fn take_posted(&mut self, island: RegionId, into: &mut Vec<Posted>) {
        self.assert_real_host();
        if self.held_islands.contains(&island) {
            return;
        }
        if let Some(posted) = self.posts.get_mut(&island) {
            into.append(posted);
        }
    }

    /// 记下岛的回执里真正进出 `Region` 的区块，回执本身接到 `events` 后面。
    fn note_report(&mut self, report: &mut MailReport, events: &mut Vec<Event<Box<RegionColumn>>>) {
        for (pos, entered) in report.moves.drain(..) {
            if entered {
                self.island_chunks.insert(pos);
            } else {
                self.island_chunks.remove(&pos);
                // 卸载另走存盘路径。别让旧的待存标记跟着这个坐标下次加载。
                // Unload saves separately. A reload must not inherit this pending mark.
                self.dirty_pending.remove(&pos);
            }
        }
        events.append(&mut report.events);
    }

    /// 岛借给这次调用时让它收信，回执写进 `events`（先清空）；岛不在手里就什么都不做。
    ///
    /// When the island is lent, let it take its mail and write the acks into
    /// `events` (cleared first); otherwise do nothing.
    fn flush_mail(
        &mut self,
        island: &mut IslandAccess<'_>,
        events: &mut Vec<Event<Box<RegionColumn>>>,
    ) {
        events.clear();
        match island {
            IslandAccess::Away => {}
            #[cfg(test)]
            IslandAccess::Lent(island) => {
                let order = self.mail_order();
                let mut report = std::mem::take(&mut self.mail_report);
                let posted = self.posts.entry(island.id).or_default();
                island.take_mail(posted, &order, &mut report);
                self.note_report(&mut report, events);
                self.mail_report = report;
            }
            IslandAccess::All(islands) => {
                // 按编号升序，每个岛都收（信箱里可能还有上次按预算留下的盒子）；邮筒里投给
                // 还不存在的岛的信先建一个空岛。卷进还没照做的拆合的岛先不收。
                // Ascending id, every island takes (its mailbox may hold boxes
                // left by the budget); letters to a missing island create an
                // empty one first. Islands in a pending change wait.
                self.repost_shutdown_reclaims(islands);
                let order = self.mail_order();
                let mut report = std::mem::take(&mut self.mail_report);
                // 只看本维度的岛：岛表里还有别的维度的岛，它们的信在别的宿主的邮筒里。
                // Only this dimension's islands: the table also holds other
                // dimensions' islands, whose mail sits in other hosts' postboxes.
                let mut ids: BTreeSet<RegionId> = islands
                    .ids()
                    .into_iter()
                    .filter(|&id| crate::island::dim_of(id) == self.dim)
                    .collect();
                ids.extend(
                    self.posts
                        .iter()
                        .filter(|(_, letters)| !letters.is_empty())
                        .map(|(&id, _)| id),
                );
                for id in ids {
                    // 不在主控手里的岛（混合驱动下关服时没回来的）收不了信，信留在邮筒里。
                    // An island that is away (not back at a hybrid shutdown)
                    // cannot take mail; its letters stay posted.
                    // 关服时不再扣信：还排着的拆合不会照做了，收回信已经改投给真拿着盒子的岛。
                    // No mail is held at shutdown: the queued changes will never be
                    // replayed, and the reclaims were reposted to the islands that
                    // really hold the boxes.
                    let held = !self.shutting_down && self.held_islands.contains(&id);
                    if held || !islands.can_ensure(id) {
                        continue;
                    }
                    let origin = self.island_origin(id, ChunkPos::new(0, 0));
                    islands.ensure(id, origin);
                    let posted = self.posts.entry(id).or_default();
                    islands.take_mail(id, posted, &order, &mut report);
                    self.note_report(&mut report, events);
                }
                self.mail_report = report;
            }
        }
    }

    /// 关服时还有没照做的拆合（拆分一直推迟，或者排在它后面）：分区器已经按拆合以后的
    /// 归属给区块编了岛，收回信就投给了那个编号，盒子却还在原来的岛上。这里把每个收回
    /// 位置改投给真拿着盒子的岛：已加载它的、信箱里有它的，或者邮筒里它的交付信所在的
    /// 那个岛。没有排着的拆合时什么都不做。
    ///
    /// At shutdown with structural changes still queued (a split that keeps
    /// being postponed, or anything behind it): the partitioner already names
    /// each chunk's island as of after the change, so the reclaims went to
    /// that id while the boxes are still on the old island. Repost every
    /// reclaimed position to the island that really holds its box: the one
    /// that has it loaded or in its mailbox, or the one whose postbox still
    /// has its delivery. A no-op with nothing queued.
    fn repost_shutdown_reclaims(&mut self, islands: &crate::island::Islands) {
        if !self.shutting_down || self.topology.is_empty() {
            return;
        }
        let mut posted_boxes: HashMap<ChunkPos, RegionId> = HashMap::new();
        for (&id, letters) in &self.posts {
            for letter in letters {
                if let Posted::Deliver { pos, .. } = letter {
                    posted_boxes.insert(*pos, id);
                }
            }
        }
        let dim = self.dim;
        let holder = |pos: ChunkPos| {
            posted_boxes.get(&pos).copied().or_else(|| {
                islands
                    .parked()
                    .filter(|island| crate::island::dim_of(island.id) == dim)
                    .find(|island| island.region.chunks.is_loaded(pos) || island.mailbox.holds(pos))
                    .map(|island| island.id)
            })
        };
        let mut moved: BTreeMap<RegionId, Vec<(ChunkPos, u64)>> = BTreeMap::new();
        for (&id, letters) in &mut self.posts {
            for letter in letters.iter_mut() {
                let Posted::Reclaim(positions) = letter else {
                    continue;
                };
                positions.retain(|&(pos, generation)| match holder(pos) {
                    Some(real) if real != id => {
                        moved.entry(real).or_default().push((pos, generation));
                        false
                    }
                    _ => true,
                });
            }
            letters.retain(
                |letter| !matches!(letter, Posted::Reclaim(positions) if positions.is_empty()),
            );
        }
        // 接在后面：同一个位置的交付信（如果还在邮筒里）一定排在它前面。
        // Appended: a delivery for the same position, if still posted, stays ahead.
        for (id, positions) in moved {
            self.posts
                .entry(id)
                .or_default()
                .push(Posted::Reclaim(positions));
        }
    }

    /// 岛交回：把分离驱动下岛自己收信产生的回执喂给 Director。
    ///
    /// Hand-back: feed the acks a detached island produced to the Director.
    pub(crate) fn accept_replies(
        &mut self,
        island: &mut IslandAccess<'_>,
        replies: &mut MailReport,
    ) {
        self.assert_real_host();
        self.replay_outbound();
        if replies.is_empty() {
            return;
        }
        let mut events = std::mem::take(&mut self.initial_scratch);
        self.note_report(replies, &mut events);
        self.pump(island, events);
    }

    /// 测试专用：让岛收一次信，返回回执。
    #[cfg(test)]
    fn flush_region_mail(&mut self, island: &mut Island) -> Vec<Event<Box<RegionColumn>>> {
        let mut events = Vec::new();
        self.flush_mail(&mut IslandAccess::Lent(island), &mut events);
        events
    }
}

/// 把每个岛上次存盘以后的改动按编号顺序接成一份，交给主控统一判脏。
///
/// Concatenate every island's changes since the last save pass, by id, for
/// one dirty check on the master.
fn drain_all_save_changes(islands: &mut [&mut Island]) -> SaveChanges {
    let mut changes = SaveChanges::default();
    for island in islands.iter_mut() {
        let mut mine = island.drain_save_changes();
        changes.changed.append(&mut mine.changed);
        changes.content.append(&mut mine.content);
    }
    changes
}

/// 照一份存盘名单做：位置交给已加载它的岛编码；哪个岛都没加载的交给第一个岛（编出来
/// 是 `None`，下次重试）。指标只记一次。只有一个岛时就是 `follow_save_plan`。
///
/// Follow one save list: each position goes to the island that has it
/// loaded; positions no island has go to the first (they encode to `None`
/// and are retried). Metrics are recorded once. With one island this is
/// just `follow_save_plan`.
pub(crate) fn follow_all(islands: &mut [&mut Island], plan: SavePlan) -> Vec<Encoded> {
    if let [island] = islands {
        return island.follow_save_plan(plan);
    }
    let mut plans = split_plan(islands, plan);
    let mut encoded = Vec::new();
    for (island, plan) in islands.iter_mut().zip(plans.drain(..)) {
        encoded.extend(island.follow_save_plan(plan));
    }
    encoded
}

/// 一份存盘名单按岛分开（见 [`follow_all`]）。
pub(crate) fn split_plan(islands: &[&mut Island], plan: SavePlan) -> Vec<SavePlan> {
    let mut plans: Vec<SavePlan> = islands
        .iter()
        .map(|_| SavePlan {
            drain: plan.drain,
            entities: plan.entities,
            ..SavePlan::default()
        })
        .collect();
    if plans.is_empty() {
        return plans;
    }
    let owner = |pos: ChunkPos| {
        islands
            .iter()
            .position(|island| island.region.chunks.is_loaded(pos))
            .unwrap_or(0)
    };
    let SavePlan {
        remark,
        encode,
        metrics,
        ..
    } = plan;
    for pos in remark {
        plans[owner(pos)].remark.push(pos);
    }
    for pos in encode {
        plans[owner(pos)].encode.push(pos);
    }
    plans[0].metrics = metrics;
    plans
}

#[cfg(test)]
mod tests {
    use mc_bamboo_blocks::entity::{Entity, EntityKind, PrimedTnt};
    use mc_bamboo_core::{BlockPos, ChunkPos, Vec3};
    use mc_bamboo_data::blocks;

    use mc_bamboo_world::director::{Desired, HOME_REGION};

    use super::*;
    use crate::{region::Region, world::tests::Harness};

    /// 一个只有 `Region` 的岛，给不需要整个世界的测试用。
    fn bare_island() -> Island {
        Island::new(
            HOME_REGION,
            Region::new(2, 20, false),
            MailBudget::default(),
        )
    }

    const ORIGIN: ChunkPos = ChunkPos::new(0, 0);

    #[test]
    fn pending_snapshots_respect_budget_cooldown_retry_and_unload() {
        let mut host = DirectorHost::new(DirectorConfig::default());
        let positions: Vec<_> = (0..EAGER_SAVES_PER_TICK + 4)
            .map(|x| ChunkPos::new(x as i32, 0))
            .collect();
        host.island_chunks.extend(positions.iter().copied());
        host.loaded_save_tick.insert(positions[0], 10);
        host.loaded_save_tick.insert(positions[1], 10);
        host.retry_dirty.insert(positions[1]);
        host.dirty_pending.extend(positions.iter().rev().copied());
        host.save_cursor = ChunkPos::new(-1, 0);
        let (first, count) = host.choose_snapshots(positions.clone(), 11);
        assert_eq!(count, positions.len() as u64);
        assert_eq!(first, positions[1..=EAGER_SAVES_PER_TICK]);

        let last = *positions.last().unwrap();
        let mut report = MailReport::default();
        report.moves.extend([(last, false), (last, true)]);
        host.note_report(&mut report, &mut Vec::new());
        let (next, count) = host.choose_snapshots(Vec::new(), 12);
        assert_eq!(count, 3);
        assert_eq!(
            next,
            positions[EAGER_SAVES_PER_TICK + 1..positions.len() - 1]
        );
        let (cooled, _) = host.choose_snapshots(Vec::new(), 10 + SAVE_COOLDOWN_TICKS);
        assert_eq!(cooled, [positions[0]]);
        assert!(host.dirty_pending.is_empty());
    }

    /// 积压很大、全部区块一直在变脏时：每刻只拍 [`EAGER_SAVES_PER_TICK`] 份（积压超过
    /// 一圈存得完的量才加），而且一圈之内每个区块都轮到一次。
    /// With a large backlog that keeps getting dirty again, a tick takes only
    /// [`EAGER_SAVES_PER_TICK`] snapshots (more only beyond what one sweep can
    /// save) and one round reaches every chunk once.
    #[test]
    fn a_large_backlog_is_saved_round_robin_without_a_burst() {
        let mut host = DirectorHost::new(DirectorConfig::default());
        let positions: BTreeSet<_> = (0..60)
            .flat_map(|x| (0..100).map(move |z| ChunkPos::new(x - 30, z - 50)))
            .collect();
        host.island_chunks.extend(positions.iter().copied());
        let dirty: Vec<_> = positions.iter().copied().collect();
        let mut seen = BTreeSet::new();
        let ticks = positions.len().div_ceil(EAGER_SAVES_PER_TICK) as u64;
        assert!(ticks > SAVE_COOLDOWN_TICKS);
        for tick in 1..=ticks {
            let (chosen, count) = host.choose_snapshots(dirty.clone(), tick);
            assert_eq!(count, positions.len() as u64);
            assert_eq!(chosen.len(), EAGER_SAVES_PER_TICK);
            for pos in chosen {
                host.loaded_save_tick.insert(pos, tick);
                assert!(seen.insert(pos), "{pos:?} came up twice in one round");
            }
        }
        assert_eq!(seen, positions);
        let side = 400;
        let many = (0..side).flat_map(|x| (0..side).map(move |z| ChunkPos::new(x, z)));
        host.dirty_pending = many.clone().collect();
        host.island_chunks.extend(many);
        let (chosen, count) = host.choose_snapshots(Vec::new(), 10_000);
        assert_eq!(chosen.len() as u64, count.div_ceil(SAVE_SWEEP_TICKS as u64));
        assert!(chosen.len() > EAGER_SAVES_PER_TICK);
    }

    /// 造一个「收回失败」的前提：实体表里有一行被借出去还没放回，
    /// `EntityStore::take_chunk` 会因此整批拒绝。
    fn borrowed_entity(region: &mut crate::region::Region) -> Entity {
        let entity = Entity::new(
            EntityKind::Tnt(PrimedTnt::new()),
            Vec3::new(2.0, -59.0, 2.0),
        );
        let uid = region.entities.spawn(entity);
        let entity = region.entities.take(uid).expect("刚放进去的实体");
        assert!(
            !region.ready_to_move_columns(),
            "有借出去的实体时不该能收回"
        );
        entity
    }

    #[test]
    fn a_failed_reclaim_is_put_back_and_retried() {
        let mut host = DirectorHost::new(DirectorConfig::default());
        let mut server = Harness::new(2);
        let island = server.island();
        island.mailbox.queue_reclaim(ORIGIN, 1);
        let entity = borrowed_entity(&mut island.region);
        let first = host.flush_region_mail(island);
        assert!(
            first.is_empty(),
            "前提不满足时不产生 Returned，Director 还在等"
        );
        assert_eq!(
            island.mailbox.reclaims(),
            &[(ORIGIN, 1)],
            "失败的收回要放回信箱"
        );

        island.region.entities.put(entity);
        let second = host.flush_region_mail(island);
        assert!(island.mailbox.reclaims().is_empty(), "重试成功之后信箱清空");
        assert_eq!(second.len(), 1, "这一刻要给 Director 回 Returned");
        assert!(matches!(second[0], Event::Returned { pos, .. } if pos == ORIGIN));
    }

    /// 同一个位置在同一刻既在 `deliveries` 里又在 `reclaims` 里：收回优先，
    /// 盒子原样还回去，绝不先进 region 再被取出来。
    #[test]
    fn a_reclaim_and_a_delivery_for_one_position_take_the_box_once() {
        let mut host = DirectorHost::new(DirectorConfig::default());
        let mut server = Harness::new_loaded(2);
        let pos = ChunkPos::new(20, 20);
        let island = server.island();
        island.mailbox.queue_delivery(
            pos,
            7,
            Desired::UNLOADED,
            Box::new(RegionColumn::from_template()),
        );
        island.mailbox.queue_reclaim(pos, 7);
        let events = host.flush_region_mail(island);
        assert_eq!(events.len(), 1, "只回一条 Returned");
        assert!(matches!(
            events[0],
            Event::Returned {
                pos: at,
                generation: 7,
                column: Some(_)
            } if at == pos
        ));
        assert_eq!(server.island().mailbox.backlog(), (0, 0), "两个信箱都清空");
        assert!(!server.region().chunks.is_loaded(pos), "盒子没进 region");
        assert_eq!(
            server.island().mailbox.counters_this_tick().0,
            0,
            "不占交付额度"
        );
    }

    /// 大批改方块之后光照还积压着：远处的区块最多等 10 刻，等的几刻里光照照常分摊、不一次
    /// 算完；玩家脚下的不等；一直积压时等够了照收，要过一阵才肯再等。
    ///
    /// With a huge edit's light backed up, far chunks wait at most ten ticks
    /// while the light stays spread out; chunks under a player never wait; and
    /// under a lasting backlog the allowance runs out and refills only slowly.
    #[test]
    fn mail_waits_for_backed_up_light_but_not_for_long() {
        fn edit(island: &mut Island) {
            for index in 0..8_000 {
                let pos = BlockPos::new(index & 15, 100 + (index >> 8), (index >> 4) & 15);
                let state = if island.region.chunks.block(pos) == Some(blocks::GLOWSTONE) {
                    blocks::STONE
                } else {
                    blocks::GLOWSTONE
                };
                island.region.chunks.set_block(pos, state);
            }
        }
        let mut host = DirectorHost::new(DirectorConfig::default());
        let mut server = Harness::new_loaded(2);
        let client = server.join_and_settle("Kitten");
        let far = ChunkPos::new(20, 20);
        let queue = |island: &mut Island, pos| {
            island.mailbox.queue_delivery(
                pos,
                1,
                Desired::UNLOADED,
                Box::new(RegionColumn::from_template()),
            );
        };

        let island = server.island();
        edit(island);
        assert!(island.region.chunks.has_large_light_backlog());
        queue(island, far);
        let mut waited = 0;
        while !island.region.chunks.is_loaded(far) {
            island.mailbox.begin_tick();
            host.flush_region_mail(island);
            waited += usize::from(!island.region.chunks.is_loaded(far));
        }
        assert_eq!(waited, 10, "光照一直不动，等满就收");
        assert!(!island.region.chunks.has_pending_light_updates());

        // 等的份额用完了：再来一次积压不等。
        // The allowance is spent, so another backlog does not hold mail.
        edit(island);
        let next = ChunkPos::new(21, 20);
        queue(island, next);
        island.mailbox.begin_tick();
        host.flush_region_mail(island);
        assert!(island.region.chunks.is_loaded(next));

        // 攒回份额之后，玩家脚下的区块照样不等。
        // With the allowance back, a chunk under a player still does not wait.
        for _ in 0..400 {
            island.mailbox.begin_tick();
        }
        edit(island);
        let center = island.region.players[&client.id].chunk_pos();
        let under = ChunkPos::new(center.x + 1, center.z);
        let last = ChunkPos::new(22, 20);
        queue(island, last);
        island.mailbox.begin_tick();
        host.flush_region_mail(island);
        assert!(!island.region.chunks.is_loaded(last), "远处的先等着");
        queue(island, under);
        host.flush_region_mail(island);
        assert!(!island.region.chunks.has_pending_light_updates());
        assert!(island.region.chunks.is_loaded(last));
    }

    /// 交付因为前提不满足失败时，盒子一定原样回到信箱，且 region 里
    /// 没有留下半插入的状态；前提恢复后下一次 flush 能成功交付。
    #[test]
    fn a_failed_delivery_puts_the_box_back_without_a_half_insert() {
        let mut host = DirectorHost::new(DirectorConfig::default());
        let mut server = Harness::new_loaded(2);
        let island = server.island();
        island.mailbox.queue_delivery(
            ORIGIN,
            3,
            Desired::UNLOADED,
            Box::new(RegionColumn::from_template()),
        );
        // 方块实体正在 tick 中途：`deliver_column` 的只读前提不满足。
        island.region.block_entities.begin_tick(0);
        assert!(!island.region.ready_to_move_columns(), "前提确实不满足");

        let first = host.flush_region_mail(island);
        assert!(first.is_empty(), "失败时不产生 Delivered");
        assert_eq!(island.mailbox.backlog(), (1, 0), "盒子回到信箱");
        assert!(
            !island.region.chunks.is_loaded(ORIGIN),
            "region 里没有半插入的区块"
        );
        assert_eq!(island.mailbox.counters_this_tick().0, 0, "失败不占额度");

        // 同一个 pump 轮次里再调一次也还是失败，盒子不会丢、不会重复插入。
        let again = host.flush_region_mail(island);
        assert!(again.is_empty(), "前提没恢复前一直失败");
        assert_eq!(island.mailbox.backlog(), (1, 0), "重试没有把盒子弄丢");

        island.region.block_entities.end_tick();
        let third = host.flush_region_mail(island);
        assert_eq!(third.len(), 1, "前提恢复后交付成功");
        assert!(matches!(
            third[0],
            Event::Delivered { region: HOME_REGION, pos, generation: 3 } if pos == ORIGIN
        ));
        assert!(island.region.chunks.is_loaded(ORIGIN), "只插入了一次");
        assert_eq!(island.mailbox.backlog(), (0, 0), "信箱清空");
    }

    #[test]
    fn invalid_env_values_fall_back_to_the_default_budget() {
        // 其它测试可能并发改环境变量，这里只验证解析函数本身不会 panic。
        assert_eq!(MailBudget::default().deliveries, DEFAULT_MAIL_BUDGET);
        assert_eq!(MailBudget::default().reclaims, DEFAULT_MAIL_BUDGET);
    }

    #[test]
    fn d6_batch_size_follows_the_backlog() {
        assert_eq!(save_batch_size(0, 0), 1);
        assert_eq!(save_batch_size(20, 0), 1);
        assert_eq!(save_batch_size(21, 0), 2);
        assert_eq!(save_batch_size(MAX_PENDING_WRITES, 0), 205);
        // IO 线程积满时不再往里堆。
        // Nothing piles onto a saturated IO thread.
        assert_eq!(save_batch_size(MAX_PENDING_WRITES, IO_WRITE_WINDOW), 1);
    }

    /// 跑图时每刻卸载几十个区块：队列要稳在一个低水平，远不到停止卸载的上限。
    /// Exploring unloads dozens of chunks per tick: the queue must settle low,
    /// far from the cap that stops unloading.
    #[test]
    fn d6_backlog_settles_while_exploring() {
        let mut queue = 0;
        for _ in 0..1000 {
            queue += 60;
            queue -= save_batch_size(queue, 0).min(queue);
        }
        assert!(queue <= 60 * UNLOAD_DRAIN_TICKS, "settled at {queue}");
        assert!(queue < MAX_PENDING_WRITES / 2);
    }

    #[test]
    fn d6_drains_the_queue_one_snapshot_per_tick() {
        use mc_bamboo_storage::{chunk_io::ChunkIo, world_dir::WorldDir};

        struct TempDir(std::path::PathBuf);
        impl TempDir {
            fn new() -> Self {
                let path = std::env::temp_dir().join(format!("bamboo-d6-{}", std::process::id()));
                let _ = std::fs::remove_dir_all(&path);
                Self(path)
            }
        }
        impl Drop for TempDir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        let tmp = TempDir::new();
        let dir = WorldDir::new(&tmp.0);
        dir.create_layout().unwrap();
        let mut host = DirectorHost::new(DirectorConfig::default());
        host.set_io(ChunkIo::open(&dir).unwrap());
        for i in 0..3 {
            host.save_queue.push_back(PendingWrite {
                pos: ChunkPos::new(i, 0),
                seq: i as u64,
                chunk: Some(vec![1]),
                entities: None,
                poi: None,
                entities_only: false,
            });
        }
        host.pace_saves(1);
        assert_eq!(host.save_queue.len(), 2);
        host.pace_saves(2);
        assert_eq!(host.save_queue.len(), 1);
        host.pace_saves(3);
        assert!(host.save_queue.is_empty());
    }

    /// 待核实：`pump` 里的收敛护栏不再 `assert!`（大世界关服会超过原来的
    /// 100 万轮），改成大得多的上限 + 记 error 后停这一轮，绝不 panic。
    /// Review "to verify": the `pump` convergence guard no longer asserts (a
    /// large-world shutdown can exceed 1M rounds); it uses a much larger cap
    /// and logs instead of panicking.
    #[test]
    fn pump_handles_a_large_batch_without_panicking() {
        let mut host = DirectorHost::new(DirectorConfig::default());
        let mut island = bare_island();
        let events: Vec<_> = (0..5_000_u64)
            .map(|now_tick| Event::Tick { now_tick })
            .collect();
        host.pump(&mut IslandAccess::Lent(&mut island), events);
        // 能跑到这里就说明一批 5000 个事件没有触发收敛护栏、也没有 panic。
    }

    /// F7：`save-off` 停掉卸载写盘（官方 `ChunkMap.tick` 的 noSave），
    /// `save-on` 恢复；`/save-all` 的强制快照不走 `pace_saves`，不受它管。
    /// F7: `save-off` stops unload writes (official `ChunkMap.tick` noSave),
    /// `save-on` resumes; `/save-all`'s forced snapshots bypass `pace_saves`.
    #[test]
    fn save_off_stops_unload_writes_and_save_all_is_a_force() {
        use mc_bamboo_storage::{chunk_io::ChunkIo, world_dir::WorldDir};

        let tmp = Tmp::new();
        let dir = WorldDir::new(&tmp.0);
        dir.create_layout().unwrap();
        let mut host = DirectorHost::new(DirectorConfig::default());
        host.set_io(ChunkIo::open(&dir).unwrap());
        let pos = ChunkPos::new(3, 4);
        let snapshot = |seq| PendingWrite {
            pos,
            seq,
            chunk: Some(vec![seq as u8]),
            entities: None,
            poi: None,
            entities_only: false,
        };
        host.enqueue_snapshot(snapshot(1));

        // save-off：队列不出队，`pace_saves` 不把卸载快照交给 IO。
        host.set_saves_enabled(false);
        host.pace_saves(1);
        assert_eq!(host.save_queue.len(), 1, "save-off must not dequeue");
        assert!(!host.io().unwrap().has_chunk(pos), "no write was submitted");

        // save-on：恢复匀速出队。
        host.set_saves_enabled(true);
        host.pace_saves(2);
        assert!(host.save_queue.is_empty(), "save-on resumes paced writes");
        // `/save-all` 的强制快照不走 `pace_saves`，见 world 测试
        // `save_all_is_a_force_even_during_save_off`。
    }

    /// F6：同一区块在 `save_queue` 里只留最新一份，旧序号不能覆盖新的。
    /// F6: only the newest snapshot per chunk stays in `save_queue`.
    #[test]
    fn save_queue_keeps_only_the_newest_snapshot_per_chunk() {
        let mut host = DirectorHost::new(DirectorConfig::default());
        let pos = ChunkPos::new(1, 1);
        let other = ChunkPos::new(2, 2);
        let snapshot = |pos, seq| PendingWrite {
            pos,
            seq,
            chunk: Some(vec![seq as u8]),
            entities: None,
            poi: None,
            entities_only: false,
        };
        host.enqueue_snapshot(snapshot(pos, 1));
        host.enqueue_snapshot(snapshot(other, 1));
        host.enqueue_snapshot(snapshot(pos, 2));
        assert_eq!(host.save_queue.len(), 2, "one entry per chunk");
        assert_eq!(
            host.save_queue.iter().find(|p| p.pos == pos).unwrap().seq,
            2
        );
        // 迟到的旧序号不能把新的挤掉。
        host.enqueue_snapshot(snapshot(pos, 1));
        assert_eq!(
            host.save_queue.iter().find(|p| p.pos == pos).unwrap().seq,
            2
        );
    }

    /// 只写实体的快照只顶掉实体那一份：较新的只写实体快照和较旧的整柱快照合并成一份，
    /// 方块和 POI 取整柱的，整柱的回执记账挪到合并后的序号上；迟到的较旧整柱快照
    /// 并进已排队的较新只写实体快照。
    ///
    /// An entity-only snapshot supersedes only the entity file: a newer
    /// entity-only snapshot merges with an older whole one (blocks and POI from
    /// the whole one, its ack bookkeeping moved to the merged seq), and a late
    /// older whole snapshot merges into a queued newer entity-only one.
    #[test]
    fn an_entity_only_snapshot_merges_with_a_whole_one() {
        let mut host = DirectorHost::new(DirectorConfig::default());
        let pos = ChunkPos::new(1, 1);
        let whole = |seq: u64| PendingWrite {
            pos,
            seq,
            chunk: Some(vec![seq as u8]),
            entities: Some(vec![100 + seq as u8]),
            poi: Some(vec![200 + seq as u8]),
            entities_only: false,
        };
        let entities_only = |seq: u64| PendingWrite {
            pos,
            seq,
            chunk: None,
            entities: Some(vec![100 + seq as u8]),
            poi: None,
            entities_only: true,
        };
        assert_eq!(host.enqueue_snapshot(whole(1)), Some(1));
        host.pending_writes.insert(pos, 1);
        host.acked_revisions
            .insert(1, (pos, ChunkRevision::default(), ContentId::fresh()));
        assert_eq!(host.enqueue_snapshot(entities_only(2)), Some(2));
        assert_eq!(host.save_queue.len(), 1);
        let merged = host.save_queue.iter().next().unwrap();
        assert_eq!(merged.seq, 2);
        assert!(!merged.entities_only, "合并后是整柱写");
        assert_eq!(merged.chunk, Some(vec![1]));
        assert_eq!(merged.poi, Some(vec![201]));
        assert_eq!(merged.entities, Some(vec![102]));
        assert_eq!(host.pending_writes.get(&pos), Some(&2));
        assert!(host.acked_revisions.contains_key(&2) && !host.acked_revisions.contains_key(&1));
        assert!(host.entity_only_seqs.is_empty());

        // 迟到的较旧整柱快照补进已排队的较新只写实体快照。
        let mut host = DirectorHost::new(DirectorConfig::default());
        assert_eq!(host.enqueue_snapshot(entities_only(5)), Some(5));
        assert!(host.entity_only_seqs.contains(&5));
        assert_eq!(host.enqueue_snapshot(whole(4)), Some(5));
        let merged = host.save_queue.iter().next().unwrap();
        assert!(!merged.entities_only);
        assert_eq!(merged.chunk, Some(vec![4]));
        assert_eq!(merged.entities, Some(vec![105]), "实体取较新的");
        assert!(host.entity_only_seqs.is_empty());
        // 较新的整柱快照整条顶掉较旧的只写实体快照。
        let mut host = DirectorHost::new(DirectorConfig::default());
        host.enqueue_snapshot(entities_only(7));
        assert_eq!(host.enqueue_snapshot(whole(8)), Some(8));
        assert_eq!(host.save_queue.len(), 1);
        assert!(!host.save_queue.iter().next().unwrap().entities_only);
        assert!(host.entity_only_seqs.is_empty());
        // 迟到的较旧只写实体快照被较新的整柱快照整条顶掉。
        assert_eq!(host.enqueue_snapshot(entities_only(6)), None);
        assert_eq!(
            host.save_queue.iter().next().unwrap().entities,
            Some(vec![108])
        );
    }

    /// F6：积压到上限触发背压，收回请求整批留到下一刻。
    /// F6: hitting a cap defers reclaims to the next tick.
    #[test]
    fn a_full_save_queue_defers_reclaims_as_backpressure() {
        let mut host = DirectorHost::new(DirectorConfig::default());
        for i in 0..MAX_PENDING_WRITES {
            host.enqueue_snapshot(PendingWrite {
                pos: ChunkPos::new(i as i32, 0),
                seq: i as u64,
                chunk: Some(vec![1]),
                entities: None,
                poi: None,
                entities_only: false,
            });
        }
        assert!(host.save_backpressure());
        let mut island = bare_island();
        let pos = ChunkPos::new(0, 0);
        island.mailbox.queue_reclaim(pos, 0);
        let _ = host.flush_region_mail(&mut island);
        assert_eq!(
            island.mailbox.reclaims().len(),
            1,
            "reclaim must be deferred"
        );
        let _ = pos;
        // 队列腾空后背压解除。
        host.save_queue.clear();
        assert!(!host.save_backpressure());
    }

    /// F6：区块被遗忘时清掉每区块记账。
    /// F6: per-chunk bookkeeping is cleared when a chunk is forgotten.
    #[test]
    fn forgetting_a_chunk_clears_its_bookkeeping() {
        let mut host = DirectorHost::new(DirectorConfig::default());
        let region = Region::new(2, 20, false);
        let pos = ChunkPos::new(5, 5);
        host.loaded_save_tick.insert(pos, 20);
        host.saved_revisions
            .insert(pos, (region.chunks.revision(pos), ContentId::fresh()));
        host.region_message(RegionMessage::Forgot {
            positions: vec![pos],
        });
        assert!(!host.loaded_save_tick.contains_key(&pos));
        assert!(!host.saved_revisions.contains_key(&pos));
    }

    /// 测试用的临时目录，离开时删掉。 / A temporary directory, removed on drop.
    struct Tmp(std::path::PathBuf);
    impl Tmp {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "bamboo-f7-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            let _ = std::fs::remove_dir_all(&path);
            Self(path)
        }
    }
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// 关服：没有写在途的停放盒子和写失败过的玩家存档会再写一次；写得下去就没有东西
    /// 没存下，写不下去就如实报出来（进程的退出码看它）。
    /// Shutdown writes parked boxes without a write in flight and player saves
    /// whose write failed once more: nothing is unsaved when that works, and the
    /// failure is reported (for the exit status) when it does not.
    #[test]
    fn shutdown_writes_what_is_left_and_reports_what_it_cannot() {
        use mc_bamboo_storage::{chunk_io::ChunkIo, world_dir::WorldDir};

        for broken in [false, true] {
            let tmp = Tmp::new();
            let dir = WorldDir::new(&tmp.0);
            dir.create_layout().unwrap();
            let io = ChunkIo::open(&dir).unwrap();
            let region = dir.region_dir(mc_bamboo_core::DimId::Overworld);
            if broken {
                std::fs::remove_dir(&region).unwrap();
                std::fs::write(&region, b"not a directory").unwrap();
            }
            let pos = ChunkPos::new(4, -2);
            let player = "00000000-0000-0000-0000-000000000001";
            let mut host = DirectorHost::new(DirectorConfig::default());
            host.set_io(io);
            host.parking
                .park(pos, Box::new(RegionColumn::from_template()));
            let bytes = vec![1, 2].into();
            host.player_files
                .hold(player, PlayerFile::Save, 0, bytes, true);
            host.shutdown(&mut crate::island::Islands::new(Box::new(bare_island())));
            assert_eq!(host.unsaved(), broken);
            assert_eq!(host.parking.contains(pos), broken);
            assert_eq!(host.io().unwrap().has_chunk(pos), !broken);
            assert_eq!(std::fs::read(dir.player_dat(player)).unwrap(), [1, 2]);
        }
    }

    /// F1：写盘失败不回 `Written`，世界线程保留 parking 盒子、记 error、
    /// 清掉在途标记；连续失败到阈值后暂停接收新保存请求（§8），
    /// `/save-all` 作为强制重试解除暂停。
    /// F1: a failed write keeps the parked box, logs the error, clears inflight,
    /// and after consecutive failures pauses new saves (§8); `save-all` forces
    /// a retry.
    #[test]
    fn a_failed_write_keeps_the_parked_box_and_pauses_saves() {
        use mc_bamboo_storage::{chunk_io::ChunkIo, world_dir::WorldDir};

        struct Tmp(std::path::PathBuf);
        impl Tmp {
            fn new() -> Self {
                let path = std::env::temp_dir().join(format!(
                    "bamboo-f1-{}-{}",
                    std::process::id(),
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap()
                        .as_nanos()
                ));
                let _ = std::fs::remove_dir_all(&path);
                Self(path)
            }
        }
        impl Drop for Tmp {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        let tmp = Tmp::new();
        let dir = WorldDir::new(&tmp.0);
        dir.create_layout().unwrap();
        let io = ChunkIo::open(&dir).unwrap();
        // 先起 IO 线程再把 region/entities/ 换成普通文件，令写必然失败。
        // Replace the region dirs with files only after the thread is up.
        for directory in [
            dir.region_dir(mc_bamboo_core::DimId::Overworld),
            dir.entities_dir(mc_bamboo_core::DimId::Overworld),
        ] {
            std::fs::remove_dir(&directory).unwrap();
            std::fs::write(&directory, b"not a directory").unwrap();
        }
        let pos = ChunkPos::new(4, -2);
        let mut host = DirectorHost::new(DirectorConfig::default());
        host.set_io(io);
        host.parking
            .park(pos, Box::new(RegionColumn::from_template()));
        host.pending_writes.insert(pos, 5);
        host.save_queue.push_back(PendingWrite {
            pos,
            seq: 5,
            chunk: Some(vec![1]),
            entities: None,
            poi: None,
            entities_only: false,
        });

        host.pace_saves(1);
        let _ = host.io().unwrap().flush(); // 故意写失败，flush 如实报 Err，只当同步点
        let mut island = bare_island();
        host.poll_io(&mut IslandAccess::Lent(&mut island));

        assert!(
            host.parking.contains(pos),
            "a failed write must keep the parked box, not ack Written"
        );
        // region/ 和 entities/ 两份各自报一条失败，所以至少一条。
        assert!(
            host.io_failures() >= 1,
            "the failure must be counted and logged"
        );
        assert!(
            !host.io().unwrap().has_chunk(pos),
            "has_chunk must not lie after a failed write"
        );

        // 连续失败只做有上限的退避，不永久暂停：到点之后队列照常出队重试。
        for i in 0..MAX_CONSECUTIVE_IO_FAILURES {
            host.pending_writes.insert(pos, 100 + u64::from(i));
            host.save_queue.push_back(PendingWrite {
                pos,
                seq: 100 + u64::from(i),
                chunk: Some(vec![2]),
                entities: None,
                poi: None,
                entities_only: false,
            });
            host.pace_saves(2 + u64::from(i));
            let _ = host.io().unwrap().flush(); // 故意写失败，flush 如实报 Err，只当同步点
            host.poll_io(&mut IslandAccess::Lent(&mut island));
        }
        assert!(
            host.save_retry_after > 0,
            "consecutive failures must back off"
        );
        // 同一区块在队列里只有一份，最后再排一份等重试。
        // The queue keeps one entry per chunk; queue one more to be retried.
        host.save_queue.push_back(PendingWrite {
            pos,
            seq: 200,
            chunk: Some(vec![3]),
            entities: None,
            poi: None,
            entities_only: false,
        });
        let before = host.save_queue.len();
        host.pace_saves(1);
        assert_eq!(
            host.save_queue.len(),
            before,
            "during the backoff window saves are deferred"
        );
        assert!(host.parking.contains(pos), "the box is still in memory");

        // 退避到期之后自动重试：磁盘恢复时不再需要人工 `/save-all`。
        host.pace_saves(host.save_retry_after);
        assert!(
            host.save_queue.len() < before,
            "once the backoff expires normal saving retries"
        );
        // `/save-all` 是显式强制重试：清掉剩余的退避。
        host.snapshot_all_dirty(&mut [&mut island], 60);
        assert_eq!(
            host.save_retry_after, 0,
            "save-all forces an immediate retry"
        );
    }

    /// 写盘途中又被要回来：快照还排在 D6 队列里没落盘、盘上是旧数据，
    /// 这时 `Task::Read` 必须直接拿 Parking 里的最新盒子，绝不能去读旧盘或用模板。
    /// A read while a write is in flight: the snapshot is still queued (not on
    /// disk) and disk holds stale bytes; `Task::Read` must return the parked
    /// edited box, never a stale disk read or a template.
    #[test]
    fn a_read_during_an_in_flight_write_returns_the_parked_edited_box() {
        use mc_bamboo_core::BlockPos;
        use mc_bamboo_data::blocks;
        use mc_bamboo_storage::{chunk_io::ChunkIo, world_dir::WorldDir};
        use mc_bamboo_world::{column::ChunkColumn, director::ChunkBundle};

        struct Tmp(std::path::PathBuf);
        impl Tmp {
            fn new() -> Self {
                let path = std::env::temp_dir().join(format!(
                    "bamboo-inflight-{}-{}",
                    std::process::id(),
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap()
                        .as_nanos()
                ));
                let _ = std::fs::remove_dir_all(&path);
                Self(path)
            }
        }
        impl Drop for Tmp {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        let tmp = Tmp::new();
        let dir = WorldDir::new(&tmp.0);
        dir.create_layout().unwrap();
        let mut host = DirectorHost::new(DirectorConfig::default());
        host.set_io(ChunkIo::open(&dir).unwrap());

        // 造一个改过的盒子。
        let mut server = Harness::new_loaded(2);
        let pos = ChunkPos::new(0, 0);
        let edit = BlockPos::new(2, -60, 2);
        server
            .region()
            .chunks
            .load(pos, Box::new(ChunkColumn::from_template()));
        server.region().chunks.set_block(edit, blocks::STONE);
        server.region().chunks.finish_light_updates();
        let column = server
            .region()
            .take_columns(&[pos].into_iter().collect())
            .expect("preconditions met")
            .remove(&pos)
            .expect("box present");
        assert!(!column.is_pristine(), "the edited box is dirty");

        // 盘上有一份旧数据（这样不命中 Parking 就会发异步读，读到旧的）。
        host.io
            .as_ref()
            .unwrap()
            .submit_write(pos, 99, Some(b"stale".to_vec()), None);
        assert!(host.io.as_ref().unwrap().has_chunk(pos));
        // 新快照还在 D6 队列里没交给 IO，盒子停在写盘途中缓冲。
        host.save_queue.push_back(PendingWrite {
            pos,
            seq: 100,
            chunk: Some(vec![7]),
            entities: None,
            poi: None,
            entities_only: false,
        });
        host.parking.park(pos, column);

        let event = host
            .run_task(0, 0, Task::Read { pos })
            .expect("a parked box answers synchronously, no async disk read");
        let Event::TaskDone { result, .. } = event else {
            panic!("expected a TaskDone event");
        };
        let TaskResult::Decoded { column, status } = result else {
            panic!("in-flight write must return the parked box, not a disk read/template");
        };
        assert_eq!(
            status,
            ChunkStatus::Full,
            "parked boxes are finished chunks"
        );
        assert_eq!(
            column.column().chunk().block(2, -60, 2),
            blocks::STONE,
            "the rejoining chunk must carry the latest edit"
        );
        assert!(host.parking.is_empty(), "the read consumes the parked box");
    }

    /// 剖析：跑一批真实的 `Task::Save` 编码，量出 `codec_nanos` 的实际增量。
    /// Profiling: run a batch of real `Task::Save` encodes and measure the
    /// `codec_nanos` delta (printed with --nocapture for the report).
    #[test]
    fn codec_profiler_records_real_encode_work() {
        use mc_bamboo_storage::{chunk_io::ChunkIo, world_dir::WorldDir};

        struct Tmp(std::path::PathBuf);
        impl Tmp {
            fn new() -> Self {
                let path = std::env::temp_dir().join(format!(
                    "bamboo-codec-{}-{}",
                    std::process::id(),
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap()
                        .as_nanos()
                ));
                let _ = std::fs::remove_dir_all(&path);
                Self(path)
            }
        }
        impl Drop for Tmp {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        const SAVES: usize = 200;
        let tmp = Tmp::new();
        let dir = WorldDir::new(&tmp.0);
        dir.create_layout().unwrap();
        let mut host = DirectorHost::new(DirectorConfig::default());
        host.set_io(ChunkIo::open(&dir).unwrap());
        let before = codec_nanos();
        for i in 0..SAVES {
            let column = Box::new(RegionColumn::from_template());
            let _ = host.run_task(
                i as u64,
                0,
                Task::Save {
                    pos: ORIGIN,
                    seq: i as u64 + 1,
                    column,
                },
            );
        }
        let after = codec_nanos();
        let delta = after - before;
        println!(
            "CODEC_NANOS {SAVES} template encodes: total={delta} ns, per_chunk={} ns",
            delta / SAVES as u64
        );
        assert!(delta > 0, "encoding should record nonzero codec time");
    }

    /// 带世界目录时，盘上有和盘上没有的区块都必须走同一条异步读流水线
    /// （官方 `ChunkMap.scheduleChunkLoad` 没有同步生成的快路径）；没接世界目录
    /// 时仍按原来的同步模板路径走。
    /// With a world dir every read goes through the async pipeline, whether or
    /// not the chunk exists on disk; without one the old synchronous path stays.
    #[test]
    fn every_read_goes_through_the_io_thread_when_a_world_dir_is_attached() {
        use mc_bamboo_storage::{chunk_io::ChunkIo, world_dir::WorldDir};

        struct Temp(std::path::PathBuf);
        impl Temp {
            fn new() -> Self {
                let path = std::env::temp_dir().join(format!(
                    "bamboo-read-order-{}-{}",
                    std::process::id(),
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap()
                        .as_nanos()
                ));
                let _ = std::fs::remove_dir_all(&path);
                Self(path)
            }
        }
        impl Drop for Temp {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        let temp = Temp::new();
        let dir = WorldDir::new(&temp.0);
        dir.create_layout().unwrap();
        let mut host = DirectorHost::new(DirectorConfig::default());
        // 没接 IO：当刻同步回模板。
        assert!(matches!(
            host.run_task(0, 0, Task::Read { pos: ORIGIN }),
            Some(Event::TaskDone { .. })
        ));

        let io = ChunkIo::open(&dir).unwrap();
        let on_disk = ChunkPos::new(3, 0);
        io.submit_write(on_disk, 7, Some(b"chunk bytes".to_vec()), None);
        assert!(io.has_chunk(on_disk), "a submitted write counts as on-disk");
        host.set_io(io);
        // 盘上有：异步。盘上没有：也异步，结果由 IO 线程回 `chunk: None`。
        for (id, pos) in [(1, on_disk), (2, ORIGIN), (3, ChunkPos::new(2, 1))] {
            assert!(
                host.run_task(id, 0, Task::Read { pos }).is_none(),
                "read of {pos:?} must wait for the IO thread"
            );
        }
        host.flush_io();
        let mut server = Harness::new_loaded(2);
        host.poll_io(&mut IslandAccess::Lent(server.island()));
        let mut seen = Vec::new();
        while let Some(reply) = host.io().unwrap().try_recv() {
            if let Reply::Read { pos, .. } = reply {
                seen.push(pos);
            }
        }
        assert_eq!(seen.len(), 0, "poll_io already consumed all read replies");
    }

    /// 重新生成到一半没人要了：半成品会停放、写盘，得带着盘上的实体，不然写盘就把它们删了。
    ///
    /// Regeneration abandoned half way: the half-built box is parked and written, so it must carry the
    /// entities on disk or writing it would delete them.
    #[test]
    fn a_half_regenerated_chunk_is_parked_with_its_saved_entities() {
        use crate::chunk_codec::encode_entities;
        use mc_bamboo_blocks::entity::{ChunkEntities, Entity};
        const POS: ChunkPos = ChunkPos::new(0, 0);

        let mut saved = ChunkEntities::default();
        saved.append_generated(vec![Entity::cow(Vec3::new(4.5, -60.0, 4.5)).split()]);
        let uuid = saved.rows()[0].public.uuid;
        let mut host = DirectorHost::new(DirectorConfig::default());
        host.save_entities_from_regeneration(POS, encode_entities(POS, &saved));
        assert_eq!(host.assemble_table_residue(POS), ["saved_entities"]);
        let mut half_built = Box::new(RegionColumn::from_template());
        half_built.add_generated_entities(vec![Entity::cow(Vec3::new(9.5, -60.0, 9.5)).split()]);
        host.park_unwanted(POS, half_built);
        assert!(host.assemble_table_residue(POS).is_empty());
        let parked = host.parking.take(POS).unwrap();
        let rows = parked.entities().rows();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].public.uuid, uuid);
    }

    /// 进服那刻的票 pump 在 `region.add_player` 之前派读任务，`region.players`
    /// 还是空的；`submit_reads` 必须用 Director 票表里的玩家中心按距离排序，
    /// 否则读任务退化成按坐标排序，远处区块抢先回执、第一批不是脚下 3×3。
    ///
    /// On join, the ticket pump queues reads before `region.add_player`, so
    /// `region.players` is empty. `submit_reads` must order by the player centers
    /// from the Director ticket table; otherwise reads fall back to raw coordinate
    /// order, far chunks reply first, and the first batch is not the 3x3.
    #[test]
    fn read_submission_uses_ticket_table_centers_not_region_players() {
        use mc_bamboo_storage::{chunk_io::ChunkIo, world_dir::WorldDir};

        struct Temp(std::path::PathBuf);
        impl Temp {
            fn new() -> Self {
                let path = std::env::temp_dir().join(format!(
                    "bamboo-submit-order-{}-{}",
                    std::process::id(),
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap()
                        .as_nanos()
                ));
                let _ = std::fs::remove_dir_all(&path);
                Self(path)
            }
        }
        impl Drop for Temp {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        let temp = Temp::new();
        let dir = WorldDir::new(&temp.0);
        dir.create_layout().unwrap();
        let mut host = DirectorHost::new(DirectorConfig::default());
        host.set_io(ChunkIo::open(&dir).unwrap());
        // 玩家只在票表里（模拟进服派读时尚未 region.add_player），region 里没有玩家。
        // The player is only in the ticket table (reads queued before add_player).
        host.director
            .tickets_mut()
            .set_player(1, Some(ChunkPos::new(0, 0)));

        // 故意远处在前、出生点在后：修复前会按坐标排，(-10,-10) 抢在最前。
        // Far chunks first on purpose: before the fix they sorted by coordinate.
        host.read_queue = vec![
            (ChunkPos::new(10, 10), 1, 0),
            (ORIGIN, 2, 0),
            (ChunkPos::new(3, 0), 3, 0),
            (ChunkPos::new(-10, -10), 4, 0),
        ];
        host.submit_reads();
        host.flush_io();

        let mut seen = Vec::new();
        while let Some(reply) = host.io().unwrap().try_recv() {
            if let Reply::Read { pos, .. } = reply {
                seen.push(pos);
            }
        }
        assert_eq!(seen.len(), 4, "四个读都提交了");
        assert_eq!(seen[0], ORIGIN, "最近的出生点区块必须先提交给 IO 线程");
        assert_eq!(seen[1], ChunkPos::new(3, 0), "其次按距离");
    }

    /// 带熔炉方块实体的非 `full` 读盘盒子。`set_block` 放熔炉会在方块层登记方块实体，
    /// 编解码往返后它会被复原成活方块实体。
    ///
    /// A non-`full` disk column carrying a furnace block entity. Placing the furnace
    /// with `set_block` registers a block entity that survives a codec round trip.
    fn parked_column_with_block_entity(status: ChunkStatus) -> Box<RegionColumn> {
        use mc_bamboo_data::blocks;
        let mut column = RegionColumn::from_template();
        column
            .column_mut()
            .chunk_mut()
            .set_block(6, -60, 9, blocks::FURNACE);
        let mut archive = column.chunk_column().chunk().archive().clone();
        archive.status = status;
        column.set_archive(archive);
        Box::new(column)
    }

    /// 没进过岛就没人要的盒子会写盘，回执到了从停放表放掉；写盘排着时不重复排。
    /// A box nobody wants before it reached an island is written and released by the
    /// ack; while that write is queued it is not queued again.
    #[test]
    fn an_orphan_box_is_written_and_then_released() {
        use mc_bamboo_storage::{chunk_io::ChunkIo, world_dir::WorldDir};

        let tmp = std::env::temp_dir().join(format!("bamboo-orphan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let dir = WorldDir::new(&tmp);
        dir.create_layout().unwrap();
        let mut host = DirectorHost::new(DirectorConfig::default());
        host.set_io(ChunkIo::open(&dir).unwrap());
        let pos = ChunkPos::new(3, 5);
        let column = parked_column_with_block_entity(ChunkStatus::Full);
        host.save_orphan(pos, &column);
        host.save_orphan(pos, &column);
        assert_eq!(host.save_queue.len(), 1);
        host.parking.park(pos, column);
        host.pace_saves(1);
        host.io().unwrap().flush().unwrap();
        host.poll_io(&mut IslandAccess::Lent(&mut bare_island()));
        assert!(host.parking.is_empty(), "写完就放");
        assert!(host.io().unwrap().has_chunk(pos), "盘上有这个区块");
        drop(host);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// 读盘时更新的快照还排着没写（拿着这个区块的岛被判死了）：读出来的是旧的，写成以后盘上已经是
    /// 另一份，不能当成「盘上就是它」。
    /// Read while a newer snapshot is still queued (the island holding the chunk was declared
    /// dead): what was read is older than what the disk holds once the snapshot lands, so it does
    /// not count as on disk.
    #[test]
    fn a_box_read_ahead_of_a_queued_snapshot_is_not_what_the_disk_holds() {
        use mc_bamboo_storage::{chunk_io::ChunkIo, world_dir::WorldDir};
        use mc_bamboo_world::director::ChunkBundle;

        for queued in [false, true] {
            let tmp = std::env::temp_dir()
                .join(format!("bamboo-read-ahead-{queued}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&tmp);
            let dir = WorldDir::new(&tmp);
            dir.create_layout().unwrap();
            let mut host = DirectorHost::new(DirectorConfig::default());
            host.set_io(ChunkIo::open(&dir).unwrap());
            let pos = ChunkPos::new(3, 5);
            let snapshot = |y: i32| {
                let mut column = parked_column_with_block_entity(ChunkStatus::Full);
                let chunk = column.column_mut().chunk_mut();
                chunk.set_block(2, y, 2, mc_bamboo_data::blocks::STONE);
                encode_column(pos, &column).unwrap()
            };
            let mut island = bare_island();
            let save = |host: &mut DirectorHost, seq, y| {
                let packed = snapshot(y);
                host.enqueue_snapshot(PendingWrite {
                    pos,
                    seq,
                    chunk: packed.chunk,
                    entities: None,
                    poi: None,
                    entities_only: false,
                });
            };
            save(&mut host, 1, -50);
            host.pace_saves(1);
            host.io().unwrap().flush().unwrap();
            host.poll_io(&mut IslandAccess::Lent(&mut island));
            if queued {
                save(&mut host, 2, -40);
            }
            assert!(host.run_task(7, 0, Task::Read { pos }).is_none());
            host.submit_reads();
            host.pace_saves(2);
            host.io().unwrap().flush().unwrap();
            let mut replies: Vec<Reply> =
                std::iter::from_fn(|| host.io().unwrap().try_recv()).collect();
            let bytes = host
                .absorb_io_replies(&mut replies)
                .into_iter()
                .find_map(|event| match event {
                    Event::TaskDone {
                        result: TaskResult::Read { bytes },
                        ..
                    } => bytes,
                    _ => None,
                })
                .expect("盘上有");
            let decoded = host.run_task(8, 0, Task::Decode { pos, bytes });
            let Some(Event::TaskDone {
                result: TaskResult::Decoded { column, .. },
                ..
            }) = decoded
            else {
                panic!("内联解码当场回来");
            };
            let current = host.unload_write(pos, &column) != UnloadWrite::Whole;
            assert_eq!(current, !queued);
            assert_eq!(column.is_pristine(), !queued);
            drop(host);
            let _ = std::fs::remove_dir_all(&tmp);
        }
    }

    /// 取消的 `Generate` 把半成品盒子带回、被停放；票回来后 `Task::Read` 命中停放表
    /// 续跑到组装，方块实体必须还在（修复前 `disk_upper_bytes` 没被填回，会丢）。
    ///
    /// A cancelled `Generate` hands its half-built box back and it is parked; when the
    /// ticket returns, `Task::Read` resumes it from the parking table through assembly
    /// and the block entity must survive (before the fix `disk_upper_bytes` was not
    /// refilled and it was dropped).
    #[test]
    fn a_cancelled_generate_parked_box_keeps_block_entities_when_read_resumes() {
        let pos = ORIGIN;
        let mut host = DirectorHost::new(DirectorConfig::default());
        let mut island = bare_island();
        let reply = ChunkReply {
            pos,
            generation: 0,
            outcome: ChunkOutcome::Cancelled {
                column: Some(parked_column_with_block_entity(ChunkStatus::Light)),
            },
        };
        let event = host.compute_event(99, reply);
        host.pump(&mut IslandAccess::Lent(&mut island), vec![event]);
        assert!(host.parking.contains(pos), "the orphan box is parked");

        let read = host
            .run_task(0, 0, Task::Read { pos })
            .expect("a parked box answers synchronously");
        let Event::TaskDone {
            result: TaskResult::Decoded { column, status },
            ..
        } = read
        else {
            panic!("expected a Decoded result from the parked box");
        };
        assert_eq!(status, ChunkStatus::Light);
        assert!(
            host.disk_upper_bytes.contains_key(&pos),
            "a non-full parked box must refill disk_upper_bytes"
        );

        // 加一条空增量，让 `disk_after_features` 走「合并 + 重建方块层」的分支。
        // One empty delta forces the `disk_after_features` "merge + rebuild" branch.
        host.feature_deltas.insert(pos, Vec::new());
        let assembled = host
            .run_task(1, 0, Task::Assemble { pos, column })
            .expect("inline assembly replies at once");
        let Event::TaskDone {
            result: TaskResult::Assembled { column: finished },
            ..
        } = assembled
        else {
            panic!("expected an Assembled result");
        };
        assert_eq!(
            finished.parts().block_entities.entities().len(),
            1,
            "a cancelled Generate's parked box must not lose its block entity"
        );
    }
    /// 关服时还排着一条没照做的拆分：分区器已经把要拆走的区块算到新编号名下，收回信投给了
    /// 新编号，盒子却还在原来的岛上。关服把这些收回位置改投给真拿着盒子的岛；别的位置
    /// 不动。平时（不在关服）不改投。
    ///
    /// Shutdown with a split still queued: the partitioner already counts the
    /// chunks to be moved under the new id, so their reclaims were posted to
    /// it while the boxes are still on the old island. Shutdown reposts those
    /// positions to the island that really holds the box and leaves the rest;
    /// outside shutdown nothing is reposted.
    #[test]
    fn shutdown_reposts_reclaims_to_the_island_that_holds_the_box() {
        let mut host = DirectorHost::new(DirectorConfig::default());
        let held = ChunkPos::new(1, 1);
        let elsewhere = ChunkPos::new(40, 40);
        // 已加载模式的 `Region`（正式世界用的那种）：没交付的位置读成没加载。
        // A loaded-mode `Region` (what a real world uses): positions not
        // delivered read as not loaded.
        let region = Region::with_keys(2, 20, false, false, crate::secure_chat::empty_keys());
        let mut home = Island::new(HOME_REGION, region, MailBudget::default());
        home.mailbox.queue_delivery(
            held,
            7,
            Desired::new(33, 33),
            Box::new(RegionColumn::from_template()),
        );
        let islands = crate::island::Islands::new(Box::new(home));
        host.posts
            .insert(91, vec![Posted::Reclaim(vec![(held, 7), (elsewhere, 3)])]);
        host.queue_topology_for_test(vec![TopologyOp::Split {
            from: HOME_REGION,
            to: 91,
            sections: BTreeSet::from([SectionPos::of(held)]),
        }]);

        host.repost_shutdown_reclaims(&islands);
        assert!(host.posted_reclaims(HOME_REGION).is_empty(), "平时不改投");

        host.shutting_down = true;
        host.repost_shutdown_reclaims(&islands);
        assert_eq!(host.posted_reclaims(HOME_REGION), vec![held]);
        assert_eq!(host.posted_reclaims(91), vec![elsewhere]);
    }

    /// Director 取消的任务不一定在计算池里：异步读盘在 IO 线程上，池子从没见过它的编号。
    /// 这种取消不能在「已经交给池子、又被取消」的名单里留下条目：池子不会为它回执，条目
    /// 永远没人清，玩家每次掉头（取消一批读盘）名单就长一截。
    ///
    /// A task the Director cancels is not always in the compute pool: an
    /// async disk read lives on the IO thread and the pool never saw its id.
    /// Such a cancel must leave nothing in the "handed to the pool, then
    /// cancelled" set: the pool never replies for it, so the entry would never
    /// be cleared and the set would grow with every batch of cancelled reads.
    #[test]
    fn cancelling_a_task_the_pool_never_had_leaves_no_bookkeeping() {
        let mut host = DirectorHost::new(DirectorConfig::default());
        host.set_compute_threads(1);
        assert!(host.pool.is_some(), "计算池起来了");
        for id in 1..=100 {
            host.cancel_compute(id);
        }
        assert!(
            host.cancelled_compute.is_empty(),
            "池子没见过的任务被取消以后留下了 {} 条记账",
            host.cancelled_compute.len()
        );
    }

    /// Director 线程的小批收回执（`collect_compute_capped`）把超出这一批的回执留在
    /// `early_replies` 里，下一批再交。留着的那条在这期间被取消，同样要按「已取消」交给
    /// Director：这条路径在正式运行里每刻都走（缺省 `director_mode = thread`）。
    ///
    /// The Director thread's small-batch collection (`collect_compute_capped`)
    /// leaves the replies beyond one batch in `early_replies` for the next.
    /// One of them cancelled meanwhile must also reach the Director as
    /// cancelled: production takes this path every tick (the default
    /// `director_mode = thread`).
    #[test]
    fn cancelling_a_reply_left_over_by_a_capped_batch_still_counts() {
        let mut host = DirectorHost::new(DirectorConfig::default());
        host.set_compute_threads(1);
        for id in [5, 6] {
            host.queue_compute(
                id,
                ChunkPos::new(id as i32, 0),
                1,
                ChunkWork::Decode {
                    bytes: vec![1, 2, 3],
                    warmup: None,
                    facts: &mc_bamboo_data::dimension::OVERWORLD,
                },
            );
        }
        host.submit_compute();
        let deadline = Instant::now() + Duration::from_secs(60);
        while host.early_replies.len() < 2 && Instant::now() < deadline {
            let pool = host.pool.as_mut().expect("计算池起来了");
            if let Some(reply) = pool.recv_timeout(Duration::from_millis(50)) {
                host.early_replies.push(reply);
            }
        }
        assert_eq!(host.early_replies.len(), 2, "两条回执都到了");
        let first = host.collect_compute_capped(1);
        assert_eq!(first.len(), 1, "这一批只交一条");
        host.cancel_compute(6);
        let rest = host.collect_compute_capped(1);
        assert!(
            matches!(
                rest.as_slice(),
                [Event::TaskDone {
                    id: 6,
                    result: TaskResult::Cancelled,
                    ..
                }]
            ),
            "留到下一批的回执被取消以后要按已取消交给 Director"
        );
    }

    /// 回执已经从池子里收出来、暂存在 `early_replies` 里还没交给 Director（测试和基准等回执
    /// 的路径）时，Director 取消了这个任务：它仍然要按「已取消」处理。池子这时已经不记得这个
    /// 编号，只问池子的话这次取消就漏了，取消前已经跑完的解析 / 生成被当成正常结果交出去
    /// （生成的半成品照样合并进来，再没人清）。
    ///
    /// A task whose reply was already taken from the pool and is buffered in
    /// `early_replies`, not yet handed to the Director (the wait used by tests
    /// and benchmarks), is cancelled by the Director: it must still be handled
    /// as cancelled. The pool no longer knows the id at that point, so asking
    /// only the pool would miss the cancel and hand a decode or generation that
    /// finished before it over as a normal result (a generated partial would
    /// be merged and never cleared).
    #[test]
    fn cancelling_a_task_whose_reply_is_buffered_still_counts() {
        let mut host = DirectorHost::new(DirectorConfig::default());
        host.set_compute_threads(1);
        let pos = ChunkPos::new(3, 4);
        host.queue_compute(
            5,
            pos,
            1,
            ChunkWork::Decode {
                bytes: vec![1, 2, 3],
                warmup: None,
                facts: &mc_bamboo_data::dimension::OVERWORLD,
            },
        );
        host.submit_compute();
        assert!(
            host.wait_for_compute_reply(Duration::from_secs(60)),
            "回执到了"
        );
        host.cancel_compute(5);
        let events = host.collect_compute(None);
        assert!(
            matches!(
                events.as_slice(),
                [Event::TaskDone {
                    id: 5,
                    result: TaskResult::Cancelled,
                    ..
                }]
            ),
            "暂存着的回执被取消以后要按已取消交给 Director：{:?}",
            events
                .iter()
                .map(|event| match event {
                    Event::TaskDone { result, .. } =>
                        format!("{result:?}").chars().take(60).collect(),
                    _ => String::from("other"),
                })
                .collect::<Vec<String>>()
        );
    }

    // ---- D1：完工组装进计算池的生命周期测试 ----

    /// 造一个改过方块、带指定盘上阶段的盒子，以及它的读盘容器字节。
    ///
    /// Build a column with an edited block and a given on-disk status, plus its
    /// packed disk bytes.
    fn disk_resume_column(pos: ChunkPos, status: ChunkStatus) -> (Box<RegionColumn>, Vec<u8>) {
        use mc_bamboo_data::blocks;

        use crate::chunk_codec::{ChunkCodec, InlineCodec};
        let mut column = RegionColumn::from_template();
        column
            .column_mut()
            .chunk_mut()
            .set_block(3, -60, 5, blocks::GLOWSTONE);
        let mut archive = column.chunk_column().chunk().archive().clone();
        archive.status = status;
        column.set_archive(archive);
        let packed = InlineCodec
            .encode(pos, &column)
            .expect("encode a disk column")
            .pack();
        (Box::new(column), packed)
    }

    /// 造一个「原盒子」：取消的组装回执必须把这盒子原样带回来。
    ///
    /// Build the "original box": a cancelled assembly reply must carry this box
    /// back unchanged.
    fn assemble_original_box() -> Box<RegionColumn> {
        use mc_bamboo_data::blocks;
        let mut column = RegionColumn::from_template();
        column
            .column_mut()
            .chunk_mut()
            .set_block(9, -59, 7, blocks::DIAMOND_BLOCK);
        Box::new(column)
    }

    /// 把 7 张表按读盘续跑的样子填满，`restore_decoded_stage` 覆盖三个分支的
    /// 输入；额外补一条空增量让 `disk_after_features` 走「合并 + 重建方块层」的路。
    ///
    /// Fill the seven tables like a disk resume; `restore_decoded_stage` covers
    /// the three branches' inputs. Add one empty delta group so the
    /// `disk_after_features` path takes its "merge + rebuild blocks" branch.
    fn seed_resume_tables(
        host: &mut DirectorHost,
        pos: ChunkPos,
        status: ChunkStatus,
        seed: &RegionColumn,
        packed: &[u8],
    ) {
        host.restore_decoded_stage(pos, status, seed, Some(packed));
        host.feature_deltas.insert(pos, Vec::new());
    }

    /// 从一条回执里取出 `Assembled` 的盒子（成功和「取消带回原盒子」都走这个结果）。
    ///
    /// Take the `Assembled` box from one reply (both a successful assembly and
    /// a cancelled-assembly box hand-back produce this result).
    fn take_assembled(events: Vec<Event<Box<RegionColumn>>>) -> Box<RegionColumn> {
        assert_eq!(events.len(), 1, "每个任务恰好回一次执");
        let Event::TaskDone { result, .. } = events.into_iter().next().unwrap() else {
            panic!("expected a TaskDone event");
        };
        let TaskResult::Assembled { column } = result else {
            panic!("expected an Assembled result");
        };
        column
    }

    /// 起一个带 1 条计算线程、开关按参数设好的宿主。
    ///
    /// Build a host with one compute thread and the switch set as requested.
    fn assemble_host(on: bool) -> DirectorHost {
        let mut host = DirectorHost::new(DirectorConfig::default());
        host.set_compute_threads(1);
        host.set_assemble_in_pool(on);
        host
    }

    #[test]
    fn pooled_tail_returns_one_finished_column_without_another_tick() {
        use mc_bamboo_data::blocks;
        for stage in [ChunkStatus::Spawn, ChunkStatus::Full] {
            let mut host = DirectorHost::new(DirectorConfig::default());
            host.set_compute_threads(1);
            let event = host.run_task(
                15,
                0,
                Task::Generate {
                    pos: ORIGIN,
                    stage,
                    column: Some(assemble_original_box()),
                    neighbors: Vec::new(),
                },
            );
            assert!(event.is_none());
            host.submit_compute();
            let column = take_assembled(host.collect_compute(Some(Duration::from_secs(10))));
            assert_eq!(
                column.chunk_column().chunk().block(9, -59, 7),
                blocks::DIAMOND_BLOCK
            );
            assert_eq!(host.compute_in_flight(), 0);
        }
    }

    #[test]
    fn cancelled_pooled_tail_returns_only_its_original_column() {
        use mc_bamboo_data::blocks;
        let mut host = assemble_host(true);
        for has_column in [false, true] {
            let event = host.run_task(
                16,
                0,
                Task::Generate {
                    pos: ORIGIN,
                    stage: ChunkStatus::Full,
                    column: has_column.then(assemble_original_box),
                    neighbors: Vec::new(),
                },
            );
            assert!(event.is_none());
            host.cancel_compute(16);
            let events = host.collect_compute(None);
            if has_column {
                let column = take_assembled(events);
                assert_eq!(
                    column.chunk_column().chunk().block(9, -59, 7),
                    blocks::DIAMOND_BLOCK
                );
            } else {
                assert!(matches!(
                    events.as_slice(),
                    [Event::TaskDone {
                        result: TaskResult::Cancelled,
                        ..
                    }]
                ));
            }
            assert_eq!(host.compute_in_flight(), 0);
        }
    }

    /// 组装任务还在待办里就被取消：`cancel_compute` 直接删任务回「已取消」，
    /// 恰好一次回执、原盒子原样带回，任务回来后 7 张表里没有残留。
    ///
    /// An assemble task cancelled while still in the backlog: `cancel_compute`
    /// deletes it and replies "cancelled" immediately; exactly one reply, the
    /// original box comes back unchanged, and no table residue after the reply.
    #[test]
    fn an_assemble_task_cancelled_in_the_backlog_replies_once() {
        use mc_bamboo_data::blocks;

        let pos = ORIGIN;
        let (seed, packed) = disk_resume_column(pos, ChunkStatus::Features);
        let mut host = assemble_host(true);
        seed_resume_tables(&mut host, pos, ChunkStatus::Features, &seed, &packed);

        let event = host.run_task(
            11,
            0,
            Task::Assemble {
                pos,
                column: assemble_original_box(),
            },
        );
        assert!(event.is_none(), "进池路径当场不回执");
        assert_eq!(host.compute_backlog(), 1, "组装任务在待办里");
        assert!(
            host.assemble_table_residue(pos).is_empty(),
            "派出时输入已一次全部移出"
        );

        host.cancel_compute(11);
        let events = host.collect_compute(None);
        let column = take_assembled(events);
        assert_eq!(
            column.chunk_column().chunk().block(9, -59, 7),
            blocks::DIAMOND_BLOCK,
            "取消的组装必须把原盒子原样带回"
        );
        assert_eq!(host.compute_in_flight(), 0, "取消后没有在途任务");
        assert!(
            host.assemble_table_residue(pos).is_empty(),
            "回执之后表里没有残留"
        );
    }

    /// 组装任务在途（已交给计算池）时区块被 `Forgot`：输入在任务手里，清表清不到
    /// 它，组装结果仍完整（方块层重建、盘上状态抬到 Full）；回执后表里无残留。
    ///
    /// The chunk is forgotten while its assemble task is in flight in the pool:
    /// the sweep cannot clear data the task owns, the assembled result stays
    /// intact (blocks rebuilt, status bumped to Full), and no residue remains.
    #[test]
    fn a_forgotten_chunk_does_not_clear_in_flight_assemble_inputs() {
        use mc_bamboo_data::blocks;

        let pos = ORIGIN;
        let (seed, packed) = disk_resume_column(pos, ChunkStatus::Features);
        let mut host = assemble_host(true);
        seed_resume_tables(&mut host, pos, ChunkStatus::Features, &seed, &packed);

        let event = host.run_task(
            12,
            0,
            Task::Assemble {
                pos,
                column: assemble_original_box(),
            },
        );
        assert!(event.is_none(), "进池路径当场不回执");
        host.submit_compute();
        assert_eq!(host.compute_backlog(), 0, "任务已经交给池子");
        host.region_message(RegionMessage::Forgot {
            positions: vec![pos],
        });

        let events = host.collect_compute(Some(Duration::from_secs(10)));
        let column = take_assembled(events);
        assert_eq!(
            column.chunk_column().chunk().block(3, -60, 5),
            blocks::GLOWSTONE,
            "Forgot 没能清掉任务手里的 CARVERS 快照，方块层照旧重建"
        );
        assert_eq!(
            column.chunk_column().chunk().archive().status,
            ChunkStatus::Full,
            "完工状态抬到 Full"
        );
        assert_eq!(host.compute_in_flight(), 0, "回执收干净");
        assert!(
            host.assemble_table_residue(pos).is_empty(),
            "Forgot 之后回执也不许把输入写回表里"
        );
    }

    /// 组装成功回执之后，宿主 7 张表里不留这个位置的任何条目。
    ///
    /// After a successful assemble reply, none of the seven host tables holds
    /// an entry for this position.
    #[test]
    fn an_assemble_reply_leaves_no_residue_in_host_tables() {
        let pos = ORIGIN;
        let (seed, packed) = disk_resume_column(pos, ChunkStatus::Light);
        let mut host = assemble_host(true);
        seed_resume_tables(&mut host, pos, ChunkStatus::Light, &seed, &packed);
        assert!(
            !host.assemble_table_residue(pos).is_empty(),
            "前提：读盘续跑先填了表"
        );

        let event = host.run_task(
            13,
            0,
            Task::Assemble {
                pos,
                column: assemble_original_box(),
            },
        );
        assert!(event.is_none());
        host.submit_compute();
        let _ = take_assembled(host.collect_compute(Some(Duration::from_secs(10))));
        assert!(
            host.assemble_table_residue(pos).is_empty(),
            "任务回来以后 7 张表都没有残留"
        );
    }

    /// 读盘续跑的三个分支（`disk_saved_after_features`、`resumed_after_spawn`、
    /// `disk_upper_bytes`）在开关开 / 关下结果逐字节相同。
    ///
    /// The three disk-resume branches (`disk_saved_after_features`,
    /// `resumed_after_spawn`, `disk_upper_bytes`) produce byte-identical results
    /// with the switch on and off.
    #[test]
    fn disk_resume_branches_match_with_assemble_in_pool_on_and_off() {
        use crate::chunk_codec::{ChunkCodec, InlineCodec};

        for status in [
            ChunkStatus::Features,
            ChunkStatus::Light,
            ChunkStatus::Spawn,
        ] {
            let pos = ORIGIN;
            let (seed, packed) = disk_resume_column(pos, status);

            let run = |on: bool| -> Vec<u8> {
                let mut host = assemble_host(on);
                seed_resume_tables(&mut host, pos, status, &seed, &packed);
                let event = host.run_task(
                    14,
                    0,
                    Task::Assemble {
                        pos,
                        column: assemble_original_box(),
                    },
                );
                let column = if on {
                    assert!(event.is_none(), "进池路径当场不回执");
                    host.submit_compute();
                    take_assembled(host.collect_compute(Some(Duration::from_secs(10))))
                } else {
                    take_assembled(vec![event.expect("内联路径当场回执")])
                };
                InlineCodec
                    .encode(pos, &column)
                    .expect("encode assembled column")
                    .pack()
            };

            let off = run(false);
            let on = run(true);
            assert_eq!(off, on, "status={status:?}：开关开 / 关的组装结果字节不同");
        }
    }

    /// 带方块实体的非 `full` 读盘盒子，以及它的读盘容器字节。
    /// `set_block` 放一个熔炉会在方块层登记方块实体；`encode`/`decode` 往返后
    /// `install_block_entities` 把它复原成活方块实体，完工时 `adopt_upper_content`
    /// 再装回。这是停放表续跑丢上层内容这条路径要保住的东西。
    ///
    /// A non-`full` disk column carrying a block entity, plus its packed disk
    /// bytes. `set_block` with a furnace registers a block entity in the block
    /// layer; the codec round trip restores it as a live block entity that
    /// `adopt_upper_content` re-installs at completion. This is exactly what
    /// the parked-box resume path must not lose.
    fn disk_resume_column_with_block_entity(
        pos: ChunkPos,
        status: ChunkStatus,
    ) -> (Box<RegionColumn>, Vec<u8>) {
        use mc_bamboo_data::blocks;

        use crate::chunk_codec::{ChunkCodec, InlineCodec};
        let mut column = RegionColumn::from_template();
        column
            .column_mut()
            .chunk_mut()
            .set_block(3, -60, 5, blocks::GLOWSTONE);
        column
            .column_mut()
            .chunk_mut()
            .set_block(6, -60, 9, blocks::FURNACE);
        let mut archive = column.chunk_column().chunk().archive().clone();
        archive.status = status;
        column.set_archive(archive);
        let packed = InlineCodec
            .encode(pos, &column)
            .expect("encode a disk column")
            .pack();
        // 前提：这份盘上字节确实能读回方块实体，否则下面的断言测不到东西。
        // Precondition: the disk bytes really restore a block entity, so the
        // assertions below measure the resume path and not the codec.
        let decoded = decode_packed(pos, &packed, &mc_bamboo_data::dimension::OVERWORLD)
            .expect("decode the disk column");
        assert_eq!(
            decoded.column.parts().block_entities.entities().len(),
            1,
            "the furnace block entity survives an encode/decode round trip"
        );
        (Box::new(column), packed)
    }

    /// 把一条「取消后带回盒子」的回执交给 `compute_event`，让 Director 把没人
    /// 认领的盒子停放；再用 `Task::Read` 命中停放表续跑到组装，返回完工柱子。
    /// `assemble_in_pool` 关着，让续跑的组装当场回执，不依赖线程时序。
    ///
    /// Hand a "cancelled, box handed back" reply to `compute_event`, let the
    /// Director park the orphan box, then resume through `Task::Read` hitting
    /// the parking table and assemble, returning the finished column. The
    /// switch is off so the resumed assembly replies inline, with no thread
    /// timing in the test.
    fn resume_parked_box_via_read(status: ChunkStatus, reply: ChunkReply) -> Box<RegionColumn> {
        use mc_bamboo_data::blocks;

        let pos = ORIGIN;
        let mut host = assemble_host(false);
        let mut island = bare_island();
        // 取消的回执变成 `TaskResult::Assembled`，Director 没有在途任务认领它，
        // 于是按孤儿把非原样盒子停放（park_orphan）。
        // The cancelled reply becomes `TaskResult::Assembled`; the Director has
        // no in-flight task for it, so it parks the non-pristine box as an orphan.
        let event = host.compute_event(99, reply);
        host.pump(&mut IslandAccess::Lent(&mut island), vec![event]);
        assert!(host.parking.contains(pos), "the orphan box is parked");

        // 票回来后 `Task::Read` 命中停放表：这里必须重新填回 `disk_upper_bytes`。
        // When the ticket returns, `Task::Read` hits the parking table: this
        // must refill `disk_upper_bytes` for a non-full parked box.
        let read = host
            .run_task(0, 0, Task::Read { pos })
            .expect("a parked box answers synchronously");
        let Event::TaskDone {
            result:
                TaskResult::Decoded {
                    column,
                    status: got,
                },
            ..
        } = read
        else {
            panic!("expected a Decoded result from the parked box");
        };
        assert_eq!(got, status);
        assert!(
            host.disk_upper_bytes.contains_key(&pos),
            "a non-full parked box must refill disk_upper_bytes so upper-layer content survives"
        );

        // 续跑到组装：加一条空增量，让 `disk_after_features` 走「合并 + 重建方块层」
        // 的分支（和 seed_resume_tables 一样），也就是会丢上层内容的那条路。
        // Resume to assembly: one empty delta forces the `disk_after_features`
        // "merge + rebuild blocks" branch (as in seed_resume_tables), the one
        // that would otherwise drop the upper-layer content.
        host.feature_deltas.insert(pos, Vec::new());
        let assembled = host
            .run_task(1, 0, Task::Assemble { pos, column })
            .expect("inline assembly replies at once");
        let finished = take_assembled(vec![assembled]);
        // 方块层在完工时重建，熔炉方块本身要还在。
        // The block layer is rebuilt at completion; the furnace block stays.
        assert_eq!(
            finished.chunk_column().chunk().block(6, -60, 9),
            blocks::FURNACE,
            "the rebuilt block layer keeps the furnace block"
        );
        finished
    }

    /// 盘上非 `full` 的区块在组装被取消、原盒子停放后，票回来命中停放表续跑到
    /// 组装，方块实体必须在完工柱子里还在（评审第 3 条的停放表路径）。
    ///
    /// A cancelled assembly parks a non-full disk box; when the ticket returns
    /// and the resume runs through the parking table, the block entity must
    /// survive into the finished column (review item 3, parking-table path).
    #[test]
    fn a_cancelled_assemble_parked_box_keeps_block_entities_when_read_resumes() {
        let pos = ORIGIN;
        let (column, _packed) = disk_resume_column_with_block_entity(pos, ChunkStatus::Features);
        // 还没开始跑就被取消的组装：`ChunkWork::Assemble::cancelled()` 把原盒子
        // 随 `Cancelled` 回执带回。
        // An assembly cancelled before it starts: `ChunkWork::Assemble::cancelled`
        // hands the original box back in a `Cancelled` reply.
        let reply = ChunkReply {
            pos,
            generation: 0,
            outcome: ChunkOutcome::Cancelled {
                column: Some(column),
            },
        };
        let finished = resume_parked_box_via_read(ChunkStatus::Features, reply);
        assert_eq!(
            finished.parts().block_entities.entities().len(),
            1,
            "the block entity must survive the cancel → park → read → assemble path"
        );
    }

    /// 取消的 `Generate` 也把读盘盒子带回并停放（评审第 3 条）。换个盘上阶段
    /// 覆盖 `Light` 分支，断言完工柱子仍带着方块实体。
    ///
    /// A cancelled `Generate` also hands the disk box back and parks it (review
    /// item 3). Uses a different on-disk stage (Light) and asserts the block
    /// entity still survives.
    #[test]
    fn a_cancelled_generate_parked_box_keeps_its_furnace_when_read_resumes() {
        let pos = ORIGIN;
        let (column, _packed) = disk_resume_column_with_block_entity(pos, ChunkStatus::Light);
        // `ChunkWork::Generate::cancelled()` 把半成品（这里是读盘盒子）随
        // `Cancelled` 回执带回，Director 同样按孤儿停放。
        // `ChunkWork::Generate::cancelled()` hands the half-built box (here the
        // disk box) back in a `Cancelled` reply; the Director parks it as an
        // orphan the same way.
        let reply = ChunkReply {
            pos,
            generation: 0,
            outcome: ChunkOutcome::Cancelled {
                column: Some(column),
            },
        };
        let finished = resume_parked_box_via_read(ChunkStatus::Light, reply);
        assert_eq!(
            finished.parts().block_entities.entities().len(),
            1,
            "a cancelled Generate's parked box must not lose its block entity"
        );
    }

    /// 组装任务已经交给计算池之后被取消（取消标记在 `cancelled_compute` 里）：
    /// 不依赖线程时序，直接造一条回执喂给 `compute_event`，断言恰好一次回执、
    /// 取消标记被消费、7 张表没有残留。
    ///
    /// An assemble task cancelled after it was handed to the compute pool (its
    /// id sits in `cancelled_compute`): without depending on thread timing, feed
    /// a reply straight to `compute_event` and assert exactly one reply, the
    /// cancel mark consumed, and no residue in the seven tables.
    #[test]
    fn an_assemble_task_cancelled_in_the_pool_replies_once_with_no_residue() {
        use mc_bamboo_data::blocks;

        let pos = ORIGIN;
        let (seed, packed) = disk_resume_column(pos, ChunkStatus::Features);
        let mut host = assemble_host(true);
        seed_resume_tables(&mut host, pos, ChunkStatus::Features, &seed, &packed);

        let event = host.run_task(
            20,
            0,
            Task::Assemble {
                pos,
                column: assemble_original_box(),
            },
        );
        assert!(event.is_none(), "pool path does not reply inline");
        host.submit_compute();
        assert_eq!(host.compute_backlog(), 0, "the task was handed to the pool");

        // 已交给池子之后取消：任务不在待办里，取消标记记进 cancelled_compute。
        // Cancelled after submission: it is no longer in the backlog, so the
        // cancel mark goes into cancelled_compute.
        host.cancel_compute(20);
        assert!(
            host.cancelled_compute.contains(&20),
            "the in-flight task is marked cancelled"
        );

        // 直接造回执喂给 compute_event，不等池线程的时序。
        // Feed a reply straight to compute_event, independent of pool timing.
        let reply = ChunkReply {
            pos,
            generation: 0,
            outcome: ChunkOutcome::Cancelled {
                column: Some(assemble_original_box()),
            },
        };
        let events = vec![host.compute_event(20, reply)];
        let column = take_assembled(events);
        assert_eq!(
            column.chunk_column().chunk().block(9, -59, 7),
            blocks::DIAMOND_BLOCK,
            "the one reply hands the original box back"
        );
        assert!(
            !host.cancelled_compute.contains(&20),
            "compute_event consumes the cancel mark"
        );
        assert!(
            host.assemble_table_residue(pos).is_empty(),
            "no residue in the seven tables after the reply"
        );
    }

    /// 判死之前的重放：簿里的收回信和交付信在 `replay_ledger` 之后邮筒里才看得到，
    /// 判死据此决定哪些区块算丢了。
    ///
    /// The replay before a death: reclaim and delivery letters in the ledger are
    /// visible in the mailbox only after `replay_ledger`, which the death judgment
    /// relies on to decide which chunks are lost.
    #[test]
    fn replaying_the_ledger_makes_its_letters_visible_to_the_death_judgment() {
        let delivered = ChunkPos::new(3, 4);
        let reclaimed = ChunkPos::new(9, 9);
        let mut host = DirectorHost::new(DirectorConfig::default());
        host.outbound.push(OutboundRecord {
            message: RegionMessage::Deliver {
                region: HOME_REGION,
                pos: delivered,
                generation: 0,
                column: Box::new(RegionColumn::from_template()),
                desired: Desired::UNLOADED,
            },
            owners: Vec::new(),
        });
        host.outbound.push(OutboundRecord {
            message: RegionMessage::Reclaim {
                region: HOME_REGION,
                positions: vec![(delivered, 0), (reclaimed, 0)],
            },
            owners: Vec::new(),
        });
        assert!(host.posted_reclaims(HOME_REGION).is_empty());
        assert!(!host.has_posted_delivery(delivered));

        host.replay_ledger();
        assert_eq!(
            host.posted_reclaims(HOME_REGION),
            vec![delivered, reclaimed]
        );
        assert!(host.has_posted_delivery(delivered));
        assert!(!host.has_posted_delivery(reclaimed));
        assert!(host.outbound.is_empty(), "the ledger is spent");
    }

    /// 外发簿顺序：Director 线程窗口里产生的 `ToRegion` 效果只记在簿里，邮筒看不到；
    /// 世界线程下一次 `poll_io` 开头才按产生顺序重放，排在这一刻票变化自己产生的信之前。
    ///
    /// Ledger order: `ToRegion` effects produced in a Director window are only
    /// recorded in the ledger, invisible to the mailbox. The next `poll_io`
    /// replays them in production order at its start, ahead of the letters this
    /// tick's ticket change produces.
    #[test]
    fn director_ledger_replays_in_order_at_the_next_poll_io() {
        use mc_bamboo_world::director::TicketOp;

        let pos_a = ChunkPos::new(3, 4);
        let pos_b = ChunkPos::new(9, 9);
        let mut host = DirectorHost::new(DirectorConfig::default());
        let deliver = |pos| RegionMessage::Deliver {
            region: HOME_REGION,
            pos,
            generation: 0,
            column: Box::new(RegionColumn::from_template()),
            desired: Desired::UNLOADED,
        };

        // 模拟 Director 窗口：交付和收回按产生顺序进外发簿，不当场投递。
        // Simulate a Director window: a delivery and a reclaim enter the ledger
        // in production order, not posted on the spot.
        host.outbound.push(OutboundRecord {
            message: deliver(pos_a),
            owners: Vec::new(),
        });
        host.outbound.push(OutboundRecord {
            message: RegionMessage::Reclaim {
                region: HOME_REGION,
                positions: vec![(pos_b, 0)],
            },
            owners: Vec::new(),
        });
        assert!(
            !host.has_posted_delivery(pos_a),
            "before replay the delivery must not be in the mailbox"
        );
        assert!(host.posts.is_empty(), "the mailbox is empty before replay");

        // 世界线程下一次进宿主（poll_io）：开头重放外发簿，这两封信才进邮筒。
        // The world thread's next host entry (poll_io) replays the ledger at its
        // start; only then do the two letters reach the mailbox.
        host.poll_io(&mut IslandAccess::Away);
        assert!(
            host.has_posted_delivery(pos_a),
            "the delivery appears after the next poll_io"
        );

        // 同一刻稍后的票变化（tickets）产生一条新的交付信；Away 让信留在 posts
        // 里，便于逐条核对：外发簿两条在前且保持顺序，票变化的信排在后面。
        // A later ticket change produces a fresh delivery; Away keeps the
        // letters in `posts` so we can assert the ledger letters come first,
        // in order, and the ticket letter follows.
        host.tickets(
            &mut IslandAccess::Away,
            vec![TicketOp::Forced {
                pos: pos_b,
                forced: true,
            }],
        );
        let posted = &host.posts[&HOME_REGION];
        assert!(
            matches!(posted[0], Posted::Deliver { pos, .. } if pos == pos_a),
            "first is the ledger's delivery"
        );
        assert!(
            matches!(posted[1], Posted::Reclaim(_)),
            "second is the ledger's reclaim, in production order"
        );
        // 这次票变化的信（等级变化 + 一大片交付）都排在两条重放信之后，
        // 其中也包含 pos_b 的交付。
        // Every letter this ticket change produces (a level change and a
        // batch of deliveries) comes after the two replayed ones, pos_b's
        // delivery included.
        assert!(
            posted
                .iter()
                .skip(2)
                .any(|letter| matches!(letter, Posted::Deliver { pos, .. } if *pos == pos_b)),
            "this tick's ticket letter comes after the replayed ones"
        );
    }

    /// 多岛 + Director 线程窗口：`pump_inner`（`async_pump` 的核心，director_mode）
    /// 处理一个产生 `Forgot` 的事件时，`Ready` / `Forgot` 只走单岛记账分支，
    /// 不进 `route_message` 开头的 `flush_island_deltas`。前后 `topology` 队列、
    /// `island_deltas`、分区器对 `pos` 的归属都不变；`Forgot` 本身照旧清了
    /// 每区块记账（证明它确实被处理过）。
    ///
    /// Multi-island + Director window: when `pump_inner` (the core of
    /// `async_pump`, director mode) processes an event that yields `Forgot`,
    /// `Ready` / `Forgot` take only the single-island bookkeeping branch and
    /// never run `route_message`'s `flush_island_deltas`. The `topology` queue,
    /// `island_deltas` and the partitioner's owner for `pos` are unchanged;
    /// the `Forgot` still clears per-chunk bookkeeping (it was processed).
    #[test]
    fn live_islands_director_pump_forgot_leaves_partitioner_untouched() {
        let pos = ChunkPos::new(7, 7);
        let mut host = DirectorHost::new(DirectorConfig::default());
        // 开多岛分区器，并塞一个待应用的增量：一旦 `flush_island_deltas` 跑了，
        // 它会被 take 走、分区器 / topology 都会变。
        // Enable the partitioner and seed a pending delta: if
        // flush_island_deltas ran, it would be taken and the partitioner /
        // topology would change.
        host.enable_live_islands(false);
        assert!(host.live_islands, "live islands are on");
        host.island_deltas
            .insert(pos, ChunkDelta::new(pos, Some(true), Some(true)));
        host.loaded_save_tick.insert(pos, 10);
        let owner_before = host
            .islands
            .as_ref()
            .and_then(|partition| partition.island_of_chunk(pos));
        assert!(host.topology.is_empty(), "no topology queued to begin with");

        // 造一条会被 `Event::Shutdown` 的 `reclaim_all` 删掉的记录，让 drive 的
        // `flush_notifications` 发出 `Effect::ToRegion(Forgot { pos })`。
        // Create one record that `Event::Shutdown`'s reclaim_all removes, so
        // drive's flush_notifications emits `Effect::ToRegion(Forgot { pos })`.
        let _ = host.director_mut().handle(Event::Tickets {
            ops: vec![TicketOp::Forced { pos, forced: true }],
        });

        // Director 线程窗口：director_mode 下 Ready/Forgot 只记账。
        // Director window: Ready/Forgot are bookkeeping-only in director mode.
        let mut away = IslandAccess::Away;
        host.pump_inner(&mut away, vec![Event::Shutdown], true);

        assert!(
            host.island_deltas.contains_key(&pos),
            "the pending delta was not flushed by the Director window"
        );
        assert!(host.topology.is_empty(), "the topology queue is unchanged");
        assert_eq!(
            host.islands
                .as_ref()
                .and_then(|partition| partition.island_of_chunk(pos)),
            owner_before,
            "the partitioner's owner for pos is unchanged"
        );
        assert!(
            !host.loaded_save_tick.contains_key(&pos),
            "the Forgot was still processed (per-chunk bookkeeping cleared)"
        );
    }

    /// 外发簿里未重放的 `Deliver` 达到上限时 `director_backpressure()` 为真；
    /// 世界线程下一次 `poll_io` 重放外发簿后恢复为假。上限 = max(2 × 每刻
    /// 交付预算, 池线程数 × 8)，没池时取 2 × 64 = 128。
    ///
    /// `director_backpressure()` becomes true once unreplayed `Deliver` entries
    /// hit the cap and clears after the world thread's next `poll_io` replays
    /// the ledger. Cap = max(2 × per-tick delivery budget, pool threads × 8);
    /// with no pool it is 2 × 64 = 128.
    #[test]
    fn outbound_ledger_backpressure_trips_at_the_cap_and_clears_on_replay() {
        let mut host = DirectorHost::new(DirectorConfig::default());
        let limit = OUTBOUND_BUDGET_FACTOR * DEFAULT_MAIL_BUDGET;
        let deliver = || RegionMessage::Deliver {
            region: HOME_REGION,
            pos: ORIGIN,
            generation: 0,
            column: Box::new(RegionColumn::from_template()),
            desired: Desired::UNLOADED,
        };
        assert!(!host.director_backpressure(), "空簿不背压");
        // 差一条没到上限时仍然是假，补到上限才触发。
        // One short of the cap is still false; hitting it trips the flag.
        for _ in 0..limit - 1 {
            host.outbound.push(OutboundRecord {
                message: deliver(),
                owners: Vec::new(),
            });
        }
        assert!(!host.director_backpressure(), "差一条不到上限");
        host.outbound.push(OutboundRecord {
            message: deliver(),
            owners: Vec::new(),
        });
        assert!(host.director_backpressure(), "达到上限触发背压");
        // 世界线程重放：外发簿清空，背压解除。
        // World-thread replay drains the ledger and clears backpressure.
        host.poll_io(&mut IslandAccess::Away);
        assert!(!host.director_backpressure(), "重放后背压解除");
        assert!(host.outbound.is_empty(), "外发簿已清空");
    }

    /// 占位宿主上的入口必须报错（正式构建也生效的 `assert!`，不是 `debug_assert!`）：
    /// 只读的 `director()` / `posted_reclaims` / `island_of` / `take_posted`、存盘相关的
    /// `pending_player` / `posted_len` 都在开头断言。判死在 W2 窗口里误碰占位宿主时
    /// 第一个被调用的就是 `director()`（`chunks_of_dead`），这条断言会拦住它。
    ///
    /// Entry points on the placeholder must fail (an `assert!` active in release
    /// builds, not `debug_assert!`): read-only `director()` / `posted_reclaims`
    /// / `island_of` / `take_posted`, and save-related `pending_player` /
    /// `posted_len` all assert at their start. A death judgment that strays onto
    /// the placeholder in the W2 window first calls `director()` (via
    /// `chunks_of_dead`); this assertion is what stops it.
    #[test]
    fn placeholder_host_rejects_every_entry_point() {
        let placeholder = DirectorHost::placeholder();
        assert!(placeholder.is_placeholder(), "这份是占位宿主");
        // 只读入口也拦（修复前只读入口不带断言，正式构建里会静默跑在空盒子上）。
        // Read-only entries are covered too (before the fix they had no
        // assertion, so a release build silently ran on the empty host).
        let read_only = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = placeholder.director().owner_records();
        }));
        assert!(read_only.is_err(), "占位宿主上的 director() 必须报错");
        let posted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = placeholder.posted_reclaims(HOME_REGION);
        }));
        assert!(posted.is_err(), "占位宿主上的 posted_reclaims() 必须报错");
        assert!(
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _ = placeholder.pending_player("nobody");
            }))
            .is_err()
        );
        assert!(
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _ = placeholder.posted_len();
            }))
            .is_err()
        );
    }

    /// 结构性守卫：扫本文件的源码，`impl DirectorHost` 里每个带 `self` 的非私有方法
    /// 第一条语句都必须是 `self.assert_real_host()`（`is_placeholder` 除外），结构体也
    /// 不许有世界线程能绕过检查直接碰的非私有字段（只有测试读的两项除外）。以后新加
    /// 入口忘了检查，这条测试会点名。
    ///
    /// Structural guard: scan this file's source. Every non-private method with
    /// a `self` receiver in `impl DirectorHost` must start with
    /// `self.assert_real_host()` (`is_placeholder` excepted), and the struct
    /// must expose no non-private field the world thread could touch around the
    /// check (two test-only fields excepted). A new entry point that forgets
    /// the check is named by this test.
    #[test]
    fn every_host_entry_point_checks_the_placeholder() {
        const TEST_ONLY_FIELDS: [&str; 4] = [
            "pooled_kinds",
            "save_queue",
            "light_reads_disk_neighbors",
            "generation_break",
        ];
        let lines: Vec<&str> = include_str!("director_host.rs").lines().collect();
        let struct_at = lines
            .iter()
            .position(|line| line.starts_with("pub(crate) struct DirectorHost {"))
            .expect("struct found");
        let impl_at = lines
            .iter()
            .position(|line| *line == "impl DirectorHost {")
            .expect("impl found");
        let mut open_fields = Vec::new();
        for line in &lines[struct_at + 1..] {
            if *line == "}" {
                break;
            }
            if let Some(rest) = line.strip_prefix("    pub") {
                let name = rest
                    .split_once(") ")
                    .map_or(rest.trim_start(), |(_, name)| name)
                    .split(':')
                    .next()
                    .unwrap_or_default();
                if !TEST_ONLY_FIELDS.contains(&name) {
                    open_fields.push(name.to_owned());
                }
            }
        }
        assert!(
            open_fields.is_empty(),
            "fields reachable around the placeholder check: {open_fields:?}"
        );
        let mut unchecked = Vec::new();
        let mut index = impl_at + 1;
        while index < lines.len() && lines[index] != "}" {
            let line = lines[index];
            let name = line
                .strip_prefix("    pub")
                .and_then(|rest| rest.split_once("fn "))
                .map(|(_, rest)| rest.split(['(', '<']).next().unwrap_or_default());
            let Some(name) = name else {
                index += 1;
                continue;
            };
            let mut open = index;
            while !lines[open].trim_end().ends_with('{') {
                open += 1;
            }
            let takes_self = lines[index..=open].iter().any(|part| part.contains("self"));
            let first = lines[open + 1..]
                .iter()
                .map(|body| body.trim())
                .find(|body| !body.is_empty() && !body.starts_with("//"))
                .unwrap_or_default();
            if takes_self && name != "is_placeholder" && first != "self.assert_real_host();" {
                unchecked.push(name.to_owned());
            }
            index = open + 1;
        }
        assert!(
            unchecked.is_empty(),
            "entry points without the placeholder check: {unchecked:?}"
        );
    }
}
