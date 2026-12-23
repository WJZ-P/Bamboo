//! 整个世界的俯视图，从存档的区域文件画，服务器开着、停着都能看。
//!
//! 世界线程不参与：开着的时候看到的是最近一次自动存盘的样子。界面来要时才看一眼哪些文件变过，
//! 变了的由一条最低优先级的线程重画，画完就退出；没人来要，线程和处理器都不占。来要图的从不等画：
//! 有旧的先给旧的，没有就说还没好。
//!
//! 画好的放在服务器目录的 `cache/map/<世界名>/<维度>/`，下次只重画变过的区块。随时可以删。
//!
//! The whole world from above, drawn from the region files of the save, with the server running or
//! not.
//!
//! The world thread has no part in it: with the server running the map shows the latest autosave.
//! Only a request looks at which files changed. Those are redrawn by one thread of the lowest
//! priority that exits when done, so with nobody asking neither a thread nor any CPU is in use. A
//! request never waits for drawing: it gets the old picture, or is told there is none yet.
//!
//! Drawings are kept under `cache/map/<world>/<dimension>/` in the server directory, so that only
//! changed chunks are drawn again. They can be deleted at any time.

#[cfg(all(test, unix))]
mod bench;
mod cache;
mod image;
mod paint;
#[cfg(test)]
mod tests;

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs, io,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use cap_fs_ext::MetadataExt;
use cap_std::{ambient_authority, fs::Dir};
use mc_bamboo_data::dimension::DimensionFacts;
use mc_bamboo_storage::{anvil::RegionPos, surface::Roof};
use serde::Serialize;
use tracing::warn;

use self::{
    cache::{CacheFile, FileState, Head, Part},
    paint::{Drawn, Failed, Painter},
};
use crate::backup;

/// 图有几级：1 个像素 1、4、16 格。 / Levels of pictures, at 1, 4 and 16 blocks a pixel.
pub const LEVELS: usize = image::STEPS.len();

/// 这么久没人来要，剩下的就不画了。界面几秒来问一次就一直画。
/// With nobody asking for this long, the rest is left undrawn. A UI that asks every few seconds
/// keeps it going.
const LEASE: Duration = Duration::from_secs(20);
/// 同一个维度的文件最多这么勤地看一遍。 / Look through the files of a dimension this often at most.
const LOOK_EVERY: Duration = Duration::from_secs(1);
/// 刚写的区块过这么久再读：头里的时间只到秒，超大的区块还有一半在别的文件里、晚一步才换上。
///
/// Leave a chunk alone for this long after it was written: headers only tell the second, and the
/// other half of an oversized chunk is in a file of its own that is swapped in a moment later.
const SETTLE: Duration = Duration::from_secs(5);
/// 画好的一共最多占这么多磁盘。 / The disk space all drawings may take together.
const CACHE_LIMIT: u64 = 512 << 20;
/// 磁盘剩得比这还少就不画，留给存档。 / With less than this left on the disk, leave it to the saves.
const KEEP_FREE: u64 = 1 << 30;
/// 写不进缓存时歇这么久再试。 / How long to rest when the cache cannot be written.
const REST: Duration = Duration::from_secs(60);
/// 世界边界内的区域编号最大到这。 / The furthest region inside the world border.
const FURTHEST: i32 = 30_000_000 / image::SIDE as i32 + 1;
/// 维度的路径最多这么多层。 / How deep the path of a dimension may be.
const DEEPEST: usize = 8;

/// 看哪个世界。 / Which world to look at.
#[derive(Debug, Clone, Copy)]
pub struct Place<'a> {
    pub server_dir: &'a Path,
    pub world_dir: &'a Path,
    /// 服务器正开着，画慢点，让着它。 / The server is running; draw slower, out of its way.
    pub running: bool,
}

/// 一个维度有哪些区域可看，界面上的 `MapIndex`。
/// Which regions of a dimension there are to see, `MapIndex` in the UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Index {
    pub dim: String,
    pub dims: Vec<String>,
    pub world: String,
    /// 坐标和图的版本；还没画过的版本是 0。 / Position and version, 0 where nothing is drawn yet.
    pub regions: Vec<(i32, i32, u64)>,
    pub pending: usize,
}

