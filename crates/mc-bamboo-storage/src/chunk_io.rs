//! 区块区域文件的 IO 线程：读写 `region/`、`entities/` 和 `poi/`。读、写分两条队列，
//! 读优先（读之前先落盘同一区块排在前面的写）；写交给几条帮手线程并行压缩，
//! 这条线程只按到达顺序落盘；读回的字节交给同一批帮手解压，按读请求顺序回报。
//!
//! 世界线程绝不等待 IO：读请求只是塞进 `requests` 通道，结果在下一刻开头由
//! `try_recv` 从 `results` 信箱收回。写请求是即发即忘；`flush` 的**阻塞**栅栏
//! 只在关服使用，`save-all` 用不阻塞的 `Barrier` 回执确认写都落盘（F3）。
//!
//! 磁盘上是官方格式：`region/r.x.z.mca` 存区块 NBT，`entities/r.x.z.mca` 存实体 NBT，
//! 都是 `RegionFile`（zlib 压缩）。世界线程交给这里的是**未压缩的 NBT 字节**，
//! 解析和序列化在世界线程上做（见 `mc-bamboo-game` 的接入层）。
//!
//! The IO thread for chunk region files: reads and writes `region/`, `entities/`
//! and `poi/`. Reads and writes queue separately with reads first (writes to
//! the same chunk queued earlier land before the read); writes are compressed in
//! parallel on helper threads and this thread only writes them in arrival
//! order. The helpers decompress reads, which are reported in request order.
//! The world thread never waits for
//! IO: a read request is only pushed into `requests`, and the result is collected
//! from the `results` mailbox at the start of the next tick. Writes are fire-and-
//! forget; the blocking `flush` barrier is shutdown-only, while `save-all` uses
//! the non-blocking `Barrier` ack to confirm its writes landed (F3).

mod codec;
mod file_bytes;
mod plugin;

use codec::{Codecs, Job, Pending};
pub use file_bytes::FileBytes;
pub use plugin::StoredChunk;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs, io,
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock, RwLock,
        atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError},
    },
    thread::{self, JoinHandle, Thread},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use mc_bamboo_core::{BlockPos, ChunkPos, DimId};
use mc_bamboo_data::version::DATA_VERSION;
use mc_bamboo_nbt::MAX_DECOMPRESSED_BYTES;

use crate::{
    anvil::{RegionCompression, RegionFile, RegionPos, open_region, sync_batch},
    world_dir::{
        PlayerTextFile, WorldDir, corrupted_copy_path, player_paths, safe_replace,
        write_player_text,
    },
};

/// 一次区域文件读最多解出的字节数，和 [`MAX_DECOMPRESSED_BYTES`] 一致。
/// Bytes one region file read may inflate to, the same as [`MAX_DECOMPRESSED_BYTES`].
pub(crate) const READ_LIMIT: usize = MAX_DECOMPRESSED_BYTES as usize;
/// 打开的区域文件缓存上限，满了就关掉最久没用的一批。
/// Open region files kept; when full, the least recently used batch is closed.
const CACHE_LIMIT: usize = 256;
/// 缓存满时一次关掉几个：要落盘的几个一起落，不必每开一个新文件就落一次盘。
/// Files closed at once when the cache is full: their syncs share one batch
/// instead of one per newly opened file.
const CACHE_EVICT: usize = CACHE_LIMIT / 4;
/// 关服 `flush` 栅栏最多容忍 IO 线程多久**没有进展**。积压再多、磁盘再慢，只要还在
/// 一条条往下写就一直等；IO 线程卡住时（例如磁盘故障）世界线程也必须能退出，超时作为
/// `Err` 报出来。
///
/// How long the shutdown `flush` barrier tolerates the IO thread making **no
/// progress**. However large the backlog or slow the disk, it keeps waiting
/// while requests are being completed; a stuck IO thread (e.g. a disk failure)
/// must still let the world thread exit, so a stall is reported as `Err`.
const FLUSH_STALL_TIMEOUT: Duration = Duration::from_secs(30);

/// 一次区块写里某一份文件（`region/`、`entities/`、`poi/` 之一）怎么处理。
///
/// How one chunk write treats one of the three files (`region/`,
/// `entities/` or `poi/`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CellWrite {
    /// 这一份不动：盘上是什么还是什么。
    /// Leave this file alone.
    Keep,
    /// 删掉这一格。
    /// Delete this cell.
    Delete,
    /// 写这些未压缩的 NBT 字节。
    /// Write these uncompressed NBT bytes.
    Write(Vec<u8>),
}

impl CellWrite {
    /// 老接口的写法：`None` 表示删掉这一格。
    /// The older convention: `None` deletes the cell.
    pub fn from_option(bytes: Option<Vec<u8>>) -> Self {
        bytes.map_or(Self::Delete, Self::Write)
    }

    /// 未压缩的字节数（不动和删除是 0）。
    /// Uncompressed byte count (0 for keep and delete).
    pub fn len(&self) -> usize {
        match self {
            Self::Write(bytes) => bytes.len(),
            Self::Keep | Self::Delete => 0,
        }
    }

    /// 没有要写的字节（不动或删除）。
    /// No bytes to write (keep or delete).
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn is_keep(&self) -> bool {
        matches!(self, Self::Keep)
    }
}

type PendingWrites = Mutex<HashMap<ChunkPos, HashSet<u64>>>;

struct PendingStructure {
    pos: ChunkPos,
    chunks: Arc<Mutex<HashSet<ChunkPos>>>,
}

impl Drop for PendingStructure {
    fn drop(&mut self) {
        self.chunks
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&self.pos);
    }
}

/// 世界线程发给 IO 线程的请求。
enum Request {
    Read {
        pos: ChunkPos,
        task_id: u64,
        generation: u64,
    },
    ReadStructures {
        pos: ChunkPos,
        done: Sender<Result<StructuresOnDisk, String>>,
    },
    ClaimStructure {
        pos: ChunkPos,
        name: String,
        initial: Option<Vec<u8>>,
        checkpoint: Arc<Mutex<HashSet<ChunkPos>>>,
        pending: Option<PendingStructure>,
        done: Sender<Result<bool, String>>,
    },
    CheckPoi {
        pos: BlockPos,
        kind: mc_bamboo_world::poi::PoiType,
        height: mc_bamboo_world::LevelHeight,
        done: Sender<Result<bool, String>>,
    },
    /// 见 [`ChunkIo::copy_chunk`]。 / See [`ChunkIo::copy_chunk`].
    CopyChunk {
        pos: ChunkPos,
        done: plugin::OnCopy,
    },
    /// 见 [`ChunkIo::discard_chunk`]。 / See [`ChunkIo::discard_chunk`].
    Discard {
        pos: ChunkPos,
        known: Arc<Mutex<HashSet<ChunkPos>>>,
        done: Sender<Result<(), String>>,
    },
    /// 三份文件按 `region/`、`entities/`、`poi/` 的顺序各自处理。
    /// The three files in `region/`, `entities/`, `poi/` order.
    Write {
        pos: ChunkPos,
        seq: u64,
        cells: [CellWrite; 3],
        timestamp: i32,
    },
    /// 某个区块有了更新的快照：丢掉还没落盘的旧 seq。
    DropSnapshot {
        pos: ChunkPos,
        seq: u64,
    },
    /// 写一个独立文件（玩家数据等），`backup` 非空时照官方做 `_old` 轮换。
    /// `player` 非空时这是一份玩家存档（带连字符 uuid 和一次写的序号）：写完后回一条
    /// `PlayerWritten`，世界线程据此丢掉内存里"已交给 IO 但还没落盘"的副本。
    /// When `player` is set this is a player save (hyphenated uuid + write seq):
    /// after the write the worker replies `PlayerWritten`, so the world thread
    /// can drop its in-memory "handed to IO but not yet on disk" copy.
    WriteFile {
        path: PathBuf,
        backup: Option<PathBuf>,
        bytes: FileBytes,
        player: Option<(String, u64)>,
    },
    /// 写一名玩家的统计或进度 JSON（官方 `ServerStatsCounter.save` /
    /// `PlayerAdvancements.save`）。排在同一条队列里，所以 `save-all flush` 的栅栏
    /// 和关服的栅栏都在它落盘之后才过。写完回一条 `PlayerTextWritten`，世界线程据此
    /// 丢掉内存里那份「已交给 IO 但还没落盘」的文本。
    ///
    /// Write one player's statistics or advancements JSON (vanilla
    /// `ServerStatsCounter.save` / `PlayerAdvancements.save`). It shares the queue,
    /// so both the `save-all flush` barrier and the shutdown barrier pass only after
    /// it landed. The reply `PlayerTextWritten` lets the world thread drop its
    /// in-flight in-memory copy.
    WritePlayerText {
        path: PathBuf,
        uuid: String,
        file: PlayerTextFile,
        seq: u64,
        text: FileBytes,
    },
    CheckDiskSpace,
    /// 这个区块的一份数据解压得开、内容读不懂，马上要被盖掉：先把它所在的区域文件留一份副本。
    /// One part of this chunk inflates but its contents make no sense, and it is about to be
    /// replaced: keep a copy of its region file first.
    KeepAside {
        pos: ChunkPos,
        part: ChunkPart,
    },
    /// 栅栏：确认此前所有请求都处理完，并对所有打开的区域文件 `sync_all`。
    /// 回执带上刷盘结果，写失败不当成功。
    /// Barrier: wait for all earlier requests and `sync_all` open region files;
    /// the reply carries the sync result so a failure is not treated as success.
    Flush {
        done: Sender<io::Result<()>>,
    },
    /// 异步栅栏：处理到它时把回执送进 `results` 信箱，不阻塞世界线程。
    /// `save-all flush` 用它等 IO 线程「此前所有写都落盘」再发成功消息。
    /// An async barrier: when reached, reply through the results mailbox instead
    /// of blocking the world thread. `save-all flush` waits for this ack.
    Barrier {
        seq: u64,
    },
    /// 测试接缝：让 IO 线程真的退出（`return`），供世界线程验证「发现 → 关服」。
    /// 单个任务 panic 由 `catch_unwind` 兜住，不会走这里。
    /// Test seam: genuinely exit the IO thread so the world thread's
    /// detect-and-shutdown path can be tested. A single task panic is caught.
    Crash,
    /// 测试接缝：让一个任务 panic，验证 `catch_unwind` 不杀线程、回执仍送达。
    /// Test seam: panic inside a task to verify `catch_unwind` keeps the thread
    /// alive and still delivers a reply.
    PanicTask {
        pos: ChunkPos,
        task_id: u64,
        generation: u64,
    },
    /// 测试接缝：worker 收到本批时先通知调用方「已停在这里」，等放行后继续处理。
    /// Test seam: the worker announces that its batch is paused and waits for a
    /// release before continuing, so a test can queue the next batch first.
    PauseForTest {
        ready: Sender<()>,
        release: Receiver<()>,
    },
    Shutdown,
}

impl Request {
    /// 写一名玩家的一份文件时，要写的内容。 / What to write, for a write of a player's file.
    fn player_file(&self) -> Option<&FileBytes> {
        match self {
            Self::WriteFile {
                bytes,
                player: Some(_),
                ..
            } => Some(bytes),
            Self::WritePlayerText { text, .. } => Some(text),
            _ => None,
        }
    }
}

/// 未到结构起点阶段，或已存区块上的可选结构标签。
/// Before the structure-starts stage, or the optional structure tag of a saved chunk.
#[derive(Debug, PartialEq)]
pub enum StructuresOnDisk {
    Missing,
    Chunk(Option<mc_bamboo_nbt::Tag>),
}

/// IO 线程送回世界线程信箱的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reply {
    /// 区块读完成。`chunk` 为 `None` 表示盘上没有这个区块；`error` 表示读坏了。
    Read {
        pos: ChunkPos,
        task_id: u64,
        generation: u64,
        chunk: Option<Vec<u8>>,
        entities: Option<Vec<u8>>,
        poi: Option<Vec<u8>>,
        error: Option<String>,
    },
    /// 一次写已经落盘，世界线程可以丢掉对应的写盘途中缓冲，并按 `present`
    /// 把 `known` 置成盘上真实状态（写成功之前不许当成盘上有）。`present` 为
    /// `None` 表示这次没碰 `region/` 那一份（只写了实体或 POI）。
    /// A write landed: the world thread drops the in-progress buffer and updates
    /// `known` to the true on-disk state. `known` must not be set before success.
    /// `present` is `None` when this write left the `region/` cell alone.
    Written {
        pos: ChunkPos,
        seq: u64,
        present: Option<bool>,
    },
    /// 已保护的区块丢弃这次写入；其余区块继续存盘。
    /// A write targeting a protected chunk was skipped.
    Protected { pos: ChunkPos, seq: u64 },
    /// 一份玩家存档已经落盘（成功或失败），世界线程据此结束这次"待写"。
    /// A player save finished (ok or not); the world thread ends that pending write.
    PlayerWritten {
        uuid: String,
        seq: u64,
        ok: bool,
        error: Option<String>,
    },
    /// 一名玩家的统计或进度 JSON 写完了（成功或失败）。官方 `ServerStatsCounter.save` /
    /// `PlayerAdvancements.save` 对写失败只记一条 `LOGGER.error`，不影响
    /// `saveEverything` 的返回值，所以这里也不进 `WriteFailed`、不让 `save-all` 报失败、
    /// 不参与存盘失败的退避。
    ///
    /// One player's statistics or advancements JSON finished (ok or not). Vanilla
    /// only logs a failure (`LOGGER.error`) and `saveEverything`'s result does not
    /// depend on it, so this never becomes a `WriteFailed`, never fails a `save-all`
    /// and never counts towards the save-failure backoff.
    PlayerTextWritten {
        uuid: String,
        file: PlayerTextFile,
        seq: u64,
        /// 写失败时的 `(路径, 原因)`。
        failure: Option<(String, String)>,
    },
    /// 一次写盘或刷盘失败。带路径和原因，世界线程据此 `error!` 记录、计数、
    /// 保留 `parking` 盒子，连续失败就停止接收新保存请求。区块写带上 `pos/seq`，
    /// 独立文件写为 `None`。`path` 是失败的文件路径文本。
    /// A write or sync failed: the world thread logs it, keeps the parked box and
    /// stops accepting new saves after consecutive failures. Chunk writes carry
    /// `pos/seq`; standalone file writes use `None`.
    WriteFailed {
        pos: Option<ChunkPos>,
        seq: Option<u64>,
        path: String,
        error: String,
    },
    /// 存档目录所在文件系统对本进程可用的字节数。
    /// Bytes available to this process on the filesystem containing the world.
    DiskSpace { available: u64 },
    /// 一道异步栅栏之前的所有写都已处理完并 `sync_all`。`seq` 对应提交时的序号；
    /// `ok` 是这段窗口里有没有写/刷盘失败（`save-all` 据此报成功或失败）。
    /// All writes before an async barrier have been processed and synced; `seq`
    /// pairs with the submitted barrier and `ok` says whether any write in that
    /// window failed (`save-all` reports success or failure from it).
    Flushed { seq: u64, ok: bool },
}

/// 一条 IO 线程的句柄。世界线程持有，非阻塞提交、tick 开头收信箱。每个维度一条
/// （多维度设计稿 2.2）：区块、实体、POI 读写这个维度的目录；玩家存档和 `data/` 文件按
/// 给出的路径写，玩家的写仍走主世界那一条。
///
/// One IO thread's handle, held by the world thread. One per dimension
/// (dimension design 2.2): chunk, entity and POI files are that dimension's;
/// player saves and `data/` files go to the paths given, player writes still
/// through the overworld's thread.
#[derive(Debug)]
pub struct ChunkIo {
    protected: Arc<RwLock<HashSet<ChunkPos>>>,
    dir: WorldDir,
    /// 这条 IO 线程管的维度。
    dim: DimId,
    /// 盘上已经有区块数据的坐标。启动扫一次区域文件头，写盘时更新。
    /// 世界线程只读这个内存集合来判断「盘上有没有」，不做同步磁盘 IO。
    /// Chunk positions that already have data on disk. Scanned from region
    /// headers at startup and updated on writes, so the world thread can ask
    /// "is this on disk?" without doing synchronous IO.
    known: Arc<Mutex<HashSet<ChunkPos>>>,
    /// 已提交、还没收到回执的写，按 `(区块, seq)` 记。读请求要把它们当成
    /// 「盘上会有」，因为读之前 IO 线程先落盘同一区块排在前面的写；`known` 绝不提前
    /// 登记。旧失败回执只清自己那个 seq，不能抹掉同一区块较新的在途写。
    /// In-flight writes keyed by `(chunk, seq)`. A read queued after a write to
    /// its chunk must see them (the IO thread lands those writes before the
    /// read), but `known` is not set until success.
    /// An older failure only clears its own seq, never a newer in-flight write.
    inflight: Arc<PendingWrites>,
    starting_structures: Arc<Mutex<HashSet<ChunkPos>>>,
    requests: Sender<Request>,
    results: Receiver<Reply>,
    worker: Option<JoinHandle<()>>,
    /// 玩家存档写的序号，交给 IO 线程回执时原样带回，用来只丢弃「最新一次」的待写副本。
    /// Sequence number for player saves; echoed by the IO thread so the world
    /// thread only drops the newest in-flight copy.
    next_player_seq: AtomicU64,
    /// 玩家统计 / 进度 JSON 写的序号，用途同上，和玩家存档分开计数。
    /// The same for the statistics / advancements JSON, counted separately.
    next_player_text_seq: AtomicU64,
    /// 异步栅栏的序号，和玩家写分开计数；回执原样带回用来配对等待的消息。
    /// Sequence number for async barriers; echoed to pair with waiting messages.
    next_barrier_seq: AtomicU64,
    /// 可选的唤醒句柄：Director 线程模式下，IO 线程每寄出一条回执后 `unpark` 它。
    /// 没设（缺省）时 IO 线程的行为和以前完全相同。
    ///
    /// Optional wake handle: in Director-thread mode the IO worker `unpark`s it
    /// after sending one reply. Unset (default) leaves worker behaviour identical.
    wake: Arc<OnceLock<Thread>>,
    /// IO 线程退出 / `send` 失败的标志。世界线程每刻据此按 R12 走关服流程。
    /// Set when the IO thread exits or a `send` fails; the world thread uses it
    /// each tick to trigger the R12 shutdown flow.
    dead: Arc<AtomicBool>,
    /// 已入队、还没处理完的请求数，给世界线程的背压门限用（F6）。
    /// Queued-but-unprocessed requests, used by the world thread's backpressure.
    in_flight: Arc<AtomicUsize>,
    clock: Arc<DiskClock>,
    /// 测试用：区块写里失败的几份，见 [`ChunkIo::fail_writes_for_test`]。
    /// Test only: the failing parts of chunk writes, see [`ChunkIo::fail_writes_for_test`].
    failing: Arc<AtomicU8>,
}

/// 读写区域文件花的时间，IO 线程记、别的线程读。
/// Time spent accessing region files, kept by the IO thread for others to read.
#[derive(Debug)]
struct DiskClock {
    epoch: Instant,
    busy: AtomicU64,
    accesses: AtomicU64,
    /// 正在做的那一次是什么时候开始的（从 `epoch` 起的纳秒），`0` 表示没有。
    /// When the current access began, in nanoseconds since `epoch`; `0` for none.
    current: AtomicU64,
}

/// 读写存档的线程到现在为止的情况。 / How the save thread has been doing so far.
#[derive(Clone, Copy, Debug, Default)]
pub struct DiskLoad {
    pub busy: Duration,
    pub accesses: u64,
    /// 正在做的那一次已经花了多久。 / How long the current access has taken.
    pub current: Duration,
    pub waiting: usize,
}

impl DiskClock {
    fn new() -> Self {
        Self {
            epoch: Instant::now(),
            busy: AtomicU64::new(0),
            accesses: AtomicU64::new(0),
            current: AtomicU64::new(0),
        }
    }

    fn now(&self) -> u64 {
        u64::try_from(self.epoch.elapsed().as_nanos()).unwrap_or(u64::MAX)
    }

    fn time<T>(&self, access: impl FnOnce() -> T) -> T {
        let began = self.now().max(1);
        self.current.store(began, Ordering::Relaxed);
        let result = access();
        self.current.store(0, Ordering::Relaxed);
        self.busy
            .fetch_add(self.now().saturating_sub(began), Ordering::Relaxed);
        self.accesses.fetch_add(1, Ordering::Relaxed);
        result
    }
}

/// 区块 IO 队列的只读句柄，供异步结构搜索使用。
/// A read-only handle to the chunk IO queue for structure searches.
#[derive(Clone)]
pub struct StructureReader {
    known: Arc<Mutex<HashSet<ChunkPos>>>,
    inflight: Arc<PendingWrites>,
    starting_structures: Arc<Mutex<HashSet<ChunkPos>>>,
    requests: Sender<Request>,
    dead: Arc<AtomicBool>,
    in_flight: Arc<AtomicUsize>,
}

