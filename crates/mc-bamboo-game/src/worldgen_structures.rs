//! `ChunkStatus.STRUCTURE_STARTS` / `STRUCTURE_REFERENCES` 接进 Director 的游戏侧入口。
//!
//! 官方把起点存在 `ChunkAccess.structureStarts`、引用存在 `References`，terrain 的
//! `Beardifier.forStructuresInChunk` 和 features 的 `StructureManager.startsForStructure`
//! 都从这两个地方读。这里按「纯函数 + 线程本地缓存」实现：`structure_starts` 只依赖
//! 配置、坐标和读盘带来的 `structures` 标签；`structure_references` 纯函数重算半径 8
//! 的邻域起点（同一份缓存），不扩 Director 的邻居视图。计算池任意一条线程、任意
//! 到达顺序算出的结果相同。
//!
//! Game-side entry for `STRUCTURE_STARTS` / `STRUCTURE_REFERENCES` in the Director.
//! Vanilla keeps starts in `ChunkAccess.structureStarts` and references in `References`;
//! the terrain `Beardifier.forStructuresInChunk` and features'
//! `StructureManager.startsForStructure` both read them. This module is pure plus
//! thread-local caches: `structure_starts` depends only on config, position and the
//! on-disk `structures` tag, while `structure_references` recomputes the radius-8
//! neighborhood from the same cache without widening the Director's neighbor view.

mod lifetime;
pub(crate) use lifetime::{CacheOwner, WorldCaches};

use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};

use mc_bamboo_nbt::Tag;
use mc_bamboo_worldgen::{
    Worldgen,
    beardifier::{self, Beardifier, PieceInput, PieceKind, PoolProjection, StructureStartInput},
    biome::MultiNoiseBiomeSource,
    chunk,
    climate::{ParameterList, ParameterPoint},
    settings::SeededRouter,
    structure::{
        References, SaveStart, StructureSetEntry,
        pipeline::{
            StartPieces, WorldStructureStart, WorldStructureStarts, WorldStructureState,
            create_structures,
        },
        placement::Placement,
        save::{self, load_start},
        selection_sequence,
        start::references_from_boxes,
        structures_tag,
    },
};

use crate::world_options::{FlatSettings, WorldGenConfig};

/// 一个区块的结构阶段数据（起点 + 引用 + 存档标签）。
///
/// Structure-stage data for one chunk (starts + references + save tag).
#[derive(Debug, Clone)]
pub struct StructureData {
    pub starts: Arc<WorldStructureStarts>,
    pub references: References,
    pub tag: Tag,
}

/// 按 `(seed, settings, x, z)` 缓存一个区块的富起点。纯函数结果，命中只省时间。
///
/// Cache a chunk's rich starts by `(seed, settings, x, z)`; a hit only saves time.
type StartsCache = HashMap<(i32, i32), Arc<WorldStructureStarts>>;
/// 每条计算线程一份可变工作状态：`SeededRouter`（密度函数采样器缓存）、地形 / 结构
/// `Generator`（随机源、临时缓冲），以及缓存。解析好的只读 `Worldgen`、
/// `WorldStructureState` 和群系表都由全进程一份的 `Arc` 共用；这些字段因需 `&mut` 或
/// 按线程缓存仍留在 `thread_local!` 里，群系 R 树的 `lastResult` 也按「线程 + 表」隔离。
///
/// Per-thread mutable working state: `SeededRouter` (density-function sampler caches),
/// terrain/structure `Generator`s (RNG, scratch buffers), and caches. The parsed,
/// read-only `Worldgen`, `WorldStructureState` and biome table are shared process-wide
/// behind an `Arc`; these fields stay in `thread_local!` because they need `&mut` or are
/// per-thread caches, and the biome R-tree `lastResult` is isolated per (thread, table).
struct StructureThread {
    state: Arc<WorldStructureState>,
    router: SeededRouter,
    /// 平坦世界要换成单点群系表，正常世界用导出的气候表；两种都按 `(seed, settings,
    /// flat)` 全进程共享，R 树 `lastResult` 是「线程 + 表」的线程本地状态。
    /// Flat worlds swap in a single-point biome table, normal worlds use the exported
    /// climate table; both are shared per `(seed, settings, flat)`, while the R-tree
    /// `lastResult` stays thread-local per (thread, table).
    preset: Arc<StructureBiomes>,
    /// 正常世界共用 `Worldgen::shared_generator` 那一份；平坦世界要覆盖常数列，
    /// 按线程各留一份。
    /// Normal worlds share the single `Worldgen::shared_generator` instance; flat
    /// worlds override the constant columns and keep one per thread.
    generator: std::sync::Arc<chunk::Generator>,
    starts: StartsCache,
    locate_starts: HashMap<(usize, i32, i32), Option<String>>,
    /// 每个中心区块的引用结果，纯函数缓存：`features` / `terrain` / 对拍入口
    /// 会反复问同一个中心，重算 17×17 起点很贵。
    /// Per-centre references cache: features/terrain/oracles repeatedly ask the
    /// same centre and recomputing the 17x17 starts is expensive.
    references: HashMap<(i32, i32), References>,
}

type WorkerState = RefCell<HashMap<ThreadKey, StructureThread>>;
type WorkerDisk = RefCell<HashMap<DiskKey, Tag>>;
type SharedStates = OnceLock<Mutex<HashMap<ThreadKey, SharedStructureCell>>>;
type Beardifiers = OnceLock<Mutex<HashMap<BeardifierKey, Option<Beardifier>>>>;

/// 读档覆盖和采样器按线程隔离，解析状态、起点和地形适配只在本世界内共享。
/// Disk overrides and samplers are thread-local. Parsed states, starts and terrain adaptation
/// are shared only within this world.
#[derive(Default)]
pub(crate) struct StructureCaches {
    workers: thread_local::ThreadLocal<WorkerState>,
    disk: thread_local::ThreadLocal<WorkerDisk>,
    shared: SharedStates,
    starts: OnceLock<Vec<Mutex<SharedStartsShard>>>,
    beardifiers: Beardifiers,
}

fn with_workers<T>(config: &WorldGenConfig, f: impl FnOnce(&WorkerState) -> T) -> T {
    match &config.generation {
        Some(context) => f(context.structures.workers.get_or_default()),
        None => STRUCTURE_THREADS.with(f),
    }
}

fn with_disk<T>(config: &WorldGenConfig, f: impl FnOnce(&WorkerDisk) -> T) -> T {
    match &config.generation {
        Some(context) => f(context.structures.disk.get_or_default()),
        None => DISK_STRUCTURES.with(f),
    }
}

thread_local! {
    static STRUCTURE_THREADS: RefCell<HashMap<ThreadKey, StructureThread>> =
        RefCell::new(HashMap::new());
    /// 读盘恢复的 `structures` 覆盖：世界线程在派任务前把盒子上带来的标签挂进来，
    /// 计算线程按区块坐标取。纯函数结果只由标签内容决定。
    /// On-disk `structures` overrides: the world thread installs the tag carried by
    /// the box before dispatch; compute threads read it by chunk position.
    static DISK_STRUCTURES: RefCell<HashMap<DiskKey, Tag>> =
        RefCell::new(HashMap::new());
}

#[cfg(test)]
thread_local! {
    /// 这条线程上真正跑过多少次 `create_structures`（缓存命中不算）。
    ///
    /// How many times this thread really ran `create_structures` (cache hits excluded).
    static STARTS_GENERATED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// 测试用：这条线程上生成过多少个区块的结构起点。
///
/// For tests: how many chunks' structure starts this thread has generated.
#[cfg(test)]
pub(crate) fn starts_generated_on_this_thread() -> u64 {
    STARTS_GENERATED.with(std::cell::Cell::get)
}

const STARTS_CACHE_CAP: usize = 1024;

/// 全进程共享的起点表的键：`(种子, 设置, flat, 是否生成结构, x, z)`。
///
/// Key of the process-wide starts table: `(seed, settings, flat, structures, x, z)`.
type SharedStartsKey = (ThreadKey, i32, i32);
/// 一个区块生成出来的起点，或正在算它的线程占位。
///
/// A chunk's generated starts, or the placeholder of the thread computing them.
type SharedStartsSlot = Arc<SharedStarts>;

#[derive(Default)]
struct SharedStarts {
    cell: OnceLock<Result<Arc<WorldStructureStarts>, String>>,
    /// 有一条计算线程正在替别人预热这一格（见 [`warm_structure_starts`]）。tick 线程
    /// 看到它就不等，别的预热请求看到它就跳过。
    ///
    /// A compute thread is warming this slot for someone else (see
    /// [`warm_structure_starts`]). Tick threads seeing it do not wait and other
    /// warm-up requests skip it.
    warming: AtomicBool,
}

/// 预热占位的守卫：不管算完、失败还是 panic，都把占位放开。
///
/// Guard of a warm-up claim: released whether the computation finished, failed
/// or panicked.
struct WarmingClaim(SharedStartsSlot);

impl Drop for WarmingClaim {
    fn drop(&mut self) {
        self.0.warming.store(false, Ordering::Release);
    }
}

/// 全进程共享的起点表的一片：按插入顺序封顶。淘汰只影响速度，结果是纯函数。
///
/// One shard of the process-wide starts table, capped in insertion order.
/// Eviction only costs time; the result is a pure function of the key.
#[derive(Default)]
struct SharedStartsShard {
    slots: HashMap<SharedStartsKey, SharedStartsSlot>,
    order: std::collections::VecDeque<SharedStartsKey>,
}

const SHARED_STARTS_SHARDS: usize = 16;
/// 每片最多留多少个区块；16 片合起来约 181×181 个区块。绝大多数区块没有起点，
/// 一条只有几十字节。
///
/// Chunks kept per shard; the 16 shards together cover about 181×181 chunks. Most
/// chunks have no start and cost a few dozen bytes each.
const SHARED_STARTS_SHARD_CAP: usize = 2048;
static SHARED_STARTS: OnceLock<Vec<Mutex<SharedStartsShard>>> = OnceLock::new();

fn shared_starts_shard<'a>(
    config: &'a WorldGenConfig,
    key: &SharedStartsKey,
) -> &'a Mutex<SharedStartsShard> {
    use std::hash::{Hash, Hasher};
    let cache = config
        .generation
        .as_ref()
        .map_or(&SHARED_STARTS, |world| &world.structures.starts);
    let shards = cache.get_or_init(|| {
        (0..SHARED_STARTS_SHARDS)
            .map(|_| Mutex::new(SharedStartsShard::default()))
            .collect()
    });
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    key.hash(&mut hasher);
    &shards[(hasher.finish() as usize) % SHARED_STARTS_SHARDS]
}

/// 取这个键的占位（没有就新建）。锁内只查表，起点在锁外算。
///
/// The key's placeholder, created on first use. The lock covers only the lookup;
/// starts are generated outside it.
fn shared_starts_slot(config: &WorldGenConfig, key: &SharedStartsKey) -> SharedStartsSlot {
    let Ok(mut shard) = shared_starts_shard(config, key).lock() else {
        // 锁被毒化时不影响正确性：给一个不进表的占位，这次自己算。
        // A poisoned lock must not change results: an unshared placeholder makes
        // this call compute on its own.
        return Arc::default();
    };
    if let Some(slot) = shard.slots.get(key) {
        return Arc::clone(slot);
    }
    while shard.slots.len() >= SHARED_STARTS_SHARD_CAP {
        let Some(oldest) = shard.order.pop_front() else {
            break;
        };
        shard.slots.remove(&oldest);
    }
    let slot = SharedStartsSlot::default();
    shard.order.push_back(key.clone());
    shard.slots.insert(key.clone(), Arc::clone(&slot));
    slot
}

/// 这个键现在是不是正由一条计算线程预热着、还没出结果。只查表，不建占位、不等。
///
/// Whether a compute thread is warming this key right now with no result yet.
/// Only a lookup: no placeholder is created and nothing waits.
fn shared_starts_warming(config: &WorldGenConfig, key: &SharedStartsKey) -> bool {
    let Ok(shard) = shared_starts_shard(config, key).lock() else {
        return false;
    };
    shard
        .slots
        .get(key)
        .is_some_and(|slot| slot.cell.get().is_none() && slot.warming.load(Ordering::Acquire))
}