/// 世界俯视图。拷贝的是同一份。 / The map of the world. Clones share it.
#[derive(Clone)]
pub struct WorldMap(Arc<Shared>);

impl Default for WorldMap {
    fn default() -> Self {
        Self::with_limit(CACHE_LIMIT)
    }
}

struct Shared {
    /// 画好的一共最多占多少磁盘。 / The disk space all drawings may take together.
    limit: u64,
    state: Mutex<State>,
    /// 正在翻世界目录。要和 `state` 一起锁时先锁这个。
    /// Held while looking through the world directory; taken before `state` when both are.
    looking: Mutex<()>,
    /// 画图的线程正开着区域文件。 / Held while the drawing thread has region files open.
    drawing: Mutex<()>,
    paused: AtomicUsize,
    gentle: AtomicBool,
}

#[derive(Default)]
struct State {
    open: Option<Open>,
    working: bool,
    asked: Option<Instant>,
    /// 写不进缓存，到这时再试。 / The cache cannot be written; try again then.
    resting: Option<Instant>,
    /// 第几个来要的，越大越新。 / Counts requests, so that later ones are larger.
    requests: u64,
}

/// 现在看着的世界。 / The world being looked at.
struct Open {
    id: u64,
    server_dir: PathBuf,
    world_dir: PathBuf,
    /// 这个世界画好的放在哪。 / Where the drawings of this world are.
    cache: PathBuf,
    /// 所有世界画好的一共占多少。 / What the drawings of all worlds take together.
    used: u64,
    dims: BTreeMap<String, Dimension>,
}

#[derive(Default)]
struct Dimension {
    looked: Option<Instant>,
    asked: Option<Instant>,
    regions: BTreeMap<(i32, i32), Region>,
}

#[derive(Debug, Default, Clone, Copy)]
struct Region {
    /// 文件现在的样子，和上次画的时候的样子。 / The file as it is, and as it was when last drawn.
    now: FileState,
    seen: Option<FileState>,
    /// 有刚写的区块没读，到这时再看。 / Freshly written chunks were left alone until then.
    again: Option<Instant>,
    version: u64,
    south: u64,
    north: u64,
    /// 缓存文件在不在。 / Whether the cache file is there.
    stored: bool,
    /// 有人等着看，数越大越急。 / Someone waits for it; larger is more urgent.
    wanted: Option<u64>,
}

impl Region {
    fn from_head(now: FileState, head: Head) -> Self {
        Self {
            now,
            seen: Some(head.from),
            again: head.again.then(Instant::now),
            version: head.version,
            south: head.south,
            north: head.north,
            stored: true,
            wanted: None,
        }
    }

    /// 画过了，里面什么都没有。 / Drawn, with nothing in it.
    fn blank(&self) -> bool {
        self.seen.is_some() && self.version == 0
    }

    fn stale(&self, at: Instant) -> bool {
        self.seen != Some(self.now) || self.again.is_some_and(|again| again <= at)
    }
}

impl Dimension {
    fn due(&self, (x, z): (i32, i32), region: &Region, now: Instant) -> bool {
        if region.stale(now) || !region.stored && region.wanted.is_some() {
            return true;
        }
        // 北边的边变了，这边最上面一排的明暗也要跟着变。北边自己还要重画的话先等它。
        // The shading of the top row follows the northern edge. Wait for a neighbour that is
        // itself about to change.
        region.stored
            && match self.regions.get(&(x, z - 1)) {
                Some(north) => north.stored && !north.stale(now) && north.south != region.north,
                None => region.north != 0,
            }
    }

    fn pending(&self, now: Instant, full: bool) -> usize {
        let regions = self.regions.iter();
        regions
            .filter(|(at, region)| {
                self.due(**at, region, now) && (!full || region.stored || region.wanted.is_some())
            })
            .count()
    }
}