fn has_region_chunk(
    known: &Mutex<HashSet<ChunkPos>>,
    inflight: &PendingWrites,
    starting_structures: &Mutex<HashSet<ChunkPos>>,
    pos: ChunkPos,
) -> bool {
    known
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains(&pos)
        || inflight
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&pos)
            .is_some_and(|seqs| !seqs.is_empty())
        || starting_structures
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(&pos)
}

impl StructureReader {
    /// 如有区块，读取它的结构标签。这个方法只供后台任务调用。
    /// Read a saved structure tag, waiting for IO on a background task.
    pub fn read(&self, pos: ChunkPos) -> Result<StructuresOnDisk, String> {
        if !has_region_chunk(&self.known, &self.inflight, &self.starting_structures, pos) {
            return Ok(StructuresOnDisk::Missing);
        }
        let (done, result) = mpsc::channel();
        self.in_flight.fetch_add(1, Ordering::SeqCst);
        if self
            .requests
            .send(Request::ReadStructures { pos, done })
            .is_err()
        {
            self.in_flight.fetch_sub(1, Ordering::SeqCst);
            self.dead.store(true, Ordering::SeqCst);
            return Err("chunk IO channel closed".to_owned());
        }
        result.recv().map_err(|error| error.to_string())?
    }
}

impl ChunkIo {
    /// 报告里使用存档目录名作为关卡标识。
    /// Identify the level by its save directory name in IO reports.
    pub fn level_id(&self) -> &str {
        self.dir
            .root()
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("world")
    }

    /// 这条 IO 线程管的维度。
    ///
    /// The dimension this IO thread serves.
    pub fn dim(&self) -> DimId {
        self.dim
    }

    /// 在同一把锁下拦住区块、实体、POI、结构引用的写入。返回需报告的区域路径。
    /// Exclude the chunk, entity, POI and structure writes under one lock and return the region path.
    pub fn protect_chunk(&self, pos: ChunkPos) -> PathBuf {
        self.protected
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(pos);
        self.dir
            .region_dir(self.dim)
            .join(RegionPos::of(pos).file_name())
    }

    /// 起主世界的 IO 线程（[`Self::open_in`] 的主世界那一份）。
    ///
    /// Start the overworld's IO thread ([`Self::open_in`] for the overworld).
    pub fn open(dir: &WorldDir) -> io::Result<Self> {
        Self::open_in(dir, DimId::Overworld)
    }

    /// 给维度 `dim` 起一条 IO 线程，读写 `dir` 下这个维度的目录。缺的维度目录在这里建。
    ///
    /// Start an IO thread for dimension `dim`, reading and writing that
    /// dimension's directories under `dir`; missing ones are created here.
    pub fn open_in(dir: &WorldDir, dim: DimId) -> io::Result<Self> {
        fs::create_dir_all(dir.region_dir(dim))?;
        fs::create_dir_all(dir.entities_dir(dim))?;
        fs::create_dir_all(dir.poi_dir(dim))?;
        let layout = dir.clone();
        let known = Arc::new(Mutex::new(scan_existing_chunks(&dir.region_dir(dim))));
        let (requests, rx) = mpsc::channel::<Request>();
        let (tx, results) = mpsc::channel::<Reply>();
        let dead = Arc::new(AtomicBool::new(false));
        let worker_dead = Arc::clone(&dead);
        let in_flight = Arc::new(AtomicUsize::new(0));
        let clock = Arc::new(DiskClock::new());
        let wake = Arc::new(OnceLock::new());
        let protected = Arc::default();
        let failing = Arc::<AtomicU8>::default();
        let state = Worker {
            protected: Arc::clone(&protected),
            dir: layout,
            tx,
            in_flight: Arc::clone(&in_flight),
            clock: Arc::clone(&clock),
            failing: Arc::clone(&failing),
            wake: Arc::clone(&wake),
            cache: Cache {
                dim,
                ..Cache::default()
            },
            latest: HashMap::new(),
            failed_since_barrier: false,
            reads: VecDeque::new(),
            decoding: VecDeque::new(),
            zipping: VecDeque::new(),
            ops: VecDeque::new(),
            unencoded: VecDeque::new(),
            encoding: 0,
            zip_threads: ZIP_THREADS,
        };
        // IO 线程只读写已经编好的字节（区域文件、压缩），不解区块内容，不读标签也不读
        // 启动表，所以不绑定。玩家文件编码时自己绑定（[`FileBytes`]）。
        // The IO thread only reads and writes bytes that are encoded already (region files,
        // compression) and never looks inside a chunk; it reads neither tags nor startup
        // registries and binds nothing. Encoding a player file binds on its own ([`FileBytes`]).
        let worker = thread::Builder::new()
            .name(
                match dim {
                    DimId::Overworld => "bamboo-chunk-io",
                    DimId::Nether => "bamboo-io-nether",
                    DimId::End => "bamboo-io-end",
                }
                .to_owned(),
            )
            .spawn(move || worker_loop(state, rx, worker_dead))?;
        Ok(Self {
            dir: dir.clone(),
            protected,
            dim,
            known,
            inflight: Arc::default(),
            starting_structures: Arc::default(),
            requests,
            results,
            worker: Some(worker),
            next_player_seq: AtomicU64::new(1),
            next_player_text_seq: AtomicU64::new(1),
            next_barrier_seq: AtomicU64::new(1),
            wake,
            dead,
            in_flight,
            clock,
            failing,
        })
    }

    /// 发一个请求；通道断了就把 `dead` 置位，让世界线程下一刻发现（R12）。
    /// Send a request; if the channel is gone, flag `dead` so the world thread
    /// notices on its next tick (R12).
    fn send_request(&self, request: Request) -> bool {
        self.in_flight.fetch_add(1, Ordering::SeqCst);
        match self.requests.send(request) {
            Ok(()) => true,
            Err(_) => {
                self.in_flight.fetch_sub(1, Ordering::SeqCst);
                self.dead.store(true, Ordering::SeqCst);
                false
            }
        }
    }

    /// 装上唤醒句柄（Director 线程模式）。IO 线程每寄出一条 `Reply` 后 `unpark` 它，
    /// 让 Director 线程不必靠超时轮询就能在回执到达时醒来。没装过时为空操作。
    ///
    /// Install a wake handle (Director-thread mode). The IO worker `unpark`s it
    /// after each `Reply` so the Director thread wakes on arrival without
    /// timeout polling. A no-op when never installed.
    pub fn set_wake(&self, thread: Thread) {
        let _ = self.wake.set(thread);
    }

    /// 已入队但还没处理的请求数（F6 背压门限）。
    /// Queued-but-unprocessed request count (F6 backpressure threshold).
    pub fn in_flight_requests(&self) -> usize {
        self.in_flight.load(Ordering::SeqCst)
    }

    /// 磁盘到现在为止的读写情况。 / How the disk has been doing so far.
    pub fn disk_load(&self) -> DiskLoad {
        let current = self.clock.current.load(Ordering::Relaxed);
        DiskLoad {
            busy: Duration::from_nanos(self.clock.busy.load(Ordering::Relaxed)),
            accesses: self.clock.accesses.load(Ordering::Relaxed),
            current: if current == 0 {
                Duration::ZERO
            } else {
                Duration::from_nanos(self.clock.now().saturating_sub(current))
            },
            waiting: self.in_flight_requests(),
        }
    }

    /// 盘上是否已经有这个区块的数据（或有任何一份已经入队、还没回执的写）。
    /// 只查内存集合，不碰磁盘。`known` 只在写成功后更新。
    pub fn has_chunk(&self, pos: ChunkPos) -> bool {
        has_region_chunk(&self.known, &self.inflight, &self.starting_structures, pos)
    }

    /// 写回执到达：只清这一个 seq 的在途标记。只有当它不比任何在途写旧时，
    /// 才把盘上真实状态更新（旧回执不能覆盖较新写的结果）。
    /// A write ack arrived: clear just its own seq. Update the on-disk truth
    /// only when no newer in-flight write remains for the chunk.
    pub fn set_known(&self, pos: ChunkPos, present: bool, seq: u64) -> bool {
        let newest = {
            let mut inflight = self.inflight.lock().unwrap_or_else(|e| e.into_inner());
            let Some(seqs) = inflight.get_mut(&pos) else {
                // 没有在途写的回执（例如关服后补发的旧回执）：不更新 known。
                return false;
            };
            seqs.remove(&seq);
            let newer = seqs.iter().any(|&other| other > seq);
            let newest = !newer;
            if seqs.is_empty() {
                inflight.remove(&pos);
            }
            newest
        };
        if newest {
            let mut known = self.known.lock().unwrap_or_else(|e| e.into_inner());
            if present {
                known.insert(pos);
            } else {
                known.remove(&pos);
            }
        }
        newest
    }

    /// 这个位置还有比 `seq` 更新的在途写吗？用于「写成功才释放盒子」。
    /// Is there a newer in-flight write for this chunk? Used before releasing
    /// the parked box on a successful ack.
    pub fn has_in_flight_write(&self, pos: ChunkPos, seq: u64) -> bool {
        self.inflight
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&pos)
            .is_some_and(|seqs| seqs.iter().any(|&other| other > seq))
    }

    /// 写失败：只清这一个 seq 的在途标记，盘上状态不变。世界线程调用。
    /// A write failed: clear only this seq; leave the on-disk truth unchanged.
    pub fn drop_inflight(&self, pos: ChunkPos, seq: Option<u64>) {
        let mut inflight = self.inflight.lock().unwrap_or_else(|e| e.into_inner());
        let Some(seqs) = inflight.get_mut(&pos) else {
            return;
        };
        // 没有 seq 的失败回执（独立文件）不动区块在途标记。
        if let Some(seq) = seq {
            seqs.remove(&seq);
            if seqs.is_empty() {
                inflight.remove(&pos);
            }
        }
    }

    /// 提交一个异步读请求，世界线程不等待。
    pub fn submit_read(&self, pos: ChunkPos, task_id: u64, generation: u64) {
        self.send_request(Request::Read {
            pos,
            task_id,
            generation,
        });
    }

    /// 测试用：以后的区块写里 `parts` 的那几份失败，别的照写。第 0、1、2 位是 `region/`、
    /// `entities/`、`poi/`，0 是恢复。
    /// Test only: from now on the chosen `parts` of chunk writes fail while the others land. Bits
    /// 0, 1 and 2 are `region/`, `entities/` and `poi/`; 0 stops failing.
    #[doc(hidden)]
    pub fn fail_writes_for_test(&self, parts: u8) {
        self.failing.store(parts, Ordering::Relaxed);
    }

    /// 当场读出盘上这个区块的三份（`region/`、`entities/`、`poi/`），只给核对用：另开只读的文件，
    /// 不经过 IO 线程。调用方保证这个区块没有还没落下的写。
    ///
    /// Read the chunk's three parts from the disk on the spot, for checks only: the files are
    /// opened again read-only, past the IO thread. The caller makes sure no write is under way.
    #[doc(hidden)]
    pub fn read_for_check(&self, pos: ChunkPos) -> [Option<Vec<u8>>; 3] {
        [0, 1, 2].map(|kind| {
            let dir = kind_dir(&self.dir, self.dim, kind);
            let region = RegionPos::of(pos);
            if !dir.join(region.file_name()).exists() {
                return None;
            }
            crate::anvil::RegionReader::open(&dir, region)
                .and_then(|mut file| file.read(pos, 256 << 20))
                .unwrap_or_else(|error| panic!("cannot read back {pos:?} (part {kind}): {error}"))
        })
    }

    /// 取得后台结构查询的句柄。
    /// Create a handle for a background structure search.
    pub fn structure_reader(&self) -> StructureReader {
        StructureReader {
            known: Arc::clone(&self.known),
            inflight: Arc::clone(&self.inflight),
            starting_structures: Arc::clone(&self.starting_structures),
            requests: self.requests.clone(),
            dead: Arc::clone(&self.dead),
            in_flight: Arc::clone(&self.in_flight),
        }
    }

    /// 从已保存的区块取结构起点和结构引用，不装载方块、实体或光照。
    /// Read the saved structure metadata without loading terrain, entities or lighting.
    pub fn read_structures(&self, pos: ChunkPos) -> Receiver<Result<StructuresOnDisk, String>> {
        let (done, result) = mpsc::channel();
        self.send_request(Request::ReadStructures { pos, done });
        result
    }

    /// 在 IO 队列中读改写未加载的区块。调用方必须持有该区块的修改权。
    /// Read, modify and save an unloaded chunk in the IO queue. The caller owns its write access.
    pub fn claim_saved_structure(
        &self,
        pos: ChunkPos,
        name: String,
    ) -> Receiver<Result<bool, String>> {
        self.claim_structure(pos, name, None)
    }

    /// 认领一个未加载起点，缺盘时允许写入生成器准备好的 STRUCTURE_STARTS 快照。
    /// Claim an unloaded start, creating its prepared STRUCTURE_STARTS snapshot if absent.
    pub fn claim_structure(
        &self,
        pos: ChunkPos,
        name: String,
        initial: Option<Vec<u8>>,
    ) -> Receiver<Result<bool, String>> {
        let (done, result) = mpsc::channel();
        let pending = initial.as_ref().map(|_| {
            self.starting_structures
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .insert(pos);
            PendingStructure {
                pos,
                chunks: Arc::clone(&self.starting_structures),
            }
        });
        self.send_request(Request::ClaimStructure {
            pos,
            name,
            initial,
            checkpoint: Arc::clone(&self.known),
            pending,
            done,
        });
        result
    }

    /// 异步检查一处盘上的 POI，在此前的写请求落盘后处理。
    /// Check a saved POI asynchronously, after earlier writes.
    pub fn check_poi(
        &self,
        pos: BlockPos,
        kind: mc_bamboo_world::poi::PoiType,
        height: mc_bamboo_world::LevelHeight,
    ) -> Receiver<Result<bool, String>> {
        let (done, result) = mpsc::channel();
        self.send_request(Request::CheckPoi {
            pos,
            kind,
            height,
            done,
        });
        result
    }

    /// 提交一个写请求。`chunk` / `entities` / `poi` 为 `None` 表示删掉对应
    /// 文件里的这一格。这里**不**更新 `known`（盘上真实状态），只登记在途；
    /// 世界线程收到 `Written` 回执才 `set_known`。写失败时 `has_chunk` 不会撒谎。
    /// This does NOT update `known` (on-disk truth); only registers the in-flight
    /// write. The world thread calls `set_known` on the `Written` ack, so a failed
    /// write never makes `has_chunk` lie.
    pub fn submit_write(
        &self,
        pos: ChunkPos,
        seq: u64,
        chunk: Option<Vec<u8>>,
        entities: Option<Vec<u8>>,
    ) {
        self.submit_write_with_poi(pos, seq, chunk, entities, None);
    }

    /// 和 [`Self::submit_write`] 同一条队列、同一个栅栏，额外带上 `poi/` 那一格。
    /// 存档编排走这一条：三份文件在一次写请求里一起落盘。
    pub fn submit_write_with_poi(
        &self,
        pos: ChunkPos,
        seq: u64,
        chunk: Option<Vec<u8>>,
        entities: Option<Vec<u8>>,
        poi: Option<Vec<u8>>,
    ) {
        self.submit_cells(
            pos,
            seq,
            [
                CellWrite::from_option(chunk),
                CellWrite::from_option(entities),
                CellWrite::from_option(poi),
            ],
        );
    }

    /// 三份文件各自「不动 / 删除 / 写」的区块写，顺序是 `region/`、`entities/`、`poi/`。
    /// 同一区块同一份文件只认最新的 seq：较新的写只顶掉较旧的写里它自己也碰的那几份。
    /// 只有碰 `region/` 的写才登记在途（[`Self::has_chunk`] 只关心那一份）。
    ///
    /// A chunk write with keep / delete / write per file, in `region/`,
    /// `entities/`, `poi/` order. Per chunk and file only the newest seq
    /// counts: a newer write supersedes only the files it touches itself.
    /// Only writes that touch `region/` are registered in flight
    /// ([`Self::has_chunk`] only cares about that file).
    pub fn submit_cells(&self, pos: ChunkPos, seq: u64, cells: [CellWrite; 3]) {
        let touches_chunk = !cells[0].is_keep();
        if touches_chunk {
            self.inflight
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .entry(pos)
                .or_default()
                .insert(seq);
        }
        if !self.send_request(Request::Write {
            pos,
            seq,
            cells,
            timestamp: unix_seconds(),
        }) && touches_chunk
        {
            // 通道断了：这次写根本没入队，撤掉刚登记的在途标记。
            self.drop_inflight(pos, Some(seq));
        }
    }

    /// 有了更新的快照，通知 IO 线程可以跳过旧 seq 的写。
    pub fn drop_snapshot(&self, pos: ChunkPos, seq: u64) {
        self.send_request(Request::DropSnapshot { pos, seq });
    }

    /// 提交一个独立文件写（玩家数据等）。`backup` 非空时轮换旧文件到它。
    /// 和区域文件共用一条 IO 线程、共用 `flush` 栅栏。
    pub fn submit_file_write(&self, path: PathBuf, backup: Option<PathBuf>, bytes: Vec<u8>) {
        self.send_request(Request::WriteFile {
            path,
            backup,
            bytes: bytes.into(),
            player: None,
        });
    }

    /// 写 `players/data/<uuid>.dat`，照官方 `PlayerDataStorage.save` 轮换 `.dat_old`。
    /// 返回这次写的序号；IO 线程写完会回一条 `PlayerWritten`，世界线程据此丢掉
    /// 内存里"已交给 IO、还没落盘"的副本，避免离开后立刻重进读到旧档。
    /// Returns this write's seq. The IO thread replies `PlayerWritten` on
    /// completion; the world thread uses it to drop the in-flight in-memory
    /// copy so an immediate rejoin never reads stale disk bytes.
    ///
    /// 还没编码的内容由压缩线程提前编好。 / Bytes not encoded yet are encoded by the compression
    /// threads ahead of the write.
    pub fn submit_player_write(&self, uuid: &str, bytes: FileBytes) -> u64 {
        let seq = self.next_player_seq.fetch_add(1, Ordering::Relaxed);
        let (path, backup) = player_paths(&self.dir, uuid);
        self.send_request(Request::WriteFile {
            path,
            backup: Some(backup),
            bytes,
            player: Some((uuid.to_owned(), seq)),
        });
        seq
    }

    /// 写一名玩家的统计 `players/stats/<uuid>.json` 或进度
    /// `players/advancements/<uuid>.json`。还没编码的由压缩线程提前编好，落盘在这条线程上做；
    /// 和区域文件、玩家存档共用同一条队列和同一道栅栏，所以
    /// `save-all flush` 和关服都会等它写完。返回这次写的序号。
    ///
    /// Write one player's `players/stats/<uuid>.json` or
    /// `players/advancements/<uuid>.json`. The compression threads encode it ahead
    /// (unless done already) and this thread writes it, sharing the queue and the
    /// barriers with region files and player saves, so `save-all flush` and the
    /// shutdown both wait for it. Returns this write's seq.
    pub fn submit_player_text(&self, uuid: &str, file: PlayerTextFile, text: FileBytes) -> u64 {
        let seq = self.next_player_text_seq.fetch_add(1, Ordering::Relaxed);
        self.send_request(Request::WritePlayerText {
            path: file.path(&self.dir, uuid),
            uuid: uuid.to_owned(),
            file,
            seq,
            text,
        });
        seq
    }

    /// 非阻塞地收一条结果；世界线程在 tick 开头循环调用到 `None`。
    pub fn try_recv(&self) -> Option<Reply> {
        self.results.try_recv().ok()
    }

    /// IO 线程是不是已经退出（panic / 通道断开 / `send` 失败）。
    /// 世界线程据此当成致命错误走关服（R12）。
    /// Whether the IO thread has quit (panic / disconnected channel / failed
    /// send); the world thread treats this as a fatal R12 error.
    pub fn worker_stopped(&self) -> bool {
        self.dead.load(Ordering::SeqCst)
            || self
                .worker
                .as_ref()
                .is_some_and(|worker| worker.is_finished())
    }

    /// 阻塞栅栏：等此前所有请求处理完并 `sync_all`。**只允许关服使用**（设计稿
    /// 明确允许世界线程等待 IO 的唯一一处）；`save-all` 一律走不阻塞的 `Barrier`
    /// 回执。刷盘、写盘失败或等待超时都会作为 `Err` 返回，不当成功、也不无限等。
    /// Blocking barrier: wait for all earlier requests and `sync_all`.
    /// **Shutdown only** (the single design-approved wait point); `save-all`
    /// always uses the non-blocking `Barrier` ack. A sync failure, write failure
    /// or wait timeout is returned as `Err`, never treated as success and never
    /// waited on forever.
    pub fn flush(&self) -> io::Result<()> {
        let (done, wait) = mpsc::channel();
        if !self.send_request(Request::Flush { done }) {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "chunk IO thread stopped",
            ));
        }
        let mut left = self.in_flight_requests();
        loop {
            match wait.recv_timeout(FLUSH_STALL_TIMEOUT) {
                Ok(result) => return result,
                Err(RecvTimeoutError::Timeout) => {
                    let now = self.in_flight_requests();
                    if now < left {
                        left = now;
                        continue;
                    }
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "chunk IO flush made no progress at shutdown",
                    ));
                }
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(io::Error::new(
                        io::ErrorKind::BrokenPipe,
                        "chunk IO thread stopped during flush",
                    ));
                }
            }
        }
    }

    /// 测试接缝：让 IO 线程真的退出。正常代码不要调用。
    /// Test seam: genuinely stop the IO thread. Do not call from production code.
    #[doc(hidden)]
    pub fn crash_for_test(&self) {
        self.send_request(Request::Crash);
    }

    /// 测试接缝：让**一个任务** panic，验证 `catch_unwind` 兜住后线程还活着、
    /// 读请求仍能收到回执（不会永远等）。
    /// Test seam: panic inside one task to verify `catch_unwind` keeps the thread
    /// alive and the read still gets a reply (never waits forever).
    #[doc(hidden)]
    pub fn panic_task_for_test(&self, pos: ChunkPos, task_id: u64, generation: u64) {
        self.send_request(Request::PanicTask {
            pos,
            task_id,
            generation,
        });
    }

    /// 暂停 worker 处理请求直到放行；`ready` 确认已进入暂停点，`release` 放行。
    /// 暂停期间排入通道的请求会在放行后由同一批 `try_iter` 收齐。测试专用。
    /// Pause request processing until released: `ready` confirms the worker is
    /// paused and `release` resumes it. Requests queued while paused are then
    /// collected together by one `try_iter`. Test-only.
    #[doc(hidden)]
    pub fn pause_for_test(&self) -> (Receiver<()>, Sender<()>) {
        let (ready_tx, ready) = mpsc::channel();
        let (release, release_rx) = mpsc::channel();
        self.send_request(Request::PauseForTest {
            ready: ready_tx,
            release: release_rx,
        });
        (ready, release)
    }

    /// 在本线程先前排队的写入之后检查世界目录可用空间。查询失败时没有回执。
    /// Check the world directory after previously queued writes. No reply on query failure.
    pub fn check_disk_space(&self) {
        self.send_request(Request::CheckDiskSpace);
    }

    /// 区块 `pos` 的 `part` 那一份内容读不懂、会被盖掉时，在它以后的写入之前把那个区域文件留一份副本。
    /// 解压就失败的不用叫，IO 线程自己会留。
    ///
    /// Keep a copy of the region file before any later write to `pos`, whose `part` makes no
    /// sense and will be replaced. Parts that fail to inflate need no call: the IO thread keeps
    /// those itself.
    pub fn keep_aside(&self, pos: ChunkPos, part: ChunkPart) {
        self.send_request(Request::KeepAside { pos, part });
    }

    /// 排一道不阻塞的栅栏并返回它的序号。IO 线程按 FIFO 处理到它时，此前提交的所有
    /// 写都已落盘且区域文件已 `sync_all`，随后往 `results` 信箱回一条 `Flushed { seq }`。
    /// 世界线程不等待，在 tick 开头收信箱时据此发 `save-all flush` 的成功消息。
    ///
    /// Enqueue a non-blocking barrier and return its seq. When the IO thread
    /// reaches it (FIFO), every earlier write has landed and been synced; it then
    /// replies `Flushed { seq }` to the results mailbox. The world thread never
    /// waits: it collects the ack at the start of a tick.
    pub fn submit_barrier(&self) -> u64 {
        let seq = self.next_barrier_seq.fetch_add(1, Ordering::Relaxed);
        self.send_request(Request::Barrier { seq });
        seq
    }

    /// 关掉 IO 线程。先排一道栅栏，保证写都落盘。
    pub fn close(&mut self) {
        let _ = self.flush();
        self.send_request(Request::Shutdown);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Drop for ChunkIo {
    fn drop(&mut self) {
        self.close();
    }
}

// FileStore.getUsableSpace 只算当前用户能用的字节，查不到时不发告警。
// Count only bytes available to the current user. A failed query does not trigger a warning.
#[cfg(unix)]
pub fn available_space(root: &Path) -> Option<u64> {
    use std::{ffi::CString, mem::MaybeUninit, os::unix::ffi::OsStrExt};
    let path = CString::new(root.as_os_str().as_bytes()).ok()?;
    let mut stat = MaybeUninit::<libc::statvfs>::uninit();
    // 路径以零结尾，结果缓冲区可写，只有成功时才读取。
    // The path is terminated and the output is writable. Read it only on success.
    let stat = unsafe {
        if libc::statvfs(path.as_ptr(), stat.as_mut_ptr()) != 0 {
            return None;
        }
        stat.assume_init()
    };
    let bytes = u128::from(stat.f_bavail) * u128::from(stat.f_frsize);
    Some(u64::try_from(bytes).unwrap_or(u64::MAX))
}

#[cfg(windows)]
pub fn available_space(root: &Path) -> Option<u64> {
    use std::{os::windows::ffi::OsStrExt, ptr::null_mut};
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let path: Vec<_> = root.as_os_str().encode_wide().chain([0]).collect();
    let mut available = 0;
    // 目录字符串在调用期间有效，只请求调用者可用的字节数。
    // The terminated path lives through the call. Only the caller's available bytes are requested.
    let ok = unsafe { GetDiskFreeSpaceExW(path.as_ptr(), &mut available, null_mut(), null_mut()) };
    (ok != 0).then_some(available)
}

#[cfg(not(any(unix, windows)))]
pub fn available_space(_root: &Path) -> Option<u64> {
    None
}

fn unix_seconds() -> i32 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i32)
        .unwrap_or(0)
}