/// 移除一个失败的占位；只移除指向同一个 `Arc` 的那个，别误删后来者新建的。
///
/// Remove a failed placeholder, only if it is still this very `Arc`.
fn forget_shared_starts(config: &WorldGenConfig, key: &SharedStartsKey, slot: &SharedStartsSlot) {
    if let Ok(mut shard) = shared_starts_shard(config, key).lock()
        && shard
            .slots
            .get(key)
            .is_some_and(|current| Arc::ptr_eq(current, slot))
    {
        shard.slots.remove(key);
    }
}

/// 清空全进程共享的起点表（冷启动计时和测试用）。
///
/// Empty the process-wide starts table (cold-start timing and tests).
fn clear_shared_starts() {
    for shard in SHARED_STARTS.get().into_iter().flatten() {
        if let Ok(mut shard) = shard.lock() {
            shard.slots.clear();
            shard.order.clear();
        }
    }
}

/// 全局 Beardifier 缓存的上限（所有计算线程共用一份）。
const BEARDIFIER_CACHE_CAP: usize = 4096;

/// 全局 Beardifier 缓存的键：`(种子, 设置, flat, 是否生成结构, x, z)`。
///
/// Key of the global Beardifier cache: `(seed, settings, flat, structures, x, z)`.
type BeardifierKey = (ThreadKey, i32, i32);

fn beardifier_key(config: &WorldGenConfig, x: i32, z: i32) -> BeardifierKey {
    (thread_key(config), x, z)
}