/// 要画的一个区域。 / A region to draw.
struct Task {
    world: u64,
    dim: String,
    at: (i32, i32),
    folder: PathBuf,
    /// 这个世界的缓存目录。 / The cache folder of this world.
    cache: PathBuf,
    server_dir: PathBuf,
    roof: Roof,
    region: Region,
    north: Option<Region>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl WorldMap {
    fn with_limit(limit: u64) -> Self {
        Self(Arc::new(Shared {
            limit,
            state: Mutex::default(),
            looking: Mutex::default(),
            drawing: Mutex::default(),
            paused: AtomicUsize::new(0),
            gentle: AtomicBool::new(false),
        }))
    }

    /// 一个维度有哪些区域可看，顺便看看哪些文件变了，开始画。会读磁盘，别在网络线程上调。
    ///
    /// The regions of a dimension. Also looks for changed files and starts drawing them. Reads the
    /// disk, so keep it off the network threads.
    pub fn index(&self, place: Place<'_>, dim: &str) -> io::Result<Index> {
        let shared = &self.0;
        let looking = lock(&shared.looking);
        let nothing = Index {
            dim: dim.to_owned(),
            dims: Vec::new(),
            world: String::new(),
            regions: Vec::new(),
            pending: 0,
        };
        if shared.is_paused() {
            // 正在恢复备份，世界目录碰不得，手上的图也马上作废。
            // A backup is being restored: hands off the world, and what is known is about to go.
            return Ok(nothing);
        }
        if !shared.settle_on(place) {
            return Ok(nothing);
        }
        let dims = dimensions(place.world_dir);
        // 看过的维度区块全没了也要看，不然旧图一直在。
        // Also look at a known dimension whose chunks are all gone, or its old pictures stay.
        let open = |state: &State| {
            state
                .open
                .as_ref()
                .is_some_and(|open| open.dims.contains_key(dim))
        };
        if dims.iter().any(|known| known == dim) || open(&lock(&shared.state)) {
            shared.look(dim)?;
        }
        drop(looking);

        let now = Instant::now();
        let mut state = lock(&shared.state);
        state.asked = Some(now);
        shared.gentle.store(place.running, Ordering::Relaxed);
        let Some(open) = &mut state.open else {
            return Ok(nothing);
        };
        let mut index = Index {
            world: format!("{:016x}", open.id),
            dims,
            ..nothing
        };
        let full = open.used >= roomy(shared.limit);
        if let Some(known) = open.dims.get_mut(dim) {
            known.asked = Some(now);
            index.pending = known.pending(now, full);
            // 一个生成完的区块都没有的不用列。 / Regions without one finished chunk are left out.
            index.regions = known
                .regions
                .iter()
                .filter(|(_, region)| !region.blank())
                .map(|(&(x, z), region)| (x, z, region.version))
                .collect();
        }
        if index.pending != 0 {
            shared.start(&mut state);
        }
        Ok(index)
    }

    /// 一张图，PNG；还没画好或者没有这个区域时是空的。会读磁盘。
    /// One picture as PNG, or nothing while it is undrawn or without such a region. Reads the disk.
    pub fn tile(
        &self,
        place: Place<'_>,
        dim: &str,
        level: usize,
        x: i32,
        z: i32,
    ) -> io::Result<Option<Vec<u8>>> {
        let shared = &self.0;
        if level >= LEVELS || shared.is_paused() {
            return Ok(None);
        }
        let known = lock(&shared.state)
            .open
            .as_ref()
            .is_some_and(|open| open.shows(place) && open.dims.contains_key(dim));
        if !known {
            self.index(place, dim)?;
        }
        let mut state = lock(&shared.state);
        state.asked = Some(Instant::now());
        state.requests += 1;
        shared.gentle.store(place.running, Ordering::Relaxed);
        let request = state.requests;
        let Some(open) = &mut state.open else {
            return Ok(None);
        };
        let (id, path) = (open.id, region_cache(&open.cache, dim, (x, z)));
        let Some(known) = open.dims.get_mut(dim) else {
            return Ok(None);
        };
        known.asked = Some(Instant::now());
        let Some(&region) = known.regions.get(&(x, z)) else {
            return Ok(None);
        };
        if region.blank() {
            return Ok(None);
        }
        if !region.stored || known.due((x, z), &region, Instant::now()) {
            let region = known.regions.get_mut(&(x, z)).expect("刚查到过");
            region.wanted = Some(request);
            shared.start(&mut state);
        }
        if !region.stored {
            return Ok(None);
        }
        drop(state);
        let read = CacheFile::open(&path, id).and_then(|mut file| file.read(Part::Picture(level)));
        if read.is_none() {
            // 坏了或者被删了，重画。 / Damaged or deleted; draw it again.
            shared.lost(id, dim, (x, z), Some(request));
        }
        Ok(read)
    }

    /// 停下，放开世界目录里的文件，直到放掉返回的东西为止；要换掉世界目录之前调。等正在读的
    /// 那一下读完，不超过几十毫秒。
    ///
    /// Stop and let go of every file in the world directory until what is returned is dropped, for
    /// whoever is about to replace that directory. Waits for the read under way, some tens of
    /// milliseconds at most.
    pub fn pause(&self) -> Paused {
        self.0.paused.fetch_add(1, Ordering::SeqCst);
        drop(lock(&self.0.looking));
        drop(lock(&self.0.drawing));
        Paused(self.clone())
    }
}

/// 见 [`WorldMap::pause`]。 / See [`WorldMap::pause`].
pub struct Paused(WorldMap);

impl Drop for Paused {
    fn drop(&mut self) {
        self.0.0.paused.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Shared {
    fn is_paused(&self) -> bool {
        self.paused.load(Ordering::SeqCst) != 0
    }

    /// 换成看这个世界；没有世界时返回 `false`。同一个目录里换了世界也认得出来。
    /// Look at this world from now on; `false` without one. Notices a different world in the same
    /// directory.
    fn settle_on(&self, place: Place<'_>) -> bool {
        let Some(id) = world_id(place.world_dir) else {
            lock(&self.state).open = None;
            return false;
        };
        let known = |open: &Open| {
            open.id == id
                && open.world_dir == place.world_dir
                && open.server_dir == place.server_dir
        };
        if lock(&self.state).open.as_ref().is_some_and(known) {
            return true;
        }
        let all = cache_root(place.server_dir);
        let name = cache_name(place.server_dir, place.world_dir);
        let open = Open {
            id,
            server_dir: place.server_dir.to_owned(),
            world_dir: place.world_dir.to_owned(),
            used: tidy(&all, &name, place.server_dir),
            cache: all.join(name),
            dims: BTreeMap::new(),
        };
        lock(&self.state).open = Some(open);
        true
    }

    /// 看一遍一个维度的区域文件，记下哪些变了、多了、少了。
    /// Go through the region files of a dimension and note what changed, came and went.
    fn look(&self, dim: &str) -> io::Result<()> {
        let mut state = lock(&self.state);
        let Some(open) = &mut state.open else {
            return Ok(());
        };
        let (id, folder) = (open.id, region_folder(&open.world_dir, dim));
        let cache = open.cache.clone();
        let known = open.dims.entry(dim.to_owned()).or_default();
        let first = known.looked.is_none();
        if known.looked.is_some_and(|at| at.elapsed() < LOOK_EVERY) {
            return Ok(());
        }
        let had: HashSet<_> = known.regions.keys().copied().collect();
        drop(state);

        let found = regions(&folder)?;
        let drawn = |at| Some(CacheFile::open(&region_cache(&cache, dim, at), id)?.head);
        let came: BTreeMap<_, _> = found
            .iter()
            .filter(|(at, _)| !had.contains(at))
            .map(|(&at, &now)| {
                let region = match drawn(at) {
                    Some(head) => Region::from_head(now, head),
                    None => Region {
                        now,
                        ..Region::default()
                    },
                };
                (at, region)
            })
            .collect();
        let gone = had.iter().filter(|at| !found.contains_key(at)).copied();
        let mut freed = gone
            .map(|at| remove(&region_cache(&cache, dim, at)))
            .sum::<u64>();
        // 刚换了世界时线程可能还在写上一个的，那就算了，下次开起来再收拾。
        // Right after a change of worlds the thread may still be writing for the last one; leave
        // it for the next start then.
        if first && let Ok(_still) = self.drawing.try_lock() {
            // 上次看过以后没了的区域，和写到一半留下的。
            // Regions gone since the last visit, and what was left half written.
            for (path, _) in files(&region_cache_folder(&cache, dim), 0) {
                let current = drawing_at(&path).is_some_and(|at| {
                    found.contains_key(&at) && path == region_cache(&cache, dim, at)
                });
                if !current {
                    freed += remove(&path);
                }
            }
        }

        let mut state = lock(&self.state);
        let Some(open) = state.open.as_mut().filter(|open| open.id == id) else {
            return Ok(());
        };
        open.used = open.used.saturating_sub(freed);
        let known = open.dims.entry(dim.to_owned()).or_default();
        known.looked = Some(Instant::now());
        known.regions.retain(|at, _| found.contains_key(at));
        for (at, region) in came {
            known.regions.entry(at).or_insert(region);
        }
        let now = Instant::now();
        for (at, region) in &mut known.regions {
            region.now = found[at];
            // 图被挤掉以后又变了：缓存满时不会自己重画，旧版本号会让窗口一直留着旧图。
            // Changed after its drawing was pushed out. With the cache full it is not redrawn
            // unasked, and the old version would have windows keep the old picture for good.
            if !region.stored && region.version != 0 && region.stale(now) {
                (region.seen, region.version) = (None, 0);
            }
        }
        Ok(())
    }

    fn start(self: &Arc<Self>, state: &mut State) {
        let resting = state.resting.is_some_and(|until| until > Instant::now());
        if state.working || resting || self.is_paused() {
            return;
        }
        let shared = Arc::clone(self);
        let started = thread::Builder::new()
            .name("bamboo-map".to_owned())
            .spawn(move || shared.work());
        match started {
            Ok(_) => state.working = true,
            Err(error) => warn!("画世界地图的线程起不来：{error}"),
        }
    }

    fn work(self: Arc<Self>) {
        /// 不管怎么退出的，下次都能再起一条。 / However it ends, the next request can start another.
        struct Working<'a>(&'a Shared);
        impl Drop for Working<'_> {
            fn drop(&mut self) {
                lock(&self.0.state).working = false;
            }
        }
        let working = Working(&self);
        mc_bamboo_core::thread_priority::yield_to_everyone();
        let mut painter = Painter::default();
        loop {
            let mut state = lock(&self.state);
            let Some(task) = self.next(&mut state) else {
                // 和 `start` 用同一把锁，不会有人以为还有线程在画。
                // Under the lock `start` takes, so nobody mistakes this thread for a live one.
                state.working = false;
                std::mem::forget(working);
                return;
            };
            drop(state);
            let drawing = lock(&self.drawing);
            let gentle = || self.gentle.load(Ordering::Relaxed);
            let drawn = painter.draw(&task, gentle, || self.is_paused());
            drop(drawing);
            self.finish(&task, drawn);
        }
    }