/// 启动扫一遍 `region/` 里已有 `.mca` 的头，得到盘上已经有数据的区块。
/// 只读 offset 表，不解压任何区块；这一步在启动时做一次。
/// Scan existing `.mca` headers at startup to learn which chunks already have
/// data on disk; reads only offset tables, no decompression.
fn scan_existing_chunks(region_dir: &Path) -> HashSet<ChunkPos> {
    let mut out = HashSet::new();
    let Ok(entries) = fs::read_dir(region_dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let Some(at) = RegionPos::from_file_name(&entry.file_name().to_string_lossy()) else {
            continue;
        };
        let Ok(region) = RegionFile::open(entry.path(), region_dir, RegionCompression::Zlib) else {
            continue;
        };
        out.extend(region.chunks(at));
    }
    out
}

/// 区域文件缓存。`kind` 0 = `region/`，1 = `entities/`，2 = `poi/`，都在 `dim` 的维度目录下。
#[derive(Default)]
struct Cache {
    codecs: Codecs,
    files: HashMap<(u8, RegionPos), CachedRegion>,
    /// 每次取用加一，用来找最久没用的文件。
    /// Counts lookups, to find the least recently used files.
    clock: u64,
    /// 腾位置关文件时没能落盘的 `(路径, 原因)`，下一次 [`Self::sync_all`] 一起报出去。
    /// `(path, reason)` of files that failed to sync while being evicted,
    /// reported by the next [`Self::sync_all`].
    evict_failures: Vec<(String, String)>,
    /// 这条 IO 线程管的维度。
    dim: DimId,
    /// 已经留过副本的区域文件和外置区块文件，每个一次运行只留一份。
    /// Region files and external chunk files a copy was kept of, once each per run.
    kept_aside: HashSet<PathBuf>,
}

struct CachedRegion {
    region: RegionFile,
    used: u64,
}

/// 维度 `dim` 下第 `kind` 类区域文件的目录（0 = `region/`，1 = `entities/`，2 = `poi/`）。
///
/// The directory of region-file kind `kind` under dimension `dim`
/// (0 = `region/`, 1 = `entities/`, 2 = `poi/`).
fn kind_dir(dir: &WorldDir, dim: DimId, kind: u8) -> std::path::PathBuf {
    match kind {
        0 => dir.region_dir(dim),
        1 => dir.entities_dir(dim),
        _ => dir.poi_dir(dim),
    }
}

/// 打开失败是不是因为文件句柄用完（`EMFILE` / `ENFILE`）。区域文件的错误只留下文字，
/// 标准库在文字末尾固定写上错误号。
///
/// Whether an open failed for lack of file handles (`EMFILE` / `ENFILE`).
/// Region-file errors only keep the text, which always ends with the OS code.
fn out_of_handles(error: &str) -> bool {
    cfg!(unix) && (error.contains("(os error 24)") || error.contains("(os error 23)"))
}

impl Cache {
    fn file(&mut self, dir: &WorldDir, kind: u8, pos: ChunkPos) -> io::Result<&mut RegionFile> {
        let key = (kind, RegionPos::of(pos));
        self.clock += 1;
        if !self.files.contains_key(&key) {
            if self.files.len() >= CACHE_LIMIT {
                self.evict(CACHE_EVICT);
            }
            let directory = kind_dir(dir, self.dim, kind);
            let mut opened =
                open_region(&directory, key.1, dir.region_compression()).map_err(|e| e.to_string());
            if !self.files.is_empty()
                && let Err(error) = &opened
                && out_of_handles(error)
            {
                // 进程能打开的文件数先到顶：关掉缓存着的再试一次，不让存盘从此全部失败。
                // The process ran out of file handles first: close the cached
                // ones and retry, so saving does not fail from here on.
                self.evict(usize::MAX);
                opened = open_region(&directory, key.1, dir.region_compression())
                    .map_err(|e| e.to_string());
            }
            let region = opened.map_err(io::Error::other)?;
            if region.damaged() {
                // 坏表项在内存里已经清掉，下一次写就盖掉盘上的头，趁现在留一份。
                // The bad entries are gone in memory and the next write replaces the header on
                // disk, so keep a copy now.
                let path = region.path().to_owned();
                if !self.kept_aside.contains(&path) {
                    tracing::error!(region = %path.display(), lost = region.repaired, short_header = region.short_header, "the region file is damaged: these chunks lie outside it and count as missing");
                    self.keep_file(path);
                }
            }
            self.files.insert(key, CachedRegion { region, used: 0 });
        }
        let cached = self.files.get_mut(&key).expect("刚插入");
        cached.used = self.clock;
        Ok(&mut cached.region)
    }

    /// 读不出来的数据会当成没有，下次存盘就盖掉原来的字节。趁还没盖，把整个区域文件原样抄一份在
    /// 旁边（`r.0.0_corrupted_<日期>.mca`，和坏掉的玩家档一个命名），服主还能拿工具抢救。
    ///
    /// Data that cannot be read counts as missing, and the next save replaces the original bytes.
    /// Before that, copy the whole region file next to it (`r.0.0_corrupted_<date>.mca`, named
    /// like a damaged player save), so an owner can still try to recover it.
    #[cold]
    fn keep_aside(&mut self, dir: &WorldDir, kind: u8, pos: ChunkPos) {
        let folder = kind_dir(dir, self.dim, kind);
        self.keep_file(folder.join(RegionPos::of(pos).file_name()));
        self.keep_file(folder.join(format!("c.{}.{}.mcc", pos.x, pos.z)));
    }

    /// 抄成功了才记下，失败的下次碰到再试。 / Only a finished copy is remembered; a failed one is tried again.
    fn keep_file(&mut self, file: PathBuf) {
        if self.kept_aside.contains(&file) {
            return;
        }
        match copy_aside(&file) {
            Ok(Some(copy)) => {
                tracing::error!(file = %file.display(), copy = %copy.display(), "kept a copy of the damaged region data before it is replaced");
                self.kept_aside.insert(file);
            }
            Ok(None) => {}
            Err(error) => {
                tracing::error!(file = %file.display(), %error, "could not keep a copy of the damaged region data");
            }
        }
    }

    /// 关掉最久没用的 `count` 个文件，改过的先一起落盘；落盘失败的留给下一道栅栏报。
    /// Close the `count` least recently used files, syncing the changed ones
    /// together first; sync failures are kept for the next barrier.
    fn evict(&mut self, count: usize) {
        let mut oldest: Vec<(u64, (u8, RegionPos))> = self
            .files
            .iter()
            .map(|(&key, cached)| (cached.used, key))
            .collect();
        if count < oldest.len() {
            oldest.select_nth_unstable_by_key(count, |&(used, _)| used);
            oldest.truncate(count);
        }
        let mut closing: Vec<RegionFile> = oldest
            .into_iter()
            .filter_map(|(_, key)| self.files.remove(&key))
            .map(|cached| cached.region)
            .collect();
        let failures = sync_changed(closing.iter_mut());
        self.evict_failures.extend(failures);
    }

    /// 刷盘并返回失败的 `(路径, 原因)`；由 worker 送回世界线程记 `error!`。
    /// Sync every open region file; return `(path, reason)` for each failure so
    /// the worker can report it to the world thread.
    ///
    /// 只同步上次落盘以来改过的文件（没改过的没有新数据要落），并且一批一起做
    /// （见 [`sync_batch`]）。之前腾位置时落盘失败的也在返回里。
    /// Only files changed since their last sync are synced (the rest hold
    /// nothing new), together as one batch (see [`sync_batch`]). Failures from
    /// earlier evictions are included.
    fn sync_all(&mut self) -> Vec<(String, String)> {
        let mut failures = std::mem::take(&mut self.evict_failures);
        failures.extend(sync_changed(
            self.files.values_mut().map(|cached| &mut cached.region),
        ));
        failures
    }
}

/// 把其中改过的文件一起落盘，返回失败的 `(路径, 原因)`。
/// Sync the changed files among these as one batch; returns `(path, reason)`
/// for each failure.
fn sync_changed<'a>(files: impl Iterator<Item = &'a mut RegionFile>) -> Vec<(String, String)> {
    let mut dirty: Vec<&mut RegionFile> = files.filter(|region| region.is_dirty()).collect();
    sync_batch(&mut dirty)
        .into_iter()
        .map(|(index, error)| (dirty[index].path().display().to_string(), error.to_string()))
        .collect()
}

/// 把一批写/刷盘失败送回世界线程信箱，`pos/seq` 只对区块写非空。
/// Send write/sync failures back to the world thread; `pos/seq` are set for chunks.
fn report_failures(
    outbox: &mut Vec<Reply>,
    failures: Vec<(String, String)>,
    pos: Option<ChunkPos>,
    seq: Option<u64>,
) -> bool {
    let mut any = false;
    for (path, error) in failures {
        any = true;
        outbox.push(Reply::WriteFailed {
            pos,
            seq,
            path,
            error,
        });
    }
    any
}

/// 线程退出时把 `dead` 置位，让世界线程立刻能发现（R12）。
/// Set `dead` when the thread exits so the world thread notices at once (R12).
struct DeathGuard(Arc<AtomicBool>);

impl Drop for DeathGuard {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// 某个任务 panic 时要补发的回执：读请求给一个带 error 的 `Read`（走模板，
/// 绝不让 Director 永远等结果），写请求给 `WriteFailed`，栅栏给 `ok=false`。
/// Replies to send when a task panics: reads get a `Read` with an error (so the
/// Director falls back to the template instead of waiting forever), writes get
/// `WriteFailed`, barriers get `ok=false`.
fn panic_replies(request: &Request) -> Vec<Reply> {
    let message = "IO task panicked".to_owned();
    match request {
        Request::Read {
            pos,
            task_id,
            generation,
        } => vec![Reply::Read {
            pos: *pos,
            task_id: *task_id,
            generation: *generation,
            chunk: None,
            entities: None,
            poi: None,
            error: Some(message),
        }],
        Request::Write { pos, seq, .. } => vec![Reply::WriteFailed {
            pos: Some(*pos),
            seq: Some(*seq),
            path: "<io task>".to_owned(),
            error: message,
        }],
        Request::WriteFile { path, player, .. } => {
            let mut out = vec![Reply::WriteFailed {
                pos: None,
                seq: None,
                path: path.display().to_string(),
                error: message.clone(),
            }];
            if let Some((uuid, seq)) = player {
                out.push(Reply::PlayerWritten {
                    uuid: uuid.clone(),
                    seq: *seq,
                    ok: false,
                    error: Some(message),
                });
            }
            out
        }
        Request::WritePlayerText {
            path,
            uuid,
            file,
            seq,
            ..
        } => vec![Reply::PlayerTextWritten {
            uuid: uuid.clone(),
            file: *file,
            seq: *seq,
            failure: Some((path.display().to_string(), message)),
        }],
        Request::PanicTask {
            pos,
            task_id,
            generation,
        } => vec![Reply::Read {
            pos: *pos,
            task_id: *task_id,
            generation: *generation,
            chunk: None,
            entities: None,
            poi: None,
            error: Some(message),
        }],
        Request::Barrier { seq } => vec![Reply::Flushed {
            seq: *seq,
            ok: false,
        }],
        _ => Vec::new(),
    }
}

/// 运行中最多用几条线程并行压缩、解压和编码玩家文件，不和 tick 线程抢核。IO 线程自己只读写盘。
/// Threads that compress, decompress and encode player files while the game
/// runs, leaving the tick threads their cores; the IO thread itself only
/// touches the disk.
const ZIP_THREADS: usize = 4;
/// 每条压缩线程最多排几条写：压缩和落盘重叠着做，两边都不空等。
/// Writes queued per compression thread, so compressing and writing overlap
/// and neither side waits idle.
const WRITES_PER_THREAD: usize = 4;

/// 区块在盘上的一份数据。 / One of a chunk's parts on disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChunkPart {
    /// `region/`：方块、方块实体、计划刻。 / Blocks, block entities and scheduled ticks.
    Region = 0,
    /// `entities/`。
    Entities = 1,
}

/// 一份文件压好之后要做的事。
/// What to do with one file once compressed.
enum Prepared {
    /// 这一份不写（不动，或者被同一区块更新的写顶掉了）。
    Skip,
    Delete,
    Data(Vec<u8>),
    Failed(String),
}

/// 抄一份 `file` 在旁边，名字和坏掉的玩家档一个样式。文件不在时是 `None`。旁边已经有大小和修改
/// 时间都相同的副本（上次运行留的）就不再抄。抄到一半失败时删掉半截的，免得看着像完整的副本。
///
/// Copy `file` next to itself, named like a damaged player save; `None` when there is no such
/// file. A copy with the same size and modification time, kept by an earlier run, is enough. A
/// copy that fails half way is removed, so it cannot pass for a whole one.
fn copy_aside(file: &Path) -> io::Result<Option<PathBuf>> {
    let metadata = match fs::metadata(file) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        metadata => metadata?,
    };
    let modified = metadata.modified()?;
    let copy = corrupted_copy_path(file);
    let start = format!(
        "{}_corrupted_",
        file.file_stem().unwrap_or_default().to_string_lossy()
    );
    for entry in fs::read_dir(file.parent().unwrap_or(Path::new(".")))?.flatten() {
        if entry.file_name().to_string_lossy().starts_with(&start)
            && entry.path().extension() == file.extension()
            && let Ok(old) = entry.metadata()
            && old.len() == metadata.len()
            && old.modified().is_ok_and(|at| at == modified)
        {
            return Ok(Some(entry.path()));
        }
    }
    fs::copy(file, &copy)
        .and_then(|_| {
            fs::OpenOptions::new()
                .write(true)
                .open(&copy)?
                .set_modified(modified)
        })
        .inspect_err(|_| {
            let _ = fs::remove_file(&copy);
        })?;
    Ok(Some(copy))
}

/// 正在压缩、还没落盘的一条写。
/// One write being compressed, not on disk yet.
struct ZippingWrite {
    pos: ChunkPos,
    seq: u64,
    timestamp: i32,
    cells: [ZippingCell; 3],
}

enum ZippingCell {
    Skip,
    Delete,
    Data(Result<Pending, String>),
}