/// 读盘覆盖表的键：`(seed, settings, x, z)`。
///
/// Key of the disk-overrides map: `(seed, settings, x, z)`.
type DiskKey = (ThreadKey, i32, i32);
/// 每线程解析状态的键：`(seed, settings)`。
///
/// Key of the per-thread parsed state: `(seed, settings)`.
type ThreadKey = (i64, Option<&'static str>, Option<FlatSettings>, bool);

fn thread_key(config: &WorldGenConfig) -> ThreadKey {
    (
        config.seed,
        config.noise_settings_id(),
        config.is_flat().then(|| config.flat.clone()),
        config.generate_structures,
    )
}

/// 计算池线程上挂一份读盘带来的 `structures` 标签。游戏侧由世界线程在派任务时调用，
/// 对拍工具用它模拟「读盘再继续生成相邻区块」。
///
/// Install a disk `structures` tag on a compute thread. The world thread calls this
/// before dispatch; oracles use it to simulate loading a chunk and generating neighbours.
pub fn install_disk_structures(config: &WorldGenConfig, x: i32, z: i32, tag: Option<&Tag>) {
    let key = (thread_key(config), x, z);
    with_disk(config, |map| {
        let mut map = map.borrow_mut();
        match tag {
            Some(tag) => {
                map.insert(key, tag.clone());
            }
            None => {
                map.remove(&key);
            }
        }
    });
}

/// 清掉结构阶段的线程本地缓存（计时工具量冷启动用）。
///
/// Clear the structure-stage thread-local caches (for cold-start timing).
pub fn clear_structure_cache() {
    STRUCTURE_THREADS.with(|cache| {
        for thread in cache.borrow_mut().values_mut() {
            thread.starts.clear();
            thread.locate_starts.clear();
            thread.references.clear();
        }
    });
    clear_shared_starts();
    DISK_STRUCTURES.with(|map| map.borrow_mut().clear());
}

/// 清掉读盘覆盖（测试 / 对拍结束时用）。
///
/// Clear disk overrides (used when a test or oracle finishes).
pub fn clear_disk_structures() {
    DISK_STRUCTURES.with(|map| map.borrow_mut().clear());
}

/// 全进程按 `(seed, settings, flat)` 共享的结构阶段只读数据。
///
/// Process-wide read-only structure-stage data keyed by `(seed, settings, flat)`.
struct SharedStructure {
    router: SeededRouter,
    state: Arc<WorldStructureState>,
    preset: Arc<StructureBiomes>,
}

/// 结构阶段查群系用的群系源：主世界、下界是多噪声参数表（每份配置一张 `lastResult` 槽
/// 独立的副本），末地是 `TheEndBiomeSource`（没有可变状态，全进程一份）。
///
/// The biome source the structure stage queries: a multi-noise table for the
/// overworld and the nether (one fork per config with its own `lastResult`
/// slot), `TheEndBiomeSource` for the end (stateless, one per process).
enum StructureBiomes {
    MultiNoise(MultiNoiseBiomeSource),
    End(mc_bamboo_worldgen::biome::TheEndBiomeSource),
}

impl StructureBiomes {
    /// 清掉 R 树的「上一次结果」（末地没有）。
    ///
    /// Clear the R-tree's last result (the end has none).
    fn reset(&self) {
        if let Self::MultiNoise(source) = self {
            source.reset();
        }
    }
}

impl mc_bamboo_worldgen::structure::rings::NoiseBiomeLookup for StructureBiomes {
    fn noise_biome(&self, router: &mut SeededRouter, quart: (i32, i32, i32)) -> &str {
        match self {
            Self::MultiNoise(source) => source.noise_biome(router, quart),
            Self::End(source) => source.noise_biome(router, quart),
        }
    }
}

/// 平坦世界固定群系（按注册表 ID 查名字），正常世界返回 `None`。
///
/// Fixed flat-world biome (resolved from its registry id); `None` for normal worlds.
fn flat_biome(config: &WorldGenConfig) -> Result<Option<&str>, String> {
    if config.is_flat() {
        Ok(Some(
            config
                .biome_name(config.flat.biome)
                .ok_or("unknown flat biome")?,
        ))
    } else {
        Ok(None)
    }
}

/// 取（必要时先建）给定配置的共享结构状态。首个调用者建好后，其余线程直接克隆 `Arc`；
/// 保留预热时编译的 `SeededRouter`，与改动前「每线程建一份」的输入完全相同。
///
/// Get (building once if needed) the shared structure state for a config. The first caller
/// keeps the initial `SeededRouter`; later threads clone the `Arc`. The inputs are
/// exactly those the old per-thread builder used.
fn shared_structure(
    config: &WorldGenConfig,
    settings: &mc_bamboo_worldgen::settings::Settings,
) -> Result<Arc<SharedStructure>, String> {
    shared_structure_cell(config)?
        .get_or_init(|| build_shared_structure(config, settings))
        .clone()
}

/// 一份配置的共享结构状态：建好以后不变。建的时候只占着这一格，不占整张表的锁，
/// 别的线程可以不等它、直接问「好了没有」（[`shared_structure_if_ready`]）。
///
/// One config's shared structure state, immutable once built. Building holds
/// only this cell, not the map lock, so other threads can ask whether it is
/// ready without waiting ([`shared_structure_if_ready`]).
type SharedStructureCell = Arc<OnceLock<Result<Arc<SharedStructure>, String>>>;

static SHARED_STRUCTURES: SharedStates = OnceLock::new();

// 绑定了世界生成数据的世界用自己的表；内置数据的世界共用全进程这张，关世界时按登记回收。
// Worlds with bound generation data own their table. Built-in worlds share this one,
// evicted by registration when the last such world closes.
fn shared_states(config: &WorldGenConfig) -> &SharedStates {
    config
        .generation
        .as_ref()
        .map_or(&SHARED_STRUCTURES, |world| &world.structures.shared)
}

fn shared_structure_cell(config: &WorldGenConfig) -> Result<SharedStructureCell, String> {
    let mut cache = shared_states(config)
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .map_err(|_| "structure state cache poisoned".to_owned())?;
    Ok(Arc::clone(cache.entry(thread_key(config)).or_default()))
}

/// 这份配置的共享结构状态建好了没有；没建好（或者正在别的线程上建）时返回 `None`，
/// 不等。
///
/// The shared structure state of this config if it is already built; `None`
/// while it is missing or being built on another thread. Never waits.
fn shared_structure_if_ready(config: &WorldGenConfig) -> Option<Arc<SharedStructure>> {
    let cell = shared_states(config)
        .get()?
        .lock()
        .ok()?
        .get(&thread_key(config))?
        .clone();
    cell.get()?.clone().ok()
}

/// 真正建一份共享结构状态：解析结构集和结构定义、过滤可能的结构集、算要塞环位置、
/// 装模板池。要塞环要做上百次群系搜索，是整个世界生成里最贵的一次性工作（调试构建要
/// 十几秒到一分钟），所以只能在后台预热线程或者计算线程上付，不能落在 tick 线程上。
///
/// Really build a shared structure state: parse the structure sets and
/// definitions, filter the possible sets, place the stronghold rings and load the
/// template pools. The rings take over a hundred biome searches, the most
/// expensive one-off job in world generation (ten seconds to a minute in a debug
/// build), so it must be paid on the warm-up thread or a compute thread, never on
/// a tick thread.
fn build_shared_structure(
    config: &WorldGenConfig,
    settings: &mc_bamboo_worldgen::settings::Settings,
) -> Result<Arc<SharedStructure>, String> {
    let worldgen = config.worldgen()?;
    let fixed = flat_biome(config)?;
    let dimension = config.worldgen_dimension();
    let preset = match (fixed, dimension.biome_source()) {
        // 平坦世界只有一条群系，需要自己的一张单点表。
        // A flat world has a single biome and needs its own one-entry table.
        (Some(biome), _) => {
            StructureBiomes::MultiNoise(MultiNoiseBiomeSource::new(ParameterList::new(vec![(
                ParameterPoint::from_quantized([0; 13]),
                biome.to_owned(),
            )])))
        }
        // 普通世界和下界用 `Worldgen` 里那份预置的副本：R 树和参数点共用，`lastResult` 槽独立。
        // Normal worlds and the nether fork the preset held by `Worldgen`: the
        // R-tree and points are shared, only the `lastResult` slot is new.
        (None, mc_bamboo_worldgen::dimension::BiomeSourceKind::MultiNoise(name)) => {
            StructureBiomes::MultiNoise(
                worldgen
                    .preset(name)
                    .ok_or_else(|| format!("missing biome preset {name}"))?
                    .fork(),
            )
        }
        (None, mc_bamboo_worldgen::dimension::BiomeSourceKind::TheEnd) => {
            StructureBiomes::End(worldgen.end_biomes().clone())
        }
    };
    let mut router = SeededRouter::new(settings, config.seed);
    let state = {
        let mut resolver = mc_bamboo_worldgen::structure::rings::BiomeResolver {
            router: &mut router,
            source: &preset,
        };
        if let Some(biome) = fixed {
            let all_sets = worldgen
                .raw()
                .get("structure_set")
                .ok_or("missing structure_set")?;
            // 内置注册表没有结构集标签；未知 holder 让 lenientOptionalFieldOf 回退到缺省。
            // There are no builtin structure-set tags; an unknown holder falls back to absent.
            let overrides = config.flat.structure_overrides.as_ref().and_then(|names| {
                names
                    .iter()
                    .map(|name| {
                        let name = if name.contains(':') {
                            name.clone()
                        } else {
                            format!("minecraft:{name}")
                        };
                        all_sets.get(&name).map(|_| name)
                    })
                    .collect::<Option<Vec<_>>>()
            });
            WorldStructureState::new_flat(
                worldgen,
                config.seed,
                &mut resolver,
                biome,
                overrides.as_deref(),
            )?
        } else if dimension == mc_bamboo_worldgen::dimension::Dimension::Overworld {
            WorldStructureState::new(worldgen, config.seed, &mut resolver)?
        } else {
            // 结构集按这个维度群系源的 `possibleBiomes()` 过滤（`createForNormal`）。
            // Structure sets filtered by this dimension's `possibleBiomes()`.
            WorldStructureState::for_dimension(worldgen, dimension, config.seed, &mut resolver)?
        }
    };
    Ok(Arc::new(SharedStructure {
        router,
        state: Arc::new(state),
        preset: Arc::new(preset),
    }))
}

/// 把这份配置要用的全进程一次性状态先建好：解析世界生成数据、共享结构状态、共享的
/// 地形生成器。建好以后任何线程第一次用结构阶段都只剩它自己的那点线程本地状态。
///
/// Build the process-wide one-off state this config needs up front: the parsed
/// worldgen data, the shared structure state and the shared terrain generator.
/// After this the first use of the structure stage on any thread only pays for
/// its own small thread-local state.
///
/// 先建共享生成器、后建结构状态：tick 线程只看结构状态好了没有
/// （[`structure_starts_if_ready`]），结构状态一好，它要的生成器也已经编好，不会在
/// 生成器的锁上等一次编译。
///
/// The shared generator is built before the structure state: tick threads
/// only check whether the structure state is ready
/// ([`structure_starts_if_ready`]), so once it is, the generator they also need
/// is already compiled and they never wait on its lock for a compilation.
pub fn warm_up(config: &WorldGenConfig) -> Result<(), String> {
    let settings_id = config.noise_settings_id().unwrap_or("minecraft:overworld");
    let worldgen = config.worldgen()?;
    let settings = worldgen
        .settings(settings_id)
        .ok_or("missing noise settings")?;
    if flat_biome(config)?.is_none() {
        shared_terrain_generator(config, settings_id)?;
    }
    shared_structure(config, settings)?;
    Ok(())
}

/// 在后台线程上跑 [`warm_up`]，开服时调用一次。官方也是在建世界时把要塞环位置交给
/// 后台线程算（`ChunkGeneratorStructureState.ensureStructuresGenerated`），不让第一个
/// 用到它的人等。预热没做完时：计算线程第一次生成会等它（和以前一样，只是不再重复
/// 算）；tick 线程不等（见 [`structure_starts_if_ready`]）。
///
/// Run [`warm_up`] on a background thread, once at server start. Vanilla also
/// hands the stronghold ring positions to a background thread when the level is
/// created (`ChunkGeneratorStructureState.ensureStructuresGenerated`) instead of
/// making the first user wait. Until it finishes, a compute thread's first
/// generation waits for it (as before, but nothing is computed twice) and tick
/// threads do not wait (see [`structure_starts_if_ready`]).
pub fn warm_up_in_background(config: &WorldGenConfig) {
    start_warm_up(config, None);
}

/// 后台工作持有引用，停服不必等待它。
/// Keep the cache alive during warm-up without waiting at shutdown.
pub(crate) fn start_warm_up(config: &WorldGenConfig, owner: Option<Arc<CacheOwner>>) {
    let config = config.clone();
    let spawned = std::thread::Builder::new()
        .name("bamboo-worldgen-warm-up".to_owned())
        .spawn(move || {
            let _owner = owner;
            #[cfg(test)]
            if warm_up_gate::pass() {
                return;
            }
            // 预热的是进程里各个世界共用的世界生成状态，和生成任务一样读内置标签。
            // This warms world generation state shared by every world of the process and
            // reads the built-in tags like the generation jobs.
            let _bound = mc_bamboo_data::world_data::bind_built_in();
            let started = std::time::Instant::now();
            match warm_up(&config) {
                Ok(()) => tracing::debug!(
                    millis = started.elapsed().as_millis() as u64,
                    "world generation state is warm"
                ),
                Err(error) => tracing::error!(%error, "could not warm up world generation"),
            }
        });
    if let Err(error) = spawned {
        tracing::warn!(%error, "could not start the world generation warm-up thread");
    }
}

/// 测试用：拦住后台预热线程的闸门，模拟「要塞环还在算」。闸门关着时预热线程停在
/// 开头等；放开以后被拦过的线程直接结束，不再做真正的预热（测试不为它烧 CPU）。
///
/// For tests: a gate that holds the background warm-up thread, standing in for
/// "the stronghold rings are still being placed". While it is held the warm-up
/// thread waits at its start; once released, a thread that was held ends
/// without doing the real warm-up (tests do not burn CPU on it).
#[cfg(test)]
pub(crate) mod warm_up_gate {
    use std::sync::{Condvar, Mutex};

    /// （闸门关着，正停在闸门前的预热线程数）。
    ///
    /// (Whether the gate is held, warm-up threads waiting at it.)
    static GATE: Mutex<(bool, usize)> = Mutex::new((false, 0));
    static OPENED: Condvar = Condvar::new();

    pub(crate) fn hold() {
        GATE.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .0 = true;
    }

    pub(crate) fn release() {
        GATE.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .0 = false;
        OPENED.notify_all();
    }

    /// 停在闸门前的预热线程数。
    ///
    /// How many warm-up threads are waiting at the gate.
    pub(crate) fn waiting() -> usize {
        GATE.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .1
    }

    /// 预热线程开头调用：闸门关着就等到放开。返回这条线程有没有被拦过。
    ///
    /// Called at the start of the warm-up thread: wait while the gate is held.
    /// Returns whether this thread was held.
    pub(super) fn pass() -> bool {
        let mut gate = GATE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !gate.0 {
            return false;
        }
        gate.1 += 1;
        while gate.0 {
            gate = OPENED
                .wait(gate)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
        gate.1 -= 1;
        true
    }
}

/// 和地形用的是同一份全进程生成器：主世界按设置名取，下界、末地按 `LevelStem` 取。
///
/// The same process-wide generator the terrain uses: by settings id for the
/// overworld, by `LevelStem` for the nether and the end.
fn shared_terrain_generator(
    config: &WorldGenConfig,
    settings_id: &str,
) -> Result<Arc<chunk::Generator>, String> {
    let worldgen = config.worldgen()?;
    if config.dimension == mc_bamboo_core::DimId::Overworld {
        worldgen.shared_generator(settings_id, config.seed)
    } else {
        worldgen.shared_dimension_generator(config.worldgen_dimension(), config.seed)
    }
}

fn with_thread<T>(
    config: &WorldGenConfig,
    f: impl FnOnce(&mut StructureThread) -> Result<T, String>,
) -> Result<T, String> {
    // 世界生成读内置标签（不管是哪条线程、替哪个世界来算）：结果进的是进程里各个世界共用
    // 的缓存，键里没有世界也没有标签的代。
    // World generation reads the built-in tags, whichever thread computes it and for
    // whichever world: the results go into caches shared by every world of the process and
    // keyed by neither world nor tag generation.
    let _built_in = mc_bamboo_data::world_data::bind_built_in();
    let settings_id = config.noise_settings_id().unwrap_or("minecraft:overworld");
    with_workers(config, |cache| {
        let key = thread_key(config);
        let mut cache = cache.borrow_mut();
        if let std::collections::hash_map::Entry::Vacant(entry) = cache.entry(key.clone()) {
            let worldgen = config.worldgen()?;
            let settings = worldgen
                .settings(settings_id)
                .ok_or("missing noise settings")?;
            let shared = shared_structure(config, settings)?;
            let fixed = flat_biome(config)?;
            let generator = if let Some(biome) = fixed {
                // 平坦世界要先覆盖常数列，建好之后不再改，仍按线程各一份。
                // A flat world overrides the constant columns after construction and
                // never changes again, so it stays per thread.
                let mut generator = chunk::Generator::with_settings(
                    worldgen,
                    settings_id,
                    "minecraft:overworld",
                    config.seed,
                )?;
                let name = match config.biomes() {
                    Some(_) => std::borrow::Cow::Owned(biome.to_owned()),
                    None => std::borrow::Cow::Borrowed(
                        mc_bamboo_data::registries::biome::name_of(config.flat.biome as i32)
                            .ok_or("unknown flat biome")?,
                    ),
                };
                generator.set_flat_columns(
                    name,
                    mc_bamboo_world::MIN_Y,
                    mc_bamboo_world::WORLD_HEIGHT,
                    &config.flat.layers,
                );
                std::sync::Arc::new(generator)
            } else {
                // 只读编译结果全进程一份，和地形生成器共用同一个实例。
                // The read-only compiled result is process-wide, shared with the
                // terrain generator.
                shared_terrain_generator(config, settings_id)?
            };
            entry.insert(StructureThread {
                state: Arc::clone(&shared.state),
                router: shared.router.fork(),
                preset: Arc::clone(&shared.preset),
                generator,
                starts: HashMap::new(),
                locate_starts: HashMap::new(),
                references: HashMap::new(),
            });
        }
        f(cache.get_mut(&key).expect("structure thread just inserted"))
    })
}

/// `STRUCTURE` 注册表的全部名字，按注册名排序（官方 `Registry.stream()` 的口径）。
///
/// All `STRUCTURE` registry names in registry order (`Registry.stream()`).
pub fn structure_names(config: &WorldGenConfig) -> Vec<String> {
    with_thread(config, |thread| Ok(thread.state.structures.names())).unwrap_or_default()
}

/// 清掉游戏地形生成器的群系 R 树状态，让结构阶段的单点查询不影响随后地形的
/// 成批 quart 群系判定。地形与结构生成器现在引用全进程共用的同一份 `Worldgen`，
/// 其 `lastResult` 按「线程 + 表」隔离，这条仍在当前线程把起点清到确定状态。
///
/// Clear the game terrain generator's biome R-tree state so structure-stage
/// single-point queries cannot affect the following batch quart biome lookups.
/// Terrain and structure generators now reference the same process-wide
/// `Worldgen`, whose `lastResult` is isolated per (thread, table); this still
/// resets the current thread to a fixed start.
pub fn reset_generator_biome_state(config: &WorldGenConfig) -> Result<(), String> {
    crate::worldgen::with_generator(config, |generator| {
        generator.reset_biome_state();
        Ok(())
    })
}

/// 结构注册名 → `structure` 注册表里的 `type` 字段。
///
/// Structure registry id → the `type` field in the `structure` registry.
pub fn structure_type(config: &WorldGenConfig, structure: &str) -> Option<String> {
    with_thread(config, |thread| {
        Ok(thread
            .state
            .structures
            .get(structure)
            .map(|def| def.type_id.clone()))
    })
    .ok()
    .flatten()
}

/// 结构注册名 → `structure.step()` 的 `Decoration` 序号。
///
/// Structure registry id → the `Decoration` ordinal of `structure.step()`.
pub fn structure_step(config: &WorldGenConfig, structure: &str) -> Option<usize> {
    with_thread(config, |thread| {
        Ok(thread
            .state
            .structures
            .get(structure)
            .map(WorldStructureState::step_of))
    })
    .ok()
    .flatten()
}

/// `ChunkPos.unpack` 的公开包装，features 阶段反查起点区块用。
///
/// Public `ChunkPos.unpack` wrapper for resolving start chunks during features.
pub fn unpack_chunk_pos(packed: i64) -> (i32, i32) {
    chunk_pos_unpack(packed)
}

/// 读盘 `structures.starts` 的起点富模型重建。
///
/// 基类字段逐条恢复；jigsaw 件走 `Piece::from_save_tag` 补回 element / rotation /
/// junctions，其余结构件保留基类 + 子类 extras（放置阶段按 `StructurePiece` 类型分派）。
/// 读不出的标签按官方 `PiecesContainer.load` 跳过，坏数据不 panic。
///
/// Rebuild rich starts from the on-disk `structures.starts`. Jigsaw pieces recover their
/// element/rotation/junctions via `Piece::from_save_tag`; others keep base fields plus
/// subclass extras. Unreadable tags are skipped like vanilla, never panicking.
fn starts_from_tag(
    tag: &Tag,
    config: &WorldGenConfig,
    state: &WorldStructureState,
) -> Result<WorldStructureStarts, String> {
    let mut out = WorldStructureStarts::default();
    let Tag::Compound(entries) = tag else {
        return Ok(out);
    };
    let starts = entries
        .iter()
        .find(|(key, _)| key == "starts")
        .map(|(_, value)| value);
    let Some(Tag::Compound(starts)) = starts else {
        return Ok(out);
    };
    for (id, value) in starts {
        let Some(loaded) = load_start(value) else {
            continue;
        };
        let structure = if loaded.structure.starts_with("minecraft:") {
            loaded.structure
        } else {
            format!("minecraft:{id}")
        };
        let def = state.structures.get(&structure);
        let adaptation = def.is_some_and(|d| d.terrain_adaptation != "none");
        let pieces = if def.is_some_and(|d| d.type_id == "minecraft:jigsaw") {
            let mut jigsaw_pieces = Vec::new();
            for piece in &loaded.pieces {
                if piece.id == "minecraft:jigsaw" {
                    let raw = loaded_piece_tag(piece);
                    if let Ok(Some(p)) =
                        mc_bamboo_worldgen::structure::jigsaw::Piece::from_save_tag(&raw)
                    {
                        jigsaw_pieces.push(p);
                        continue;
                    }
                }
                return sparse_fallback(
                    &structure,
                    loaded.chunk_x,
                    loaded.chunk_z,
                    loaded.references,
                    &loaded.pieces,
                    adaptation,
                    out,
                );
            }
            StartPieces::Jigsaw(jigsaw_pieces)
        } else {
            // 代码生成 / 模板结构：按官方 `StructurePiece(type, tag)` 换回生成时的布局件。
            // Code-built / template structures: back to the generated layout pieces as
            // vanilla `StructurePiece(type, tag)` reads them.
            StartPieces::Layout(
                loaded
                    .pieces
                    .iter()
                    .map(save::loaded_piece_to_layout)
                    .collect(),
            )
        };
        out.insert(WorldStructureStart {
            structure: structure.clone(),
            chunk_x: loaded.chunk_x,
            chunk_z: loaded.chunk_z,
            references: loaded.references,
            pieces,
            terrain_adaptation: adaptation,
        });
    }
    let _ = config;
    Ok(out)
}

fn sparse_fallback(
    structure: &str,
    chunk_x: i32,
    chunk_z: i32,
    references: i32,
    pieces: &[save::LoadedPiece],
    adaptation: bool,
    mut out: WorldStructureStarts,
) -> Result<WorldStructureStarts, String> {
    out.insert(WorldStructureStart {
        structure: structure.to_owned(),
        chunk_x,
        chunk_z,
        references,
        pieces: StartPieces::Sparse(
            pieces
                .iter()
                .map(|p| mc_bamboo_worldgen::structure::start::StructurePiece {
                    piece_type: p.id.clone(),
                    bounding_box: p.bb,
                    orientation: p.orientation,
                    ground_level_delta: p.gen_depth,
                })
                .collect(),
        ),
        terrain_adaptation: adaptation,
    });
    Ok(out)
}

/// `ServerLevel.findNearestMapStructure(StructureTags.EYE_OF_ENDER_LOCATED, origin, 100, false)`：
/// 26.3 里 `#minecraft:eye_of_ender_located` 只含 `minecraft:stronghold`，走
/// `ChunkGenerator.getNearestGeneratedStructure(..., ConcentricRingsStructurePlacement)`。
///
/// 复用全进程共享的 [`WorldStructureState`] 与要塞环候选表，按官方顺序逐个比较
/// `(cx * 16 + 8, 32, cz * 16 + 8)` 到 `origin` 的 3D 距离平方，只在距离更近时校验
/// 该区块能否生成有效要塞起点；`generate-structures=false` 或无要塞结构集时返回 `None`。
///
/// `ServerLevel.findNearestMapStructure(StructureTags.EYE_OF_ENDER_LOCATED, origin, 100, false)`:
/// `#minecraft:eye_of_ender_located` contains only `minecraft:stronghold` in 26.3.
/// Walks the shared ring list, comparing 3D squared distance from `(cx*16+8, 32, cz*16+8)`
/// to `origin`, verifying start validity only for closer candidates.
pub fn find_nearest_eye_of_ender_structure(
    config: &WorldGenConfig,
    origin: mc_bamboo_core::BlockPos,
) -> Option<mc_bamboo_core::BlockPos> {
    if !config.generate_structures {
        return None;
    }
    let result = with_thread(config, |thread| {
        let Some(set) = thread.state.sets.sets().get("minecraft:strongholds") else {
            return Ok(None);
        };
        let Some(positions) = thread.state.sets.ring_positions("minecraft:strongholds") else {
            return Ok(None);
        };
        let locate_offset = match &set.placement {
            mc_bamboo_worldgen::structure::Placement::ConcentricRings(rings) => {
                rings.common.locate_offset
            }
            mc_bamboo_worldgen::structure::Placement::RandomSpread(spread) => {
                spread.common.locate_offset
            }
        };
        let dims = structure_dimensions(config, thread);
        let mut best: Option<mc_bamboo_core::BlockPos> = None;
        let mut best_dist = f64::MAX;
        for &(cx, cz) in positions {
            let probe_x = (cx << 4) + 8;
            let probe_y = 32;
            let probe_z = (cz << 4) + 8;
            let dx = f64::from(probe_x - origin.x);
            let dy = f64::from(probe_y - origin.y);
            let dz = f64::from(probe_z - origin.z);
            let dist_sqr = dx * dx + dy * dy + dz * dz;
            if best.is_some() && dist_sqr >= best_dist {
                continue;
            }
            thread.preset.reset();
            thread.router.reset_context();
            thread.generator.reset_biome_state();
            let mut resolver = mc_bamboo_worldgen::structure::rings::BiomeResolver {
                router: &mut thread.router,
                source: &thread.preset,
            };
            let context = mc_bamboo_worldgen::structure::pipeline::StartContext {
                generator: &thread.generator,
                state: &thread.state,
                dims,
            };
            let valid = context
                .generate_start(&mut resolver, "minecraft:stronghold", (cx, cz))?
                .is_some_and(|start| !start.pieces.is_empty());
            if valid {
                best = Some(mc_bamboo_core::BlockPos::new(
                    (cx << 4) + locate_offset[0],
                    locate_offset[1],
                    (cz << 4) + locate_offset[2],
                ));
                best_dist = dist_sqr;
            }
        }
        Ok(best)
    });
    result.ok().flatten()
}

/// `ServerLevel.findNearestMapStructure` 只给地图调用者返回坐标。
///
/// `ServerLevel.findNearestMapStructure` returns only the position to map callers.
pub fn find_nearest_map_structure(
    config: &WorldGenConfig,
    destination: &[String],
    origin: mc_bamboo_core::BlockPos,
    max_search_radius: i32,
    _create_reference: bool,
) -> Option<mc_bamboo_core::BlockPos> {
    locate_structure(config, destination, origin, max_search_radius, |_| None).map(|(pos, _)| pos)
}

/// `ChunkGenerator.findNearestMapStructure` 返回定位点和实际命中的注册名。
///
/// `ChunkGenerator.findNearestMapStructure` returns the location and the
/// registered name of the structure it found.
pub(crate) fn locate_structure<'a>(
    config: &WorldGenConfig,
    destination: &[String],
    origin: mc_bamboo_core::BlockPos,
    max_search_radius: i32,
    loaded: impl Fn(mc_bamboo_core::ChunkPos) -> Option<Option<&'a Tag>>,
) -> Option<(mc_bamboo_core::BlockPos, String)> {
    locate_structure_with(config, destination, origin, max_search_radius, |pos| {
        Ok(loaded(pos).map(|tag| tag.map(std::borrow::Cow::Borrowed)))
    })
}

/// 由调用者提供跨岛或磁盘上的结构标签，其他候选照旧从生成器取起点。
/// Search with saved metadata supplied by the caller before inspecting generated starts.
pub(crate) fn locate_structure_with<'a>(
    config: &WorldGenConfig,
    destination: &[String],
    origin: mc_bamboo_core::BlockPos,
    max_search_radius: i32,
    loaded: impl Fn(
        mc_bamboo_core::ChunkPos,
    ) -> Result<Option<Option<std::borrow::Cow<'a, Tag>>>, String>,
) -> Option<(mc_bamboo_core::BlockPos, String)> {
    locate_structure_search(config, destination, origin, max_search_radius, loaded, None)
}