    /// 接下来画哪个：有人等着的先画，越晚要的越先；然后是离原点近的。
    /// What to draw next: what someone waits for, latest first, then whatever is closest to the
    /// origin.
    fn next(&self, state: &mut State) -> Option<Task> {
        let now = Instant::now();
        let recent = |asked: Option<Instant>| asked.is_some_and(|at| now - at < LEASE);
        if !recent(state.asked) || self.is_paused() || state.resting.is_some_and(|at| at > now) {
            return None;
        }
        state.resting = None;
        let open = state.open.as_ref()?;
        let full = open.used >= roomy(self.limit);
        let (dim, at) = open
            .dims
            .iter()
            .filter(|(_, known)| recent(known.asked))
            .flat_map(|(dim, known)| {
                let regions = known.regions.iter();
                regions
                    .filter(|(at, region)| known.due(**at, region, now))
                    // 满了就只画有人要看的，不然会一边画一边删。
                    // Once full only draw what is asked for, or drawing and deleting never ends.
                    .filter(|(_, region)| !full || region.stored || region.wanted.is_some())
                    .map(move |(at, region)| (dim, *at, region.wanted))
            })
            .min_by_key(|&(_, (x, z), wanted)| {
                let away = i64::from(x).pow(2) + i64::from(z).pow(2);
                (std::cmp::Reverse(wanted), away, z, x)
            })
            .map(|(dim, at, _)| (dim.clone(), at))?;
        let known = &open.dims[&dim];
        Some(Task {
            world: open.id,
            at,
            folder: region_folder(&open.world_dir, &dim),
            cache: open.cache.clone(),
            server_dir: open.server_dir.clone(),
            roof: roof(&dim),
            region: known.regions[&at],
            north: known.regions.get(&(at.0, at.1 - 1)).copied(),
            dim,
        })
    }