/// IO 线程的状态：读、写分两条队列，读优先；写在交给磁盘之前并行压缩。
///
/// The IO thread's state: separate read and write queues with reads first;
/// writes are compressed in parallel before they reach the disk.
struct Worker {
    protected: Arc<RwLock<HashSet<ChunkPos>>>,
    dir: WorldDir,
    tx: Sender<Reply>,
    in_flight: Arc<AtomicUsize>,
    clock: Arc<DiskClock>,
    failing: Arc<AtomicU8>,
    wake: Arc<OnceLock<Thread>>,
    cache: Cache,
    /// 每个区块每份文件最新快照的 seq，用于丢掉还没落盘的旧快照（只写实体的较新快照
    /// 不能顶掉较旧快照里的方块和 POI）。收进队列时登记，写完删掉。
    /// The newest seq per chunk and file, noted when queued and dropped once
    /// written (a newer entity-only snapshot must not drop an older one's
    /// blocks and POI).
    latest: HashMap<(ChunkPos, usize), u64>,
    /// 当前窗口里的失败只属于「下一道栅栏」：每道栅栏之后清零。
    /// 每个 `/save-all` 请求排自己的栅栏，中间夹别的栅栏不会错位（中 9）。
    /// Failures in this window belong to the next barrier; reset right after it.
    failed_since_barrier: bool,
    /// 等着的读，先到先读，优先于写。
    /// Queued reads, first come first served, ahead of the writes.
    reads: VecDeque<Request>,
    /// 在飞的解压按读入顺序回报，写和栅栏都不能越过。
    /// Publish pending decodes in read order, before writes and barriers.
    decoding: VecDeque<PendingRead>,
    /// 已经交给帮手压缩的写，按到达顺序落盘；都在 `ops` 里的请求之前。
    /// Writes handed to the helpers, landing in arrival order; all of them come
    /// before the requests in `ops`.
    zipping: VecDeque<ZippingWrite>,
    /// 其余请求（写、栅栏、独立文件、测试接缝），严格按到达顺序。
    /// Everything else (writes, barriers, files, test seams) in arrival order.
    ops: VecDeque<Request>,
    /// 还没交给帮手编码的玩家文件，按到达顺序。
    /// Player files not handed to the helpers for encoding yet, in arrival order.
    unencoded: VecDeque<FileBytes>,
    /// 交给了帮手编码、还没写的玩家文件数；它们是 `ops` 里最前面的那几份。
    /// Player files handed to the helpers for encoding and not written yet: the first ones in
    /// `ops`.
    encoding: usize,
    /// 压缩能用几条线程。平时是 [`ZIP_THREADS`]；收到关服栅栏后游戏已经停了，用满核。
    /// Compression threads allowed: [`ZIP_THREADS`] normally, every core once
    /// the shutdown barrier arrived and the game has stopped.
    zip_threads: usize,
}

/// 处理完一条请求之后要不要退出线程。
#[derive(PartialEq, Eq)]
enum Flow {
    Continue,
    Stop,
}

impl Worker {
    /// 回执到了就唤醒 Director 线程；没装句柄时 `get()` 为空，什么都不做。
    fn notify(&self) {
        if let Some(thread) = self.wake.get() {
            thread.unpark();
        }
    }

    /// 收进一条请求：读进读队列，别的进操作队列；写和丢快照登记最新 seq。
    /// 测试的暂停接缝当场握手：通知调用方「已停在这里」，等放行再继续收。
    ///
    /// Take one request: reads to the read queue, the rest to the op queue;
    /// writes and snapshot drops note their seq. The pause test seam hand-shakes
    /// on the spot and waits for the release before taking more.
    fn accept(&mut self, request: Request) {
        if let Some(bytes) = request.player_file() {
            self.unencoded.push_back(bytes.clone());
            self.encode_ahead();
        }
        let mut note_latest = |pos: ChunkPos, kind: usize, seq: u64| {
            let current = self.latest.entry((pos, kind)).or_insert(seq);
            if seq > *current {
                *current = seq;
            }
        };
        match request {
            Request::Read { .. } => self.reads.push_back(request),
            Request::PauseForTest { ready, release } => {
                let _ = ready.send(());
                let _ = release.recv();
                self.in_flight.fetch_sub(1, Ordering::SeqCst);
            }
            Request::Write {
                pos,
                seq,
                ref cells,
                ..
            } => {
                for (kind, cell) in cells.iter().enumerate() {
                    if !cell.is_keep() {
                        note_latest(pos, kind, seq);
                    }
                }
                self.ops.push_back(request);
            }
            Request::DropSnapshot { pos, seq } => {
                for kind in 0..3 {
                    note_latest(pos, kind, seq);
                }
                self.ops.push_back(request);
            }
            Request::Flush { .. } => {
                // 只有关服才排这种栅栏：没有 tick 线程要让，剩下的写尽快压完。
                // Only shutdown queues this barrier: no tick threads to spare
                // cores for, so the remaining writes compress on all of them.
                self.zip_threads = thread::available_parallelism()
                    .map_or(ZIP_THREADS, |cores| cores.get().max(ZIP_THREADS));
                self.ops.push_back(request);
            }
            other => self.ops.push_back(other),
        }
    }

    /// 把排在前面的玩家文件交给帮手编码，直到排满。几十人一起离开时，光在这条线程上一份份编
    /// 要比落盘还久，盘上就晚好几百毫秒才有他们的存档。写到时还没编好的，这条线程等它或者自己编。
    ///
    /// Hand the player files at the head of the queue to the helpers for encoding until the
    /// window is full. When dozens leave together, encoding one after another on this thread takes
    /// longer than the disk writes and their saves would reach the disk hundreds of milliseconds
    /// later. Whatever is not encoded by its turn, this thread waits for or encodes itself.
    fn encode_ahead(&mut self) {
        while self.encoding < self.zip_threads * WRITES_PER_THREAD
            && let Some(bytes) = self.unencoded.pop_front()
        {
            self.encoding += 1;
            let width = self.encoding.min(self.zip_threads);
            let _ = self.cache.codecs.submit(Job::Encode(bytes), width);
        }
    }

    /// 队列里所有还没处理的请求从在途计数里扣掉（线程要退出时）。
    fn drop_queued(&mut self) {
        let queued = self.reads.len() + self.zipping.len() + self.ops.len();
        self.reads.clear();
        self.zipping.clear();
        self.ops.clear();
        self.unencoded.clear();
        self.in_flight.fetch_sub(queued, Ordering::SeqCst);
    }

    /// 处理完一条请求：先从在途计数里减掉（F6：量「通道里 + 正在处理」），再发回执。
    /// One request done: drop it from the in-flight count (F6), then reply.
    fn finish(&self, outbox: Vec<Reply>) {
        self.in_flight.fetch_sub(1, Ordering::SeqCst);
        for reply in outbox {
            let _ = self.tx.send(reply);
            self.notify();
        }
    }

    /// 读一个区块。之前排着的同一区块的写先落盘：读到的一定是最新的快照。
    /// Read one chunk. Writes to it queued earlier land first, so the read
    /// sees the newest snapshot.
    fn serve_read(&mut self, read: Request) {
        let Request::Read {
            pos,
            task_id,
            generation,
        } = read
        else {
            return;
        };
        let mut earlier = Vec::new();
        let mut index = 0;
        while index < self.ops.len() {
            // 留副本排在写之前，跟着一起提前，不然抄到的是写过的文件。
            // A copy queued before a write moves along, or it would hold what the write left.
            let same_chunk = match &self.ops[index] {
                Request::Write { pos: at, .. }
                | Request::ClaimStructure { pos: at, .. }
                | Request::CopyChunk { pos: at, .. }
                | Request::Discard { pos: at, .. }
                | Request::KeepAside { pos: at, .. } => *at == pos,
                _ => false,
            };
            if same_chunk {
                earlier.push(self.ops.remove(index).expect("刚看过"));
            } else {
                index += 1;
            }
        }
        // 这个区块正在压缩的写先落盘；连同排在它前面的，顺序不变。
        // Writes to this chunk being compressed land first, together with those
        // ahead of them, keeping the order.
        let zipping = self
            .zipping
            .iter()
            .rposition(|write| write.pos == pos)
            .map_or(0, |last| last + 1);
        if zipping > 0 || !earlier.is_empty() {
            self.drain_reads();
        }
        for _ in 0..zipping {
            self.land_write();
        }
        if !earlier.is_empty() {
            // 它们越过了别的区块的写：区块之间互不影响，同一区块仍按到达顺序。
            // These overtake writes to other chunks: chunks do not affect each
            // other, and one chunk's requests keep their arrival order.
            let others = std::mem::take(&mut self.zipping);
            for op in earlier {
                if matches!(op, Request::Write { .. }) {
                    self.start_write(op);
                } else {
                    self.land_writes();
                    self.serve_op(op);
                }
            }
            self.land_writes();
            self.zipping = others;
        }
        let width = self.decoding.len() + 1;
        let cells = catch_unwind(AssertUnwindSafe(|| {
            self.clock.time(|| {
                std::array::from_fn(|kind| {
                    queue_cell(&mut self.cache, &self.dir, kind as u8, pos, width)
                })
            })
        }))
        .unwrap_or_else(|_| [Err("IO task panicked".to_owned()), Ok(None), Ok(None)]);
        self.decoding.push_back(PendingRead {
            pos,
            task_id,
            generation,
            cells,
        });
        if self.decoding.len() >= ZIP_THREADS {
            self.finish_read();
        }
        if self.reads.is_empty() {
            self.drain_reads();
        }
    }

    fn finish_read(&mut self) {
        if let Some(read) = self.decoding.pop_front() {
            let pos = read.pos;
            let (reply, unreadable) = read.finish();
            for kind in unreadable {
                self.cache.keep_aside(&self.dir, kind, pos);
            }
            self.finish(vec![reply]);
        }
    }

    fn drain_reads(&mut self) {
        while !self.decoding.is_empty() {
            self.finish_read();
        }
    }

    /// 把队头连着的写交给帮手压缩，直到排满。
    /// Hand the writes at the head of the queue to the helpers until the
    /// window is full.
    fn start_writes(&mut self) {
        while self.zipping.len() < self.zip_threads * WRITES_PER_THREAD
            && matches!(self.ops.front(), Some(Request::Write { .. }))
        {
            let write = self.ops.pop_front().expect("刚看过");
            self.start_write(write);
        }
    }

    /// 开始一条写：每份文件只在自己是最新 seq 时才压缩。
    /// Start one write: each file is compressed only when this is its newest seq.
    fn start_write(&mut self, request: Request) {
        let Request::Write {
            pos,
            seq,
            cells,
            timestamp,
        } = request
        else {
            unreachable!("这里只有写");
        };
        let compression = self.dir.region_compression();
        let mut kind = 0;
        let cells = cells.map(|cell| {
            let newest = self.latest.get(&(pos, kind)) == Some(&seq);
            kind += 1;
            match cell {
                CellWrite::Keep => ZippingCell::Skip,
                _ if !newest => ZippingCell::Skip,
                CellWrite::Delete => ZippingCell::Delete,
                CellWrite::Write(bytes) => ZippingCell::Data(
                    self.cache
                        .codecs
                        .submit(Job::Compress(bytes, compression), self.zip_threads),
                ),
            }
        });
        self.zipping.push_back(ZippingWrite {
            pos,
            seq,
            timestamp,
            cells,
        });
    }

    fn land_writes(&mut self) {
        while !self.zipping.is_empty() {
            self.land_write();
        }
    }

    /// 等最早那条写压完，落盘并回执。压缩期间来了更新的写，被顶掉的几份不落；一份都
    /// 不剩的整条跳过。
    ///
    /// Wait for the oldest write's compression, write it and reply. Files that a
    /// newer write superseded meanwhile are skipped, and so is the whole write
    /// when none is left.
    fn land_write(&mut self) {
        let Some(ZippingWrite {
            pos,
            seq,
            timestamp,
            cells,
        }) = self.zipping.pop_front()
        else {
            return;
        };
        let failing = self.failing.load(Ordering::Relaxed);
        let mut kind = 0;
        let cells = cells.map(|cell| {
            let newest = self.latest.get(&(pos, kind)) == Some(&seq);
            kind += 1;
            match cell {
                _ if !newest => Prepared::Skip,
                ZippingCell::Data(_) | ZippingCell::Delete if failing & 1 << (kind - 1) != 0 => {
                    Prepared::Failed("injected failure".to_owned())
                }
                ZippingCell::Skip => Prepared::Skip,
                ZippingCell::Delete => Prepared::Delete,
                ZippingCell::Data(result) => match result.and_then(Pending::finish) {
                    Ok(bytes) => Prepared::Data(bytes),
                    Err(error) => Prepared::Failed(error),
                },
            }
        });
        let live: [bool; 3] = std::array::from_fn(|kind| !matches!(cells[kind], Prepared::Skip));
        let mut outbox = Vec::new();
        if live.iter().any(|&live| live) {
            let present = live[0].then(|| matches!(cells[0], Prepared::Data(_)));
            let protected = self.protected.read().unwrap_or_else(|e| e.into_inner());
            let skipped = protected.contains(&pos);
            let outcome = catch_unwind(AssertUnwindSafe(|| {
                if skipped {
                    Vec::new()
                } else {
                    self.clock
                        .time(|| write_one(&mut self.cache, &self.dir, pos, &cells, timestamp))
                }
            }));
            drop(protected);
            let failures = outcome
                .unwrap_or_else(|_| vec![("<io task>".to_owned(), "IO task panicked".to_owned())]);
            // 只有要写的几份都写成功才回 Written；失败绝不谎报成功。
            if skipped {
                outbox.push(Reply::Protected { pos, seq });
            } else if failures.is_empty() {
                outbox.push(Reply::Written { pos, seq, present });
            } else if report_failures(&mut outbox, failures, Some(pos), Some(seq)) {
                self.failed_since_barrier = true;
            }
            // 写成功或失败都算处理完，清掉去重记账（F6）。
            for (kind, &live) in live.iter().enumerate() {
                if live {
                    self.latest.remove(&(pos, kind));
                }
            }
        }
        self.finish(outbox);
    }

    /// 写以外的操作，严格按到达顺序。
    /// A non-write op, strictly in arrival order.
    fn serve_op(&mut self, request: Request) -> Flow {
        if matches!(request, Request::Crash) {
            // 测试接缝：让线程真的退出，供世界线程验证 R12（不走 catch_unwind）。
            // 退出前把没处理的请求从在途计数里扣掉，不留泄漏（低）。
            self.in_flight.fetch_sub(1, Ordering::SeqCst);
            self.drop_queued();
            return Flow::Stop;
        }
        if request.player_file().is_some() {
            self.encoding -= 1;
            self.encode_ahead();
        }
        let replies = panic_replies(&request);
        let mut outbox: Vec<Reply> = Vec::new();
        let mut flushed: Option<(Sender<io::Result<()>>, io::Result<()>)> = None;
        let mut stop = false;
        let outcome = catch_unwind(AssertUnwindSafe(|| match request {
            Request::DropSnapshot { .. } | Request::PauseForTest { .. } => {}
            Request::ReadStructures { pos, done } => {
                let result = read_structure_chunk(&mut self.cache, &self.dir, pos).map(|root| {
                    root.filter(|(_, fields)| has_structure_starts(fields))
                        .map_or(StructuresOnDisk::Missing, |(_, mut fields)| {
                            let tag = fields
                                .iter()
                                .rposition(|(key, _)| key == "structures")
                                .map(|index| fields.swap_remove(index).1);
                            StructuresOnDisk::Chunk(tag)
                        })
                });
                let _ = done.send(result);
            }
            Request::ClaimStructure {
                pos,
                name,
                initial,
                checkpoint,
                pending,
                done,
            } => {
                let protected = self.protected.read().unwrap_or_else(|e| e.into_inner());
                let result = if protected.contains(&pos) {
                    Ok(false)
                } else {
                    claim_saved_structure(
                        &mut self.cache,
                        &self.dir,
                        pos,
                        &name,
                        initial.as_deref(),
                    )
                };
                drop(protected);
                if matches!(result, Ok(true)) {
                    checkpoint
                        .lock()
                        .unwrap_or_else(|error| error.into_inner())
                        .insert(pos);
                }
                drop(pending);
                let _ = done.send(result);
            }
            Request::CopyChunk { pos, done } => {
                done(plugin::read_stored(&mut self.cache, &self.dir, pos));
            }
            Request::Discard { pos, known, done } => {
                let protected = self.protected.read().unwrap_or_else(|e| e.into_inner());
                let result = if protected.contains(&pos) {
                    Err("the chunk is protected".to_owned())
                } else {
                    plugin::discard(&mut self.cache, &self.dir, pos)
                };
                drop(protected);
                if result.is_ok() {
                    known
                        .lock()
                        .unwrap_or_else(|error| error.into_inner())
                        .remove(&pos);
                }
                let _ = done.send(result);
            }
            Request::CheckPoi {
                pos,
                kind,
                height,
                done,
            } => {
                let result = (|| {
                    let Some(bytes) = read_cell(&mut self.cache, &self.dir, 2, pos.chunk())? else {
                        return Ok(false);
                    };
                    let (_, entries) =
                        mc_bamboo_nbt::read_named(&bytes, mc_bamboo_nbt::Accounter::saved())
                            .map_err(|error| error.to_string())?;
                    let chunk =
                        crate::poi_nbt::decode_in(&mc_bamboo_nbt::Tag::Compound(entries), height)
                            .map_err(|error| error.to_string())?;
                    Ok(chunk.sections.iter().any(|(y, section)| {
                        *y == pos.y >> 4
                            && section.get(pos).is_some_and(|record| record.kind == kind)
                    }))
                })();
                let _ = done.send(result);
            }
            Request::Read { .. } | Request::Write { .. } => {
                unreachable!("读和写不走这里")
            }
            Request::WriteFile {
                path,
                backup,
                bytes,
                player,
            } => {
                let result = bytes
                    .get()
                    .and_then(|bytes| safe_replace(&path, bytes, backup.as_deref()));
                if let Err(error) = result.as_ref()
                    && report_failures(
                        &mut outbox,
                        vec![(path.display().to_string(), error.to_string())],
                        None,
                        None,
                    )
                {
                    self.failed_since_barrier = true;
                }
                if let Some((uuid, seq)) = player {
                    let error = result.as_ref().err().map(|e| e.to_string());
                    let ok = result.is_ok();
                    outbox.push(Reply::PlayerWritten {
                        uuid,
                        seq,
                        ok,
                        error,
                    });
                }
            }
            Request::WritePlayerText {
                path,
                uuid,
                file,
                seq,
                text,
            } => {
                // 官方只在写失败时记一条日志、照常往下走；不进 `failed_since_barrier`，
                // 所以 `save-all` 的成败和存盘退避都不看这两份 JSON。
                // Vanilla only logs a failure and carries on; this stays out of
                // `failed_since_barrier`, so neither `save-all`'s result nor the save
                // backoff depends on these two JSON files.
                let failure = text
                    .get()
                    .and_then(|text| write_player_text(&path, text))
                    .err()
                    .map(|error| (path.display().to_string(), error.to_string()));
                outbox.push(Reply::PlayerTextWritten {
                    uuid,
                    file,
                    seq,
                    failure,
                });
            }
            Request::KeepAside { pos, part } => {
                self.cache.keep_aside(&self.dir, part as u8, pos);
            }
            Request::CheckDiskSpace => {
                if let Some(available) = available_space(self.dir.root()) {
                    outbox.push(Reply::DiskSpace { available });
                }
            }
            Request::Flush { done } => {
                let failures = self.cache.sync_all();
                let sync_failed = report_failures(&mut outbox, failures.clone(), None, None);
                let failed = self.failed_since_barrier || sync_failed || !failures.is_empty();
                let result = if failed {
                    Err(io::Error::other(format!(
                        "{} region file(s) failed to sync / earlier writes failed",
                        failures.len()
                    )))
                } else {
                    Ok(())
                };
                flushed = Some((done, result));
                self.failed_since_barrier = false;
            }
            Request::Barrier { seq } => {
                let sync_failed = report_failures(&mut outbox, self.cache.sync_all(), None, None);
                let ok = !self.failed_since_barrier && !sync_failed;
                outbox.push(Reply::Flushed { seq, ok });
                self.failed_since_barrier = false;
            }
            Request::PanicTask { .. } => {
                panic!("injected single-task panic (test seam)");
            }
            Request::Crash | Request::Shutdown => {
                stop = true;
            }
        }));
        if outcome.is_err() {
            outbox.extend(replies);
            self.failed_since_barrier = true;
        }
        if stop {
            let _ = report_failures(&mut outbox, self.cache.sync_all(), None, None);
            self.drop_queued();
        }
        self.finish(outbox);
        if let Some((done, result)) = flushed {
            let _ = done.send(result);
        }
        if stop { Flow::Stop } else { Flow::Continue }
    }
}