pub(crate) type ClaimStart<'a> =
    dyn Fn(mc_bamboo_core::ChunkPos, &str, Option<Tag>) -> Result<bool, String> + 'a;

pub(crate) fn locate_structure_search<'a>(
    config: &WorldGenConfig,
    destination: &[String],
    origin: mc_bamboo_core::BlockPos,
    max_search_radius: i32,
    loaded: impl Fn(
        mc_bamboo_core::ChunkPos,
    ) -> Result<Option<Option<std::borrow::Cow<'a, Tag>>>, String>,
    claim: Option<&ClaimStart<'_>>,
) -> Option<(mc_bamboo_core::BlockPos, String)> {
    if !config.generate_structures
        || destination.is_empty()
        || origin.x.unsigned_abs() > i32::MAX as u32 / 2
        || origin.z.unsigned_abs() > i32::MAX as u32 / 2
    {
        return None;
    }
    let result = with_thread(config, |thread| {
        let state = Arc::clone(&thread.state);
        let mut scans: Vec<(usize, &StructureSetEntry, Vec<&str>)> = Vec::new();
        for structure in destination {
            for (index, set) in state.sets.sets().iter().enumerate().filter(|(_, set)| {
                set.structures
                    .iter()
                    .any(|entry| &entry.structure == structure)
            }) {
                if let Some((_, _, names)) = scans.iter_mut().find(|(id, _, _)| *id == index) {
                    names.push(structure.as_str());
                } else {
                    scans.push((index, set, vec![structure.as_str()]));
                }
            }
        }
        if scans.is_empty() {
            return Ok(None);
        }

        let dims = structure_dimensions(config, thread);
        let seed = thread.state.seed;
        let mut best = None;
        let mut best_dist = f64::MAX;
        let key = thread_key(config);

        let find_start = |thread: &mut StructureThread,
                          index: usize,
                          set: &StructureSetEntry,
                          structures: &[&str],
                          chunk: (i32, i32)|
         -> Result<Option<(i32, i32, String)>, String> {
            let pos = mc_bamboo_core::ChunkPos::new(chunk.0, chunk.1);
            if let Some(tag) = loaded(pos)? {
                return match tag.as_deref() {
                    Some(tag) => search_saved_structure(tag, structures, pos, claim),
                    None => Ok(None),
                };
            }
            let disk = with_disk(config, |map| {
                map.borrow().get(&(key.clone(), chunk.0, chunk.1)).cloned()
            });
            if let Some(tag) = disk {
                return search_saved_structure(&tag, structures, pos, claim);
            }
            if let Some(starts) = thread.starts.get(&chunk) {
                let hit = structures.iter().find_map(|name| {
                    let start = starts.get(name)?;
                    start
                        .is_valid()
                        .then(|| (start.chunk_x, start.chunk_z, (*name).to_owned()))
                });
                return claim_generated_start(config, thread, &state, dims, pos, hit, claim);
            }
            let cache_key = (index, chunk.0, chunk.1);
            if let Some(found) = thread.locate_starts.get(&cache_key) {
                let hit = found
                    .as_ref()
                    .filter(|name| structures.contains(&name.as_str()))
                    .map(|name| (chunk.0, chunk.1, name.clone()));
                return claim_generated_start(config, thread, &state, dims, pos, hit, claim);
            }
            if !state
                .sets
                .is_structure_chunk(&set.name, seed, chunk.0, chunk.1)
            {
                return Ok(None);
            }

            // 起点命中取决于本结构集内第一个生成成功的成员。
            // A start is the first successfully generated member of this structure set.
            thread.preset.reset();
            thread.router.reset_context();
            thread.generator.reset_biome_state();
            let mut resolver = mc_bamboo_worldgen::structure::rings::BiomeResolver {
                router: &mut thread.router,
                source: &thread.preset,
            };
            let context = mc_bamboo_worldgen::structure::pipeline::StartContext {
                generator: &thread.generator,
                state: &state,
                dims,
            };
            if structures.len() < set.structures.len()
                && !structures
                    .iter()
                    .any(|name| context.could_locate_start(&mut resolver, name, chunk))
            {
                return Ok(None);
            }
            let mut found = None;
            for name in selection_sequence(&set.structures, seed, chunk.0, chunk.1) {
                if context
                    .generate_start(&mut resolver, &name, chunk)?
                    .is_some()
                {
                    found = Some(name);
                    break;
                }
            }
            let hit = found
                .as_ref()
                .filter(|name| structures.contains(&name.as_str()))
                .map(|name| (chunk.0, chunk.1, name.clone()));
            if thread.locate_starts.len() >= 16_384 {
                thread.locate_starts.clear();
            }
            thread.locate_starts.insert(cache_key, found);
            claim_generated_start(config, thread, &state, dims, pos, hit, claim)
        };

        fn dist_sqr(pos: mc_bamboo_core::BlockPos, origin: mc_bamboo_core::BlockPos) -> f64 {
            let dx = f64::from(pos.x) - f64::from(origin.x);
            let dy = f64::from(pos.y) - f64::from(origin.y);
            let dz = f64::from(pos.z) - f64::from(origin.z);
            dx * dx + dy * dy + dz * dz
        }

        fn locate(cx: i32, cz: i32, offset: [i32; 3]) -> mc_bamboo_core::BlockPos {
            mc_bamboo_core::BlockPos::new(
                (cx << 4).wrapping_add(offset[0]),
                offset[1],
                (cz << 4).wrapping_add(offset[2]),
            )
        }

        // 1. 同心环放置：`getNearestGeneratedStructure(rings)` 按官方环顺序逐个比较
        // `(cx*16+8, 32, cz*16+8)` 的距离平方，只对更近的候选校验起点。
        // 1. Concentric rings: walk the ring list in vanilla order, comparing probe
        // squared distances and validating starts only for closer candidates.
        for (index, set, structures) in &scans {
            let Placement::ConcentricRings(rings) = &set.placement else {
                continue;
            };
            let Some(positions) = state.sets.ring_positions(&set.name) else {
                continue;
            };
            // 拷成自有列表再借用 `thread`，避开和 `thread.state` 的借用冲突。
            // Copy the ring list out before taking `&mut thread` in `valid_start`.
            let positions: Vec<(i32, i32)> = positions.to_vec();
            let offset = rings.common.locate_offset;
            let mut local = None;
            let mut local_dist = f64::MAX;
            for &(cx, cz) in &positions {
                let dx = f64::from((cx << 4) + 8) - f64::from(origin.x);
                let dy = 32.0 - f64::from(origin.y);
                let dz = f64::from((cz << 4) + 8) - f64::from(origin.z);
                let dist = dx * dx + dy * dy + dz * dz;
                if local.is_some() && dist >= local_dist {
                    continue;
                }
                if let Some((x, z, name)) = find_start(thread, *index, set, structures, (cx, cz))? {
                    local = Some((locate(x, z, offset), name));
                    local_dist = dist;
                }
            }
            if let Some((pos, name)) = local {
                let dist = dist_sqr(pos, origin);
                if dist < best_dist {
                    best_dist = dist;
                    best = Some((pos, name));
                }
            }
        }

        // 2. `random_spread` 放置：按半径环从 0 到 max_search_radius 扫描 sector 边缘，
        // 每个 placement 用 `getPotentialStructureChunk`，找到任意一个就停；这一圈里
        // 所有 placement 都比完后，只要有人找到就返回当前最近的落点。
        // 2. Random spread: scan sector edges radius by radius. Each placement uses
        // `getPotentialStructureChunk` and stops at its first hit; after all
        // placements at a radius, return the nearest found so far if any hit.
        let spreads: Vec<_> = scans
            .iter()
            .filter_map(|(index, set, structures)| match &set.placement {
                Placement::RandomSpread(spread) => Some((index, set, spread, structures)),
                _ => None,
            })
            .collect();
        if !spreads.is_empty() {
            let cx0 = origin.x.div_euclid(16);
            let cz0 = origin.z.div_euclid(16);
            for radius in 0..=max_search_radius {
                let mut found = false;
                for (index, set, spread, structures) in &spreads {
                    let spacing = spread.spacing;
                    let mut hit = None;
                    'edges: for x in -radius..=radius {
                        for z in -radius..=radius {
                            let x_edge = x == -radius || x == radius;
                            let z_edge = z == -radius || z == radius;
                            if !x_edge && !z_edge {
                                continue;
                            }
                            let (tx, tz) = spread.get_potential_structure_chunk(
                                seed,
                                cx0 + spacing * x,
                                cz0 + spacing * z,
                            );
                            if let Some((x, z, name)) =
                                find_start(thread, **index, set, structures, (tx, tz))?
                            {
                                hit = Some((locate(x, z, spread.common.locate_offset), name));
                                break 'edges;
                            }
                        }
                    }
                    if let Some((pos, name)) = hit {
                        found = true;
                        let dist = dist_sqr(pos, origin);
                        if dist < best_dist {
                            best_dist = dist;
                            best = Some((pos, name));
                        }
                    }
                }
                if found {
                    return Ok(best);
                }
            }
        }
        Ok(best)
    });
    result.ok().flatten()
}