    fn finish(&self, task: &Task, drawn: Result<Drawn, Failed>) {
        let mut state = lock(&self.state);
        let State { open, resting, .. } = &mut *state;
        let Some(open) = open.as_mut().filter(|open| open.id == task.world) else {
            return;
        };
        let Some(known) = open.dims.get_mut(&task.dim) else {
            return;
        };
        let Some(region) = known.regions.get_mut(&task.at) else {
            return;
        };
        match drawn {
            Ok(drawn) => {
                *region = Region {
                    again: drawn.head.again.then(|| Instant::now() + SETTLE),
                    ..Region::from_head(drawn.head.from, drawn.head)
                };
                if drawn.north_lost
                    && let Some(north) = known.regions.get_mut(&(task.at.0, task.at.1 - 1))
                {
                    // 重画一遍，不然这边一直等着它。 / Redraw it, or this one keeps waiting for it.
                    (north.stored, north.seen) = (false, None);
                }
                open.used = open.used.saturating_add_signed(drawn.grown);
            }
            Err(Failed::Stopped) => return,
            Err(Failed::Region) => {
                // 等它变了再试。 / Try again when it changes.
                (region.seen, region.again, region.wanted) = (Some(region.now), None, None);
                return;
            }
            Err(Failed::Cache(reason)) => {
                warn!("世界地图存不下来，过一分钟再试：{reason}");
                *resting = Some(Instant::now() + REST);
                return;
            }
        }
        if open.used <= self.limit {
            return;
        }
        let (root, cache) = (cache_root(&open.server_dir), open.cache.clone());
        drop(state);
        let removed = make_room(
            &root,
            &region_cache(&cache, &task.dim, task.at),
            roomy(self.limit),
        );
        let freed: u64 = removed.iter().map(|(_, size)| size).sum();
        let mut gone: HashMap<PathBuf, HashSet<(i32, i32)>> = HashMap::new();
        for (path, _) in removed {
            if let (Some(folder), Some(at)) = (path.parent(), drawing_at(&path)) {
                gone.entry(folder.to_owned()).or_default().insert(at);
            }
        }
        let mut state = lock(&self.state);
        let Some(open) = state.open.as_mut().filter(|open| open.id == task.world) else {
            return;
        };
        open.used = open.used.saturating_sub(freed);
        for (dim, known) in &mut open.dims {
            for at in gone
                .get(&region_cache_folder(&cache, dim))
                .into_iter()
                .flatten()
            {
                if let Some(region) = known.regions.get_mut(at) {
                    // 版本留着：看过它的窗口手里还有。 / Keep the version: windows still have it.
                    region.stored = false;
                }
            }
        }
    }