/// IO 线程：读写分两条队列，读优先（读之前先落盘同一区块排在前面的写）；写交给帮手
/// 压缩，压好的按到达顺序落盘，每落一条就回头看有没有新的读；栅栏、独立文件和测试接缝
/// 严格按到达顺序。
///
/// The IO thread: separate read and write queues with reads first (writes to
/// the same chunk queued earlier land before the read); helpers compress the
/// writes, which land in arrival order with a look at new reads after each one;
/// barriers, standalone files and test seams keep strict arrival order.
fn worker_loop(mut worker: Worker, rx: Receiver<Request>, dead: Arc<AtomicBool>) {
    let _guard = DeathGuard(dead);
    let mut disconnected = false;
    loop {
        if worker.reads.is_empty() && worker.zipping.is_empty() && worker.ops.is_empty() {
            if disconnected {
                break;
            }
            match rx.recv() {
                Ok(request) => worker.accept(request),
                Err(_) => break,
            }
        }
        loop {
            match rx.try_recv() {
                Ok(request) => worker.accept(request),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    disconnected = true;
                    break;
                }
            }
        }
        if let Some(read) = worker.reads.pop_front() {
            worker.serve_read(read);
            continue;
        }
        worker.start_writes();
        if !worker.zipping.is_empty() {
            worker.land_write();
            continue;
        }
        if let Some(op) = worker.ops.pop_front()
            && worker.serve_op(op) == Flow::Stop
        {
            return;
        }
    }
    let mut outbox = Vec::new();
    let _ = report_failures(&mut outbox, worker.cache.sync_all(), None, None);
    for reply in outbox {
        let _ = worker.tx.send(reply);
        worker.notify();
    }
}

type PendingCell = Result<Option<Pending>, String>;

struct PendingRead {
    pos: ChunkPos,
    task_id: u64,
    generation: u64,
    cells: [PendingCell; 3],
}

impl PendingRead {
    /// 回执，和读坏了的那几份文件。 / The reply, and which of the files could not be read.
    fn finish(self) -> (Reply, Vec<u8>) {
        let pos = self.pos;
        let mut unreadable = Vec::new();
        let [chunk, entities, poi] = self.cells;
        let (chunk, error) = match finish_cell(chunk) {
            Ok(bytes) => (bytes, None),
            Err(message) => {
                unreadable.push(0);
                (None, Some(format!("region chunk {pos:?}: {message}")))
            }
        };
        let mut side = |cell, kind, what| {
            finish_side_cell(cell, what, pos).unwrap_or_else(|()| {
                unreadable.push(kind);
                None
            })
        };
        // 只有主体读坏才重生成这一柱。实体或 POI 读坏各自当作空数据。
        // Only a failed main read triggers regeneration. A failed side cell is empty.
        let reply = Reply::Read {
            pos,
            task_id: self.task_id,
            generation: self.generation,
            chunk,
            entities: side(entities, 1, "entities"),
            poi: side(poi, 2, "poi"),
            error,
        };
        (reply, unreadable)
    }
}

fn finish_cell(cell: PendingCell) -> Result<Option<Vec<u8>>, String> {
    cell?.map(Pending::finish).transpose()
}

fn read_cell(
    cache: &mut Cache,
    dir: &WorldDir,
    kind: u8,
    pos: ChunkPos,
) -> Result<Option<Vec<u8>>, String> {
    finish_cell(queue_cell(cache, dir, kind, pos, 1))
}

fn queue_cell(
    cache: &mut Cache,
    dir: &WorldDir,
    kind: u8,
    pos: ChunkPos,
    width: usize,
) -> PendingCell {
    let directory = kind_dir(dir, cache.dim, kind);
    if !directory.join(RegionPos::of(pos).file_name()).exists() {
        return Ok(None);
    }
    let region = cache
        .file(dir, kind, pos)
        .map_err(|error| format!("open: {error}"))?;
    let cell = match region.read_compressed(pos) {
        // 保留底层可区分的错误，向世界交付时才按缺失处理，不生成异常报告。
        // Keep the distinct low-level error. Deliver a missing cell without an IO report.
        Err(crate::anvil::AnvilError::MissingExternal) => {
            tracing::error!(?pos, path = %region.path().display(), "external chunk path is not a file");
            return Ok(None);
        }
        result => result.map_err(|error| error.to_string())?,
    };
    cell.map(|cell| cache.codecs.submit(Job::Decompress(cell), width))
        .transpose()
}

type NamedChunk = (String, Vec<(String, mc_bamboo_nbt::Tag)>);

fn read_structure_chunk(
    cache: &mut Cache,
    dir: &WorldDir,
    pos: ChunkPos,
) -> Result<Option<NamedChunk>, String> {
    read_cell(cache, dir, 0, pos)?
        .map(|bytes| {
            mc_bamboo_nbt::read_named(&bytes, mc_bamboo_nbt::Accounter::saved())
                .map_err(|error| error.to_string())
        })
        .transpose()
}

fn named_field<'a>(
    fields: &'a [(String, mc_bamboo_nbt::Tag)],
    name: &str,
) -> Option<&'a mc_bamboo_nbt::Tag> {
    fields
        .iter()
        .rfind(|(key, _)| key == name)
        .map(|(_, tag)| tag)
}

fn has_structure_starts(fields: &[(String, mc_bamboo_nbt::Tag)]) -> bool {
    use mc_bamboo_nbt::Tag;
    use mc_bamboo_world::ticket::ChunkStatus;

    !matches!(
        named_field(fields, "Status"),
        Some(Tag::String(name)) if ChunkStatus::from_disk_name(name) == ChunkStatus::Empty
    )
}

fn claim_saved_structure(
    cache: &mut Cache,
    dir: &WorldDir,
    pos: ChunkPos,
    name: &str,
    initial: Option<&[u8]>,
) -> Result<bool, String> {
    use mc_bamboo_nbt::Tag;
    use mc_bamboo_world::ticket::ChunkStatus;

    let current = read_structure_chunk(cache, dir, pos)?;
    // 别的版本存的区块一个字节都不改。 / Never touch a chunk another version saved.
    if let Some((_, fields)) = &current
        && !matches!(
            named_field(fields, "DataVersion"),
            Some(Tag::Int(DATA_VERSION))
        )
    {
        return Err("the chunk was saved by another Minecraft version".to_owned());
    }
    let decode_initial = |bytes| {
        mc_bamboo_nbt::read_named(bytes, mc_bamboo_nbt::Accounter::saved())
            .map_err(|error| error.to_string())
    };
    let (root_name, mut fields) = match (current, initial) {
        (Some((name, mut fields)), Some(initial)) if !has_structure_starts(&fields) => {
            let (_, initial) = decode_initial(initial)?;
            let Some(structures) = named_field(&initial, "structures") else {
                return Ok(false);
            };
            fields.retain(|(key, _)| key != "Status" && key != "structures");
            fields.push((
                "Status".into(),
                Tag::String(ChunkStatus::StructureStarts.disk_name()),
            ));
            fields.push(("structures".into(), structures.clone()));
            (name, fields)
        }
        (Some(current), _) => current,
        (None, Some(initial)) => decode_initial(initial)?,
        (None, None) => return Ok(false),
    };
    let claimed = match fields.iter_mut().rfind(|(key, _)| key == "structures") {
        Some((_, structures)) => crate::chunk_nbt::claim_structure_start(structures, name),
        None => false,
    };
    if claimed {
        let mut bytes = Vec::new();
        mc_bamboo_nbt::write_named(
            &root_name,
            &mc_bamboo_nbt::Tag::Compound(fields),
            &mut bytes,
        );
        let compressed = cache
            .codecs
            .submit(Job::Compress(bytes, dir.region_compression()), 1)?
            .finish()?;
        cache
            .file(dir, 0, pos)
            .map_err(|error| error.to_string())?
            .write_compressed(pos, Some(&compressed), unix_seconds())
            .map_err(|error| error.to_string())?;
    }
    Ok(claimed)
}

/// 读实体或 POI 那一格；读坏了记一条 warn，当成这一格不存在。
/// Read the entity or POI cell; a bad read is logged and treated as absent.
fn finish_side_cell(cell: PendingCell, what: &str, pos: ChunkPos) -> Result<Option<Vec<u8>>, ()> {
    finish_cell(cell).map_err(|error| {
        tracing::warn!(
            x = pos.x,
            z = pos.z,
            %error,
            "could not read chunk {what} data; loading the chunk without it"
        );
    })
}