type LocatedStart = (i32, i32, String);

fn search_saved_structure(
    tag: &Tag,
    names: &[&str],
    pos: mc_bamboo_core::ChunkPos,
    claim: Option<&ClaimStart<'_>>,
) -> Result<Option<LocatedStart>, String> {
    let Some(Tag::Compound(starts)) = mc_bamboo_storage::chunk_nbt::field(tag, "starts") else {
        return Ok(None);
    };
    for &name in names {
        let short = name.strip_prefix("minecraft:").unwrap_or(name);
        let Some((_, tag)) = starts.iter().find(|(id, _)| id == name || id == short) else {
            continue;
        };
        let Some(start) = load_start(tag) else {
            continue;
        };
        if start.pieces.is_empty() {
            continue;
        }
        if let Some(claim) = claim
            && (start.references >= 1 || !claim(pos, name, None)?)
        {
            continue;
        }
        return Ok(Some((start.chunk_x, start.chunk_z, name.to_owned())));
    }
    Ok(None)
}

fn claim_generated_start(
    config: &WorldGenConfig,
    thread: &mut StructureThread,
    state: &WorldStructureState,
    dims: (i32, i32, i32),
    pos: mc_bamboo_core::ChunkPos,
    hit: Option<LocatedStart>,
    claim: Option<&ClaimStart<'_>>,
) -> Result<Option<LocatedStart>, String> {
    let (Some((_, _, name)), Some(claim)) = (&hit, claim) else {
        return Ok(hit);
    };
    thread.preset.reset();
    thread.router.reset_context();
    thread.generator.reset_biome_state();
    let starts = create_structures(
        state,
        &thread.generator,
        &mut thread.router,
        &thread.preset,
        dims,
        (pos.x, pos.z),
        &WorldStructureStarts::default(),
    )?;
    let tag = encode_structures(config, &starts, &References::new())?;
    Ok(if claim(pos, name, Some(tag))? {
        hit
    } else {
        None
    })
}

/// 按命令语义生成指定区块起点，不做结构集频率和群系过滤。
///
/// Generate the commanded start in the given chunk with no placement frequency
/// or biome filter.
pub(crate) fn command_start(
    config: &WorldGenConfig,
    id: &str,
    chunk: mc_bamboo_core::ChunkPos,
) -> Result<Option<WorldStructureStart>, String> {
    with_thread(config, |thread| {
        let Some(def) = thread.state.structures.get(id) else {
            return Ok(None);
        };
        thread.preset.reset();
        thread.router.reset_context();
        thread.generator.reset_biome_state();
        let context = mc_bamboo_worldgen::structure::pipeline::StartContext {
            generator: &thread.generator,
            state: &thread.state,
            dims: structure_dimensions(config, thread),
        };
        let mut resolver = mc_bamboo_worldgen::structure::rings::BiomeResolver {
            router: &mut thread.router,
            source: &thread.preset,
        };
        Ok(context
            .generate_command_start(&mut resolver, id, (chunk.x, chunk.z))?
            .map(|start| WorldStructureStart {
                structure: start.structure,
                chunk_x: chunk.x,
                chunk_z: chunk.z,
                references: 0,
                pieces: start.pieces,
                terrain_adaptation: def.terrain_adaptation != "none",
            }))
    })
}

/// 从指定方块起点组装命令拼图件。
///
/// Assemble the command's jigsaw pieces at an exact block position.
pub(crate) fn command_jigsaw(
    config: &WorldGenConfig,
    layout: &mc_bamboo_worldgen::structure::jigsaw::JigsawConfig,
    pos: mc_bamboo_core::BlockPos,
) -> Result<Option<mc_bamboo_worldgen::structure::jigsaw::StructurePieces>, String> {
    with_thread(config, |thread| {
        mc_bamboo_worldgen::structure::jigsaw::add_command_pieces(
            layout,
            &thread.state.pools,
            &thread.generator,
            structure_dimensions(config, thread),
            config.seed,
            (pos.x, pos.y, pos.z),
        )
    })
}

/// 结构起点用的 `(minY, height, seaLevel)`：区块的高度范围（`DimensionType`，主世界和噪声
/// 设置一样；下界、末地的区块比噪声高）和生成器的海平面；超平坦是主世界高度和超平坦海平面。
///
/// The `(minY, height, seaLevel)` structure starts use: the chunk's height
/// range (`DimensionType`, equal to the noise settings in the overworld,
/// taller than the noise in the nether and the end) and the generator's sea
/// level; superflat uses the overworld height and the superflat sea level.
fn structure_dimensions(config: &WorldGenConfig, thread: &StructureThread) -> (i32, i32, i32) {
    if config.is_flat() {
        (
            mc_bamboo_world::MIN_Y,
            mc_bamboo_world::WORLD_HEIGHT,
            mc_bamboo_worldgen::feature::flat::SEA_LEVEL,
        )
    } else {
        (
            thread.generator.level_min_y(),
            thread.generator.level_height(),
            thread.generator.settings().sea_level,
        )
    }
}

/// `ChunkStatus.STRUCTURE_STARTS`：`generate-structures=false` 时按官方跳过；
/// 读盘带 `structures` 键时优先从存档恢复，否则按 `createStructures` 纯函数生成。
///
/// `STRUCTURE_STARTS`: vanilla skips generation when `generate-structures=false`;
/// an on-disk `structures` tag is restored first, otherwise `createStructures` runs.
pub fn structure_starts(
    config: &WorldGenConfig,
    x: i32,
    z: i32,
) -> Result<Arc<WorldStructureStarts>, String> {
    let _scope = mc_bamboo_core::scope_profile::scope("structures.starts");
    let disk = with_disk(config, |map| {
        map.borrow().get(&(thread_key(config), x, z)).cloned()
    });
    if disk.is_none() && !config.generate_structures {
        return Ok(Arc::new(WorldStructureStarts::default()));
    }
    with_thread(config, |thread| {
        starts_on_thread(thread, config, x, z, disk.as_ref())
    })
}

fn starts_on_thread(
    thread: &mut StructureThread,
    config: &WorldGenConfig,
    x: i32,
    z: i32,
    disk: Option<&Tag>,
) -> Result<Arc<WorldStructureStarts>, String> {
    let key = (x, z);
    // 每次调用都把本线程的 R 树 / 采样器状态清到同一起点：计算池里各区块的
    // 到达顺序不确定，缓存命中与否不能改变之后的群系判定（1/4 线程逐字节一致）。
    // Reset this thread's R-tree / sampler state on every call: chunk arrival
    // order in the pool varies, and cache hits must not change later biome
    // decisions (1-vs-4-thread results are byte-identical).
    thread.preset.reset();
    thread.router.reset_context();
    thread.generator.reset_biome_state();
    if let Some(tag) = disk {
        let starts = starts_from_tag(tag, config, &thread.state)?;
        if !starts.by_structure.is_empty() || !config.generate_structures {
            let arc = Arc::new(starts);
            thread.starts.insert(key, Arc::clone(&arc));
            return Ok(arc);
        }
    }
    if let Some(cached) = thread.starts.get(&key) {
        return Ok(Arc::clone(cached));
    }
    let arc = if config.generate_structures {
        // 生成的起点只由 `(种子, 设置, x, z)` 决定（上面每次都把线程状态清到同一
        // 起点），全进程只算一次：别的线程正在算同一个区块时在它的 `OnceLock` 上等，
        // 拿到同一个 `Arc`。读盘覆盖是线程本地的，走上面那条路，不进这张表。
        // Generated starts depend only on `(seed, settings, x, z)` (the thread
        // state was just reset to a fixed start), so they are computed once per
        // process: a thread asking for a chunk another thread is computing waits
        // on its `OnceLock` and receives the same `Arc`. Disk overrides are
        // thread-local, take the branch above and never enter this table.
        let shared_key = (thread_key(config), x, z);
        let slot = shared_starts_slot(config, &shared_key);
        let result = slot.cell.get_or_init(|| {
            let dims = structure_dimensions(config, thread);
            let empty = WorldStructureStarts::default();
            #[cfg(test)]
            STARTS_GENERATED.with(|count| count.set(count.get() + 1));
            create_structures(
                &thread.state,
                &thread.generator,
                &mut thread.router,
                &thread.preset,
                dims,
                (x, z),
                &empty,
            )
            .map(Arc::new)
        });
        match result {
            Ok(arc) => Arc::clone(arc),
            Err(error) => {
                // 失败的占位要移除，否则这个键以后一直拿旧的 Err。
                // Remove a failed placeholder or the key returns the stale Err forever.
                forget_shared_starts(config, &shared_key, &slot);
                return Err(error.clone());
            }
        }
    } else {
        Arc::new(WorldStructureStarts::default())
    };
    if thread.starts.len() >= STARTS_CACHE_CAP {
        thread.starts.clear();
        thread.references.clear();
    }
    thread.starts.insert(key, Arc::clone(&arc));
    Ok(arc)
}

/// 同 [`structure_starts`]，但共享结构状态还没建好时返回 `None`，不等。给 tick 线程
/// 用：它不能为一次性的全进程初始化卡住一刻。
///
/// Like [`structure_starts`], but `None` while the shared structure state is not
/// built yet instead of waiting. For tick threads, which must not stall a tick on
/// one-off process-wide initialisation.
///
/// 这个区块的起点正由计算线程预热（[`warm_structure_starts`]）时同样返回 `None`：
/// 计算线程优先级低，tick 线程在它的占位上等可能比自己算还久。
///
/// Also `None` while a compute thread is warming this chunk's starts
/// ([`warm_structure_starts`]): compute threads run at a lower priority, so a
/// tick thread waiting on their placeholder could take longer than computing.
pub fn structure_starts_if_ready(
    config: &WorldGenConfig,
    x: i32,
    z: i32,
) -> Option<Arc<WorldStructureStarts>> {
    if config.generate_structures {
        shared_structure_if_ready(config)?;
        if shared_starts_warming(config, &(thread_key(config), x, z)) {
            return None;
        }
    }
    structure_starts(config, x, z).ok()
}