    /// 缓存文件不能用了。 / A cache file is of no use any more.
    fn lost(self: &Arc<Self>, id: u64, dim: &str, at: (i32, i32), wanted: Option<u64>) {
        let mut state = lock(&self.state);
        let open = state.open.as_mut().filter(|open| open.id == id);
        let known = open.and_then(|open| open.dims.get_mut(dim));
        if let Some(region) = known.and_then(|known| known.regions.get_mut(&at)) {
            region.stored = false;
            region.wanted = wanted;
            self.start(&mut state);
        }
    }
}

impl Open {
    fn shows(&self, place: Place<'_>) -> bool {
        self.world_dir == place.world_dir
            && self.server_dir == place.server_dir
            && world_id(place.world_dir) == Some(self.id)
    }
}

/// 是哪一个世界：目录本身的编号和建立时间。改名、存盘都不变，换进来另一个就变。
/// Which world this is: the identity of the directory itself and when it was made. Renaming and
/// saving keep it, swapping in another changes it.
fn world_id(world_dir: &Path) -> Option<u64> {
    let dir = Dir::open_ambient_dir(world_dir, ambient_authority()).ok()?;
    let meta = dir.dir_metadata().ok()?;
    let made = meta.created().ok();
    let made = made.and_then(|at| at.into_std().duration_since(UNIX_EPOCH).ok());
    let made = made.map_or(0, |at| at.as_nanos() as u64);
    Some(cache::hash(
        &[meta.ino().to_le_bytes(), made.to_le_bytes()].concat(),
    ))
}

/// 存过区块的维度，原版三个在前。名字都是从磁盘上列出来的，来要的只能从里面挑。
/// Dimensions with saved chunks, the vanilla three first. The names all come from listing the disk,
/// and a request can only pick among them.
fn dimensions(world_dir: &Path) -> Vec<String> {
    fn walk(folder: &Path, name: &str, deep: usize, found: &mut Vec<String>) {
        if deep > 1 && has_regions(&folder.join("region")) {
            found.push(name.to_owned());
        }
        let Ok(entries) = fs::read_dir(folder) else {
            return;
        };
        for entry in entries.flatten() {
            let Ok(next) = entry.file_name().into_string() else {
                continue;
            };
            let allowed = |c: char| matches!(c, 'a'..='z' | '0'..='9' | '_' | '.' | '-');
            let own = deep > 1 && ["region", "entities", "poi", "data"].contains(&&*next);
            if deep > DEEPEST || own || !next.chars().all(allowed) || !entry.path().is_dir() {
                continue;
            }
            let name = match deep {
                0 => next,
                1 => format!("{name}:{next}"),
                _ => format!("{name}/{next}"),
            };
            walk(&entry.path(), &name, deep + 1, found);
        }
    }
    let mut found = Vec::new();
    walk(&world_dir.join("dimensions"), "", 0, &mut found);
    let vanilla = |name: &String| DimensionFacts::all().position(|facts| facts.key == name);
    found.sort_unstable_by_key(|name| (vanilla(name).unwrap_or(usize::MAX), name.clone()));
    found
}

fn has_regions(folder: &Path) -> bool {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    entries
        .filter_map(|entry| entry.file_name().into_string().ok())
        .any(|name| RegionPos::from_file_name(&name).is_some())
}

/// 顶上有没有基岩。数据包加的维度不知道，看区块自己。
/// Whether there is bedrock overhead. For dimensions from data packs the chunks have to tell.
fn roof(dim: &str) -> Roof {
    match DimensionFacts::by_key(dim) {
        Some(facts) if facts.has_ceiling => Roof::Below(facts.min_y + facts.logical_height - 1),
        Some(_) => Roof::None,
        None => Roof::Guess,
    }
}

fn dimension_path(root: &Path, dim: &str) -> PathBuf {
    dim.split([':', '/'])
        .fold(root.to_owned(), |path, part| path.join(part))
}

fn region_folder(world_dir: &Path, dim: &str) -> PathBuf {
    dimension_path(&world_dir.join("dimensions"), dim).join("region")
}

/// 一个维度里的区域文件。只认官方会写的名字，世界边界外的不要。
/// The region files of a dimension: only names vanilla writes, and none beyond the world border.
fn regions(folder: &Path) -> io::Result<BTreeMap<(i32, i32), FileState>> {
    let mut found = BTreeMap::new();
    let entries = match fs::read_dir(folder) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(found),
        entries => entries?,
    };
    for entry in entries.flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let Some(at) = RegionPos::from_file_name(&name) else {
            continue;
        };
        let inside = |at: i32| (-FURTHEST..=FURTHEST).contains(&at);
        if at.file_name() != name || !inside(at.x) || !inside(at.z) {
            continue;
        }
        // 管道、设备这些打开就会卡住。 / Opening a pipe or a device could hang.
        let meta = fs::metadata(entry.path()).ok();
        if let Some(meta) = meta.filter(fs::Metadata::is_file) {
            found.insert((at.x, at.z), file_state(&meta));
        }
    }
    Ok(found)
}