/// 写 `region/`、`entities/` 和 `poi/` 里压好的几份（[`Prepared::Skip`] 的不碰），
/// 返回失败的 `(路径, 原因)`。
/// Write the prepared `region/`, `entities/` and `poi/` files (skipping
/// [`Prepared::Skip`]); return `(path, reason)` failures.
fn write_one(
    cache: &mut Cache,
    dir: &WorldDir,
    pos: ChunkPos,
    cells: &[Prepared; 3],
    timestamp: i32,
) -> Vec<(String, String)> {
    let mut failures = Vec::new();
    for (index, cell) in cells.iter().enumerate() {
        let kind = index as u8;
        let directory = kind_dir(dir, cache.dim, kind);
        let path = directory.join(RegionPos::of(pos).file_name());
        let data = match cell {
            Prepared::Skip => continue,
            Prepared::Delete => None,
            Prepared::Data(bytes) => Some(bytes.as_slice()),
            Prepared::Failed(error) => {
                failures.push((path.display().to_string(), error.clone()));
                continue;
            }
        };
        match cache.file(dir, kind, pos) {
            Ok(region) => {
                if let Err(error) = region.write_compressed(pos, data, timestamp) {
                    failures.push((path.display().to_string(), error.to_string()));
                }
            }
            Err(error) => {
                failures.push((path.display().to_string(), error.to_string()));
            }
        }
    }
    failures
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    pub(in crate::chunk_io) struct TempDir(pub(in crate::chunk_io) std::path::PathBuf);

    impl TempDir {
        pub(in crate::chunk_io) fn new(tag: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("bamboo-chunk-io-{tag}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn collect(io: &ChunkIo) -> Vec<Reply> {
        let mut out = Vec::new();
        while let Some(reply) = io.try_recv() {
            out.push(reply);
        }
        out
    }

    /// 区域文件的错误只剩文字，句柄用完要从标准库写的错误号里认出来。
    /// Region-file errors are text only; handle exhaustion is told by the OS code.
    #[cfg(unix)]
    #[test]
    fn running_out_of_file_handles_is_recognized() {
        use crate::anvil::AnvilError;
        for code in [libc::EMFILE, libc::ENFILE] {
            let error = AnvilError::Io(io::Error::from_raw_os_error(code).to_string());
            assert!(out_of_handles(&error.to_string()), "{error}");
        }
        for code in [libc::ENOENT, libc::ENOSPC, libc::EIO] {
            let error = AnvilError::Io(io::Error::from_raw_os_error(code).to_string());
            assert!(!out_of_handles(&error.to_string()), "{error}");
        }
    }

    #[test]
    fn protected_cell_rejects_queued_and_shutdown_writes() {
        let tmp = TempDir::new("protected-cell");
        let dir = WorldDir::new(&tmp.0);
        let io = ChunkIo::open(&dir).unwrap();
        let pos = ChunkPos::new(32031, 32031);
        let other = ChunkPos::new(0, 0);
        let initial = Some(vec![1, 2, 3]);
        io.submit_write_with_poi(pos, 1, initial.clone(), initial.clone(), initial.clone());
        io.flush().unwrap();
        let paths = [
            dir.region_dir(DimId::Overworld),
            dir.entities_dir(DimId::Overworld),
            dir.poi_dir(DimId::Overworld),
        ]
        .map(|dir| dir.join(RegionPos::of(pos).file_name()));
        let before = paths.each_ref().map(|path| fs::read(path).unwrap());
        let (ready, resume) = io.pause_for_test();
        ready.recv().unwrap();
        io.submit_write_with_poi(pos, 2, None, None, None);
        assert_eq!(io.protect_chunk(pos), paths[0]);
        resume.send(()).unwrap();
        io.flush().unwrap();
        assert!(collect(&io).contains(&Reply::Protected { pos, seq: 2 }));
        assert!(
            !io.claim_saved_structure(pos, "minecraft:trial_chambers".into())
                .recv()
                .unwrap()
                .unwrap()
        );
        io.submit_write_with_poi(pos, 3, Some(vec![9]), Some(vec![9]), Some(vec![9]));
        io.submit_write(other, 4, initial.clone(), None);
        io.flush().unwrap();
        io.submit_read(other, 5, 0);
        io.flush().unwrap();
        assert!(collect(&io).iter().any(
            |r| matches!(r, Reply::Read { pos, chunk, .. } if *pos == other && *chunk == initial)
        ));
        drop(io);
        assert_eq!(paths.map(|path| fs::read(path).unwrap()), before);
    }

    #[test]
    fn missing_external_chunk_returns_an_empty_reply_without_a_read_failure() {
        let tmp = TempDir::new("external-absent");
        let dir = WorldDir::new(&tmp.0);
        dir.create_layout().unwrap();
        let pos = ChunkPos::new(5, 6);
        let region = dir.region_dir(DimId::Overworld);
        {
            let mut file =
                open_region(&region, RegionPos::of(pos), RegionCompression::None).unwrap();
            file.write(pos, Some(&vec![7; 1 << 20]), 1).unwrap();
        }
        fs::remove_file(region.join("c.5.6.mcc")).unwrap();
        let mut io = ChunkIo::open(&dir).unwrap();
        assert!(io.has_chunk(pos));
        io.submit_read(pos, 1, 0);
        io.flush().unwrap();
        let replies = collect(&io);
        assert!(
            matches!(replies.as_slice(), [Reply::Read {pos: at, chunk: None, error: None, ..}] if *at == pos),
            "{replies:?}"
        );
        io.close();
    }

    /// 外置大区块（`.mcc`）在启动扫描里必须被认出来：官方 `RegionFile.hasChunk`
    /// 只看 `.mca` 的 offset 表，外置区块的表项非零、数据在 `.mcc` 里。
    #[test]
    fn startup_scan_recognizes_external_mcc_chunks() {
        use crate::anvil::open_region;

        let tmp = TempDir::new("scan-external");
        let dir = WorldDir::new(&tmp.0);
        dir.create_layout().unwrap();
        let pos = ChunkPos::new(5, 6);
        // 造一个超过 1 MiB 的区块，RegionFile::write 会走外置文件。
        let mut data = Vec::new();
        let mut state = 0x1234_5678_u64;
        for _ in 0..300 {
            for _ in 0..4096 {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                data.push((state >> 24) as u8);
            }
        }
        {
            let mut region = open_region(
                dir.region_dir(DimId::Overworld),
                crate::anvil::RegionPos::of(pos),
                RegionCompression::Zlib,
            )
            .unwrap();
            region.write(pos, Some(&data), 1).unwrap();
            region.sync().unwrap();
            assert!(region.has_chunk(pos));
        }
        assert!(
            dir.region_dir(DimId::Overworld).join("c.5.6.mcc").exists(),
            "确实写出了外置文件"
        );
        let known = scan_existing_chunks(&dir.region_dir(DimId::Overworld));
        assert!(known.contains(&pos), "启动扫描必须认出 .mcc 外置区块");
        // 真的能读回来。
        let mut io = ChunkIo::open(&dir).unwrap();
        assert!(io.has_chunk(pos));
        io.submit_read(pos, 1, 0);
        let _ = io.flush();
        let replies = collect(&io);
        assert!(
            replies
                .iter()
                .any(|r| matches!(r, Reply::Read { pos: at, chunk: Some(_), .. } if *at == pos)),
            "外置区块的 NBT 能读回来：{replies:?}"
        );
        io.close();
    }

    #[test]
    fn a_write_can_be_read_back_and_missing_chunks_are_none() {
        let tmp = TempDir::new("roundtrip");
        let dir = WorldDir::new(&tmp.0);
        dir.create_layout().unwrap();
        let mut io = ChunkIo::open(&dir).unwrap();
        let pos = ChunkPos::new(3, -2);

        io.submit_write(
            pos,
            1,
            Some(b"chunk-nbt".to_vec()),
            Some(b"entity-nbt".to_vec()),
        );
        io.flush().unwrap();
        collect(&io); // 丢掉 Written 回执

        io.submit_read(pos, 42, 7);
        io.flush().unwrap();
        let replies = collect(&io);
        assert_eq!(
            replies,
            vec![Reply::Read {
                pos,
                task_id: 42,
                generation: 7,
                chunk: Some(b"chunk-nbt".to_vec()),
                entities: Some(b"entity-nbt".to_vec()),
                poi: None,
                error: None,
            }]
        );

        io.submit_read(ChunkPos::new(20, 20), 43, 1);
        io.flush().unwrap();
        let replies = collect(&io);
        assert!(matches!(
            replies.as_slice(),
            [Reply::Read { chunk: None, .. }]
        ));
        io.close();
    }

    /// 这一格在区域文件里的压缩 ID（数据头第 5 个字节）。
    /// The compression id of one cell in a region file (the fifth byte of its header).
    fn cell_compression(file: &Path, pos: ChunkPos) -> u8 {
        let bytes = fs::read(file).unwrap();
        let index = (pos.x.rem_euclid(32) + pos.z.rem_euclid(32) * 32) as usize;
        let offset = u32::from_be_bytes(bytes[index * 4..index * 4 + 4].try_into().unwrap());
        let sector = (offset >> 8) as usize;
        assert!(sector >= 2, "the cell exists");
        bytes[sector * 4096 + 4]
    }

    /// `region-file-compression`：区块、实体两份都按目录上设的压缩写（`none` 是 3，默认
    /// `deflate` 是 2），读回来不受影响。
    ///
    /// `region-file-compression`: both the chunk and the entity file are written with the
    /// compression set on the directory (`none` is 3, the default `deflate` is 2) and read
    /// back unchanged.
    #[test]
    fn writes_use_the_configured_region_compression() {
        for (compression, id) in [(RegionCompression::None, 3), (RegionCompression::Zlib, 2)] {
            let tmp = TempDir::new("compression");
            let mut dir = WorldDir::new(&tmp.0);
            dir.set_region_compression(compression);
            dir.create_layout().unwrap();
            let mut io = ChunkIo::open(&dir).unwrap();
            // 两条以上的写走并行压缩那一支。
            // More than one write takes the parallel compression branch.
            let positions = [ChunkPos::new(1, 2), ChunkPos::new(-3, 4)];
            for pos in positions {
                io.submit_write(
                    pos,
                    1,
                    Some(b"chunk-nbt".to_vec()),
                    Some(b"entity".to_vec()),
                );
            }
            io.flush().unwrap();
            collect(&io);
            for pos in positions {
                let name = RegionPos::of(pos).file_name();
                let chunk = dir.region_dir(DimId::Overworld).join(&name);
                let entities = dir.entities_dir(DimId::Overworld).join(&name);
                assert_eq!(cell_compression(&chunk, pos), id);
                assert_eq!(cell_compression(&entities, pos), id);
                io.submit_read(pos, 1, 1);
            }
            io.flush().unwrap();
            let chunks: Vec<_> = collect(&io)
                .into_iter()
                .filter_map(|reply| match reply {
                    Reply::Read { chunk, .. } => chunk,
                    _ => None,
                })
                .collect();
            assert_eq!(chunks, [b"chunk-nbt".to_vec(), b"chunk-nbt".to_vec()]);
            io.close();
        }
    }

    /// 每个维度一条 IO 线程，各读写自己的 `dimensions/minecraft/<维度>/` 目录：下界的写
    /// 落在 `the_nether/region` 和 `the_nether/entities`，主世界那条线程看不见它，同一个
    /// 坐标两边互不干扰（多维度设计稿第 4 节）。
    ///
    /// One IO thread per dimension, each on its own `dimensions/minecraft/<dim>/`
    /// directories: the nether's write lands in `the_nether/region` and
    /// `the_nether/entities`, the overworld thread cannot see it, and the same
    /// position stays independent on both sides (dimension design section 4).
    #[test]
    fn each_dimension_reads_and_writes_its_own_directories() {
        let tmp = TempDir::new("per-dimension");
        let dir = WorldDir::new(&tmp.0);
        dir.create_layout().unwrap();
        let pos = ChunkPos::new(-1, 2);
        let mut nether = ChunkIo::open_in(&dir, DimId::Nether).unwrap();
        let mut overworld = ChunkIo::open(&dir).unwrap();
        for kind in ["region", "entities", "poi"] {
            assert!(
                tmp.0
                    .join("dimensions/minecraft/the_nether")
                    .join(kind)
                    .is_dir(),
                "打开时建好下界的 {kind}/"
            );
        }
        nether.submit_write(pos, 1, Some(b"nether".to_vec()), Some(b"ghast".to_vec()));
        nether.flush().unwrap();
        collect(&nether);
        let file = RegionPos::of(pos).file_name();
        assert!(dir.region_dir(DimId::Nether).join(&file).exists());
        assert!(dir.entities_dir(DimId::Nether).join(&file).exists());
        assert!(
            !dir.region_dir(DimId::Overworld).join(&file).exists(),
            "下界的写不落进主世界的目录"
        );
        assert!(nether.has_chunk(pos));
        assert!(!overworld.has_chunk(pos), "主世界那条线程看不见下界的区块");
        overworld.submit_read(pos, 1, 0);
        overworld.flush().unwrap();
        assert!(matches!(
            collect(&overworld).as_slice(),
            [Reply::Read { chunk: None, .. }]
        ));
        nether.submit_read(pos, 2, 0);
        nether.flush().unwrap();
        assert!(matches!(
            collect(&nether).as_slice(),
            [Reply::Read { chunk: Some(chunk), entities: Some(entities), .. }]
                if chunk == b"nether" && entities == b"ghast"
        ));
        // 重新打开时只扫自己维度的区域文件。
        // Reopening scans only its own dimension's region files.
        nether.close();
        overworld.close();
        assert!(
            ChunkIo::open_in(&dir, DimId::Nether)
                .unwrap()
                .has_chunk(pos)
        );
        assert!(!ChunkIo::open_in(&dir, DimId::End).unwrap().has_chunk(pos));
    }

    /// 把某个区域文件里一格的压缩 ID 改成 lz4（4），这一格从此读不出来。
    /// Rewrite one cell's compression id to lz4 (4) so it can no longer be read.
    fn break_cell(file: &Path, pos: ChunkPos) {
        let mut bytes = fs::read(file).unwrap();
        let index = (pos.x.rem_euclid(32) + pos.z.rem_euclid(32) * 32) as usize;
        let offset = u32::from_be_bytes(bytes[index * 4..index * 4 + 4].try_into().unwrap());
        let sector = (offset >> 8) as usize;
        assert!(sector >= 2, "the cell exists");
        bytes[sector * 4096 + 4] = 4;
        fs::write(file, bytes).unwrap();
    }

    /// 官方 `EntityStorage.loadEntities` / `SectionStorage` 读坏了只报告、当成空，
    /// 区块本体（`ChunkMap` 那一份）不受影响。实体或 POI 那一格坏了，方块数据
    /// 必须照常交回，不能把整个区块当成读坏、重新生成盖掉玩家的建筑。
    ///
    /// Official `EntityStorage.loadEntities` / `SectionStorage` report a bad read
    /// and continue with nothing; the chunk itself is unaffected. A broken entity
    /// or POI cell must still return the block data instead of failing the whole
    /// read, which would regenerate the chunk over the player's builds.
    #[test]
    fn a_broken_entity_or_poi_cell_does_not_hide_the_chunk() {
        let tmp = TempDir::new("side-file-broken");
        let dir = WorldDir::new(&tmp.0);
        dir.create_layout().unwrap();
        let entity_broken = ChunkPos::new(1, 2);
        let poi_broken = ChunkPos::new(2, 2);
        {
            let mut io = ChunkIo::open(&dir).unwrap();
            for pos in [entity_broken, poi_broken] {
                io.submit_write_with_poi(
                    pos,
                    1,
                    Some(b"chunk-nbt".to_vec()),
                    Some(b"entity-nbt".to_vec()),
                    Some(b"poi-nbt".to_vec()),
                );
            }
            io.flush().unwrap();
            io.close();
        }
        break_cell(
            &dir.entities_dir(DimId::Overworld).join("r.0.0.mca"),
            entity_broken,
        );
        break_cell(&dir.poi_dir(DimId::Overworld).join("r.0.0.mca"), poi_broken);

        let mut io = ChunkIo::open(&dir).unwrap();
        io.submit_read(entity_broken, 1, 0);
        io.submit_read(poi_broken, 2, 0);
        io.flush().unwrap();
        let replies = collect(&io);
        assert_eq!(
            replies,
            vec![
                Reply::Read {
                    pos: entity_broken,
                    task_id: 1,
                    generation: 0,
                    chunk: Some(b"chunk-nbt".to_vec()),
                    entities: None,
                    poi: Some(b"poi-nbt".to_vec()),
                    error: None,
                },
                Reply::Read {
                    pos: poi_broken,
                    task_id: 2,
                    generation: 0,
                    chunk: Some(b"chunk-nbt".to_vec()),
                    entities: Some(b"entity-nbt".to_vec()),
                    poi: None,
                    error: None,
                },
            ]
        );
        io.close();
    }

    /// 读不出来的数据马上会被新内容盖掉，盖之前整个区域文件要原样留一份；同一个文件只留一次，
    /// 读得出来的不留。解压得开、内容读不懂的由世界那边叫一声。
    ///
    /// Data that cannot be read is about to be replaced, so its whole region file is kept as it was
    /// first: once per file, and never for one that reads fine. What inflates but makes no sense is
    /// kept when the world asks.
    #[test]
    fn a_region_file_is_kept_before_its_unreadable_data_is_replaced() {
        let tmp = TempDir::new("kept-aside");
        let dir = WorldDir::new(&tmp.0);
        dir.create_layout().unwrap();
        let home = DimId::Overworld;
        let (broken, also_broken) = (ChunkPos::new(1, 2), ChunkPos::new(5, 6));
        let (fine, nonsense) = (ChunkPos::new(40, 2), ChunkPos::new(-1, -1));
        let mut io = ChunkIo::open(&dir).unwrap();
        for pos in [broken, also_broken, fine, nonsense] {
            io.submit_write(pos, 1, Some(b"chunk".to_vec()), Some(b"mobs".to_vec()));
        }
        io.close();
        let region = dir.region_dir(home).join("r.0.0.mca");
        break_cell(&region, broken);
        break_cell(&region, also_broken);
        break_cell(&dir.entities_dir(home).join("r.0.0.mca"), broken);
        let same = |kept: Vec<(String, Vec<u8>)>, expected: &[(&str, &[u8])]| {
            let names = |all: &mut dyn Iterator<Item = String>| all.collect::<Vec<_>>();
            assert_eq!(
                names(&mut kept.iter().map(|(name, _)| name.clone())),
                names(&mut expected.iter().map(|(name, _)| (*name).to_owned()))
            );
            for ((name, bytes), (_, original)) in kept.iter().zip(expected) {
                assert_eq!(bytes.len(), original.len(), "{name}");
                let differs = bytes.iter().zip(*original).position(|(a, b)| a != b);
                assert_eq!(differs, None, "{name}");
            }
        };
        let kept = |folder: PathBuf| -> Vec<(String, Vec<u8>)> {
            let mut files: Vec<_> = fs::read_dir(folder)
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .filter(|path| path.to_string_lossy().contains("_corrupted_"))
                .map(|path| {
                    let name = path.file_name().unwrap().to_string_lossy().into_owned();
                    assert_eq!(RegionPos::from_file_name(&name), None, "{name}");
                    let (start, _) = name.split_once("_corrupted_").unwrap();
                    (start.to_owned(), fs::read(&path).unwrap())
                })
                .collect();
            files.sort();
            files
        };
        let before = fs::read(&region).unwrap();
        let mobs = fs::read(dir.entities_dir(home).join("r.0.0.mca")).unwrap();
        let odd = fs::read(dir.region_dir(home).join("r.-1.-1.mca")).unwrap();

        let mut io = ChunkIo::open(&dir).unwrap();
        for pos in [broken, also_broken, fine, nonsense] {
            io.submit_read(pos, 1, 0);
        }
        // 世界要等读完才会写同一个区块。 / The world only writes a chunk once its read is back.
        io.flush().unwrap();
        io.keep_aside(nonsense, ChunkPart::Region);
        for pos in [broken, also_broken, nonsense] {
            io.submit_write(pos, 2, Some(b"anew".to_vec()), None);
        }
        io.close();
        assert_ne!(fs::read(&region).unwrap(), before);
        same(
            kept(dir.region_dir(home)),
            &[("r.-1.-1", &odd), ("r.0.0", &before)],
        );
        same(kept(dir.entities_dir(home)), &[("r.0.0", &mobs)]);
        same(kept(dir.poi_dir(home)), &[]);
    }

    fn copies(folder: PathBuf) -> Vec<PathBuf> {
        fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.to_string_lossy().contains("_corrupted_"))
            .collect()
    }

    /// 留副本排在写之前；后面来的读把同一区块的写提前时，留副本要跟着提前，不然抄到的是新内容。
    ///
    /// The copy is queued ahead of a write. When a later read pulls that chunk's write forward the
    /// copy must come along, or it would hold the new contents.
    #[test]
    fn a_read_does_not_carry_the_write_past_the_copy() {
        let tmp = TempDir::new("kept-order");
        let dir = WorldDir::new(&tmp.0);
        let pos = ChunkPos::new(1, 2);
        let folder = dir.entities_dir(DimId::Overworld);
        let mut io = ChunkIo::open(&dir).unwrap();
        io.submit_write(pos, 1, None, Some(b"the old mobs".to_vec()));
        io.flush().unwrap();
        let before = fs::read(folder.join("r.0.0.mca")).unwrap();
        let (ready, resume) = io.pause_for_test();
        ready.recv().unwrap();
        io.keep_aside(pos, ChunkPart::Entities);
        io.submit_write(pos, 2, None, Some(b"none left".to_vec()));
        io.submit_read(pos, 1, 0);
        resume.send(()).unwrap();
        io.close();
        let kept = copies(folder);
        assert_eq!(kept.len(), 1);
        assert!(fs::read(&kept[0]).unwrap() == before);
        assert!(copies(dir.region_dir(DimId::Overworld)).is_empty());
    }

    /// 断电后变短的文件：指到外面的表项和只剩 0 的扇区都要留副本，抄下来的还是原来的头。
    ///
    /// A file cut short by a power failure: both entries outside it and sectors left blank are
    /// kept, with the original header in the copy.
    #[test]
    fn a_region_file_cut_short_is_kept_with_its_header() {
        let tmp = TempDir::new("cut-short");
        let dir = WorldDir::new(&tmp.0);
        let folder = dir.region_dir(DimId::Overworld);
        let path = folder.join("r.0.0.mca");
        let [blank, outside] = [ChunkPos::new(0, 0), ChunkPos::new(1, 0)];
        for lost in [outside, blank] {
            let _ = fs::remove_dir_all(&tmp.0);
            let mut io = ChunkIo::open(&dir).unwrap();
            for pos in [blank, outside] {
                io.submit_write(pos, 1, Some(vec![7; 64]), None);
                io.flush().unwrap();
            }
            io.close();
            let mut bytes = fs::read(&path).unwrap();
            if lost == outside {
                bytes.truncate(8192 + 4096 - 100);
            } else {
                bytes[8192..8192 + 4096].fill(0);
            }
            fs::write(&path, &bytes).unwrap();
            let mut io = ChunkIo::open(&dir).unwrap();
            io.submit_read(lost, 1, 0);
            io.flush().unwrap();
            let replies = collect(&io);
            assert!(
                matches!(&replies[..], [Reply::Read { chunk: None, error, .. }] if error.is_some() == (lost == blank)),
                "{replies:?}"
            );
            io.submit_write(lost, 2, Some(b"anew".to_vec()), None);
            io.close();
            let kept = copies(folder.clone());
            assert_eq!(kept.len(), 1, "{lost:?}");
            assert!(fs::read(&kept[0]).unwrap() == bytes, "{lost:?}");
        }
    }

    /// 坏格子没人重写时，每次开服不再抄一遍；抄失败的（目录写不了）恢复以后还会再试。
    ///
    /// A bad cell nobody rewrites is not copied again on every start, and a copy that failed
    /// (the folder was not writable) is tried again once possible.
    #[test]
    fn a_copy_is_kept_once_and_a_failed_one_is_tried_again() {
        let tmp = TempDir::new("kept-once");
        let dir = WorldDir::new(&tmp.0);
        let folder = dir.entities_dir(DimId::Overworld);
        let all = [ChunkPos::new(1, 2), ChunkPos::new(5, 6)];
        let mut io = ChunkIo::open(&dir).unwrap();
        for pos in all {
            io.submit_write(pos, 1, Some(b"chunk".to_vec()), Some(b"mobs".to_vec()));
        }
        io.close();
        for pos in all {
            break_cell(&folder.join("r.0.0.mca"), pos);
        }
        let read = |io: &ChunkIo, pos| {
            io.submit_read(pos, 1, 0);
            io.flush().unwrap();
        };
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let allow = |mode| {
                fs::set_permissions(&folder, fs::Permissions::from_mode(mode)).unwrap();
            };
            let mut io = ChunkIo::open(&dir).unwrap();
            allow(0o555);
            read(&io, all[0]);
            allow(0o755);
            assert!(copies(folder.clone()).is_empty());
            read(&io, all[1]);
            assert_eq!(copies(folder.clone()).len(), 1);
            io.close();
        }
        for _ in 0..2 {
            let mut io = ChunkIo::open(&dir).unwrap();
            read(&io, all[0]);
            io.close();
        }
        assert_eq!(copies(folder).len(), 1);
    }

    /// 官方读区块不设大小上限。塞满成书的仓库区块超过 16 MiB 也要读得回来，不能当成没有。
    ///
    /// Vanilla reads chunks of any size. A storage chunk full of written books past 16 MiB must
    /// come back too instead of counting as missing.
    #[test]
    fn a_chunk_larger_than_sixteen_mebibytes_comes_back() {
        let tmp = TempDir::new("huge");
        let dir = WorldDir::new(&tmp.0);
        dir.create_layout().unwrap();
        let pos = ChunkPos::new(3, 3);
        let huge = vec![7; (16 << 20) + 4096];
        let mut io = ChunkIo::open(&dir).unwrap();
        io.submit_write(pos, 1, Some(huge.clone()), None);
        io.close();
        let mut io = ChunkIo::open(&dir).unwrap();
        io.submit_read(pos, 1, 0);
        io.flush().unwrap();
        let replies = collect(&io);
        assert!(
            matches!(&replies[..], [Reply::Read { chunk: Some(bytes), error: None, .. }] if *bytes == huge)
        );
        io.close();
    }

    #[test]
    fn chunks_survive_reopening_the_io_thread() {
        let tmp = TempDir::new("reopen");
        let dir = WorldDir::new(&tmp.0);
        dir.create_layout().unwrap();
        let pos = ChunkPos::new(1, 1);
        {
            let mut io = ChunkIo::open(&dir).unwrap();
            io.submit_write(pos, 1, Some(b"persisted".to_vec()), None);
            io.flush().unwrap();
            io.close();
        }
        let mut reopened = ChunkIo::open(&dir).unwrap();
        reopened.submit_read(pos, 9, 2);
        reopened.flush().unwrap();
        let replies = collect(&reopened);
        assert!(matches!(
            replies.as_slice(),
            [Reply::Read { chunk: Some(bytes), .. }] if bytes == b"persisted"
        ));
        // 读取一个从没写过的区域不该凭空创建空的 .mca 文件。
        let untouched = ChunkPos::new(40, 40);
        reopened.submit_read(untouched, 10, 3);
        reopened.flush().unwrap();
        let _ = collect(&reopened);
        assert!(
            !dir.region_dir(DimId::Overworld)
                .join(RegionPos::of(untouched).file_name())
                .exists()
        );
        reopened.close();
    }

    /// 读优先：排在一串写后面的读先读；但同一区块排在前面的写先落盘，读到的是新快照。
    /// Reads go first: a read queued behind a run of writes is served before
    /// them, but writes to its own chunk queued earlier land first, so it sees
    /// the new snapshot.
    #[test]
    fn reads_go_ahead_of_queued_writes_but_after_their_own_chunk() {
        let tmp = TempDir::new("read-first");
        let dir = WorldDir::new(&tmp.0);
        dir.create_layout().unwrap();
        let mut io = ChunkIo::open(&dir).unwrap();
        let target = ChunkPos::new(5, 5);
        io.submit_write(target, 1, Some(b"old".to_vec()), None);
        io.flush().unwrap();
        let _ = collect(&io);
        let (ready, release) = io.pause_for_test();
        ready.recv_timeout(Duration::from_secs(30)).unwrap();
        for index in 0..40_u64 {
            let pos = ChunkPos::new(40 + index as i32, 0);
            io.submit_write(pos, 100 + index, Some(vec![index as u8; 4096]), None);
        }
        io.submit_write(target, 2, Some(b"new".to_vec()), None);
        io.submit_read(target, 7, 0);
        release.send(()).unwrap();
        io.flush().unwrap();
        let replies = collect(&io);
        let read_at = replies
            .iter()
            .position(|reply| matches!(reply, Reply::Read { task_id: 7, .. }))
            .expect("读回执");
        let first_other_write = replies
            .iter()
            .position(|reply| matches!(reply, Reply::Written { pos, .. } if *pos != target))
            .expect("别的写回执");
        assert!(read_at < first_other_write, "读排在别的写前面：{replies:?}");
        assert!(matches!(
            &replies[read_at],
            Reply::Read { chunk: Some(bytes), .. } if bytes == b"new"
        ));
        assert_eq!(
            replies
                .iter()
                .filter(|reply| matches!(reply, Reply::Written { .. }))
                .count(),
            41,
            "写一条不少"
        );
        io.close();
    }

    #[test]
    fn helper_streams_match_file_bytes_and_read_replies_stay_ordered() {
        let tmp = TempDir::new("codec-order");
        let dir = WorldDir::new(&tmp.0);
        dir.create_layout().unwrap();
        let mut io = ChunkIo::open(&dir).unwrap();
        let pos = ChunkPos::new(1, 1);
        let data = vec![37; 1 << 19];
        let reference = tmp.0.join("reference");
        fs::create_dir_all(&reference).unwrap();
        let region = RegionPos::of(pos);
        let mut file = open_region(&reference, region, dir.region_compression()).unwrap();
        file.write(pos, Some(&data), 12345).unwrap();
        file.sync().unwrap();
        assert!(io.send_request(Request::Write {
            pos,
            seq: 1,
            cells: [
                CellWrite::Write(data.clone()),
                CellWrite::Keep,
                CellWrite::Keep
            ],
            timestamp: 12345,
        }));
        io.flush().unwrap();
        assert_eq!(
            fs::read(reference.join(region.file_name())).unwrap(),
            fs::read(dir.region_dir(DimId::Overworld).join(region.file_name())).unwrap()
        );
        let _ = collect(&io);
        let (ready, release) = io.pause_for_test();
        ready.recv_timeout(Duration::from_secs(30)).unwrap();
        for task in 0..12 {
            let at = if task % 3 == 0 {
                pos
            } else {
                ChunkPos::new(2, 1)
            };
            io.submit_read(at, task, task + 10);
        }
        let barrier = io.submit_barrier();
        release.send(()).unwrap();
        io.flush().unwrap();
        let mut replies = collect(&io).into_iter();
        for task in 0..12 {
            let Some(Reply::Read {
                task_id,
                generation,
                chunk,
                error: None,
                ..
            }) = replies.next()
            else {
                panic!("missing read {task}");
            };
            assert_eq!((task_id, generation), (task, task + 10));
            assert_eq!(chunk.as_ref(), (task % 3 == 0).then_some(&data));
        }
        assert!(matches!(replies.next(), Some(Reply::Flushed { seq, ok: true }) if seq == barrier));
        assert_eq!(io.in_flight_requests(), 0);
        io.close();
    }

    /// 读盘延迟：先在一个区域里写满 1024 个区块，量逐个读的回执延迟；再在后面压一批
    /// 写（另一个区域）的同时量读，看读会不会被排在写后面。报 p50 / p95 / p99 和写吞吐。
    ///
    /// ```text
    /// cargo test --release -p mc-bamboo-storage chunk_read_latency_under_writes -- --ignored --nocapture
    /// ```
    ///
    /// Read latency: fill one region with 1024 chunks, time each read's reply
    /// alone, then again while a burst of writes (another region) is queued,
    /// to see whether reads wait behind writes. Reports p50 / p95 / p99 and
    /// the write throughput.
    #[test]
    #[ignore = "基准，用 release 手动跑"]
    fn chunk_read_latency_under_writes() {
        measure_read_latency(false);
    }

    /// 相同读写，先生成写入载荷，避免测到构造测试数据的时间。
    /// Prebuild the same payloads to exclude fixture generation from read latency.
    #[test]
    #[ignore = "基准，用 release 手动跑"]
    fn chunk_read_latency_prebuilt_writes() {
        measure_read_latency(true);
    }

    fn measure_read_latency(prebuild: bool) {
        let writes = std::env::var("BENCH_WRITES")
            .ok()
            .and_then(|raw| raw.parse().ok())
            .unwrap_or(600_u64);
        let tmp = TempDir::new(if prebuild {
            "read-prebuilt"
        } else {
            "read-latency"
        });
        let dir = WorldDir::new(&tmp.0);
        dir.create_layout().unwrap();
        // 约 60 KB、压缩到两成左右的「区块」。
        let payload = |salt: u64| -> Vec<u8> {
            let mut state = salt.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
            (0..60_000)
                .map(|i| {
                    if i % 5 == 0 {
                        state ^= state << 13;
                        state ^= state >> 7;
                        state ^= state << 17;
                        (state >> 24) as u8
                    } else {
                        (i % 61) as u8
                    }
                })
                .collect()
        };
        let mut io = ChunkIo::open(&dir).unwrap();
        for index in 0..1024_u64 {
            let pos = ChunkPos::new((index % 32) as i32, (index / 32) as i32);
            io.submit_write_with_poi(pos, index + 1, Some(payload(index)), None, None);
        }
        io.flush().unwrap();
        let _ = collect(&io);
        let wait_read = |io: &ChunkIo, task: u64| {
            loop {
                if let Some(Reply::Read { task_id, .. }) = io.try_recv()
                    && task_id == task
                {
                    return;
                }
                std::thread::yield_now();
            }
        };
        let percentiles = |mut samples: Vec<f64>| {
            samples.sort_by(f64::total_cmp);
            let at = |q: f64| samples[((samples.len() - 1) as f64 * q).round() as usize];
            (at(0.5), at(0.95), at(0.99))
        };
        let mut quiet = Vec::new();
        for task in 0..200_u64 {
            let pos = ChunkPos::new((task * 7 % 32) as i32, (task * 13 % 32) as i32);
            let started = Instant::now();
            io.submit_read(pos, task, 0);
            wait_read(&io, task);
            quiet.push(started.elapsed().as_secs_f64() * 1e3);
        }
        // 写和读交错着一口气排进去（每 3 条写后面跟 1 条读），再收回执：读的延迟是
        // 回执到达减去排进去的时刻，量的是「读排在一串写后面要等多久」。
        // Writes and reads are queued in one go (one read after every three
        // writes), then the replies are collected: a read's latency is its
        // reply time minus its submit time, i.e. how long it waits behind writes.
        let mut ready: VecDeque<_> = (0..if prebuild { writes } else { 0 })
            .map(|index| payload(index + 5000))
            .collect();
        let started = Instant::now();
        let mut submitted = HashMap::new();
        for index in 0..writes {
            let pos = ChunkPos::new(64 + (index % 32) as i32, (index / 32 % 32) as i32);
            io.submit_write_with_poi(
                pos,
                10_000 + index,
                Some(ready.pop_front().unwrap_or_else(|| payload(index + 5000))),
                None,
                None,
            );
            if index % 3 == 2 {
                let task = 1000 + index;
                let pos = ChunkPos::new((task * 7 % 32) as i32, (task * 13 % 32) as i32);
                io.submit_read(pos, task, 0);
                submitted.insert(task, started.elapsed().as_secs_f64());
            }
        }
        let barrier = io.submit_barrier();
        let mut loaded = Vec::new();
        let mut writes_done = None;
        while writes_done.is_none() || loaded.len() < submitted.len() {
            match io.try_recv() {
                Some(Reply::Read { task_id, .. }) => {
                    if let Some(at) = submitted.get(&task_id) {
                        loaded.push((started.elapsed().as_secs_f64() - at) * 1e3);
                    }
                }
                Some(Reply::Flushed { seq, .. }) if seq == barrier => {
                    writes_done = Some(started.elapsed().as_secs_f64());
                }
                _ => std::thread::yield_now(),
            }
        }
        let write_secs = writes_done.expect("栅栏到了");
        let loaded_max = loaded.iter().copied().fold(0.0_f64, f64::max);
        let (q50, q95, q99) = percentiles(quiet);
        let (l50, l95, l99) = percentiles(loaded);
        println!(
            "read ms quiet p50 {q50:.3} p95 {q95:.3} p99 {q99:.3}; among {writes} writes \
             p50 {l50:.3} p95 {l95:.3} p99 {l99:.3} max {loaded_max:.3}; writes done in \
             {write_secs:.3} s ({:.0}/s)",
            writes as f64 / write_secs
        );
        io.close();
    }

    /// 只写实体的较新快照只顶掉较旧快照里的实体那一份：同一批里的整柱旧快照照样写
    /// 方块和 POI；反过来较新的整柱快照把较旧的只写实体快照整条顶掉。不动的那一份
    /// 盘上保持原样，回执里 `present` 为 `None`。
    ///
    /// A newer entity-only snapshot supersedes only the entity file of an
    /// older one: an older full snapshot in the same batch still writes its
    /// blocks and POI. A newer full snapshot supersedes an older entity-only
    /// one entirely. Kept files stay as they are; the ack's `present` is `None`.
    #[test]
    fn per_file_writes_supersede_only_the_files_they_touch() {
        let tmp = TempDir::new("per-file");
        let dir = WorldDir::new(&tmp.0);
        dir.create_layout().unwrap();
        let pos = ChunkPos::new(3, -2);
        let read_back = |io: &ChunkIo, task: u64| {
            io.submit_read(pos, task, 0);
            io.flush().unwrap();
            collect(io)
                .into_iter()
                .find_map(|reply| match reply {
                    Reply::Read {
                        chunk,
                        entities,
                        poi,
                        ..
                    } => Some((chunk, entities, poi)),
                    _ => None,
                })
                .expect("读回执")
        };
        let mut io = ChunkIo::open(&dir).unwrap();
        // 同一批：较旧的整柱 + 较新的只写实体。
        let (ready, release) = io.pause_for_test();
        ready.recv_timeout(Duration::from_secs(30)).unwrap();
        io.submit_write_with_poi(
            pos,
            1,
            Some(b"chunk-1".to_vec()),
            Some(b"entities-1".to_vec()),
            Some(b"poi-1".to_vec()),
        );
        io.submit_cells(
            pos,
            2,
            [
                CellWrite::Keep,
                CellWrite::Write(b"entities-2".to_vec()),
                CellWrite::Keep,
            ],
        );
        release.send(()).unwrap();
        io.flush().unwrap();
        let replies = collect(&io);
        assert!(replies.contains(&Reply::Written {
            pos,
            seq: 1,
            present: Some(true),
        }));
        assert!(replies.contains(&Reply::Written {
            pos,
            seq: 2,
            present: None,
        }));
        assert_eq!(
            read_back(&io, 1),
            (
                Some(b"chunk-1".to_vec()),
                Some(b"entities-2".to_vec()),
                Some(b"poi-1".to_vec())
            )
        );
        // 只删实体那一格，方块和 POI 不动。
        io.submit_cells(
            pos,
            3,
            [CellWrite::Keep, CellWrite::Delete, CellWrite::Keep],
        );
        assert_eq!(
            read_back(&io, 2),
            (Some(b"chunk-1".to_vec()), None, Some(b"poi-1".to_vec()))
        );
        // 同一批：较旧的只写实体被较新的整柱整条顶掉，不回执。
        let (ready, release) = io.pause_for_test();
        ready.recv_timeout(Duration::from_secs(30)).unwrap();
        io.submit_cells(
            pos,
            4,
            [
                CellWrite::Keep,
                CellWrite::Write(b"entities-4".to_vec()),
                CellWrite::Keep,
            ],
        );
        io.submit_write_with_poi(pos, 5, Some(b"chunk-5".to_vec()), None, None);
        release.send(()).unwrap();
        io.flush().unwrap();
        let replies = collect(&io);
        assert!(
            !replies
                .iter()
                .any(|reply| matches!(reply, Reply::Written { seq: 4, .. }))
        );
        assert!(replies.contains(&Reply::Written {
            pos,
            seq: 5,
            present: Some(true),
        }));
        assert_eq!(read_back(&io, 3), (Some(b"chunk-5".to_vec()), None, None));
        io.close();
    }

    #[test]
    fn batched_overwrites_keep_latest_inline_and_external_chunks() {
        let tmp = TempDir::new("mixed-overwrites");
        let dir = WorldDir::new(&tmp.0);
        dir.create_layout().unwrap();
        let positions = [
            ChunkPos::new(2, 3),
            ChunkPos::new(4, 3),
            ChunkPos::new(33, 4),
            ChunkPos::new(-1, 13),
        ];
        let mut state = 42_u64;
        let large: Vec<u8> = (0..1 << 20)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                (state >> 24) as u8
            })
            .collect();
        let mut io = ChunkIo::open(&dir).unwrap();
        let mut expected = Vec::new();
        for wave in 0..3 {
            let (ready, release) = io.pause_for_test();
            ready.recv_timeout(Duration::from_secs(30)).unwrap();
            expected.clear();
            for revision in 1..=5 {
                for (slot, &pos) in positions.iter().enumerate() {
                    let external = (wave + slot).is_multiple_of(2);
                    let mut bytes = vec![wave as u8, slot as u8, revision];
                    if revision == 5 {
                        if external {
                            bytes.extend_from_slice(&large);
                        }
                        expected.push(bytes.clone());
                    }
                    io.submit_write(
                        pos,
                        wave as u64 * 5 + u64::from(revision),
                        Some(bytes),
                        None,
                    );
                }
            }
            let barrier = io.submit_barrier();
            for (slot, &pos) in positions.iter().enumerate() {
                io.submit_read(pos, slot as u64, wave as u64);
            }
            release.send(()).unwrap();
            io.flush().unwrap();
            let replies = collect(&io);
            assert!(replies.contains(&Reply::Flushed {
                seq: barrier,
                ok: true
            }));
            assert!(
                !replies
                    .iter()
                    .any(|reply| matches!(reply, Reply::WriteFailed { .. }))
            );
            for (slot, &pos) in positions.iter().enumerate() {
                assert!(replies.contains(&Reply::Written {
                    pos,
                    seq: wave as u64 * 5 + 5,
                    present: Some(true),
                }));
                let read = replies
                    .iter()
                    .find(|reply| matches!(reply, Reply::Read { pos: at, .. } if *at == pos));
                assert!(matches!(
                    read, Some(Reply::Read { chunk: Some(bytes), error: None, .. }) if bytes == &expected[slot]
                ));
                let external = dir
                    .region_dir(DimId::Overworld)
                    .join(format!("c.{}.{}.mcc", pos.x, pos.z));
                assert_eq!(external.exists(), (wave + slot).is_multiple_of(2));
            }
        }
        io.close();
        let reopened = ChunkIo::open(&dir).unwrap();
        for (slot, &pos) in positions.iter().enumerate() {
            assert!(reopened.has_chunk(pos));
            reopened.submit_read(pos, slot as u64, 3);
        }
        reopened.flush().unwrap();
        let replies = collect(&reopened);
        assert_eq!(replies.len(), positions.len());
        for (slot, reply) in replies.iter().enumerate() {
            assert!(matches!(
                reply, Reply::Read { pos, chunk: Some(bytes), error: None, .. }
                    if *pos == positions[slot] && bytes == &expected[slot]
            ));
        }
    }

    #[test]
    fn a_standalone_file_write_goes_through_the_io_thread() {
        let tmp = TempDir::new("filewrite");
        let dir = WorldDir::new(&tmp.0);
        dir.create_layout().unwrap();
        let mut io = ChunkIo::open(&dir).unwrap();
        let path = dir.players_data_dir().join("some-player.dat");
        io.submit_file_write(path.clone(), None, b"player bytes".to_vec());
        io.flush().unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"player bytes");
        io.close();
    }

    /// 玩家写会回一条带 uuid/seq 的 `PlayerWritten`，世界线程据此结束待写。
    /// A player write replies `PlayerWritten` with its uuid/seq so the world
    /// thread can end the pending write.
    /// 几份玩家文件同时编码，不是轮到写哪份才编哪份：这两份各要等到另一份也开始编了才编得完。
    /// 还没写的比一次能排的多也一样，写出来的都对。
    ///
    /// Player files are encoded side by side, not each when its write comes up: either of these
    /// two only finishes once the other has started. With more waiting than fit in the window at
    /// once, everything written is still right.
    #[test]
    fn player_files_are_encoded_side_by_side_ahead_of_the_writes() {
        let tmp = TempDir::new("encode-ahead");
        let dir = WorldDir::new(&tmp.0);
        dir.create_layout().unwrap();
        let io = ChunkIo::open(&dir).unwrap();

        let (ready, resume) = io.pause_for_test();
        ready.recv().unwrap();
        let started = Arc::new((Mutex::new(0), std::sync::Condvar::new()));
        for uuid in ["aaaa", "bbbb"] {
            let started = Arc::clone(&started);
            let bytes = FileBytes::encoded_later(move || {
                let (count, changed) = &*started;
                *count.lock().unwrap() += 1;
                changed.notify_all();
                let count = count.lock().unwrap();
                let limit = Duration::from_secs(20);
                let (count, _) = changed
                    .wait_timeout_while(count, limit, |n| *n < 2)
                    .unwrap();
                (*count == 2)
                    .then(|| b"both".to_vec())
                    .ok_or("编的时候只有自己")
            });
            io.submit_player_write(uuid, bytes);
        }
        let many = ZIP_THREADS * WRITES_PER_THREAD * 3;
        for index in 0..many {
            let text = move || io::Result::Ok(index.to_string().into_bytes());
            let text = FileBytes::encoded_later(text);
            io.submit_player_text(&index.to_string(), PlayerTextFile::Stats, text);
        }
        resume.send(()).unwrap();
        io.flush().unwrap();
        for uuid in ["aaaa", "bbbb"] {
            assert_eq!(fs::read(player_paths(&dir, uuid).0).unwrap(), b"both");
        }
        for index in 0..many {
            let path = PlayerTextFile::Stats.path(&dir, &index.to_string());
            assert_eq!(fs::read_to_string(path).unwrap(), index.to_string());
        }
    }

    #[test]
    fn player_write_emits_a_completion_receipt() {
        let tmp = TempDir::new("player-receipt");
        let dir = WorldDir::new(&tmp.0);
        dir.create_layout().unwrap();
        let mut io = ChunkIo::open(&dir).unwrap();

        let first = io.submit_player_write("aaaa-bbbb", b"save one".to_vec().into());
        let second = io.submit_player_write("cccc-dddd", b"save two".to_vec().into());
        io.flush().unwrap();

        let mut receipts = Vec::new();
        while let Some(reply) = io.try_recv() {
            if let Reply::PlayerWritten {
                uuid,
                seq,
                ok,
                error,
            } = reply
            {
                receipts.push((uuid, seq, ok, error));
            }
        }
        receipts.sort_by_key(|(_, seq, _, _)| *seq);
        assert_eq!(first, 1);
        assert_eq!(second, 2);
        assert_eq!(
            receipts,
            vec![
                ("aaaa-bbbb".to_owned(), first, true, None),
                ("cccc-dddd".to_owned(), second, true, None),
            ]
        );
        // 两份存档都真的落盘了。
        assert_eq!(fs::read(dir.player_dat("aaaa-bbbb")).unwrap(), b"save one");
        assert_eq!(fs::read(dir.player_dat("cccc-dddd")).unwrap(), b"save two");
        io.close();
    }

    #[test]
    #[cfg(any(unix, windows))]
    fn disk_space_is_checked_on_the_world_volume_and_query_errors_are_silent() {
        let tmp = TempDir::new("disk-space");
        let dir = WorldDir::new(&tmp.0);
        dir.create_layout().unwrap();
        let mut io = ChunkIo::open(&dir).unwrap();
        io.check_disk_space();
        io.flush().unwrap();
        assert!(matches!(collect(&io).as_slice(), [Reply::DiskSpace { .. }]));
        assert_eq!(available_space(&tmp.0.join("no-such-world")), None);
        io.close();
    }

    /// 异步栅栏的回执排在它之前的写全部处理完之后才到，且带提交时的序号。
    /// The async barrier ack arrives after all earlier writes and carries its seq.
    #[test]
    fn an_async_barrier_replies_after_prior_writes() {
        let tmp = TempDir::new("barrier");
        let dir = WorldDir::new(&tmp.0);
        dir.create_layout().unwrap();
        let mut io = ChunkIo::open(&dir).unwrap();
        let pos = ChunkPos::new(2, -3);
        io.submit_write(pos, 1, Some(b"chunk".to_vec()), None);
        let path = dir.players_data_dir().join("p.dat");
        io.submit_file_write(path.clone(), None, b"player".to_vec());
        let seq = io.submit_barrier();
        // 用阻塞 flush 作测试的同步点：它排在栅栏之后，返回时栅栏回执已经进信箱。
        // Use a blocking flush as the test's sync point: queued after the barrier,
        // so when it returns the barrier ack is already in the mailbox.
        io.flush().unwrap();
        let replies = collect(&io);
        assert!(
            replies
                .iter()
                .any(|r| matches!(r, Reply::Flushed { seq: got, ok: true } if *got == seq)),
            "the barrier should reply through the results mailbox with its seq"
        );
        // 排在栅栏之前的独立文件写确实落了盘。
        assert_eq!(fs::read(&path).unwrap(), b"player");
        io.close();
    }

    /// 统计 / 进度 JSON 和区域文件共用队列和栅栏：栅栏回执到的时候两份文件都在盘上、
    /// 内容是最后一次写的（同一个玩家的两次写不乱序），而且写失败不让 `save-all` 报失败。
    /// 失败的那一份照旧回一条带路径和原因的回执，供世界线程记官方那条日志。
    ///
    /// The statistics / advancements JSON shares the queue and the barriers with the
    /// region files: by the time the barrier is acknowledged both files are on disk
    /// with the content of the last write (two writes for one player never reorder),
    /// and a failed write never fails a `save-all`. The failure still comes back with
    /// its path and reason for the world thread's vanilla log line.
    #[test]
    fn player_text_writes_land_before_a_barrier_and_never_fail_a_save() {
        let tmp = TempDir::new("player-text");
        let dir = WorldDir::new(&tmp.0);
        dir.create_layout().unwrap();
        let mut io = ChunkIo::open(&dir).unwrap();
        let uuid = "00000000-0000-0000-0000-00000000002a";
        for round in ["first", "second"] {
            for file in PlayerTextFile::ALL {
                io.submit_player_text(
                    uuid,
                    file,
                    format!("{}: {round}", file.description()).into(),
                );
            }
        }
        // 这个玩家的统计档案位置上放一个普通文件：建目录必然失败，写也必然失败。
        // A plain file where this player's statistics directory would go: creating
        // the parent, and so the write, cannot succeed.
        let broken = "00000000-0000-0000-0000-00000000002b";
        fs::create_dir_all(dir.player_stats_dir()).unwrap();
        fs::write(dir.player_stats(broken), b"not a directory").unwrap();
        let blocked = dir.player_stats(broken).join("deeper.json");
        io.send_request(Request::WritePlayerText {
            path: blocked.clone(),
            uuid: broken.to_owned(),
            file: PlayerTextFile::Stats,
            seq: 99,
            text: "nowhere".to_owned().into(),
        });
        let barrier = io.submit_barrier();
        io.flush().unwrap();
        let replies = collect(&io);
        for file in PlayerTextFile::ALL {
            assert_eq!(
                fs::read_to_string(file.path(&dir, uuid)).unwrap(),
                format!("{}: second", file.description()),
                "栅栏之前两次写都落了盘，留下的是后写的那一份"
            );
            assert!(
                !file.path(&dir, uuid).with_extension("json.tmp").exists(),
                "临时文件改名以后不留下"
            );
        }
        assert!(
            replies
                .iter()
                .any(|r| matches!(r, Reply::Flushed { seq: got, ok: true } if *got == barrier)),
            "两份 JSON 里有一份写失败，栅栏仍然报成功"
        );
        let failed: Vec<_> = replies
            .iter()
            .filter_map(|reply| match reply {
                Reply::PlayerTextWritten {
                    uuid,
                    failure: Some((path, error)),
                    ..
                } => Some((uuid.clone(), path.clone(), error.clone())),
                _ => None,
            })
            .collect();
        assert_eq!(failed.len(), 1, "只有那一次注定失败的写回了失败");
        assert_eq!(failed[0].0, broken);
        assert_eq!(failed[0].1, blocked.display().to_string());
        assert!(!failed[0].2.is_empty(), "失败回执带着原因");
        assert!(
            !replies
                .iter()
                .any(|reply| matches!(reply, Reply::WriteFailed { .. })),
            "这两份 JSON 的写失败不走 WriteFailed，不计入存盘失败"
        );
        let mut done: Vec<_> = replies
            .iter()
            .filter_map(|reply| match reply {
                Reply::PlayerTextWritten {
                    uuid: who,
                    file,
                    seq,
                    failure: None,
                } if who == uuid => Some((*seq, *file)),
                _ => None,
            })
            .collect();
        done.sort_by_key(|(seq, _)| *seq);
        assert_eq!(
            done,
            vec![
                (1, PlayerTextFile::Stats),
                (2, PlayerTextFile::Advancements),
                (3, PlayerTextFile::Stats),
                (4, PlayerTextFile::Advancements),
            ],
            "回执按提交顺序带着自己的序号回来"
        );
        io.close();
    }

    /// 关服：排在队列里的统计 / 进度 JSON 在 `close` 返回之前写完。
    ///
    /// Shutdown: the queued statistics / advancements JSON is written before
    /// `close` returns.
    #[test]
    fn closing_writes_the_queued_player_text() {
        let tmp = TempDir::new("player-text-close");
        let dir = WorldDir::new(&tmp.0);
        dir.create_layout().unwrap();
        let mut io = ChunkIo::open(&dir).unwrap();
        let uuid = "00000000-0000-0000-0000-00000000003c";
        for file in PlayerTextFile::ALL {
            io.submit_player_text(uuid, file, format!("saved {}", file.description()).into());
        }
        io.close();
        for file in PlayerTextFile::ALL {
            assert_eq!(
                fs::read_to_string(file.path(&dir, uuid)).unwrap(),
                format!("saved {}", file.description())
            );
        }
    }

    /// 暂停接缝本身要真的挡住 worker：放行前写请求不能落盘。
    /// The pause seam really holds the worker: no write lands before release.
    #[test]
    fn a_paused_worker_does_not_process_queued_requests() {
        let tmp = TempDir::new("pause");
        let dir = WorldDir::new(&tmp.0);
        dir.create_layout().unwrap();
        let mut io = ChunkIo::open(&dir).unwrap();
        let (ready, release) = io.pause_for_test();
        ready.recv().expect("worker 到达暂停点");
        let pos = ChunkPos::new(7, 8);
        io.submit_write(pos, 1, Some(b"later".to_vec()), None);
        let region = dir
            .region_dir(DimId::Overworld)
            .join(RegionPos::of(pos).file_name());
        assert!(!region.exists(), "暂停期间 worker 不该碰磁盘");
        assert_eq!(io.in_flight_requests(), 2, "暂停的请求和写都还在计数里");
        release.send(()).expect("放行 worker");
        io.flush().unwrap();
        assert_eq!(io.in_flight_requests(), 0);
        assert_eq!(
            collect(&io),
            vec![Reply::Written {
                pos,
                seq: 1,
                present: Some(true),
            }]
        );
        assert!(region.exists(), "放行后写真的落盘");
        io.close();
    }

    /// POI 和 region / entities 走同一条写请求、同一个 flush 栅栏，落在
    /// `poi/r.X.Z.mca`，并且能被下一次读请求读回来。
    #[test]
    fn poi_writes_share_the_queue_and_land_in_the_poi_dir() {
        let tmp = TempDir::new("poi-io");
        let dir = WorldDir::new(&tmp.0);
        dir.create_layout().unwrap();
        let mut io = ChunkIo::open(&dir).unwrap();
        let pos = ChunkPos::new(1, -1);
        io.submit_write_with_poi(
            pos,
            1,
            Some(b"chunk".to_vec()),
            None,
            Some(b"poi-nbt".to_vec()),
        );
        io.flush().unwrap();
        let written: Vec<_> = collect(&io)
            .into_iter()
            .filter(|r| matches!(r, Reply::Written { .. }))
            .collect();
        assert_eq!(written.len(), 1, "一次写只有一条成功回执");
        assert!(
            dir.poi_dir(DimId::Overworld)
                .join(RegionPos::of(pos).file_name())
                .exists()
        );

        io.submit_read(pos, 9, 2);
        io.flush().unwrap();
        let reads = collect(&io);
        assert!(reads.iter().any(|r| matches!(
            r,
            Reply::Read { poi: Some(bytes), .. } if bytes == b"poi-nbt"
        )));
        io.close();
    }

    #[test]
    fn lodestone_poi_check_reads_just_the_saved_poi_after_pending_writes() {
        use mc_bamboo_world::{
            LevelHeight,
            poi::{PoiSection, poi_for_state},
        };

        let temp = TempDir::new("lodestone-poi");
        let dir = WorldDir::new(&temp.0);
        dir.create_layout().unwrap();
        let mut io = ChunkIo::open(&dir).unwrap();
        let pos = BlockPos::new(-15, -45, 35);
        let kind = poi_for_state(mc_bamboo_data::blocks::LODESTONE).unwrap();
        let mut section = PoiSection::empty();
        section.add(pos, kind);
        let root = crate::poi_nbt::encode(&[(pos.y >> 4, &section)]);
        let mut bytes = Vec::new();
        mc_bamboo_nbt::write_named("", &root, &mut bytes);
        io.submit_write_with_poi(pos.chunk(), 1, None, None, Some(bytes));
        let result = io.check_poi(pos, kind, LevelHeight::OVERWORLD);
        assert_eq!(
            result.recv_timeout(Duration::from_secs(5)).unwrap(),
            Ok(true)
        );

        io.submit_write_with_poi(pos.chunk(), 2, None, None, None);
        let result = io.check_poi(pos, kind, LevelHeight::OVERWORLD);
        assert_eq!(
            result.recv_timeout(Duration::from_secs(5)).unwrap(),
            Ok(false)
        );
        io.close();
    }

    #[test]
    fn a_saved_structure_start_can_be_claimed_only_once() {
        use mc_bamboo_nbt::{Tag, parse_snbt_prefix};

        let temp = TempDir::new("structure-claim");
        let dir = WorldDir::new(&temp.0);
        dir.create_layout().unwrap();
        let mut io = ChunkIo::open(&dir).unwrap();
        let pos = ChunkPos::new(1, -2);
        let tag = |references| {
            parse_snbt_prefix(&format!(
                r#"{{DataVersion:{DATA_VERSION},Other:42L,structures:{{starts:{{"minecraft:trial_chambers":{{id:"minecraft:trial_chambers",ChunkX:1,ChunkZ:-2,references:{references},Children:[{{id:"minecraft:jigsaw"}}]}}}},References:{{}}}}}}"#,
            ))
            .unwrap()
            .0
        };
        let mut original = Vec::new();
        mc_bamboo_nbt::write_named("", &tag(0), &mut original);
        io.submit_write(pos, 1, Some(original), None);
        assert_eq!(
            io.structure_reader().read(pos).unwrap(),
            StructuresOnDisk::Chunk(crate::chunk_nbt::field(&tag(0), "structures").cloned())
        );
        let first = io.claim_saved_structure(pos, "minecraft:trial_chambers".into());
        let second = io.claim_saved_structure(pos, "minecraft:trial_chambers".into());
        let get = |result: Receiver<Result<bool, String>>| {
            result
                .recv_timeout(Duration::from_secs(5))
                .unwrap()
                .unwrap()
        };
        assert!(get(first));
        assert!(!get(second));
        let structures = io
            .read_structures(pos)
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .unwrap();
        assert_eq!(
            structures,
            StructuresOnDisk::Chunk(crate::chunk_nbt::field(&tag(1), "structures").cloned())
        );
        io.submit_read(pos, 2, 0);
        io.flush().unwrap();
        let mut expected = Vec::new();
        mc_bamboo_nbt::write_named("", &tag(1), &mut expected);
        assert!(collect(&io).iter().any(|reply| {
            matches!(reply, Reply::Read { chunk: Some(bytes), .. } if bytes == &expected)
        }));
        assert!(matches!(
            crate::chunk_nbt::field(&tag(1), "Other"),
            Some(Tag::Long(42))
        ));
        io.close();
    }

    #[test]
    fn a_claim_advances_an_empty_chunk_without_replacing_other_fields() {
        use mc_bamboo_nbt::{Tag, parse_snbt_prefix};

        let temp = TempDir::new("empty-structure-claim");
        let dir = WorldDir::new(&temp.0);
        dir.create_layout().unwrap();
        let mut io = ChunkIo::open(&dir).unwrap();
        let pos = ChunkPos::new(0, 0);
        let pack = |text: &str| {
            let mut bytes = Vec::new();
            mc_bamboo_nbt::write_named("", &parse_snbt_prefix(text).unwrap().0, &mut bytes);
            bytes
        };
        io.submit_write(
            pos,
            1,
            Some(pack(&format!(
                r#"{{DataVersion:{DATA_VERSION},Status:"minecraft:empty",Other:42L}}"#
            ))),
            None,
        );
        assert_eq!(
            io.structure_reader().read(pos).unwrap(),
            StructuresOnDisk::Missing
        );
        let initial = pack(
            r#"{Status:"minecraft:structure_starts",structures:{starts:{"minecraft:trial_chambers":{id:"minecraft:trial_chambers",ChunkX:0,ChunkZ:0,references:0,Children:[{id:"minecraft:jigsaw"}]}}}}"#,
        );
        assert_eq!(
            io.claim_structure(pos, "minecraft:trial_chambers".into(), Some(initial))
                .recv_timeout(Duration::from_secs(5))
                .unwrap(),
            Ok(true)
        );
        io.submit_read(pos, 2, 0);
        io.flush().unwrap();
        let bytes = collect(&io)
            .into_iter()
            .find_map(|reply| match reply {
                Reply::Read { chunk, .. } => chunk,
                _ => None,
            })
            .unwrap();
        let (_, fields) =
            mc_bamboo_nbt::read_named(&bytes, mc_bamboo_nbt::Accounter::uncompressed_quota())
                .unwrap();
        assert_eq!(named_field(&fields, "Other"), Some(&Tag::Long(42)));
        assert_eq!(
            named_field(&fields, "Status"),
            Some(&Tag::String("minecraft:structure_starts".into()))
        );
        let tag = |key| named_field(&fields, key).unwrap();
        let starts = crate::chunk_nbt::field(tag("structures"), "starts").unwrap();
        let start = crate::chunk_nbt::field(starts, "minecraft:trial_chambers").unwrap();
        assert_eq!(
            crate::chunk_nbt::field(start, "references"),
            Some(&Tag::Int(1))
        );
        io.close();
    }

    /// 旧版本、更新的版本、没写版本的区块都不许认领：认领会改写它。
    ///
    /// Chunks of an older, a newer or no known version cannot be claimed, since that rewrites them.
    #[test]
    fn a_claim_never_touches_a_chunk_of_another_version() {
        let temp = TempDir::new("structure-claim-version");
        let dir = WorldDir::new(&temp.0);
        dir.create_layout().unwrap();
        let mut io = ChunkIo::open(&dir).unwrap();
        for (x, version) in ["DataVersion:3465,", "DataVersion:9999,", ""]
            .into_iter()
            .enumerate()
        {
            let pos = ChunkPos::new(x as i32, 0);
            let mut chunk = Vec::new();
            mc_bamboo_nbt::write_named(
                "",
                &mc_bamboo_nbt::parse_snbt_prefix(&format!(
                    r#"{{{version}structures:{{starts:{{"minecraft:trial_chambers":{{id:"minecraft:trial_chambers",references:0}}}}}}}}"#
                ))
                .unwrap()
                .0,
                &mut chunk,
            );
            io.submit_write(pos, 1, Some(chunk), None);
            io.flush().unwrap();
            let file = dir.region_dir(DimId::Overworld).join("r.0.0.mca");
            let before = fs::read(&file).unwrap();
            assert!(
                io.claim_saved_structure(pos, "minecraft:trial_chambers".into())
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap()
                    .is_err(),
                "{version}"
            );
            io.flush().unwrap();
            assert_eq!(fs::read(&file).unwrap(), before);
        }
        io.close();
    }

    #[test]
    fn a_newer_snapshot_drops_the_older_write() {
        let tmp = TempDir::new("drop");
        let dir = WorldDir::new(&tmp.0);
        dir.create_layout().unwrap();
        let mut io = ChunkIo::open(&dir).unwrap();
        let pos = ChunkPos::new(0, 0);
        // 暂停 worker 后一次排两个写，保证它们真的落在同一批里。
        let (ready, release) = io.pause_for_test();
        ready.recv().expect("worker 到达暂停点");
        io.submit_write(pos, 5, Some(b"old".to_vec()), None);
        io.submit_write(pos, 6, Some(b"new".to_vec()), None);
        release.send(()).expect("放行 worker");
        io.flush().unwrap();
        let written: Vec<u64> = collect(&io)
            .into_iter()
            .filter_map(|r| match r {
                Reply::Written { seq, .. } => Some(seq),
                _ => None,
            })
            .collect();
        assert_eq!(written, vec![6]);
        io.close();
    }

    /// 注入一个必然失败的独立文件写：世界线程必须收到带路径和原因的 `WriteFailed`。
    /// Inject a doomed standalone write: the world thread must get a
    /// `WriteFailed` reply carrying the path and the reason.
    #[test]
    fn a_failing_write_is_reported_with_path_and_reason() {
        let tmp = TempDir::new("writefail");
        let dir = WorldDir::new(&tmp.0);
        dir.create_layout().unwrap();
        let mut io = ChunkIo::open(&dir).unwrap();
        // 把父目录变成一个文件，safe_replace 的 create_dir_all 必然失败。
        // Make the parent a file so safe_replace's create_dir_all must fail.
        let blocker = dir.players_data_dir().join("blocker");
        fs::write(&blocker, b"not a directory").unwrap();
        let doomed = blocker.join("player.dat");
        io.submit_file_write(doomed, None, b"data".to_vec());
        // 这里故意写失败，flush 会如实报 Err，只用它当同步点。
        let _ = io.flush();
        let failures: Vec<(String, String)> = collect(&io)
            .into_iter()
            .filter_map(|r| match r {
                Reply::WriteFailed { path, error, .. } => Some((path, error)),
                _ => None,
            })
            .collect();
        assert_eq!(failures.len(), 1, "exactly one failure should be reported");
        assert!(failures[0].0.contains("blocker"), "path should be reported");
        assert!(!failures[0].1.is_empty(), "reason should be reported");
        io.close();
    }

    /// 复查 F1 的用例反过来断言：区块写失败时**不**发 `Written`，改发带
    /// `pos/seq` 的 `WriteFailed`；世界线程处理失败后 `has_chunk` 为假，
    /// 之后读盘得到 `chunk: None`（照官方走模板，不会假装盘上有旧数据）。
    /// The inverse of review finding F1: a failed chunk write sends NO `Written`,
    /// but a `WriteFailed` carrying pos/seq. After the world thread handles it,
    /// `has_chunk` is false and a read honestly reports no chunk on disk.
    #[test]
    fn a_failed_chunk_write_sends_no_written_ack_and_never_marks_known() {
        let tmp = TempDir::new("chunk-write-fail");
        let dir = WorldDir::new(&tmp.0);
        dir.create_layout().unwrap();
        let mut io = ChunkIo::open(&dir).unwrap();
        let pos = ChunkPos::new(5, -3);
        // 把 region/ 和 entities/ 换成普通文件，open_region 必然失败。
        // Replace the region directories with files so open_region must fail.
        for directory in [
            dir.region_dir(DimId::Overworld),
            dir.entities_dir(DimId::Overworld),
        ] {
            fs::remove_dir(&directory).unwrap();
            fs::write(&directory, b"not a directory").unwrap();
        }

        io.submit_write(pos, 7, Some(b"chunk-nbt".to_vec()), None);
        // 写必然失败，flush 会如实返回 Err，这里只拿它当同步点。
        let _ = io.flush();
        let replies = collect(&io);

        // ① 没有假的成功回执。
        assert!(
            !replies.iter().any(|r| matches!(r, Reply::Written { .. })),
            "a failed write must never report Written"
        );
        // ② 失败回执带 pos/seq 和原因，世界线程据此保留 parking 盒子。
        let failures: Vec<_> = replies
            .iter()
            .filter_map(|r| match r {
                Reply::WriteFailed {
                    pos: Some(p),
                    seq: Some(s),
                    path,
                    error,
                } => Some((*p, *s, path.as_str(), error.as_str())),
                _ => None,
            })
            .collect();
        assert!(!failures.is_empty(), "the failure must be reported");
        assert_eq!(failures[0].0, pos);
        assert_eq!(failures[0].1, 7);
        assert!(!failures[0].3.is_empty(), "the reason must be included");

        // 世界线程收到失败回执后清掉在途标记：盘上状态绝不能被提前登记。
        io.drop_inflight(pos, Some(7));
        assert!(
            !io.has_chunk(pos),
            "a failed write must not make has_chunk lie"
        );

        io.submit_read(pos, 1, 0);
        let _ = io.flush();
        let reads = collect(&io);
        assert!(
            reads
                .iter()
                .any(|r| matches!(r, Reply::Read { chunk: None, .. })),
            "the read honestly reports no chunk on disk"
        );
        io.close();
    }

    /// F6：在途请求计数随入队上升、处理完回到 0，给世界线程的背压门限用。
    /// F6: the in-flight counter rises on submit and returns to 0 once the
    /// requests are processed (used by the world thread's backpressure).
    #[test]
    fn in_flight_requests_are_counted_and_drained() {
        let tmp = TempDir::new("in-flight");
        let dir = WorldDir::new(&tmp.0);
        dir.create_layout().unwrap();
        let mut io = ChunkIo::open(&dir).unwrap();
        assert_eq!(io.in_flight_requests(), 0);
        // flush 当同步点：worker 先把计数减掉再发回执，所以 `flush` 返回时这两条写
        // 和栅栏本身都已不在计数里。多跑几轮，回执抢在计数前面的旧写法几乎每次都会露出来。
        for round in 0..64_u64 {
            io.submit_write(ChunkPos::new(0, 0), 2 * round + 1, Some(vec![1]), None);
            io.submit_write(ChunkPos::new(1, 0), 2 * round + 2, Some(vec![2]), None);
            io.flush().unwrap();
            assert_eq!(io.in_flight_requests(), 0, "round {round}");
        }
        // 每次写都计了时，做完就不再算「正在做」。
        // Every write was timed, and nothing counts as running once done.
        let load = io.disk_load();
        assert!((64..=128).contains(&load.accesses), "{load:?}");
        assert!(load.busy > Duration::ZERO);
        assert_eq!((load.current, load.waiting), (Duration::ZERO, 0));
        io.close();
    }

    /// F4：单个任务 panic 被 `catch_unwind` 兜住，IO 线程继续活着、
    /// 读请求照样收到带 error 的回执（Director 不会永远等），之后正常读写仍可用。
    /// F4: a single task panic is caught; the IO thread stays alive, the read
    /// still gets a reply with an error (Director never waits forever), and
    /// later reads/writes still work.
    #[test]
    fn a_single_task_panic_does_not_kill_the_io_thread() {
        let tmp = TempDir::new("task-panic");
        let dir = WorldDir::new(&tmp.0);
        dir.create_layout().unwrap();
        let mut io = ChunkIo::open(&dir).unwrap();
        let pos = ChunkPos::new(2, 2);

        io.panic_task_for_test(pos, 42, 1);
        // 用阻塞 flush 当同步点：panic 的回执已经进了信箱。
        let _ = io.flush();
        let replies = collect(&io);
        assert!(
            replies.iter().any(|r| matches!(
                r,
                Reply::Read {
                    task_id: 42,
                    error: Some(_),
                    ..
                }
            )),
            "the panicking read must still get a reply, never hang the Director"
        );
        assert!(
            !io.worker_stopped(),
            "one task panic must not kill the IO thread"
        );

        // 线程还活着：之后的正常写/读照常工作。
        io.submit_write(pos, 1, Some(b"after-panic".to_vec()), None);
        io.flush().unwrap();
        let _ = collect(&io);
        io.submit_read(pos, 43, 2);
        io.flush().unwrap();
        let reads = collect(&io);
        assert!(
            reads.iter().any(|r| matches!(
                r,
                Reply::Read { chunk: Some(bytes), .. } if bytes == b"after-panic"
            )),
            "the IO thread still serves requests after a caught panic"
        );
        io.close();
    }

    /// IO 线程真的退出后 `dead` 置位、`worker_stopped` 为真，`flush` 立刻返回 Err
    /// 而不是挂死；世界线程据此按 R12 走关服。
    /// A genuine IO-thread exit sets `dead`; `worker_stopped` is true and `flush`
    /// returns Err immediately, so the world thread runs the R12 shutdown.
    #[test]
    fn a_dead_io_thread_is_detected_and_flush_reports_failure() {
        let tmp = TempDir::new("panic");
        let dir = WorldDir::new(&tmp.0);
        dir.create_layout().unwrap();
        let mut io = ChunkIo::open(&dir).unwrap();
        assert!(!io.worker_stopped());
        io.crash_for_test();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while !io.worker_stopped() {
            assert!(
                std::time::Instant::now() < deadline,
                "IO worker did not stop within 60s"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(io.worker_stopped(), "worker death must be visible");
        // 之后的 submit 也会 send 失败，`dead` 保持置位，世界线程照样能发现。
        io.submit_write(ChunkPos::new(0, 0), 1, Some(vec![1]), None);
        assert!(
            io.worker_stopped(),
            "a failed send must also be visible as IO death"
        );
        assert!(
            io.flush().is_err(),
            "flush on a dead worker must fail, not hang"
        );
        io.close();
    }
}