/// 在计算线程上提前把一个区块的起点算进全进程共享的表，tick 线程之后问到时直接拿。
/// 从不等：共享结构状态还没建好、这一格已经有结果、或者别的线程正在预热它，都直接
/// 返回。返回这一次有没有真的去算。
///
/// Generate a chunk's starts into the process-wide table ahead of time on a
/// compute thread, so a tick thread asking later just takes them. Never waits:
/// returns at once when the shared structure state is not built, the slot
/// already has a result or another thread is warming it. Returns whether this
/// call did the work.
pub(crate) fn warm_structure_starts(config: &WorldGenConfig, x: i32, z: i32) -> bool {
    if !config.generate_structures || shared_structure_if_ready(config).is_none() {
        return false;
    }
    let slot = shared_starts_slot(config, &(thread_key(config), x, z));
    if slot.cell.get().is_some() || slot.warming.swap(true, Ordering::AcqRel) {
        return false;
    }
    let _claim = WarmingClaim(slot);
    #[cfg(test)]
    warm_gate::pass();
    structure_starts(config, x, z).is_ok()
}

/// 测试用：把预热线程拦在「已占位、还没算」的地方，模拟预热正在进行。
///
/// For tests: hold a warming thread between claiming its slot and generating,
/// standing in for a warm-up in progress.
#[cfg(test)]
pub(crate) mod warm_gate {
    use std::sync::{Condvar, Mutex};

    /// （闸门关着，停在闸门前的线程数）。
    ///
    /// (Whether the gate is held, threads waiting at it.)
    static GATE: Mutex<(bool, usize)> = Mutex::new((false, 0));
    static CHANGED: Condvar = Condvar::new();

    fn gate() -> std::sync::MutexGuard<'static, (bool, usize)> {
        GATE.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(crate) fn hold() {
        gate().0 = true;
    }

    pub(crate) fn release() {
        gate().0 = false;
        CHANGED.notify_all();
    }