fn file_state(meta: &fs::Metadata) -> FileState {
    let modified = meta.modified().unwrap_or(UNIX_EPOCH);
    let since = modified.duration_since(UNIX_EPOCH).unwrap_or_default();
    FileState {
        len: meta.len(),
        modified: since.as_nanos() as u64,
    }
}

/// 是不是刚刚的事。时钟被调回去过的不算，不然要等到那时候。
/// Whether that was just now. Times ahead of a clock that was set back do not count.
fn just_now(at: Duration) -> bool {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.is_ok_and(|now| now.abs_diff(at) < SETTLE)
}

fn cache_root(server_dir: &Path) -> PathBuf {
    server_dir.join("cache").join("map")
}

/// 世界在缓存里的目录名。名字不适合当目录名、或者不在服务器目录里的，用一串散列代替。
/// The folder of a world in the cache. A hash stands in for names that do not fit as a folder and
/// for worlds outside the server directory.
fn cache_name(server_dir: &Path, world_dir: &Path) -> String {
    let inside = world_dir.strip_prefix(server_dir).ok();
    match inside.and_then(Path::to_str) {
        Some(name) if backup::safe_name(name) && !name.starts_with('~') => name.to_owned(),
        _ => {
            let path = world_dir.as_os_str().as_encoded_bytes();
            format!("~{:016x}", cache::hash(path))
        }
    }
}

fn region_cache_folder(cache: &Path, dim: &str) -> PathBuf {
    dimension_path(cache, dim)
}

fn region_cache(cache: &Path, dim: &str, (x, z): (i32, i32)) -> PathBuf {
    region_cache_folder(cache, dim).join(format!("r.{x}.{z}.map"))
}

/// 画好的或者写到一半的一个区域是哪个；`None` 是别人的文件，不算也不删。
/// Which region a finished or half-written drawing shows. `None` is somebody else's file, neither
/// counted nor deleted.
fn drawing_at(path: &Path) -> Option<(i32, i32)> {
    let name = path.file_name()?.to_str()?;
    let stem = name
        .strip_suffix(".map")
        .or_else(|| name.strip_suffix(".part"))?;
    let at = RegionPos::from_file_name(&format!("{stem}.mca"))?;
    Some((at.x, at.z))
}

/// 删掉已经没有的世界的，返回剩下的一共多大。 / Drop what is left of deleted worlds and return
/// the size of the rest.
fn tidy(root: &Path, current: &str, server_dir: &Path) -> u64 {
    for entry in fs::read_dir(root).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let linked = entry.file_type().map_or(true, |kind| !kind.is_dir());
        if name != current && !linked && !server_dir.join(&name).is_dir() {
            clear(&entry.path());
        }
    }
    files(root, usize::MAX)
        .iter()
        .map(|(_, meta)| meta.len())
        .sum()
}

/// 删掉一个目录里画好的图和空下来的目录。别的都留着：`level-name` 写成 `cache/map` 时，这里面还有
/// 世界本身。
///
/// Delete the drawings in a folder and the folders this empties. Everything else stays: with a
/// `level-name` of `cache/map` the world itself is in here too.
fn clear(folder: &Path) {
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            clear(&entry.path());
        } else if kind.is_file() && drawing_at(&entry.path()).is_some() {
            let _ = fs::remove_file(entry.path());
        }
    }
    let _ = fs::remove_dir(folder);
}

/// 一个目录里画好的图，往下最多看 `deep` 层。
/// The drawings in a folder, up to `deep` levels down.
fn files(folder: &Path, deep: usize) -> Vec<(PathBuf, fs::Metadata)> {
    let mut found = Vec::new();
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        // 不跟着链接走。 / Links are not followed.
        match entry.metadata() {
            Ok(meta) if meta.is_file() => {
                if drawing_at(&entry.path()).is_some() {
                    found.push((entry.path(), meta));
                }
            }
            Ok(meta) if meta.is_dir() && deep != 0 => found.extend(files(&entry.path(), deep - 1)),
            _ => {}
        }
    }
    found
}

fn remove(path: &Path) -> u64 {
    let size = fs::symlink_metadata(path).map_or(0, |meta| meta.len());
    match fs::remove_file(path) {
        Ok(()) => size,
        Err(_) => 0,
    }
}

/// 到了这么多就不再自己画，超过上限时也删到这么多：留一截给有人要看的。
/// Where drawing ahead stops, and what is deleted down to when over the limit. The rest is room for
/// what someone asks to see.
fn roomy(limit: u64) -> u64 {
    limit / 10 * 9
}

/// 从最早画的删起，删到不超过 `limit`。返回删了哪些、各多大。
/// Delete the oldest drawings down to `limit`. Returns what went and how large each was.
fn make_room(root: &Path, keep: &Path, limit: u64) -> Vec<(PathBuf, u64)> {
    let mut all = files(root, usize::MAX);
    all.sort_by_cached_key(|(_, meta)| meta.modified().unwrap_or(UNIX_EPOCH));
    let mut used: u64 = all.iter().map(|(_, meta)| meta.len()).sum();
    let mut removed = Vec::new();
    for (path, meta) in all {
        if used <= limit {
            break;
        }
        if path != keep && fs::remove_file(&path).is_ok() {
            used -= meta.len();
            removed.push((path, meta.len()));
        }
    }
    removed
}