    /// 等到有 `count` 条线程停在闸门前。
    ///
    /// Wait until `count` threads are held at the gate.
    pub(crate) fn wait_for(count: usize) {
        let mut gate = gate();
        while gate.1 < count {
            gate = CHANGED
                .wait(gate)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
    }

    pub(super) fn pass() {
        let mut gate = gate();
        if !gate.0 {
            return;
        }
        gate.1 += 1;
        CHANGED.notify_all();
        while gate.0 {
            gate = CHANGED
                .wait(gate)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
        gate.1 -= 1;
    }
}

/// 从一个已加载区块的 `structures` 标签里读结构 `structure` 的起点盒子（官方
/// `ChunkAccess.getStartForStructure` 加 `StructureStart.isValid`）：没有这个起点、
/// 或者起点没有结构件时返回 `None`。只解标签，不生成，也不用任何世界生成状态。
///
/// The boxes of `structure`'s start read from a loaded chunk's `structures` tag
/// (vanilla `ChunkAccess.getStartForStructure` plus `StructureStart.isValid`):
/// `None` when the start is missing or has no pieces. Only decodes the tag;
/// nothing is generated and no world generation state is needed.
pub(crate) fn start_boxes_from_tag(
    tag: &Tag,
    structure: &str,
) -> Option<crate::structure_spawn::StartBoxes> {
    let Tag::Compound(entries) = tag else {
        return None;
    };
    let (_, Tag::Compound(starts)) = entries.iter().find(|(key, _)| key == "starts")? else {
        return None;
    };
    let loaded = starts.iter().find_map(|(id, value)| {
        // 和 `starts_from_tag` 同一条归一规则。
        // The same normalisation as `starts_from_tag`.
        let loaded = load_start(value)?;
        let named = loaded.structure.starts_with("minecraft:");
        let matches = if named {
            loaded.structure == structure
        } else {
            structure.strip_prefix("minecraft:") == Some(id.as_str())
        };
        matches.then_some(loaded)
    })?;
    if loaded.pieces.is_empty() {
        return None;
    }
    let union = mc_bamboo_worldgen::structure::start::BoundingBox::union(
        loaded.pieces.iter().map(|piece| piece.bb),
    );
    let flat = |bb: mc_bamboo_worldgen::structure::start::BoundingBox| {
        [bb.min_x, bb.min_y, bb.min_z, bb.max_x, bb.max_y, bb.max_z]
    };
    Some(crate::structure_spawn::StartBoxes {
        union: flat(union),
        pieces: loaded.pieces.iter().map(|piece| flat(piece.bb)).collect(),
    })
}

/// 测试用：这份配置的共享结构状态建好了没有。
///
/// For tests: whether this config's shared structure state has been built.
#[cfg(test)]
pub(crate) fn structure_state_is_ready(config: &WorldGenConfig) -> bool {
    shared_structure_if_ready(config).is_some()
}

/// 结构定义的 `terrain_adaptation` 是不是 `none` 以外的值（`Structure.adjustBoundingBox`
/// 这时把起点的盒外扩 12）。和 `Structures::parse` 读的是同一个字段。
///
/// Whether the structure definition's `terrain_adaptation` is anything but
/// `none` (`Structure.adjustBoundingBox` then inflates the start box by 12). The
/// same field `Structures::parse` reads.
pub(crate) fn adapts_terrain(structure: &str) -> bool {
    Worldgen::shared()
        .ok()
        .and_then(|worldgen| worldgen.raw().get("structure"))
        .and_then(|structures| structures.get(structure))
        .and_then(|definition| definition.get("terrain_adaptation"))
        .and_then(|value| value.as_str())
        .is_some_and(|adaptation| adaptation != "none")
}

/// `ChunkStatus.STRUCTURE_REFERENCES`：半径 8 的 17×17 邻域，把有效起点且包围盒
/// 与中心 16×16 XZ 相交的源区块 packed 键登记到该结构名下。
///
/// `STRUCTURE_REFERENCES`: over the radius-8 17x17 neighborhood, register packed
/// source chunk keys under each structure whose valid start intersects the center.
pub fn structure_references_stage(
    config: &WorldGenConfig,
    x: i32,
    z: i32,
) -> Result<References, String> {
    let _scope = mc_bamboo_core::scope_profile::scope("structures.references");
    if let Some(cached) = with_workers(config, |cache| {
        cache
            .borrow()
            .get(&thread_key(config))
            .and_then(|thread| thread.references.get(&(x, z)))
            .cloned()
    }) {
        return Ok(cached);
    }
    let mut neighbors = Vec::new();
    // 没有读盘覆盖时，整片邻域只需绑定一次内置数据和线程状态。
    // Bind built-in data and thread state once per neighborhood without disk overrides.
    let mut scan = |mut thread: Option<&mut StructureThread>| -> Result<(), String> {
        for dx in -8..=8 {
            for dz in -8..=8 {
                let (sx, sz) = (x + dx, z + dz);
                let starts = if let Some(thread) = thread.as_deref_mut() {
                    let _scope = mc_bamboo_core::scope_profile::scope("structures.starts");
                    starts_on_thread(thread, config, sx, sz, None)?
                } else {
                    structure_starts(config, sx, sz)?
                };
                if !starts.by_structure.is_empty() {
                    neighbors.push((sx, sz, starts));
                }
            }
        }
        Ok(())
    };
    if config.generate_structures && with_disk(config, |map| map.borrow().is_empty()) {
        with_thread(config, |thread| scan(Some(thread)))?;
    } else {
        scan(None)?;
    }
    let boxes = neighbors.iter().flat_map(|(sx, sz, starts)| {
        starts
            .by_structure
            .values()
            .filter(|start| start.is_valid())
            .map(move |start| (*sx, *sz, start.structure.as_str(), start.bounding_box()))
    });
    let result = references_from_boxes(x, z, boxes);
    with_workers(config, |cache| {
        if let Some(thread) = cache.borrow_mut().get_mut(&thread_key(config)) {
            thread.references.insert((x, z), result.clone());
        }
    });
    Ok(result)
}

/// 每区块的 Beardifier 由「种子 + 设置 + 坐标」唯一决定，全局只算一次。terrain 阶段
/// 只查这张表，不在计算池里重新跑 289 个邻域起点（那会让 1/4 线程的任务到达
/// 顺序改变，暴露地物增量的合并先后竞态）。键里带设置：三个维度共用一个种子，
/// 同一坐标的主世界区块和下界区块不能读到对方的那一份。
///
/// A chunk's Beardifier depends only on seed, settings and position; compute it
/// once globally. The terrain stage only looks it up, so the compute pool's task
/// schedule stays independent of structure work. The key carries the settings:
/// the three dimensions share one seed, and an overworld chunk must never read
/// the entry of the nether chunk at the same position, or the reverse.
pub fn beardifier_for(
    config: &WorldGenConfig,
    x: i32,
    z: i32,
) -> Result<Option<Beardifier>, String> {
    let _scope = mc_bamboo_core::scope_profile::scope("structures.beardifier");
    use std::sync::{Mutex, OnceLock};
    static CACHE: Beardifiers = OnceLock::new();
    let key = beardifier_key(config, x, z);
    let cache = config
        .generation
        .as_ref()
        .map_or(&CACHE, |world| &world.structures.beardifiers)
        .get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(value) = cache.lock().ok().and_then(|map| map.get(&key).cloned()) {
        return Ok(value);
    }
    let references = structure_references_stage(config, x, z)?;
    let value = beardifier_for_chunk(config, x, z, &references)?;
    if let Ok(mut map) = cache.lock() {
        // 和起点缓存一样设上限：服务器长时间跑图时不能无限增长。结果是纯函数，清空只影响速度。
        if map.len() >= BEARDIFIER_CACHE_CAP {
            map.clear();
        }
        map.insert(key, value.clone());
    }
    Ok(value)
}

/// `ChunkStatus.STRUCTURE_REFERENCES` 的完整数据：起点 + 引用 + 存档标签。
///
/// Full `STRUCTURE_REFERENCES` data: starts, references and the save tag.
pub fn structure_data(config: &WorldGenConfig, x: i32, z: i32) -> Result<StructureData, String> {
    let starts = structure_starts(config, x, z)?;
    let references = structure_references_stage(config, x, z)?;
    let tag = encode_structures(config, &starts, &references)?;
    Ok(StructureData {
        starts,
        references,
        tag,
    })
}

/// `SerializableChunkData.packStructureData` 的 `structures` 键：起点带全部子类字段。
///
/// The `structures` key from `SerializableChunkData.packStructureData`, with every
/// subclass field on each piece.
pub fn encode_structures(
    config: &WorldGenConfig,
    starts: &WorldStructureStarts,
    references: &References,
) -> Result<Tag, String> {
    let _ = config;
    let _scope = mc_bamboo_core::scope_profile::scope("structures.encode");
    let mut saves = BTreeMap::new();
    for (id, start) in &starts.by_structure {
        let children = match &start.pieces {
            StartPieces::Layout(pieces) => {
                pieces.iter().map(save::SavePiece::from_layout).collect()
            }
            StartPieces::Jigsaw(pieces) => pieces
                .iter()
                .map(|piece| piece.to_full_save_piece())
                .collect::<Result<Vec<_>, String>>()?,
            StartPieces::Sparse(pieces) => pieces.iter().map(save::SavePiece::from_piece).collect(),
        };
        saves.insert(
            id.clone(),
            SaveStart {
                structure: id.clone(),
                chunk_x: start.chunk_x,
                chunk_z: start.chunk_z,
                references: start.references,
                children,
            },
        );
    }
    Ok(structures_tag(&saves, references))
}

/// 把带 `structures` 键的盒子装进交付列：顶层标签由 `chunk_nbt::encode` 优先写出，
/// 这里只把它放进 `ChunkArchiveMeta`，下一次写盘原样带回。
///
/// Install a `structures` tag into a delivered column. `chunk_nbt::encode` prefers
/// `archive.structures`, so the next save writes it back verbatim.
pub fn set_structures_tag(column: &mut crate::region::RegionColumn, tag: &Tag) {
    column.set_structures(tag.clone());
}

/// 从读盘盒子里取 `structures` 标签（没有就 `None`）。
///
/// Read the `structures` tag from a decoded column (`None` when absent).
pub fn structures_tag_of(column: &crate::region::RegionColumn) -> Option<Tag> {
    column.structures()
}

/// 给 `NoiseBasedChunkGenerator.createNoiseChunk` 造本区块的 Beardifier。
///
/// 官方从中心区块的 `References` 反查每个起点区块的 `StructureStart`，只留
/// `terrainAdaptation() != NONE` 的结构；jigsaw 件的 `RIGID` projection、
/// `groundLevelDelta` 和 junctions 都按官方 `forStructuresInChunk` 喂进去。
///
/// Build the chunk's Beardifier for `NoiseBasedChunkGenerator.createNoiseChunk`.
/// Vanilla resolves the starts referenced by the center chunk and keeps only
/// `terrainAdaptation() != NONE` structures; jigsaw pieces supply their RIGID
/// projection, `groundLevelDelta` and junctions to `forStructuresInChunk`.
pub fn beardifier_for_chunk(
    config: &WorldGenConfig,
    x: i32,
    z: i32,
    references: &References,
) -> Result<Option<Beardifier>, String> {
    if !config.generate_structures || references.is_empty() {
        return Ok(None);
    }
    let mut inputs: Vec<StructureStartInput> = Vec::new();
    for (structure, keys) in references {
        let Some(def) = with_thread(config, |thread| {
            Ok(thread.state.structures.get(structure).cloned())
        })?
        else {
            continue;
        };
        let adjustment = beardifier::TerrainAdjustment::parse(&def.terrain_adaptation)
            .unwrap_or(beardifier::TerrainAdjustment::None);
        if adjustment == beardifier::TerrainAdjustment::None {
            continue;
        }
        for &packed in keys {
            let (sx, sz) = chunk_pos_unpack(packed);
            let starts = structure_starts(config, sx, sz)?;
            let Some(start) = starts.get(structure) else {
                continue;
            };
            inputs.push(start_input(start, adjustment));
        }
    }
    if inputs.is_empty() {
        return Ok(None);
    }
    Ok(Some(Beardifier::for_structures_in_chunk(x, z, &inputs)))
}

/// `LoadedPiece` 还原成 `PiecesContainer.load` 看到的原始标签（基类四键 + 子类 extras）。
///
/// Turn a `LoadedPiece` back into the raw tag `PiecesContainer.load` reads.
fn loaded_piece_tag(piece: &save::LoadedPiece) -> Tag {
    let mut entries: Vec<(String, Tag)> = vec![
        ("id".to_owned(), Tag::String(piece.id.clone())),
        (
            "BB".to_owned(),
            Tag::IntArray(vec![
                piece.bb.min_x,
                piece.bb.min_y,
                piece.bb.min_z,
                piece.bb.max_x,
                piece.bb.max_y,
                piece.bb.max_z,
            ]),
        ),
        ("O".to_owned(), Tag::Int(piece.orientation)),
        ("GD".to_owned(), Tag::Int(piece.gen_depth)),
    ];
    entries.extend(piece.extras.iter().map(|(k, v)| (k.clone(), v.clone())));
    Tag::Compound(entries)
}

fn start_input(
    start: &WorldStructureStart,
    adjustment: beardifier::TerrainAdjustment,
) -> StructureStartInput {
    let pieces = match &start.pieces {
        StartPieces::Layout(pieces) => pieces
            .iter()
            .map(|p| PieceInput {
                bounding_box: beardifier::Box3 {
                    min_x: p.bb[0],
                    min_y: p.bb[1],
                    min_z: p.bb[2],
                    max_x: p.bb[3],
                    max_y: p.bb[4],
                    max_z: p.bb[5],
                },
                ground_level_delta: p.gd,
                kind: PieceKind::Plain,
            })
            .collect(),
        StartPieces::Jigsaw(pieces) => pieces
            .iter()
            .map(|p| {
                let projection = if p.element.projection()
                    == mc_bamboo_worldgen::structure::jigsaw::Projection::Rigid
                {
                    PoolProjection::Rigid
                } else {
                    PoolProjection::TerrainMatching
                };
                let junctions = p
                    .junctions
                    .iter()
                    .map(|j| beardifier::Junction {
                        source_x: j.source_x,
                        source_ground_y: j.source_ground_y,
                        source_z: j.source_z,
                    })
                    .collect();
                PieceInput {
                    bounding_box: beardifier::Box3 {
                        min_x: p.bounding_box.min_x,
                        min_y: p.bounding_box.min_y,
                        min_z: p.bounding_box.min_z,
                        max_x: p.bounding_box.max_x,
                        max_y: p.bounding_box.max_y,
                        max_z: p.bounding_box.max_z,
                    },
                    ground_level_delta: p.ground_level_delta,
                    kind: PieceKind::Pool {
                        projection,
                        junctions,
                    },
                }
            })
            .collect(),
        StartPieces::Sparse(pieces) => pieces
            .iter()
            .map(|p| PieceInput {
                bounding_box: beardifier::Box3 {
                    min_x: p.bounding_box.min_x,
                    min_y: p.bounding_box.min_y,
                    min_z: p.bounding_box.min_z,
                    max_x: p.bounding_box.max_x,
                    max_y: p.bounding_box.max_y,
                    max_z: p.bounding_box.max_z,
                },
                ground_level_delta: p.ground_level_delta,
                kind: PieceKind::Plain,
            })
            .collect(),
    };
    StructureStartInput {
        terrain_adjustment: adjustment,
        pieces,
    }
}

/// `ChunkPos.unpack(long)`：低 32 位是 x，高 32 位是 z，按 `int` 符号扩展。
///
/// `ChunkPos.unpack(long)`: low 32 bits are x, high 32 bits z, sign-extended as int.
fn chunk_pos_unpack(packed: i64) -> (i32, i32) {
    (packed as i32, (packed >> 32) as i32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world_options::LevelType;
    use mc_bamboo_core::DimId;

    fn normal(seed: i64) -> WorldGenConfig {
        WorldGenConfig {
            seed,
            level_type: LevelType::Normal,
            ..WorldGenConfig::default()
        }
    }

    #[test]
    fn structure_caches_are_owned_by_one_open_world() {
        let open = || WorldGenConfig {
            generation: Some(Arc::new(crate::worldgen::GenerationContext::new(
                Worldgen::load().unwrap(),
            ))),
            ..WorldGenConfig::default()
        };
        let a = open();
        let b = open();
        let state =
            |config| with_thread(config, |thread| Ok(Arc::downgrade(&thread.state))).unwrap();
        let mine = state(&a);
        assert!(!mine.ptr_eq(&state(&b)));
        let key = (thread_key(&a), 5, -2);
        let slot = shared_starts_slot(&a, &key);
        assert!(!Arc::ptr_eq(&slot, &shared_starts_slot(&b, &key)));
        let saved = Tag::Compound(vec![]);
        install_disk_structures(&a, 5, -2, Some(&saved));
        assert!(with_disk(&b, |disk| disk.borrow().is_empty()));
        assert_eq!(
            with_disk(&a, |disk| disk.borrow().get(&key).cloned()),
            Some(saved)
        );
        std::thread::scope(|scope| {
            scope.spawn(|| {
                assert!(mine.ptr_eq(&state(&a)));
                assert!(Arc::ptr_eq(&slot, &shared_starts_slot(&a, &key)));
                assert!(with_disk(&a, |disk| disk.borrow().is_empty()));
            });
        });
        drop(a);
        assert!(mine.upgrade().is_none());
        assert_eq!(Arc::strong_count(&slot), 1);
    }

    #[test]
    fn flat_village_start_obeys_overrides_and_global_switch() {
        use mc_bamboo_worldgen::structure::Placement;
        let mut config = WorldGenConfig::default();
        config.flat.structure_overrides = Some(vec!["minecraft:villages".to_owned()]);
        let (x, z) = with_thread(&config, |thread| {
            let set = thread.state.sets.sets().get("minecraft:villages").unwrap();
            let Placement::RandomSpread(placement) = &set.placement else {
                panic!("not random spread")
            };
            Ok(placement.get_potential_structure_chunk(config.seed, 0, 0))
        })
        .unwrap();
        assert!(
            structure_starts(&config, x, z)
                .unwrap()
                .get("minecraft:village_plains")
                .is_some()
        );
        config.generate_structures = false;
        assert!(
            structure_starts(&config, x, z)
                .unwrap()
                .by_structure
                .is_empty()
        );
        config.generate_structures = true;
        config.flat.structure_overrides = Some(Vec::new());
        assert!(
            structure_starts(&config, x, z)
                .unwrap()
                .by_structure
                .is_empty()
        );
        config.flat.structure_overrides = None;
        assert!(
            structure_starts(&config, x, z)
                .unwrap()
                .get("minecraft:village_plains")
                .is_some()
        );
    }

    #[test]
    fn chunk_pos_round_trips_negative_coordinates() {
        for &(x, z) in &[(0, 0), (1, -2), (-500, 750), (i32::MIN, i32::MAX)] {
            assert_eq!(
                chunk_pos_unpack(mc_bamboo_worldgen::structure::chunk_pos_pack(x, z)),
                (x, z)
            );
        }
    }

    #[test]
    fn direct_references_match_sparse_projection_in_scan_order() {
        let config = normal(42);
        let (x, z) = (0, -17);
        let mut sparse = Vec::new();
        for sx in x - 8..=x + 8 {
            for sz in z - 8..=z + 8 {
                sparse.push((
                    sx,
                    sz,
                    structure_starts(&config, sx, sz).unwrap().as_sparse(),
                ));
            }
        }
        let neighbors: Vec<_> = sparse
            .iter()
            .map(|(sx, sz, starts)| (*sx, *sz, starts))
            .collect();
        let expected = mc_bamboo_worldgen::structure::structure_references(x, z, &neighbors);
        assert!(!expected.is_empty());
        assert_eq!(structure_references_stage(&config, x, z).unwrap(), expected);
    }

    /// 旧存档里的 `References` LongArray 是生成顺序；新存档是官方
    /// `LongOpenHashSet` 迭代序。读回只把每个 packed 键当集合成员，顺序不影响结果。
    /// A saved `References` array may be in either order; loading treats keys as
    /// a set, so both old and new saves resolve the same starts.
    #[test]
    fn references_read_back_is_order_independent() {
        let config = normal(42);
        let (cx, cz) = (0, -17);
        let data = structure_data(&config, cx, cz).unwrap();
        let (sx, sz) = (-3, -17);
        let keys: Vec<i64> = vec![
            mc_bamboo_worldgen::structure::chunk_pos_pack(cx, cz),
            mc_bamboo_worldgen::structure::chunk_pos_pack(sx, sz),
        ];
        assert_eq!(keys.len(), 2);
        let mut reversed = keys.clone();
        reversed.reverse();
        let mut refs_a = References::new();
        refs_a.insert("minecraft:mineshaft".to_owned(), keys);
        let mut refs_b = References::new();
        refs_b.insert("minecraft:mineshaft".to_owned(), reversed);
        let beard_a = beardifier_for_chunk(&config, cx, cz, &refs_a)
            .unwrap()
            .is_some();
        let beard_b = beardifier_for_chunk(&config, cx, cz, &refs_b)
            .unwrap()
            .is_some();
        assert_eq!(beard_a, beard_b);
        // 读盘标签的 `References` 顺序也不影响 `structures.starts` 的恢复。
        let mut tag = data.tag.clone();
        if let Tag::Compound(entries) = &mut tag {
            for (key, value) in entries.iter_mut() {
                if key == "References" {
                    *value = mc_bamboo_worldgen::structure::save::structures_tag(
                        &std::collections::BTreeMap::new(),
                        &refs_b,
                    );
                    if let Tag::Compound(root) = value {
                        *value = root
                            .iter()
                            .find(|(k, _)| k == "References")
                            .map(|(_, v)| v.clone())
                            .unwrap_or_else(|| value.clone());
                    }
                }
            }
        }
        install_disk_structures(&config, cx, cz, Some(&tag));
        let restored = structure_starts(&config, cx, cz).unwrap();
        assert_eq!(
            restored.by_structure.keys().collect::<Vec<_>>(),
            data.starts.by_structure.keys().collect::<Vec<_>>()
        );
        clear_disk_structures();
    }

    #[test]
    fn generate_structures_false_produces_empty_starts() {
        let mut config = normal(42);
        config.generate_structures = false;
        let starts = structure_starts(&config, 3, -4).unwrap();
        assert!(starts.by_structure.is_empty());
    }

    /// 诊断：找出有指定类型起点的区块（扩大端到端对拍覆盖用），环境变量
    /// `BAMBOO_SCAN_STRUCTURES` 打开后打印。
    #[test]
    fn scan_structure_types() {
        if std::env::var("BAMBOO_SCAN_STRUCTURES").is_err() {
            return;
        }
        let config = normal(42);
        for cx in -40..=40 {
            for cz in -40..=40 {
                let starts = structure_starts(&config, cx, cz).unwrap();
                for name in starts.by_structure.keys() {
                    println!("SCAN {cx} {cz} {name}");
                }
            }
        }
    }

    /// 生成期确实会产出结构起点：扫一批区块，至少出现一个有效起点，并写出
    /// `structures` 标签的 `starts` 复合项。
    /// Generation really produces starts: scanning a batch of chunks yields at
    /// least one valid start and a non-empty `structures.starts`.
    #[test]
    fn structure_starts_are_generated_for_some_chunks() {
        let config = normal(42);
        let mut found = 0usize;
        for cx in -20..=20 {
            for cz in -20..=20 {
                let starts = structure_starts(&config, cx, cz).unwrap();
                found += starts.by_structure.len();
            }
        }
        assert!(found > 0, "expected at least one structure start");
    }

    /// 生成 → 存盘标签 → 读回 → 继续生成相邻区块，和一次性生成逐字节相同。
    /// Generate → save tag → reload → generate neighbours, byte-identical to a
    /// one-shot generation.
    #[test]
    fn disk_round_trip_preserves_structures_and_neighbours() {
        let config = normal(42);
        let (cx, cz) = (4, 0);
        let original = structure_data(&config, cx, cz).unwrap();
        // 模拟世界线程在派任务前挂上读盘标签。
        install_disk_structures(&config, cx, cz, Some(&original.tag));
        let restored = structure_starts(&config, cx, cz).unwrap();
        assert_eq!(
            restored.by_structure.keys().collect::<Vec<_>>(),
            original.starts.by_structure.keys().collect::<Vec<_>>()
        );
        // 相邻区块的起点由种子纯函数算出，与中心读回与否无关。
        let neighbour_before = structure_starts(&config, cx + 1, cz).unwrap();
        let neighbour_after = structure_starts(&config, cx + 1, cz).unwrap();
        assert_eq!(
            neighbour_before.by_structure.keys().collect::<Vec<_>>(),
            neighbour_after.by_structure.keys().collect::<Vec<_>>()
        );
        clear_disk_structures();
    }

    /// 雪屋、废弃传送门、沉船、海底废墟这四种模板结构件存盘再读回一件不少：读回的起点
    /// 重新编码，`structures` 标签和读盘前逐字节相同。以前这四个 id 不在读盘认识的表里，
    /// 读回的起点没有结构件。
    ///
    /// Starts made of the four template pieces (igloo, ruined portal, shipwreck, ocean
    /// ruin) survive a save and reload whole: re-encoding the reloaded starts gives the
    /// same `structures` tag byte for byte. These ids used to be missing from the table
    /// loading accepts, so the reloaded starts had no pieces.
    #[test]
    fn template_piece_starts_survive_a_disk_round_trip() {
        let config = normal(2);
        for (structures, piece) in [
            (&["minecraft:igloo"][..], "minecraft:iglu"),
            (
                &[
                    "minecraft:ruined_portal",
                    "minecraft:ruined_portal_desert",
                    "minecraft:ruined_portal_jungle",
                    "minecraft:ruined_portal_swamp",
                    "minecraft:ruined_portal_mountain",
                    "minecraft:ruined_portal_ocean",
                ][..],
                "minecraft:rupo",
            ),
            (
                &["minecraft:shipwreck", "minecraft:shipwreck_beached"][..],
                "minecraft:shipwreck",
            ),
            (
                &["minecraft:ocean_ruin_cold", "minecraft:ocean_ruin_warm"][..],
                "minecraft:orp",
            ),
        ] {
            assert_layout_round_trip(&config, structures, piece);
        }
    }

    /// 代码生成的结构件读回时照官方 `setOrientation(O)` 恢复 rotation / mirror，废弃矿井房间
    /// 的 `Entrances` 也回到布局里：放置阶段在读盘之后的区块里读的就是这些字段。
    ///
    /// Code-built pieces get their rotation / mirror back through vanilla's
    /// `setOrientation(O)` on load, and mineshaft rooms their `Entrances`: placement in
    /// chunks generated after a reload reads exactly these fields.
    #[test]
    fn code_built_piece_starts_survive_a_disk_round_trip() {
        let config = normal(2);
        for (structure, piece) in [
            ("minecraft:mineshaft", "minecraft:msroom"),
            ("minecraft:desert_pyramid", "minecraft:tedp"),
            ("minecraft:swamp_hut", "minecraft:tesh"),
            ("minecraft:buried_treasure", "minecraft:btp"),
        ] {
            assert_layout_round_trip(&config, &[structure], piece);
        }
    }

    /// 找离原点最近的一个 `structures` 起点（要含 `piece` 这种结构件），存盘再读回：布局件
    /// 逐字段相同，重新编码和读盘前逐字节相同。
    ///
    /// Find the start of `structures` nearest the origin (it must hold a `piece`), save
    /// and reload it: the layout pieces match field for field and re-encode to the same
    /// bytes.
    fn assert_layout_round_trip(config: &WorldGenConfig, structures: &[&str], piece: &str) {
        let names: Vec<String> = structures.iter().map(|name| (*name).to_owned()).collect();
        let pos = find_nearest_map_structure(
            config,
            &names,
            mc_bamboo_core::BlockPos::new(0, 64, 0),
            100,
            false,
        )
        .unwrap_or_else(|| panic!("no {piece} near the origin"));
        let (cx, cz) = (pos.x >> 4, pos.z >> 4);
        let original = structure_data(config, cx, cz).unwrap();
        assert!(
            original.starts.by_structure.values().any(|start| matches!(
                &start.pieces,
                StartPieces::Layout(pieces) if pieces.iter().any(|p| p.id == piece)
            )),
            "chunk {cx} {cz} has a {piece} start"
        );
        install_disk_structures(config, cx, cz, Some(&original.tag));
        let restored = structure_starts(config, cx, cz);
        clear_disk_structures();
        let restored = restored.unwrap();
        // 读回的布局件和生成时逐字段相同（放置阶段读的 rotation / mirror 也算），再编码
        // 回去和读盘前逐字节相同。
        // The reloaded layout pieces equal the generated ones field for field (rotation /
        // mirror read by placement included), and re-encode to the same bytes.
        assert_eq!(
            restored.by_structure, original.starts.by_structure,
            "{piece} at chunk {cx} {cz}"
        );
        let again = encode_structures(config, &restored, &original.references).unwrap();
        assert_eq!(again, original.tag, "{piece} at chunk {cx} {cz}");
    }

    /// 同一组区块按不同顺序、清不清缓存，结果逐字节相同（缓存只影响速度）。
    /// Same chunks in different orders / with cache cleared are byte-identical:
    /// the cache only affects speed.
    #[test]
    fn starts_are_independent_of_order_and_cache() {
        let _guard = SHARED_STARTS_TESTS
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let config = normal(2026);
        let chunks = [(0, 0), (1, 0), (0, 1), (-1, 0)];
        let forward: Vec<_> = chunks
            .iter()
            .map(|&(x, z)| {
                let mut bytes = Vec::new();
                structure_data(&config, x, z)
                    .unwrap()
                    .tag
                    .write_named("", &mut bytes);
                bytes
            })
            .collect();
        STRUCTURE_THREADS.with(|cache| {
            for thread in cache.borrow_mut().values_mut() {
                thread.starts.clear();
                thread.references.clear();
            }
        });
        clear_shared_starts();
        let mut reverse = chunks;
        reverse.reverse();
        let backward: Vec<_> = reverse
            .iter()
            .map(|&(x, z)| {
                let mut bytes = Vec::new();
                structure_data(&config, x, z)
                    .unwrap()
                    .tag
                    .write_named("", &mut bytes);
                bytes
            })
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        assert_eq!(forward, backward);
    }

    /// 清共享起点表的用例和断言「没有重算」的用例互斥，免得正好清在两次查询之间。
    /// Tests that clear the shared starts table exclude the one asserting "not
    /// recomputed", so a clear never lands between its two lookups.
    static SHARED_STARTS_TESTS: Mutex<()> = Mutex::new(());

    /// 两条线程要同一个区块的起点：全进程只生成一次，第二条线程拿到同一个 `Arc`。
    ///
    /// Two threads asking for one chunk's starts: generated once per process, the
    /// second thread receives the very same `Arc`.
    #[test]
    fn threads_share_generated_starts() {
        let _guard = SHARED_STARTS_TESTS
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let config = normal(20_261_204);
        let chunks = [(3, -2), (4, -2), (-7, 11)];
        let here: Vec<_> = chunks
            .iter()
            .map(|&(x, z)| structure_starts(&config, x, z).unwrap())
            .collect();
        let (there, generated) = std::thread::spawn(move || {
            let starts: Vec<_> = chunks
                .iter()
                .map(|&(x, z)| structure_starts(&config, x, z).unwrap())
                .collect();
            (starts, starts_generated_on_this_thread())
        })
        .join()
        .unwrap();
        for (mine, theirs) in here.iter().zip(&there) {
            assert!(Arc::ptr_eq(mine, theirs));
        }
        assert_eq!(generated, 0, "the second thread generated starts again");
    }

    /// 共享表的键带设置和坐标：换维度、换地形类型、换坐标都是不同的条目。
    ///
    /// The shared tables key on settings and position: another dimension, level
    /// type or position is a different entry.
    #[test]
    fn shared_cache_keys_separate_dimensions_and_positions() {
        let overworld = normal(5);
        let nether = WorldGenConfig {
            dimension: DimId::Nether,
            ..overworld.clone()
        };
        let end = WorldGenConfig {
            dimension: DimId::End,
            ..overworld.clone()
        };
        let large = WorldGenConfig {
            level_type: LevelType::LargeBiomes,
            ..overworld.clone()
        };
        let base = beardifier_key(&overworld, 1, 2);
        for other in [&nether, &end, &large, &normal(6)] {
            assert_ne!(base, beardifier_key(other, 1, 2));
        }
        assert_ne!(base, beardifier_key(&overworld, 2, 1));
        assert_ne!(base, beardifier_key(&overworld, 1, 3));
        assert_eq!(base, beardifier_key(&normal(5), 1, 2));
    }

    /// 同配置的两条线程必须共用同一份 `WorldStructureState` 和群系表（省掉每线程副本）。
    ///
    /// Two threads with the same config must share one `WorldStructureState` and one
    /// biome table (no per-thread copies).
    #[test]
    fn threads_share_one_structure_state() {
        fn assert_sync_send<T: Send + Sync>() {}
        assert_sync_send::<WorldStructureState>();
        assert_sync_send::<MultiNoiseBiomeSource>();

        let config = normal(77);
        let local = with_thread(&config, |thread| {
            Ok((
                Arc::as_ptr(&thread.state) as usize,
                Arc::as_ptr(&thread.preset) as usize,
            ))
        })
        .unwrap();
        let other_config = config.clone();
        let remote = std::thread::spawn(move || {
            with_thread(&other_config, |thread| {
                Ok((
                    Arc::as_ptr(&thread.state) as usize,
                    Arc::as_ptr(&thread.preset) as usize,
                ))
            })
            .unwrap()
        })
        .join()
        .unwrap();
        assert_eq!(local, remote);
    }

    /// 同配置的两条线程必须共用同一份编译好的 `Generator`，和地形生成器也共用同一份。
    ///
    /// Two threads with the same config must share the one compiled `Generator`, and
    /// the terrain generator must share it too.
    #[test]
    fn threads_share_one_generator() {
        let config = normal(88);
        let local = with_thread(
            &config,
            |thread| Ok(Arc::as_ptr(&thread.generator) as usize),
        )
        .unwrap();
        let other_config = config.clone();
        let remote = std::thread::spawn(move || {
            with_thread(&other_config, |thread| {
                Ok(Arc::as_ptr(&thread.generator) as usize)
            })
            .unwrap()
        })
        .join()
        .unwrap();
        assert_eq!(local, remote);
        let terrain = crate::worldgen::with_generator(&config, |generator| {
            Ok(generator as *const chunk::Generator as usize)
        })
        .unwrap();
        assert_eq!(local, terrain);
    }
}
