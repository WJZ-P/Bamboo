//! 把一个主世界区块生成到 `terrain`（CARVERS 跑完）的纯计算入口。
//!
//! 游戏里的 [`crate::chunk_generator::NoiseGenerator`] 和 `mc-bamboo-vanilla` 的
//! `gen-world` 对拍都调用这里的 [`generate_chunk`]，保证两边比的是同一份代码。
//! 官方 26.3 的 `terrain` 状态一步跑 `doFill → buildSurface → generateCarvers`；
//! 这里照调 `mc_bamboo_worldgen::chunk::Generator`，到 CARVERS 为止（地物、结构、
//! 光照是后面的阶段，本轮先不接）。
//!
//! Pure entry point that generates one overworld chunk up to `terrain` (after
//! CARVERS). Both the in-game [`crate::chunk_generator::NoiseGenerator`] and
//! the `gen-world` oracle call [`generate_chunk`] here, so they exercise the
//! same code. Vanilla 26.3's `terrain` status runs `doFill → buildSurface →
//! generateCarvers` in one step; we call the matching
//! `mc_bamboo_worldgen::chunk::Generator`, stopping at CARVERS (features,
//! structures and light are later stages, not wired this round).

use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap},
    sync::{
        Arc, Mutex, OnceLock, Weak,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
    time::Instant,
};

use mc_bamboo_blocks::{
    ChunkTicks, TickPriority,
    archive::ticks::SavedEntry,
    entity::{
        ENTITY_RANDOM_SEED, Entity, EntityStore, JavaRandom,
        mob::MobType,
        store::{ChunkEntities, EntityRow},
    },
};
use mc_bamboo_core::{BlockPos, ChunkPos, DimId, Vec3};
use mc_bamboo_data::{blocks, registries, state_cell};
use mc_bamboo_nbt::Tag;
use mc_bamboo_world::{
    LevelHeight, SECTION_SIZE,
    chunk::HeightmapKind,
    column::{ChunkColumn, ChunkColumnParts, SectionParts},
    palette::packed_worldgen_section,
};
use mc_bamboo_worldgen::{
    Worldgen,
    beardifier::Beardifier,
    chunk,
    feature::ticks::{GeneratedTick, TickKind},
};

use crate::{
    region::{RegionColumn, RegionColumnParts},
    world_options::WorldGenConfig,
    worldgen_compact::CompactTerrain,
};

/// 一个区块 16×16 个柱子，和 `chunk::CHUNK_WIDTH` 一致。
const WIDTH: usize = 16;
/// 一段的 quart 群系格数。
const SECTION_BIOMES: usize = 64;

/// 官方 `ChunkStatus` 各阶段 prime/更新的六张高度图的序列化名。
///
/// `WORLDGEN_HEIGHTMAPS`（`OCEAN_FLOOR_WG`、`WORLD_SURFACE_WG`）是 EMPTY..BIOMES
/// 之后的两张，`FINAL_HEIGHTMAPS`（其余四张）是 TERRAIN 及之后 prime 的四张。
///
/// The six heightmap serialization names the `ChunkStatus` stages prime/update.
/// `WORLDGEN_HEIGHTMAPS` are the two after EMPTY..BIOMES; `FINAL_HEIGHTMAPS` are
/// the four primed at TERRAIN and later.
pub const HEIGHTMAP_KEYS: [&str; 6] = [
    "WORLD_SURFACE_WG",
    "WORLD_SURFACE",
    "OCEAN_FLOOR_WG",
    "OCEAN_FLOOR",
    "MOTION_BLOCKING",
    "MOTION_BLOCKING_NO_LEAVES",
];

/// 一个区块到 `terrain` 阶段的样子。
///
/// `blocks` 是维度高度那么多层 × 256（`x*16+z`）个默认状态 ID，y 从维度的最低层往上；
/// `biomes` 是每段 64 个 quart 格，顺序 `x → y → z`（和
/// `Generator::biomes` 的输出一致）；`heightmaps` 是 [`HEIGHTMAP_KEYS`] 里每张图的
/// 256 列世界高度（`Heightmap.getFirstAvailable`，即最高地面的上面一格），下标 `x+z*16`。
///
/// A chunk at `terrain`: `blocks` is one layer per block of the dimension's
/// height × 256 (`x*16+z`) default state ids, y from its lowest layer up;
/// `biomes` is 64 quart cells per section in `x → y → z` order; `heightmaps` holds, for each
/// [`HEIGHTMAP_KEYS`] type, the 256 per-column world heights
/// (`Heightmap.getFirstAvailable`), indexed `x+z*16`.
#[derive(Debug, Clone)]
pub struct GeneratedChunk {
    /// 区块属于哪个维度：决定世界高度（`blocks` 的第 0 层是哪一格）和有没有天空光。
    ///
    /// The chunk's dimension: fixes the world height (which y layer 0 of
    /// `blocks` is) and whether there is sky light.
    pub dimension: DimId,
    pub blocks: Vec<Vec<u16>>,
    pub biomes: Vec<Vec<u32>>,
    pub heightmaps: BTreeMap<&'static str, Vec<i32>>,
    /// 官方 `PostProcessing` 位置表（doFill 的含水层格 + FEATURES 的标记）。
    /// Official `PostProcessing` positions (doFill aquifer cells + FEATURES marks).
    pub post_processing: Vec<(i32, i32, i32)>,
    /// `FEATURES` 写下的方块实体：世界坐标和地物 / 结构给的自定义键（不含 `id` 与
    /// 坐标，组装时按方块状态补上）。同一格最多一条。
    ///
    /// Block entities written during `FEATURES`: world position plus the custom
    /// keys a feature or structure supplied (no `id` or coordinates; assembly adds
    /// them from the block state). At most one per cell.
    pub block_entities: Vec<GeneratedBlockEntity>,
    /// `FEATURES` 阶段结构件写进区块的实体（远古守卫者一类）。按来源中心的固定
    /// 先后追加，组装时变成 `ChunkEntities` 的行。
    ///
    /// Entities structure pieces wrote into the chunk during `FEATURES` (elder
    /// guardians and the like). Appended in fixed source-center order and turned
    /// into `ChunkEntities` rows at assembly.
    pub entities: Vec<mc_bamboo_worldgen::feature::GeneratedEntity>,
    /// 生成期的其余实体（末影水晶、物品展示框、跑完 `finalizeSpawn` 的结构生物和模板实体），
    /// 已经写成官方实体条目（不带 `UUID`），按来源中心的固定先后追加。
    ///
    /// The other generated entities (end crystals, item frames, structure mobs
    /// and template entities after `finalizeSpawn`) as vanilla entries without
    /// `UUID`, appended in fixed source order.
    pub entity_tags: Vec<Tag>,
    /// `FEATURES` 排下的计划刻，按来源中心的固定先后追加，每格每种一条。组装时装进
    /// 区块的计划刻表，区块开始 tick 后泉水、岩浆才流起来。
    ///
    /// Ticks scheduled during `FEATURES`, in fixed source-center order, one per position
    /// and kind. Assembly puts them in the chunk's tick table; springs and lava start
    /// flowing once the chunk ticks.
    pub ticks: Vec<GeneratedTick>,
}

impl GeneratedChunk {
    /// 区块的世界高度。
    ///
    /// The chunk's world height.
    pub fn level_height(&self) -> LevelHeight {
        LevelHeight::of(mc_bamboo_data::dimension::DimensionFacts::of(
            self.dimension,
        ))
    }

    /// 维度有没有天空光。
    ///
    /// Whether the dimension has sky light.
    pub fn has_skylight(&self) -> bool {
        mc_bamboo_data::dimension::DimensionFacts::of(self.dimension).has_skylight
    }
}

/// 一条生成期方块实体：世界坐标 `(x, y, z)` 和自定义键的复合标签。
/// One generated block entity: world position `(x, y, z)` and its custom keys.
pub type GeneratedBlockEntity = ((i32, i32, i32), Tag);

type WorkerGenerators = RefCell<HashMap<(i64, &'static str), Arc<chunk::Generator>>>;

/// 一次打开世界时冻结的生成表及其派生缓存。内置路径不创建这个对象。
/// Generation tables and caches for one world opening. The core path creates none.
pub struct GenerationContext {
    pub(crate) tables: Worldgen,
    pub(crate) spawn_overrides: Option<crate::structure_spawn::OwnedRules>,
    pub(crate) pack_links: crate::datapack::world_registries::generation::Links,
    pub(crate) live: std::sync::Arc<dyn mc_bamboo_blocks::features::FeaturePlacer>,
    pub(crate) biome_sources: thread_local::ThreadLocal<crate::biome_lookup::Sources>,
    workers: thread_local::ThreadLocal<WorkerGenerators>,
    terrain: OnceLock<Vec<Mutex<TerrainShard>>>,
    pub(crate) features: crate::worldgen_features::FeatureCaches,
    pub(crate) structures: crate::worldgen_structures::StructureCaches,
    pub(crate) light:
        crate::worldgen_side_cache::TerrainSideCache<crate::worldgen_light::LightBase>,
}

impl GenerationContext {
    /// 用完整的生成表为这次开世界建立独立缓存。
    /// Give this opening its own caches backed by the compiled generation tables.
    pub fn new(tables: Worldgen) -> Self {
        Self {
            live: std::sync::Arc::new(mc_bamboo_worldgen::feature::live::LivePlacer::for_world(
                &tables,
            )),
            tables,
            spawn_overrides: None,
            pack_links: Default::default(),
            biome_sources: thread_local::ThreadLocal::new(),
            workers: thread_local::ThreadLocal::new(),
            terrain: OnceLock::new(),
            features: Default::default(),
            structures: Default::default(),
            light: crate::worldgen_side_cache::TerrainSideCache::new(1024),
        }
    }
}

impl PartialEq for GenerationContext {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
    }
}

impl Eq for GenerationContext {}

impl std::fmt::Debug for GenerationContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GenerationContext").finish_non_exhaustive()
    }
}

// 解析好的只读 `Worldgen` 全进程共用一份（`Worldgen::shared()`），按种子/设置编译好的
// `Generator` 也全进程共用一份（`Worldgen::shared_generator`）。每条计算线程只留一个
// `Arc` 句柄。`Generator` 引用共享 `Worldgen` 里的群系 `ParameterList`，其 R 树
// `lastResult` 是「线程 + 表」各自的线程本地状态（官方是 `ThreadLocal`），所以查询历史
// 仍按线程隔离。官方的 `RandomState` 由 `ChunkMap` 创建和持有，并非每条工作线程一份。
// The parsed, read-only `Worldgen` is shared process-wide (`Worldgen::shared()`), and so
// is the per-seed/per-settings compiled `Generator`
// (`Worldgen::shared_generator`): each compute thread keeps only an `Arc` handle. A
// `Generator` references the shared `Worldgen`'s biome `ParameterList`, whose
// R-tree `lastResult` is per-(thread, table) thread-local state (vanilla:
// `ThreadLocal`), so lookup history stays thread-isolated. Vanilla creates and
// owns its `RandomState` in `ChunkMap`, not on each worker.
thread_local! {
    static GENERATORS: WorkerGenerators =
        RefCell::new(HashMap::new());
}

/// 世界关闭时释放宿主线程保留的生成器引用。
/// Release the host thread's generator reference on world close.
pub(crate) fn release_thread_generator(key: (i64, &'static str)) {
    GENERATORS.with_borrow_mut(|cache| cache.remove(&key));
}

/// 在按 `config` 建好的 `Generator` 上跑一段计算。
///
/// `settings_id` 由世界类型决定；三种噪声世界共用 `minecraft:overworld` 群系预设
/// （`WorldPresets.bootstrap`），只有 `NoiseGeneratorSettings` 不同。
///
/// Run a computation on the `Generator` built for `config`. `settings_id` comes
/// from the level type; all three noise worlds share the `minecraft:overworld`
/// biome preset (`WorldPresets.bootstrap`) and differ only in
/// `NoiseGeneratorSettings`.
pub(crate) fn with_generator<T>(
    config: &WorldGenConfig,
    f: impl FnOnce(&chunk::Generator) -> Result<T, String>,
) -> Result<T, String> {
    // 世界生成读内置标签（不管是哪条线程、替哪个世界来算）：结果进的是进程里各个世界共用
    // 的缓存，键里没有世界也没有标签的代。
    // World generation reads the built-in tags, whichever thread computes it and for
    // whichever world: the results go into caches shared by every world of the process and
    // keyed by neither world nor tag generation.
    let _built_in = mc_bamboo_data::world_data::bind_built_in();
    // 下界、末地的设置名和主世界三种预设都不同，所以设置名就能当键。
    // The nether and end settings ids differ from the three overworld presets,
    // so the settings id alone keys the cache.
    let settings_id = config.noise_settings_id().unwrap_or("minecraft:overworld");
    let key = (config.seed, settings_id);
    let run = |cache: &WorkerGenerators| {
        let mut cache = cache.borrow_mut();
        if let std::collections::hash_map::Entry::Vacant(entry) = cache.entry(key) {
            // 只读数据全进程共用一份；每线程只留一个 `Arc` 句柄。下界、末地照 `LevelStem`
            // 建（区块高度来自 `DimensionType`，末地用 `TheEndBiomeSource`）。
            // The read-only data is shared process-wide; each thread keeps only an
            // `Arc`. The nether and end follow their `LevelStem` (chunk height from
            // `DimensionType`, `TheEndBiomeSource` for the end).
            let worldgen = config.worldgen()?;
            let generator = if config.dimension == DimId::Overworld {
                worldgen.shared_generator(settings_id, config.seed)?
            } else {
                worldgen.shared_dimension_generator(config.worldgen_dimension(), config.seed)?
            };
            entry.insert(generator);
        }
        let generator = cache.get(&key).expect("generator was just inserted");
        // 每次进入生成纯函数都清掉群系参数表的 R 树 `lastResult`：结构阶段的
        // 单点群系查询会改写它，不清的话 1/4 线程的区块到达顺序会让 quart
        // 群系平局落到不同条目，最终方块不同。`lastResult` 现在按「线程 + 表」
        // 存在线程本地，仍要在每条线程每次生成前显式清到确定起点。
        // Clear the biome parameter list's R-tree `lastResult` on every entry:
        // structure-stage single-point queries mutate it, and without this reset
        // chunk arrival order changes batch quart-biome tie-breaks. `lastResult`
        // now lives per (thread, table) in thread-local storage and still has to be
        // reset to a fixed start before each generation on each thread.
        generator.reset_biome_state();
        f(generator)
    };
    match &config.generation {
        Some(context) => run(context.workers.get_or_default()),
        None => GENERATORS.with(run),
    }
}

/// [`HEIGHTMAP_KEYS`] 每项的位；键名不在表里时返回 0。
/// One bit per [`HEIGHTMAP_KEYS`] entry; zero for an unknown key.
fn predicate_bit(key: &str) -> u8 {
    match key {
        "WORLD_SURFACE_WG" => 1 << 0,
        "WORLD_SURFACE" => 1 << 1,
        "OCEAN_FLOOR_WG" => 1 << 2,
        "OCEAN_FLOOR" => 1 << 3,
        "MOTION_BLOCKING" => 1 << 4,
        "MOTION_BLOCKING_NO_LEAVES" => 1 << 5,
        _ => 0,
    }
}

/// 一个方块状态对六张高度图各自算不算「地面」，一次查完状态事实。
///
/// `NOT_AIR`（air / cave_air / void_air 都不算）、`MATERIAL_MOTION_BLOCKING`
/// （不含流体）以及两张含流体的 `MOTION_BLOCKING` 谓词，全部由状态的静态事实决定；
/// 按状态 ID 缓存这六位，逐列扫方块时就不必每层重复查表。
///
/// Which of the six heightmaps count a block state as ground, computed from the
/// state's static facts once. The mask is cached by state id, so the per-column
/// top-down scan does not re-query the same facts at every layer.
fn heightmap_mask(state: u32) -> u8 {
    use mc_bamboo_data::facts;
    const MASK_SIZE: usize = blocks::TOTAL_STATES as usize;
    // 0 表示「还没算过」；`1<<6` 是哨兵，让「六位全 0」也能命中缓存。
    // 掩码是状态的静态事实，并发写同一个槽只会写入完全相同的值。
    // Zero means "not computed"; `1<<6` is a sentinel so an all-zero mask is
    // cached too. Each slot only ever receives the same value, so relaxed
    // atomics suffice even with concurrent writers.
    static CACHE: [std::sync::atomic::AtomicU8; MASK_SIZE] =
        [const { std::sync::atomic::AtomicU8::new(0) }; MASK_SIZE];
    let slot = &CACHE[state as usize];
    let cached = slot.load(std::sync::atomic::Ordering::Relaxed);
    if cached != 0 {
        return cached & 0x3f;
    }
    let facts = mc_bamboo_data::state_facts(state);
    let not_air = facts & facts::AIR == 0;
    let motion = facts & facts::MOTION_BLOCKING != 0;
    let motion_no_leaves = facts & facts::MOTION_BLOCKING_NO_LEAVES != 0;
    let fluid_nonempty = mc_bamboo_data::state_fluid(state).fluid != registries::fluid::EMPTY;
    let mut mask = 0;
    if not_air {
        mask |= predicate_bit("WORLD_SURFACE_WG") | predicate_bit("WORLD_SURFACE");
    }
    if motion {
        mask |= predicate_bit("OCEAN_FLOOR_WG") | predicate_bit("OCEAN_FLOOR");
    }
    if motion || fluid_nonempty {
        mask |= predicate_bit("MOTION_BLOCKING");
    }
    if motion_no_leaves || fluid_nonempty {
        mask |= predicate_bit("MOTION_BLOCKING_NO_LEAVES");
    }
    let stored = mask | 1 << 6;
    slot.store(stored, std::sync::atomic::Ordering::Relaxed);
    mask
}

/// 照 `Heightmap.primeHeightmaps`：每列从顶往下找第一个满足各自谓词的方块，记 `y+1`；
/// 整列没有就留在最低层 `min_y`。六张图都从最终 CARVERS 方块 prime（官方 doFill 的两张 WG
/// 经 setBlockState 增量维护到 CARVERS，最终值与从最终方块 prime 相同）。
///
/// Mirrors `Heightmap.primeHeightmaps`: per column, top-down, find the first block
/// satisfying each type's predicate and record `y+1`; an empty column stays at
/// `min_y`. All six maps are primed from the final CARVERS blocks (vanilla's two
/// doFill WG maps are maintained by setBlockState up to CARVERS, so their final
/// values equal a prime over the final blocks).
fn compute_heightmaps(blocks: &[Vec<u16>], min_y: i32) -> BTreeMap<&'static str, Vec<i32>> {
    const ALL_BITS: u8 = (1 << HEIGHTMAP_KEYS.len()) - 1;
    let mut columns: [Vec<i32>; HEIGHTMAP_KEYS.len()] =
        std::array::from_fn(|_| vec![min_y; WIDTH * WIDTH]);
    // 普通空气不命中任何一张图。只跳过顶部连续的整层空气，混合层仍逐列判断。
    // Plain air matches no heightmap. Only skip contiguous full air layers at the top.
    let height = blocks
        .iter()
        .rposition(|layer| layer.as_slice() != [state_cell(blocks::AIR); WIDTH * WIDTH])
        .map_or(0, |i| i as i32 + 1);
    for x in 0..WIDTH {
        for z in 0..WIDTH {
            // 方块层是 `x*16+z`（GeneratedChunk.blocks 的布局），高度图是官方的
            // `Heightmap.getIndex(x,z) = x + z*16`，两者下标顺序不同。
            // The block layers use `x*16+z` (GeneratedChunk.blocks layout) while
            // heightmaps use vanilla's `Heightmap.getIndex(x,z) = x + z*16`.
            let block_index = x * WIDTH + z;
            let map_index = x + z * WIDTH;
            let mut pending = ALL_BITS;
            for local_y in (0..height).rev() {
                if pending == 0 {
                    break;
                }
                let state = u32::from(blocks[local_y as usize][block_index]);
                let found = heightmap_mask(state) & pending;
                if found != 0 {
                    for (index, column) in columns.iter_mut().enumerate() {
                        if found & (1 << index) != 0 {
                            column[map_index] = min_y + local_y + 1;
                        }
                    }
                    pending &= !found;
                }
            }
        }
    }
    HEIGHTMAP_KEYS.into_iter().zip(columns).collect()
}

/// 从存档元数据里还原 `PostProcessing` 的世界坐标列表（按存档里的标记顺序）。
///
/// 存档里是每段一个 packed short 列表，段下标 `s` 对应
/// `y = min_y + s*16 + ((packed>>4)&15)`，`x` / `z` 取低 8 位的低 / 高半字节。
///
/// Restore the world-space `PostProcessing` list from saved archive metadata,
/// preserving the recorded order. The save stores one packed-short list per section.
pub fn post_processing_from_archive(
    archive: &mc_bamboo_world::chunk::ChunkArchiveMeta,
    pos: ChunkPos,
    min_y: i32,
) -> Vec<(i32, i32, i32)> {
    let Some(Tag::List(sections)) = archive.post_processing.as_ref() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (section, entries) in sections.iter().enumerate() {
        let Tag::List(entries) = entries else {
            continue;
        };
        for entry in entries {
            let Tag::Short(packed) = entry else {
                continue;
            };
            let packed = *packed as u16;
            let x = (packed & 15) as i32;
            let y = ((packed >> 4) & 15) as i32;
            let z = ((packed >> 8) & 15) as i32;
            out.push((
                pos.x * 16 + x,
                min_y + section as i32 * 16 + y,
                pos.z * 16 + z,
            ));
        }
    }
    out
}

/// 存档元数据里的 `PostProcessing` 原样按段取出（每段 packed short，按标记顺序）。
/// 没有这个键时返回 `None`；段或条目类型不对的跳过。
///
/// The archive's `PostProcessing` as per-section packed shorts in mark order;
/// `None` when the key is absent, malformed sections/entries are skipped.
pub fn post_processing_sections(
    archive: &mc_bamboo_world::chunk::ChunkArchiveMeta,
) -> Option<Vec<Vec<u16>>> {
    let Some(Tag::List(sections)) = archive.post_processing.as_ref() else {
        return None;
    };
    Some(
        sections
            .iter()
            .map(|section| match section {
                Tag::List(entries) => entries
                    .iter()
                    .filter_map(|entry| match entry {
                        Tag::Short(packed) => Some(*packed as u16),
                        _ => None,
                    })
                    .collect(),
                _ => Vec::new(),
            })
            .collect(),
    )
}

/// 从读盘柱子还原 `GeneratedChunk` 的方块 / 群系 / 四张 FINAL 高度图与
/// `PostProcessing`，给非 full 区块续跑 `features` / `light` 阶段当输入。
///
/// Rebuild a `GeneratedChunk` (blocks, biomes, FINAL heightmaps and
/// `PostProcessing`) from a decoded column for resumed stages.
pub fn generated_chunk_from_column(
    column: &RegionColumn,
    pos: ChunkPos,
    dimension: DimId,
) -> GeneratedChunk {
    let chunk = column.chunk_column().chunk();
    let height = chunk.height();
    let mut blocks = Vec::with_capacity(height.height() as usize);
    for y in height.min_y()..height.top_y() {
        let mut layer = vec![0_u16; 256];
        for x in 0..WIDTH {
            for z in 0..WIDTH {
                layer[x * WIDTH + z] = state_cell(chunk.block(x, y, z));
            }
        }
        blocks.push(layer);
    }
    let mut biomes = Vec::with_capacity(height.section_count());
    for section in 0..height.section_count() {
        let y = height.min_y() + section as i32 * SECTION_SIZE;
        let mut cells = vec![0_u32; 64];
        for qx in 0..4 {
            for qy in 0..4 {
                for qz in 0..4 {
                    cells[qx * 16 + qy * 4 + qz] =
                        chunk.biome_at(qx * 4, y + qy as i32 * 4, qz * 4);
                }
            }
        }
        biomes.push(cells);
    }
    GeneratedChunk {
        dimension,
        blocks,
        biomes,
        heightmaps: compute_heightmaps_public_owned(chunk),
        post_processing: post_processing_from_archive(chunk.archive(), pos, height.min_y()),
        // 读盘柱子的方块实体由 `adopt_upper_content` 从盘上内容装回。
        // A disk column's block entities come back through `adopt_upper_content`.
        block_entities: Vec::new(),
        // 实体同样从盘上内容装回，不从生成期重新造。
        // Entities likewise come back from the disk content.
        entities: Vec::new(),
        entity_tags: Vec::new(),
        ticks: Vec::new(),
    }
}

/// 从读盘柱子取回两层生成期光照（官方 `SerializableChunkData.read` 恢复的段）。
pub fn generated_light_from_column(
    column: &RegionColumn,
) -> mc_bamboo_world::light::generate::GeneratedLight {
    use mc_bamboo_core::LightLayer;
    use mc_bamboo_world::light::SectionPos;
    let height = column.chunk_column().chunk().height();
    let layers = |layer: LightLayer| {
        (0..height.light_section_count())
            .map(|slot| {
                column
                    .chunk_column()
                    .section(
                        layer,
                        SectionPos::new(0, height.min_light_section() + slot as i32, 0),
                    )
                    .cloned()
            })
            .collect()
    };
    mc_bamboo_world::light::generate::GeneratedLight {
        sky: layers(LightLayer::Sky),
        block: layers(LightLayer::Block),
    }
}

fn compute_heightmaps_public_owned(
    chunk: &mc_bamboo_world::chunk::Chunk,
) -> BTreeMap<&'static str, Vec<i32>> {
    let height = chunk.height();
    let mut blocks = Vec::with_capacity(height.height() as usize);
    for y in height.min_y()..height.top_y() {
        let mut layer = vec![0_u16; 256];
        for x in 0..WIDTH {
            for z in 0..WIDTH {
                layer[x * WIDTH + z] = state_cell(chunk.block(x, y, z));
            }
        }
        blocks.push(layer);
    }
    compute_heightmaps(&blocks, height.min_y())
}

/// 对拍用：从逐层方块算出六张高度图（正式路径里 `build_region_column` 用同一份）。
///
/// Oracle-only: compute the six heightmaps from block layers (the same function
/// `build_region_column` uses when heightmaps are absent).
#[cfg(feature = "oracle-samples")]
pub fn compute_heightmaps_public(chunk: &GeneratedChunk) -> BTreeMap<&'static str, Vec<i32>> {
    compute_heightmaps(&chunk.blocks, chunk.level_height().min_y())
}

/// 超平坦：按预设的层从主世界最低层往上填方块，整个区块一个群系。
///
/// Flat: fill blocks from the overworld's lowest layer using the preset layers;
/// one biome everywhere.
fn flat_chunk(config: &WorldGenConfig) -> GeneratedChunk {
    let height = LevelHeight::OVERWORLD;
    let mut blocks = vec![vec![state_cell(blocks::AIR); WIDTH * WIDTH]; height.height() as usize];
    use mc_bamboo_worldgen::feature::flat::{layer_states, terrain_layer};
    for (layer, state) in blocks.iter_mut().zip(layer_states(&config.flat.layers)) {
        if terrain_layer(state) {
            layer.fill(state_cell(state));
        }
    }
    let cells = vec![config.flat.biome; SECTION_BIOMES];
    let heightmaps = compute_heightmaps(&blocks, height.min_y());
    GeneratedChunk {
        dimension: DimId::Overworld,
        blocks,
        biomes: vec![cells; height.section_count()],
        heightmaps,
        post_processing: Vec::new(),
        block_entities: Vec::new(),
        entities: Vec::new(),
        entity_tags: Vec::new(),
        ticks: Vec::new(),
    }
}

/// 地形缓存键：`(种子, 世界类型, x, z, 是否带 Beardifier)`。带结构件影响与
/// `Beardifier.EMPTY` 算出的地形不同，必须分开存；地形是纯函数，命中与否只影响速度。
///
/// Terrain cache key: `(seed, settings, x, z, has Beardifier)`. Terrain with
/// structure influence differs from the `Beardifier.EMPTY` one, so the two must
/// not share an entry. Terrain is pure; a hit only affects speed.
type TerrainCacheKey = (
    i64,
    Option<&'static str>,
    i32,
    i32,
    bool,
    Option<crate::world_options::FlatSettings>,
);

/// 分片数：每片一把锁，8 条计算线程不会全堵在一把锁上。键按哈希取片。
///
/// Shard count: one lock per shard, keyed by hash, so worker threads do not
/// serialize behind a single global lock.
const TERRAIN_CACHE_SHARDS: usize = 16;
/// 触发淘汰后清到上限的 3/4，避免每次插入都淘汰一条。
/// After eviction starts, trim to 3/4 of the limit instead of evicting one
/// entry per insertion.
const TERRAIN_CACHE_TRIM_FRACTION: usize = 4;

/// 一条「正在算 / 已经算完」的地形。等待方在同一个 `OnceLock` 上等，
/// 拿到的是计算方放进来的同一个 `Arc`。`Result` 让 panic / 生成失败不会
/// 让等待方永久挂住（见 `Inflight::compute`）。
///
/// One in-flight/computed terrain entry. Waiters block on the same `OnceLock`
/// and receive the very same `Arc`. The `Result` keeps a panic or generation
/// error from hanging waiters forever.
type Inflight = Arc<OnceLock<Result<Arc<GeneratedChunk>, String>>>;

/// 一片：条目表、按插入顺序排的键、实测堆字节数、本片的测量计数。
///
/// One shard: entries, insertion-order keys, measured heap bytes, and stats.
#[derive(Default)]
struct TerrainShard {
    entries: HashMap<TerrainCacheKey, Arc<GeneratedChunk>>,
    /// 已提交到 `entries` 的键对应的占位；等待方只看这里，不看 `entries`。
    /// Placeholder for every key in `entries`; waiters only use this map.
    inflight: HashMap<TerrainCacheKey, Inflight>,
    /// 热层条目按放进来的先后，和放进来的时刻。
    /// Hot entries in insertion order with their insertion time.
    order: std::collections::VecDeque<(TerrainCacheKey, Instant)>,
    bytes: usize,
    hits: u64,
    misses: u64,
    evictions: u64,
    trims: u64,
    /// 本片里每个**还活着**的键被哪些线程独立算过；淘汰时把该键贡献的重复次数
    /// 累加进 `duplicate_total` 后删掉，测量表不会随跑图时间无限增长。
    /// Threads that independently computed each live key; on eviction the key's
    /// duplicates are folded into `duplicate_total` and the entry is dropped,
    /// so the measurement map cannot grow without bound.
    computed_by: HashMap<TerrainCacheKey, Vec<usize>>,
    duplicate_total: u64,
    /// 每条条目「哪些使用者已经用完」的位图：低 9 位是 3×3 个中心的地物已算完，
    /// 接着 9 位是 3×3 个区块已完工。两组都满就删（见 `worldgen_cache`）。
    /// Per-entry bitmap of finished consumers: the low 9 bits are the 3×3
    /// feature runs already computed, the next 9 the 3×3 chunks already
    /// assembled. The entry is dropped when both are full (see `worldgen_cache`).
    consumers_done: HashMap<TerrainCacheKey, u32>,
    /// 因为使用者都用完而删掉的条目数。
    /// Entries dropped because every consumer was done.
    dependency_releases: u64,
    /// 冷层：热层按字节淘汰下来的条目压缩后放这里（一条约 20 KiB，见
    /// `worldgen_compact`），再被查到时解码放回热层。一个键不会同时在两层。
    /// Cold tier: entries evicted from the hot tier by the byte limit are kept
    /// here compacted (~20 KiB each, see `worldgen_compact`) and decoded back
    /// into the hot tier when looked up again. A key is never in both tiers.
    cold: HashMap<TerrainCacheKey, ColdTerrain>,
    // 区分同一个键反复进出冷层的不同实例。
    // Distinguish repeated insertions of the same key into the cold tier.
    cold_order: std::collections::VecDeque<(TerrainCacheKey, u64)>,
    next_cold_stamp: u64,
    cold_bytes: usize,
    /// 从冷层解码回来的次数。
    /// Lookups served by decoding a cold entry.
    cold_hits: u64,
    /// 从冷层解码回热层的条目留着它压缩的那份（约 20 KiB，算进热层字节数）：地形
    /// 不会再变，这个条目再被淘汰时把这一份直接放回冷层，不用重新压缩。
    /// An entry decoded back into the hot tier keeps its compacted copy (~20 KiB,
    /// counted in the hot bytes): terrain never changes, so when the entry is
    /// evicted again this copy goes straight back to the cold tier instead of
    /// being compacted anew.
    thawed: HashMap<TerrainCacheKey, CompactTerrain>,
}

impl TerrainShard {
    /// 删掉一条条目和它的占位、位图、测量记录，更新字节数；`order` 里的旧键
    /// 留给淘汰循环跳过。删掉的数据交回调用方，好在放开分片锁以后再释放。
    /// Remove an entry with its placeholder, bitmap and measurement record and
    /// update the byte counts; the stale key in `order` is skipped by eviction.
    /// The removed data is handed back so the caller can free it after
    /// releasing the shard lock.
    fn remove_entry(&mut self, key: &TerrainCacheKey) -> Option<RemovedTerrain> {
        let hot = self.remove_hot(key);
        let cold = self.remove_cold(key);
        if hot.is_none() && cold.is_none() {
            return None;
        }
        self.consumers_done.remove(key);
        Some((hot, cold))
    }

    /// 把一条条目从热层拿走（连同占位、测量记录和它留着的压缩副本），位图留着。
    /// Take an entry out of the hot tier (with its placeholder, measurement
    /// record and kept compacted copy); its bitmap stays.
    fn remove_hot(&mut self, key: &TerrainCacheKey) -> Option<HotTerrain> {
        let removed = self.entries.remove(key)?;
        self.inflight.remove(key);
        let kept = self.thawed.remove(key);
        let bytes = generated_chunk_heap_bytes(&removed)
            + kept.as_ref().map_or(0, CompactTerrain::heap_bytes);
        self.bytes = self.bytes.saturating_sub(bytes);
        TOTAL_BYTES.fetch_sub(bytes, Ordering::Relaxed);
        if let Some(threads) = self.computed_by.remove(key) {
            self.duplicate_total += threads.len().saturating_sub(1) as u64;
        }
        Some((removed, kept))
    }

    /// 把一条条目从冷层拿走，位图留着。
    /// Take an entry out of the cold tier; its bitmap stays.
    fn remove_cold(&mut self, key: &TerrainCacheKey) -> Option<ColdTerrain> {
        let removed = self.cold.remove(key)?;
        let bytes = removed.compact.heap_bytes();
        self.cold_bytes = self.cold_bytes.saturating_sub(bytes);
        TOTAL_BYTES.fetch_sub(bytes, Ordering::Relaxed);
        Some(removed)
    }

    /// 热层超过 `hot_limit` 时按插入顺序拿走最旧的条目，清到 3/4。拿走的条目
    /// 交回调用方，由它在锁外压缩（[`demote_unlocked`]）或释放；冷层预算为 0
    /// 时位图跟着删。
    ///
    /// Past `hot_limit`, take the oldest hot entries out in insertion order
    /// down to 3/4 of it. They are handed back so the caller compacts
    /// ([`demote_unlocked`]) or frees them outside the lock; with a zero cold
    /// budget their bitmaps go too.
    fn trim_hot(
        &mut self,
        hot_limit: usize,
        cold_limit: usize,
    ) -> Vec<(TerrainCacheKey, HotTerrain)> {
        let mut evicted = Vec::new();
        if self.bytes <= hot_limit {
            return evicted;
        }
        self.trims += 1;
        let target = hot_limit * (TERRAIN_CACHE_TRIM_FRACTION - 1) / TERRAIN_CACHE_TRIM_FRACTION;
        while self.bytes > target {
            let Some((oldest, _)) = self.order.pop_front() else {
                break;
            };
            let Some(chunk) = self.remove_hot(&oldest) else {
                continue;
            };
            self.evictions += 1;
            if cold_limit == 0 {
                self.consumers_done.remove(&oldest);
            }
            evicted.push((oldest, chunk));
        }
        evicted
    }

    /// 拿走 `before` 以前就在热层里的条目，交给调用方在锁外压进冷层。
    /// Take the entries that were already hot at `before` out, for the caller to
    /// compact into the cold tier outside the lock.
    fn take_hot_before(&mut self, before: Instant) -> Vec<(TerrainCacheKey, HotTerrain)> {
        let mut taken = Vec::new();
        while let Some((_, since)) = self.order.front()
            && *since < before
        {
            let (key, _) = self.order.pop_front().expect("front exists");
            if let Some(chunk) = self.remove_hot(&key) {
                taken.push((key, chunk));
            }
        }
        taken
    }

    /// 把锁外压缩好的一条放进冷层，冷层超了再按插入顺序丢最旧的。压缩期间
    /// 这个键又被查过（已回到热层或正在算）就不放，热层那份为准。
    ///
    /// Put an entry compacted outside the lock into the cold tier, then drop the
    /// oldest cold entries past the cold budget. If the key was looked up again
    /// meanwhile (back in the hot tier or being computed) the hot copy wins and
    /// this one is not stored.
    fn insert_cold(
        &mut self,
        key: TerrainCacheKey,
        version: u64,
        compact: CompactTerrain,
        cold_limit: usize,
    ) {
        if self.entries.contains_key(&key) || self.inflight.contains_key(&key) {
            return;
        }
        // 按现在的路径一个键不会同时在两层；万一冷层里已有旧的一份，先连字节数
        // 一起拿掉，计数才不会漂。
        // A key is never in both tiers on today's paths; should a stale cold
        // copy exist, remove it with its bytes first so the counts cannot drift.
        self.remove_cold(&key);
        let bytes = compact.heap_bytes();
        let stamp = self.next_cold_stamp;
        self.next_cold_stamp = stamp.wrapping_add(1);
        self.cold_order.push_back((key.clone(), stamp));
        self.cold.insert(
            key,
            ColdTerrain {
                stamp,
                version,
                compact,
            },
        );
        self.cold_bytes += bytes;
        let total = TOTAL_BYTES.fetch_add(bytes, Ordering::Relaxed) + bytes;
        PEAK_BYTES.fetch_max(total, Ordering::Relaxed);
        while self.cold_bytes > cold_limit {
            let Some((oldest, stamp)) = self.cold_order.pop_front() else {
                break;
            };
            // 跳过已升温的旧实例，即使同一个键后来又进了冷层。
            // Skip promoted records even when the same key has since gone cold again.
            if self
                .cold
                .get(&oldest)
                .is_some_and(|entry| entry.stamp == stamp)
            {
                self.remove_cold(&oldest);
                self.consumers_done.remove(&oldest);
            }
        }
        self.compact_cold_order();
    }

    /// `order` 里攒了太多已删条目的旧键时压一遍，免得只靠按依赖释放时它无限增长。
    /// Compact `order` once stale keys of released entries pile up, so it cannot
    /// grow without bound when entries leave by dependency release.
    fn compact_order(&mut self) {
        if self.order.len() > 2 * self.entries.len() + 64 {
            let entries = &self.entries;
            self.order.retain(|(key, _)| entries.contains_key(key));
        }
    }

    fn compact_cold_order(&mut self) {
        if self.cold_order.len() > 2 * self.cold.len() + 64 {
            let cold = &self.cold;
            self.cold_order
                .retain(|(key, stamp)| cold.get(key).is_some_and(|entry| entry.stamp == *stamp));
        }
    }
}

/// 热层的一条：地形，和它从冷层解码回来时留下的压缩副本（没进过冷层就没有）。
/// One hot entry: the terrain and the compacted copy kept when it was decoded
/// from the cold tier (none if it has never been cold).
type HotTerrain = (Arc<GeneratedChunk>, Option<CompactTerrain>);

/// 冷层的一条：压缩的地形、它进冷层时的序号（跳过 `cold_order` 里的旧记录用）、
/// 压缩前那份的版本号（解码回来沿用，见 [`terrain_version`]）。
/// One cold entry: the compacted terrain, its insertion stamp (to skip stale
/// `cold_order` records) and the version of the terrain it was compacted from
/// (kept when it is decoded again, see [`terrain_version`]).
struct ColdTerrain {
    stamp: u64,
    version: u64,
    compact: CompactTerrain,
}

/// 从缓存删掉的一条（热层那份、冷层那份），在放开分片锁以后才释放。
/// An entry removed from the cache (hot copy, cold copy), freed only after the
/// shard lock is released.
type RemovedTerrain = (Option<HotTerrain>, Option<ColdTerrain>);

/// 地形缓存每算出一份新地形领一个版本号；从冷层解码回来的沿用压缩前那份的。
/// Every terrain the cache computes takes a new version; one decoded from the
/// cold tier keeps the version of the terrain it was compacted from.
static NEXT_TERRAIN_VERSION: AtomicU64 = AtomicU64::new(1);

fn next_terrain_version() -> u64 {
    NEXT_TERRAIN_VERSION.fetch_add(1, Ordering::Relaxed)
}

/// 地形缓存交出去的每份地形是哪个版本，按 `Arc` 地址分片存。条目里的 `Weak` 让这块
/// 内存在条目还在时不会被别的 `Arc` 重用，所以拿着一个活的 `Arc` 查到的就是它自己的；
/// 已经没人用的条目在表长到上次清理后两倍时清掉。
///
/// The version of every terrain the cache hands out, sharded by `Arc` address.
/// The `Weak` in an entry keeps that memory from being reused by another `Arc`
/// while the entry exists, so a lookup with a live `Arc` finds its own entry;
/// entries nobody uses any more are pruned once a shard doubles in size.
#[derive(Default)]
struct VersionShard {
    versions: HashMap<usize, (Weak<GeneratedChunk>, u64)>,
    prune_at: usize,
}

const VERSION_SHARDS: usize = 16;

fn version_shard(address: usize) -> &'static Mutex<VersionShard> {
    static SHARDS: OnceLock<Vec<Mutex<VersionShard>>> = OnceLock::new();
    let shards = SHARDS.get_or_init(|| {
        (0..VERSION_SHARDS)
            .map(|_| Mutex::new(VersionShard::default()))
            .collect()
    });
    let mixed = (address as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    &shards[(mixed >> 60) as usize % VERSION_SHARDS]
}

/// 记下这份刚由地形缓存算出（或解码）的地形的版本号。
/// Record the version of a terrain the cache has just computed (or decoded).
fn register_terrain_version(chunk: &Arc<GeneratedChunk>, version: u64) {
    let address = Arc::as_ptr(chunk) as usize;
    let Ok(mut shard) = version_shard(address).lock() else {
        return;
    };
    if shard.versions.len() >= shard.prune_at {
        shard
            .versions
            .retain(|_, (weak, _)| weak.strong_count() > 0);
        shard.prune_at = (shard.versions.len() * 2).max(64);
    }
    shard
        .versions
        .insert(address, (Arc::downgrade(chunk), version));
}

/// 这份地形是地形缓存交出的哪个版本。同一个版本号的地形逐格相同（解码回来的也是）；
/// 不是缓存交出的（读盘来的、绕开缓存现算的）是 `None`。
///
/// Which version of the terrain cache's output this terrain is. Terrain of one
/// version is identical cell for cell (decoded copies too); terrain the cache
/// did not hand out (loaded from disk, generated around the cache) is `None`.
pub(crate) fn terrain_version(chunk: &Arc<GeneratedChunk>) -> Option<u64> {
    let address = Arc::as_ptr(chunk) as usize;
    let shard = version_shard(address).lock().ok()?;
    shard.versions.get(&address).map(|&(_, version)| version)
}

/// 地形缓存里一格现在的样子。
/// What the terrain cache holds for a cell right now.
pub(crate) enum CachedTerrain {
    /// 热层里的那份。
    /// The hot copy.
    Hot(Arc<GeneratedChunk>),
    /// 冷层里压缩着的那份的版本号。
    /// The version of the compacted copy in the cold tier.
    Cold(u64),
}

/// 看一眼地形缓存里 `(x, z)` 有什么（`beardified` 同 [`cached_beardified_chunk`] 的键）：
/// 不解码、不现算。正在算的和没有的都是 `None`。热层那份照常算一次命中；冷层那份
/// 不算，调用方不解码它就没有查过地形。
///
/// Look at what the terrain cache holds for `(x, z)` (`beardified` keys as in
/// [`cached_beardified_chunk`]) without decoding or generating anything. A cell
/// being computed or absent is `None`. A hot copy counts as a hit as usual; a
/// cold one does not, since a caller that does not decode it never looked the
/// terrain up.
pub(crate) fn peek_cached_terrain(
    config: &WorldGenConfig,
    x: i32,
    z: i32,
    beardified: bool,
) -> Option<CachedTerrain> {
    crate::worldgen_cache::touch();
    let key = terrain_cache_key(config, x, z, beardified);
    let mut shard = world_terrain(config)[shard_index(&key)].lock().ok()?;
    if let Some(chunk) = shard.entries.get(&key) {
        let chunk = Arc::clone(chunk);
        shard.hits += 1;
        LOOKUP_HITS.fetch_add(1, Ordering::Relaxed);
        return Some(CachedTerrain::Hot(chunk));
    }
    shard
        .cold
        .get(&key)
        .map(|cold| CachedTerrain::Cold(cold.version))
}

/// 测试专用：把 `(x, z)` 不带 Beardifier 的那条从热层压进冷层；交回它现在是否在冷层。
/// Test-only: demote the entry of `(x, z)` without a Beardifier from the hot tier
/// to the cold tier; returns whether it is cold now.
#[cfg(test)]
pub(crate) fn demote_terrain_for_test(config: &WorldGenConfig, x: i32, z: i32) -> bool {
    let key = terrain_cache_key(config, x, z, false);
    let shard = &world_terrain(config)[shard_index(&key)];
    let hot = shard.lock().unwrap().remove_hot(&key);
    if let Some(hot) = hot {
        demote_unlocked(shard, vec![(key.clone(), hot)], shard_byte_limits().1);
    }
    terrain_is_cold_for_test(config, x, z)
}

/// 测试专用：`(x, z)` 不带 Beardifier 的那条现在在冷层（没被解码回热层）。
/// Test-only: whether the entry of `(x, z)` without a Beardifier is cold now.
#[cfg(test)]
pub(crate) fn terrain_is_cold_for_test(config: &WorldGenConfig, x: i32, z: i32) -> bool {
    let key = terrain_cache_key(config, x, z, false);
    let shard = world_terrain(config)[shard_index(&key)].lock().unwrap();
    shard.cold.contains_key(&key) && !shard.entries.contains_key(&key)
}

/// 测试专用：复制一份地形，登记成和原来同一个版本，就像从冷层解码出来的那份。
/// Test-only: copy a terrain registered as the same version, like a copy decoded
/// from the cold tier.
#[cfg(test)]
pub(crate) fn same_version_copy(chunk: &Arc<GeneratedChunk>) -> Arc<GeneratedChunk> {
    let copy = Arc::new((**chunk).clone());
    register_terrain_version(&copy, terrain_version(chunk).expect("a cached terrain"));
    copy
}

/// 测试专用：复制一份地形，登记成新的版本，就像整条删掉以后重算出来的那份。
/// Test-only: copy a terrain registered as a new version, like terrain recomputed
/// after its entry was dropped.
#[cfg(test)]
pub(crate) fn new_version_copy(chunk: &Arc<GeneratedChunk>) -> Arc<GeneratedChunk> {
    let copy = Arc::new((**chunk).clone());
    register_terrain_version(&copy, next_terrain_version());
    copy
}

/// 在分片锁外压缩 [`TerrainShard::trim_hot`] 拿走的条目，再短暂拿锁放进冷层；
/// 冷层预算为 0 时只是在锁外释放它们。压缩放在锁外，别的线程（包括记依赖位的
/// 世界线程）就不会因为它等这把锁。条目留着压缩副本的直接用那份，不重新压缩。
///
/// Compact the entries taken by [`TerrainShard::trim_hot`] outside the shard
/// lock, then briefly relock to store them cold; with a zero cold budget they
/// are just freed outside the lock. Compacting unlocked keeps other threads
/// (including the world thread setting dependency bits) from waiting on this
/// lock. An entry that kept its compacted copy reuses it instead of being
/// compacted again.
fn demote_unlocked(
    shard: &Mutex<TerrainShard>,
    evicted: Vec<(TerrainCacheKey, HotTerrain)>,
    cold_limit: usize,
) {
    if cold_limit == 0 || evicted.is_empty() {
        return;
    }
    let compacted: Vec<(TerrainCacheKey, u64, CompactTerrain)> = evicted
        .into_iter()
        .map(|(key, (chunk, kept))| {
            let compact = kept.unwrap_or_else(|| CompactTerrain::encode(&chunk));
            // 热层的每份都登记过；万一没有，领个新版本号，只是解码回来的不和别的共享。
            // Every hot entry is registered; failing that, a new version only means
            // the decoded copy shares nothing with others.
            let version = terrain_version(&chunk).unwrap_or_else(next_terrain_version);
            (key, version, compact)
        })
        .collect();
    if let Ok(mut shard) = shard.lock() {
        for (key, version, compact) in compacted {
            shard.insert_cold(key, version, compact, cold_limit);
        }
    }
}

/// 给 `(x, z)` 的地形条目（带 / 不带 Beardifier 两条都算）记上使用者位，
/// 两组位都满了就删。条目不在缓存里时什么都不做。删掉的数据在锁外释放。
///
/// Set consumer bits on the terrain entries at `(x, z)` (with and without a
/// Beardifier) and drop an entry once both groups are full. Missing entries are
/// left alone. Removed data is freed outside the lock.
fn mark_terrain_consumer(config: &WorldGenConfig, x: i32, z: i32, bits: u32) {
    use crate::worldgen_cache::ALL_3X3;
    for beardified in [false, true] {
        let key = terrain_cache_key(config, x, z, beardified);
        let Ok(mut shard) = world_terrain(config)[shard_index(&key)].lock() else {
            continue;
        };
        if !shard.entries.contains_key(&key) && !shard.cold.contains_key(&key) {
            continue;
        }
        let done = shard.consumers_done.entry(key.clone()).or_default();
        *done |= bits;
        if *done != ALL_3X3 | (ALL_3X3 << 9) {
            continue;
        }
        let removed = shard.remove_entry(&key);
        if removed.is_some() {
            shard.dependency_releases += 1;
            shard.compact_order();
            shard.compact_cold_order();
        }
        drop(shard);
        drop(removed);
    }
}

/// 以 `(x, z)` 的第 `bit` 个 3×3 邻居为中心的地物已经算完。
/// The feature run centered on 3×3 neighbor `bit` of `(x, z)` is computed.
pub(crate) fn mark_terrain_feature_run(config: &WorldGenConfig, x: i32, z: i32, bit: u32) {
    mark_terrain_consumer(config, x, z, 1 << bit);
}

/// `(x, z)` 的第 `bit` 个 3×3 邻居区块已经完工。
/// 3×3 neighbor chunk `bit` of `(x, z)` has been assembled.
pub(crate) fn mark_terrain_chunk_finished(config: &WorldGenConfig, x: i32, z: i32, bit: u32) {
    mark_terrain_consumer(config, x, z, 1 << (bit + 9));
}

/// 空闲释放：清空全部条目，但保留测量计数（和压测用的 [`clear_terrain_cache`]
/// 不同）。正在算的占位留着：计算方算完照常提交，等待方照常拿到结果。
///
/// Idle release: drop every entry but keep the measurement counters (unlike the
/// benchmark-only [`clear_terrain_cache`]). In-flight placeholders stay, so a
/// computing thread still commits and its waiters still get the result.
pub(crate) fn release_terrain_cache() {
    for shard in terrain_shards() {
        let Ok(mut shard) = shard.lock() else {
            continue;
        };
        let keys: Vec<TerrainCacheKey> = shard
            .entries
            .keys()
            .chain(shard.cold.keys())
            .cloned()
            .collect();
        // 删掉的数据攒起来，放开这一片的锁以后再释放。
        // Collect the removed data and free it after this shard's lock is released.
        let removed: Vec<RemovedTerrain> = keys
            .iter()
            .filter_map(|key| shard.remove_entry(key))
            .collect();
        // 只有正在算（或正从冷层解码）的键还可能用得上位图。
        // Only keys still computing (or thawing) can still use a bitmap.
        let TerrainShard {
            inflight,
            consumers_done,
            ..
        } = &mut *shard;
        consumers_done.retain(|key, _| inflight.contains_key(key));
        shard.order.clear();
        shard.order.shrink_to_fit();
        shard.cold_order.clear();
        shard.cold_order.shrink_to_fit();
        shard.cold.shrink_to_fit();
        shard.thawed.shrink_to_fit();
        shard.entries.shrink_to_fit();
        shard.inflight.shrink_to_fit();
        shard.consumers_done.shrink_to_fit();
        drop(shard);
        drop(removed);
    }
}

/// 把 `before` 以前就在热层里的条目压进冷层。前沿几秒就用完一份地形；还留着的多半是
/// 已生成区域最外几圈的，要等玩家走过来才再用到，压缩着留就行（约 213 KiB → 20 KiB，
/// 用到时几十微秒解开）。后台线程定时调。
///
/// Compact the entries that were already hot at `before` into the cold tier. An
/// advancing front is done with a terrain within seconds; what is still here is
/// mostly the outer rings of the generated area, needed again only once a player
/// walks that way, so it is kept compacted (about 213 KiB to 20 KiB, expanded in
/// tens of microseconds). Called periodically from a background thread.
pub(crate) fn compact_terrain_before(before: Instant) {
    let (_, cold_limit) = shard_byte_limits();
    if cold_limit == 0 {
        return;
    }
    for shard in terrain_shards() {
        let Ok(taken) = shard.lock().map(|mut shard| shard.take_hot_before(before)) else {
            continue;
        };
        demote_unlocked(shard, taken, cold_limit);
    }
}

/// 全进程一份的缓存；`OnceLock` 初始化后只读，锁只护查表和插入。
///
/// One process-wide cache. After `OnceLock` init it is read-only; the locks
/// guard only lookups and inserts.
static TERRAIN_CACHE: OnceLock<Vec<Mutex<TerrainShard>>> = OnceLock::new();

fn terrain_shards() -> &'static [Mutex<TerrainShard>] {
    TERRAIN_CACHE.get_or_init(new_terrain_shards)
}

fn world_terrain(config: &WorldGenConfig) -> &[Mutex<TerrainShard>] {
    match &config.generation {
        Some(context) => context.terrain.get_or_init(new_terrain_shards),
        None => terrain_shards(),
    }
}

fn new_terrain_shards() -> Vec<Mutex<TerrainShard>> {
    (0..TERRAIN_CACHE_SHARDS)
        .map(|_| Mutex::new(TerrainShard::default()))
        .collect()
}

fn terrain_cache_key(config: &WorldGenConfig, x: i32, z: i32, beardified: bool) -> TerrainCacheKey {
    if config.is_flat() {
        (0, None, 0, 0, false, Some(config.flat.clone()))
    } else {
        (
            config.seed,
            config.noise_settings_id(),
            x,
            z,
            beardified,
            None,
        )
    }
}

fn shard_index(key: &TerrainCacheKey) -> usize {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    key.hash(&mut hasher);
    (hasher.finish() as usize) % TERRAIN_CACHE_SHARDS
}

/// 每片热层、冷层的字节上限。
///
/// Byte limits of the hot and cold tiers per shard.
fn shard_byte_limits() -> (usize, usize) {
    let (hot, cold) = crate::worldgen_cache::terrain_tier_limits();
    (hot / TERRAIN_CACHE_SHARDS, cold / TERRAIN_CACHE_SHARDS)
}

/// 一个 `GeneratedChunk` 占的堆字节数（各 `Vec` 的 `capacity` 相加）。
///
/// Heap bytes held by one `GeneratedChunk` (sum of each `Vec`'s capacity).
pub fn generated_chunk_heap_bytes(chunk: &GeneratedChunk) -> usize {
    let blocks: usize = chunk
        .blocks
        .iter()
        .map(|layer| layer.capacity() * size_of::<u16>())
        .sum();
    let biomes: usize = chunk
        .biomes
        .iter()
        .map(|section| section.capacity() * size_of::<u32>())
        .sum();
    let heightmaps: usize = chunk
        .heightmaps
        .values()
        .map(|map| map.capacity() * size_of::<i32>())
        .sum();
    blocks + biomes + heightmaps + chunk.blocks.capacity() * size_of::<Vec<u16>>()
}

/// 地形缓存的测量快照。`bytes` 是各条目实测堆字节数之和，`peak_bytes` 是本次跑图
/// 的峰值；`cross_thread_duplicates` 是「同一区块被不同计算线程各自独立算过」多出来
/// 的次数；`trims` 是字节超限触发的分片清理次数。
///
/// Measurement snapshot of the terrain cache: live measured heap bytes and its
/// high-water mark, redundant cross-thread computations, and byte-limit trims.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TerrainCacheStats {
    pub entries: usize,
    pub bytes: usize,
    pub peak_bytes: usize,
    pub byte_limit: usize,
    pub hits: u64,
    pub misses: u64,
    pub clears: u64,
    pub evictions: u64,
    pub trims: u64,
    pub cross_thread_duplicates: u64,
    /// 因为使用者都用完而提前删掉的条目数。
    /// Entries dropped early because every consumer was done.
    pub dependency_releases: u64,
    /// 冷层（压缩条目）的条目数、字节数（已含在 `bytes` 里）和解码命中次数。
    /// Cold (compacted) tier entry count, bytes (included in `bytes`) and
    /// lookups served by decoding.
    pub cold_entries: usize,
    pub cold_bytes: usize,
    pub cold_hits: u64,
}

/// 测量用的全局字节数 / 峰值（只在插入和淘汰时更新，Relaxed 足够，压测报告跑完读一次）。
/// Global byte count and high-water mark for measurements (Relaxed is enough;
/// the benchmark reads the stats once after the run).
static PEAK_BYTES: AtomicUsize = AtomicUsize::new(0);
static TOTAL_BYTES: AtomicUsize = AtomicUsize::new(0);
static NEXT_THREAD_ID: AtomicUsize = AtomicUsize::new(1);
/// 便宜的全局命中 / 未命中计数（测量插桩按调用差分用，不需要遍历 16 把分片锁）。
/// Cheap global hit/miss counters for instrumentation deltas (no 16-shard walk).
static LOOKUP_HITS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static LOOKUP_MISSES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// 进程累计的地形缓存命中 / 未命中次数，给 `worldgen_profile` 的按次差分用。
/// Process-wide terrain lookup hit/miss counts, for per-call instrumentation deltas.
pub fn terrain_lookup_counts() -> (u64, u64) {
    use std::sync::atomic::Ordering;
    (
        LOOKUP_HITS.load(Ordering::Relaxed),
        LOOKUP_MISSES.load(Ordering::Relaxed),
    )
}

/// 测试专用：并发到达计数与条件变量，让计算线程确定等到所有并发线程都拿到同一份
/// 在途占位后再继续执行（或 panic），替代固定睡眠。
///
/// Test-only arrival counter and condvar so the computing thread waits until
/// every concurrent thread has obtained the shared in-flight slot before
/// proceeding (or panicking), replacing fixed sleeps.
#[cfg(test)]
static TEST_WAIT_ARRIVALS: OnceLock<(Mutex<(usize, usize)>, std::sync::Condvar)> = OnceLock::new();

#[cfg(test)]
fn test_wait_arrivals() -> &'static (Mutex<(usize, usize)>, std::sync::Condvar) {
    TEST_WAIT_ARRIVALS.get_or_init(|| (Mutex::new((0, 0)), std::sync::Condvar::new()))
}

#[cfg(test)]
fn arm_test_waiters(expected: usize) {
    let (lock, cvar) = test_wait_arrivals();
    let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
    *state = (0, expected);
    cvar.notify_all();
}

#[cfg(test)]
fn note_test_arrival() {
    let (lock, cvar) = test_wait_arrivals();
    let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
    if state.1 > 0 {
        state.0 += 1;
        if state.0 >= state.1 {
            cvar.notify_all();
        }
    }
}

#[cfg(test)]
fn wait_for_test_arrivals() {
    let (lock, cvar) = test_wait_arrivals();
    let guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    let (mut state, wait) = cvar
        .wait_timeout_while(
            guard,
            std::time::Duration::from_secs(60),
            |&mut (arrived, expected)| expected > 0 && arrived < expected,
        )
        .unwrap_or_else(|e| e.into_inner());
    let expected = state.1;
    let arrived = state.0;
    // 只拦第一次进入计算闭包的线程（panic 后重跑的等待方不再等）。
    // Only hold the first computing thread; a waiter retrying after panic runs freely.
    *state = (0, 0);
    drop(state);
    assert!(
        !wait.timed_out(),
        "concurrent test threads did not all reach the in-flight slot ({arrived}/{expected})"
    );
}
/// 测试专用：让等待方拿到一个不同坐标的结果，用于改坏确认。
/// Test-only: give waiters a result from a different coordinate (break test).
#[cfg(test)]
static TEST_BREAK_WAITER: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// 测试专用：让下一次执行的计算闭包 panic，验证等待方不会挂住。
/// Test-only: make the next computing closure panic.
#[cfg(test)]
static TEST_COMPUTE_PANIC: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
/// 测试专用：让下一次执行的计算闭包返回 `Err`，验证失败占位会被清掉。
/// Test-only: make the next computing closure return `Err`.
#[cfg(test)]
static TEST_COMPUTE_ERROR: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
/// 测试专用：测试种子（[`test_switches_apply`]）的计算闭包真正跑了几次。只有拿着
/// [`TEST_CACHE_LOCK`] 的并发测试用这些种子，所以计数不受别的测试、清缓存和淘汰影响
/// （`computed_by` 会随淘汰和清缓存一起丢掉，整套并行跑时会被别的测试挤掉）。
/// Test-only: how many times the computing closure ran for the test seeds.
/// Only the concurrency tests holding [`TEST_CACHE_LOCK`] use those seeds, so
/// the count is immune to other tests, clears and eviction (`computed_by` goes
/// away with eviction and clears, which other tests trigger in a parallel run).
#[cfg(test)]
static TEST_COMPUTATIONS: AtomicUsize = AtomicUsize::new(0);
/// 这几个测试共用进程级的测试开关与全局缓存（并发测试、会清缓存或填满缓存的测试），
/// 必须串行跑。
/// These tests share process-wide test switches and the cache (the
/// concurrency tests and those that clear or fill it), so they must not run
/// in parallel.
#[cfg(test)]
static TEST_CACHE_LOCK: Mutex<()> = Mutex::new(());

/// 测试开关只对并发测试自己用的种子生效。同一个测试进程里别的测试也在并行用
/// 这份缓存，不加这层限制的话，它们会抢走“下一次计算 panic / 返回 Err”的开关。
/// The test switches only apply to the seeds the concurrency tests use. Other
/// tests share this cache in the same process and would otherwise consume the
/// "next computation panics / fails" switch.
#[cfg(test)]
fn test_switches_apply(seed: i64) -> bool {
    matches!(seed, 0x5eed_9999 | 0x5eed_7777 | 0x5eed_6666)
}

thread_local! {
    static MEASURE_THREAD_ID: usize = NEXT_THREAD_ID.fetch_add(1, Ordering::Relaxed);
    /// 本次 `cached_terrain` 调用是否真的执行了生成闭包（而非在占位上等待）。
    /// Whether this call ran the generation closure instead of waiting.
    static COMPUTED_FLAG: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// 读一份全进程汇总的缓存测量快照（压测 / 报告用）。
///
/// Read the process-wide aggregate cache measurement snapshot (benchmarks / reports).
pub fn terrain_cache_stats() -> TerrainCacheStats {
    let mut stats = TerrainCacheStats {
        byte_limit: crate::worldgen_cache::terrain_byte_limit(),
        peak_bytes: PEAK_BYTES.load(Ordering::Relaxed),
        ..TerrainCacheStats::default()
    };
    for shard in terrain_shards() {
        let Ok(shard) = shard.lock() else {
            continue;
        };
        stats.entries += shard.entries.len();
        stats.bytes += shard.bytes + shard.cold_bytes;
        stats.cold_entries += shard.cold.len();
        stats.cold_bytes += shard.cold_bytes;
        stats.cold_hits += shard.cold_hits;
        stats.hits += shard.hits;
        stats.misses += shard.misses;
        stats.evictions += shard.evictions;
        stats.trims += shard.trims;
        stats.clears += shard.trims;
        stats.dependency_releases += shard.dependency_releases;
        // 每个键只在一个片里；被 N 条不同线程算过就贡献 N-1 次重复计算。
        // Each key lives in exactly one shard and contributes N-1 duplicates.
        stats.cross_thread_duplicates += shard.duplicate_total
            + shard
                .computed_by
                .values()
                .map(|threads| threads.len().saturating_sub(1) as u64)
                .sum::<u64>();
    }
    stats
}

/// 清掉地形缓存和测量计数（压测量冷启动时用；只在跑图前调用）。
///
/// Clear the terrain cache and measurement counters (cold-start benchmarks;
/// call only before a run, never from a worker thread).
pub fn clear_terrain_cache() {
    LOOKUP_HITS.store(0, Ordering::Relaxed);
    LOOKUP_MISSES.store(0, Ordering::Relaxed);
    for shard in terrain_shards() {
        if let Ok(mut shard) = shard.lock() {
            *shard = TerrainShard::default();
        }
    }
    PEAK_BYTES.store(0, Ordering::Relaxed);
    TOTAL_BYTES.store(0, Ordering::Relaxed);
}

/// 带缓存的 `generate_chunk`，`features` / `light` 阶段拼 3×3 视图用。
/// 命中返回全进程共享的 `Arc`，不复制 200 KiB 的方块数组。
///
/// Cached `generate_chunk` for the `features` / `light` 3x3 views. A hit returns
/// a process-wide shared `Arc` instead of copying ~200 KiB of block arrays.
pub(crate) fn cached_generate_chunk(
    config: &WorldGenConfig,
    x: i32,
    z: i32,
) -> Result<Arc<GeneratedChunk>, String> {
    cached_terrain(config, x, z, None)
}

/// 与 [`cached_generate_chunk`] 同一张缓存，但这一格带结构件的 Beardifier。
/// `beardifier` 只由 `(种子, 世界类型, x, z)` 决定，所以键里的 `true` 足以区分；
/// 基线高度查询仍走 `beardifier=None` 的 `cached_generate_chunk`，不受影响。
///
/// Same cache as [`cached_generate_chunk`], for a cell with a structure
/// Beardifier. The Beardifier is a pure function of the key, so `true` in the
/// key is enough; baseline height queries keep using the `None` path.
pub(crate) fn cached_beardified_chunk(
    config: &WorldGenConfig,
    x: i32,
    z: i32,
    beardifier: &mc_bamboo_worldgen::beardifier::Beardifier,
) -> Result<Arc<GeneratedChunk>, String> {
    cached_terrain(config, x, z, Some(beardifier))
}

fn cached_terrain(
    config: &WorldGenConfig,
    x: i32,
    z: i32,
    beardifier: Option<&mc_bamboo_worldgen::beardifier::Beardifier>,
) -> Result<Arc<GeneratedChunk>, String> {
    let _scope = mc_bamboo_core::scope_profile::scope("terrain.cache");
    crate::worldgen_cache::touch();
    let key = terrain_cache_key(config, x, z, beardifier.is_some());
    let shards = world_terrain(config);
    let index = shard_index(&key);
    // 锁内只做查表 / 放占位；生成在锁外。同一个键只有一条线程真正在算，
    // 其他线程在同一个 OnceLock 上等它，不再各算一遍。
    // Hold the lock only for lookup / placeholder insertion; generation runs
    // outside the lock. Only one thread computes a key; the rest wait on it.
    let mut waiting = false;
    let (slot, mut thawed) = {
        let Ok(mut shard) = shards[index].lock() else {
            // 锁被毒化时不影响正确性：绕开缓存直接算一次。
            // A poisoned lock must not change results: bypass the cache.
            return Ok(Arc::new(generate_chunk_with_beardifier(
                config, x, z, beardifier,
            )?));
        };
        if let Some(cached) = shard.entries.get(&key) {
            let cached = Arc::clone(cached);
            shard.hits += 1;
            LOOKUP_HITS.fetch_add(1, Ordering::Relaxed);
            return Ok(cached);
        }
        if let Some(existing) = shard.inflight.get(&key) {
            let existing = Arc::clone(existing);
            shard.hits += 1;
            LOOKUP_HITS.fetch_add(1, Ordering::Relaxed);
            waiting = true;
            (existing, None)
        } else {
            let slot = Arc::new(OnceLock::new());
            shard.inflight.insert(key.clone(), Arc::clone(&slot));
            // 冷层里有压缩的那份：拿出来，下面在锁外解码后放回热层，算命中。
            // A compacted copy in the cold tier: take it out, decode it outside
            // the lock below and put it back into the hot tier; counts as a hit.
            let thawed = shard.remove_cold(&key);
            if thawed.is_some() {
                shard.hits += 1;
                shard.cold_hits += 1;
                LOOKUP_HITS.fetch_add(1, Ordering::Relaxed);
            } else {
                shard.misses += 1;
                LOOKUP_MISSES.fetch_add(1, Ordering::Relaxed);
            }
            (slot, thawed)
        }
    };
    #[cfg(test)]
    if test_switches_apply(config.seed) {
        note_test_arrival();
    }

    // `get_or_init` 的闭包只在第一条到达的线程上跑；它不持有分片锁，也
    // 不会再次进入地形缓存（`generate_chunk_with_beardifier` 只调纯函数
    // `with_generator` / `Generator::terrain_with_region`），所以无环、不死锁。
    //
    // 闭包 panic 时**不做任何补偿写入**：标准库保证 `OnceLock` 保持未初始化，
    // 等待它的下一条线程会接着跑自己的闭包重算；panic 在计算线程正常向上
    // 传。以前版本在闭包里用 guard 对同一把 `OnceLock` 调 `set`，文档明确
    // 这会在初始化中重入导致死锁 / abort（实测超时）。生成返回 `Err` 时
    // `get_or_init` 已把 Err 存进锁里，下面的失败路径负责清掉占位。
    //
    // `get_or_init` runs on the first thread only and never re-enters the
    // terrain cache, so there is no cycle. On panic the standard library
    // leaves the OnceLock uninitialised and the next waiter simply re-runs
    // the closure; compensating with `set` inside the initializer would
    // deadlock (verified). A returned `Err` is already stored in the lock
    // and its placeholder is removed by the failure path below.
    /// panic 时把本次的占位从分片里移除；不对 `OnceLock` 做任何写入。
    /// On unwind, remove this call's placeholder; never touch the OnceLock.
    struct Cleanup<'a> {
        shards: &'a [Mutex<TerrainShard>],
        index: usize,
        key: TerrainCacheKey,
        slot: &'a Inflight,
        armed: bool,
    }
    impl Drop for Cleanup<'_> {
        fn drop(&mut self) {
            if !self.armed {
                return;
            }
            if let Ok(mut shard) = self.shards[self.index].lock()
                && shard
                    .inflight
                    .get(&self.key)
                    .is_some_and(|current| Arc::ptr_eq(current, self.slot))
            {
                // 如果期间别的等待方已经重算成功并提交，保留占位（它现在是
                // 有效条目的占位）；否则移除，让后续调用能重新建一个。
                // If another waiter already re-ran and committed, keep the
                // placeholder (it now backs a valid entry); otherwise remove
                // it so the next call can create a fresh one.
                if !shard.entries.contains_key(&self.key) {
                    shard.inflight.remove(&self.key);
                }
            }
        }
    }
    let mut cleanup = Cleanup {
        shards,
        index,
        key: key.clone(),
        slot: &slot,
        armed: true,
    };
    COMPUTED_FLAG.with(|flag| flag.set(false));
    let wait_scope = waiting.then(|| mc_bamboo_core::scope_profile::scope("terrain.wait_inflight"));
    let compute = || {
        COMPUTED_FLAG.with(|flag| flag.set(true));
        // 冷层拿出来的那份：解码就是原来的地形，不用重新生成。别的线程抢先跑了
        // 这个闭包时它手里没有压缩的那份，会现算出同样的结果。
        // A copy taken from the cold tier decodes to the original terrain, no
        // regeneration needed. If another thread ran this closure first it has
        // no compacted copy and simply generates the same result.
        if let Some(cold) = &thawed {
            let _scope = mc_bamboo_core::scope_profile::scope("terrain.thaw");
            let chunk = Arc::new(cold.compact.decode());
            register_terrain_version(&chunk, cold.version);
            return Ok(chunk);
        }
        #[cfg(test)]
        if test_switches_apply(config.seed) {
            TEST_COMPUTATIONS.fetch_add(1, Ordering::Relaxed);
            wait_for_test_arrivals();
            if TEST_COMPUTE_PANIC.swap(false, Ordering::Relaxed) {
                panic!("test-only terrain generation panic");
            }
        }
        #[cfg(test)]
        if test_switches_apply(config.seed) && TEST_COMPUTE_ERROR.swap(false, Ordering::Relaxed) {
            return Err("test-only terrain generation error".to_owned());
        }
        let _scope = mc_bamboo_core::scope_profile::scope("terrain.compute_other");
        let chunk = Arc::new(generate_chunk_with_beardifier(config, x, z, beardifier)?);
        register_terrain_version(&chunk, next_terrain_version());
        Ok(chunk)
    };
    let result = if waiting {
        crate::compute_pool::while_waiting(|| slot.get_or_init(compute))
    } else {
        slot.get_or_init(compute)
    };
    drop(wait_scope);
    cleanup.armed = false;
    let chunk = match result {
        Ok(chunk) => Arc::clone(chunk),
        Err(error) => {
            // 失败占位必须移除，否则这个键以后每次查询都直接拿到旧的 Err，
            // 而且不在 `order` 里、永远不会被字节淘汰清掉。只移除指向同一个
            // `Arc` 的那个，别误删后来者新建的占位。
            // A failed placeholder must be removed or the key would return the
            // stale Err forever and never be evicted. Remove only this Arc.
            if let Ok(mut shard) = shards[index].lock()
                && shard
                    .inflight
                    .get(&key)
                    .is_some_and(|current| Arc::ptr_eq(current, &slot))
            {
                shard.inflight.remove(&key);
            }
            return Err(error.clone());
        }
    };

    // 只有真正跑过 `get_or_init` 闭包的线程才算「计算过」：等待方在
    // OnceLock 上等到结果，没有重复执行地形计算。由闭包里的线程本地
    // `COMPUTED_FLAG` 区分两者。
    // Only the thread that ran the `get_or_init` closure counts as computing;
    // waiters did no terrain work.
    let computed_here = COMPUTED_FLAG.with(|flag| flag.replace(false));
    if !computed_here {
        #[cfg(test)]
        if test_switches_apply(config.seed) && TEST_BREAK_WAITER.load(Ordering::Relaxed) {
            // 改坏确认只在测试里生效：等待方故意拿另一坐标的地形。
            // Test-only break: the waiter takes a different coordinate.
            let wrong = generate_chunk_with_beardifier(config, x + 1, z, beardifier)?;
            return Ok(Arc::new(wrong));
        }
        return Ok(chunk);
    }

    // 计算方把结果提交进缓存（字节计数、淘汰都在锁内）。占位一直留在
    // `inflight` 里，直到这个键被淘汰，等待方才不会拿到半初始化的条目。
    // The computing thread commits the result (byte accounting and eviction
    // inside the lock). The placeholder stays until eviction so waiters never
    // see a half-initialised entry.
    let bytes = generated_chunk_heap_bytes(&chunk);
    let thread_id = MEASURE_THREAD_ID.with(|id| *id);
    if let Ok(mut shard) = shards[index].lock() {
        let computed = shard.computed_by.entry(key.clone()).or_default();
        if !computed.contains(&thread_id) {
            computed.push(thread_id);
        }
        if !shard.entries.contains_key(&key) {
            // panic 的计算线程可能已经清掉占位；重算成功的等待方补回来，
            // 保证 `entries` 和 `inflight` 一一对应（等待方查 inflight）。
            // The panicking computer may have cleared the placeholder; the
            // waiter that re-ran restores it so the two maps stay in sync.
            shard
                .inflight
                .entry(key.clone())
                .or_insert_with(|| Arc::clone(&slot));
            shard.order.push_back((key.clone(), Instant::now()));
            shard.entries.insert(key.clone(), Arc::clone(&chunk));
            // 这条线程手里有压缩副本，说明上面的闭包走的是解码：`chunk` 就是这份
            // 副本解出来的，留着它，下次淘汰不用重新压缩。
            // Holding a compacted copy means the closure above decoded it: `chunk`
            // came out of this very copy, so keep it and the next eviction need
            // not compact again.
            let mut bytes = bytes;
            if let Some(cold) = thawed.take() {
                bytes += cold.compact.heap_bytes();
                shard.thawed.insert(key.clone(), cold.compact);
            }
            shard.bytes += bytes;
            let total = TOTAL_BYTES.fetch_add(bytes, Ordering::Relaxed) + bytes;
            PEAK_BYTES.fetch_max(total, Ordering::Relaxed);
        }
        // 按字节封顶：超了就按插入顺序从最旧的条目开始淘汰，清到 3/4 预算。
        // 占位和条目一起淘汰；不在 `entries` 里的（正在算的）占位不能被淘汰。
        // 淘汰下来的条目放开锁以后再压缩进冷层（或释放）。
        // Byte-bounded oldest-first eviction; placeholders without an entry
        // (still computing) are never evicted. Evicted entries are compacted
        // into the cold tier (or freed) after the lock is released.
        let (hot_limit, cold_limit) = shard_byte_limits();
        let evicted = shard.trim_hot(hot_limit, cold_limit);
        let result = Arc::clone(shard.entries.get(&key).unwrap_or(&chunk));
        drop(shard);
        demote_unlocked(&shards[index], evicted, cold_limit);
        return Ok(result);
    }
    // 锁被毒化时不影响正确性：直接返回这次算出的地形，只是没进缓存。
    // A poisoned lock must not change results: return the freshly generated
    // terrain uncached.
    Ok(chunk)
}

/// 生成中心区块到 `terrain` 阶段。
///
/// 纯函数：只依赖 `config`（种子、世界类型、flat 预设）和坐标。噪声世界用
/// `Generator::biomes` + `Generator::terrain(Carvers)`；flat 用官方
/// `FlatLevelSource` 的层和群系。
///
/// Generate the center chunk up to `terrain`. Pure: depends only on `config`
/// (seed, level type, flat preset) and coordinates. Noise worlds use
/// `Generator::biomes` + `Generator::terrain(Carvers)`; flat uses vanilla
/// `FlatLevelSource` layers and biome.
pub fn generate_chunk(config: &WorldGenConfig, x: i32, z: i32) -> Result<GeneratedChunk, String> {
    generate_chunk_with_beardifier(config, x, z, None)
}

/// [`generate_chunk`] 加一个本区块的 `Beardifier`。官方 `createNoiseChunk` 用
/// `Beardifier.forStructuresInChunk(structureManager, chunkPos)`；没有结构时传 `None`
/// 等于官方 `Beardifier.EMPTY`。`first_occupied_height` 等基线高度查询固定 EMPTY。
///
/// `generate_chunk` with the chunk's Beardifier. Vanilla's `createNoiseChunk` uses
/// `Beardifier.forStructuresInChunk`; `None` equals `Beardifier.EMPTY`. Baseline
/// height queries stay on EMPTY.
pub fn generate_chunk_with_beardifier(
    config: &WorldGenConfig,
    x: i32,
    z: i32,
    beardifier: Option<&Beardifier>,
) -> Result<GeneratedChunk, String> {
    if config.is_flat() {
        return Ok(flat_chunk(config));
    }
    with_generator(config, |generator| {
        let region = {
            let _scope = mc_bamboo_core::scope_profile::scope("terrain.biome_region");
            generator.biome_region(x, z)?
        };
        let terrain = generator.terrain_with_region_and_post_processing(
            x,
            z,
            chunk::Stage::Carvers,
            beardifier,
            &region,
        )?;
        let biomes = region.center().sections().to_vec();
        let _scope = mc_bamboo_core::scope_profile::scope("terrain.heightmaps");
        let heightmaps = compute_heightmaps(&terrain.blocks, generator.level_min_y());
        Ok(GeneratedChunk {
            dimension: config.dimension,
            blocks: terrain.blocks,
            biomes,
            heightmaps,
            post_processing: terrain.post_processing,
            block_entities: Vec::new(),
            entities: Vec::new(),
            entity_tags: Vec::new(),
            ticks: Vec::new(),
        })
    })
}

/// 只算 `BIOMES` 阶段（供流水线里 `biomes` 这一步用），方块全是空气。
///
/// Compute only the `BIOMES` stage (for the `biomes` pipeline step); blocks are air.
pub fn generate_biomes(config: &WorldGenConfig, x: i32, z: i32) -> Result<GeneratedChunk, String> {
    if config.is_flat() {
        return Ok(flat_chunk(config));
    }
    with_generator(config, |generator| {
        let biomes = generator.biomes(x, z)?;
        let blocks =
            vec![vec![state_cell(blocks::AIR); WIDTH * WIDTH]; generator.level_height() as usize];
        let heightmaps = compute_heightmaps(&blocks, generator.level_min_y());
        Ok(GeneratedChunk {
            dimension: config.dimension,
            blocks,
            biomes,
            heightmaps,
            post_processing: Vec::new(),
            block_entities: Vec::new(),
            entities: Vec::new(),
            entity_tags: Vec::new(),
            ticks: Vec::new(),
        })
    })
}

/// 把生成的方块和群系组装成一个可交付的 [`RegionColumn`]。
///
/// 方块和群系按官方 `PalettedContainer` 的下标顺序写进每段一个 `SectionParts`，
/// 高度图给 `None` 让 `Chunk::from_sections` 从方块重算（等价于
/// `Heightmap.primeHeightmaps`）；光照层留空、`isLightOn=false`，由运行时光照
/// 引擎在交付后算（设计稿 5.6，见 README 已知限制）。
///
/// Assemble generated blocks/biomes into a deliverable [`RegionColumn`]. Blocks
/// and biomes are written into one `SectionParts` per section using vanilla's
/// `PalettedContainer` index order; heightmaps are `None` so
/// `Chunk::from_sections` recomputes them from the blocks (equivalent to
/// `Heightmap.primeHeightmaps`); light layers are empty with `isLightOn=false`,
/// settled by the runtime light engine after delivery (design 5.6, see README
/// known limitations).
pub fn build_region_column(chunk: &GeneratedChunk) -> Result<Box<RegionColumn>, String> {
    build_region_column_in(
        chunk,
        mc_bamboo_data::keyed::count(mc_bamboo_data::keyed::BIOME) as u32,
    )
}

pub(crate) fn build_region_column_in(
    chunk: &GeneratedChunk,
    biome_count: u32,
) -> Result<Box<RegionColumn>, String> {
    let _scope = mc_bamboo_core::scope_profile::scope("column.build");
    let height = chunk.level_height();
    let section_count = height.section_count();
    if chunk.blocks.len() != height.height() as usize || chunk.biomes.len() != section_count {
        return Err("generated chunk has the wrong number of layers or sections".to_owned());
    }
    let mut sections = Vec::with_capacity(section_count);
    let mut values = [blocks::AIR; SECTION_SIZE as usize * WIDTH * WIDTH];
    let mut cells_in_order = [0u32; 64];
    for section in 0..section_count {
        for (local_y, layer) in chunk.blocks
            [section * SECTION_SIZE as usize..(section + 1) * SECTION_SIZE as usize]
            .iter()
            .enumerate()
        {
            for x in 0..WIDTH {
                for z in 0..WIDTH {
                    // 容器下标 `y*256 + z*16 + x`，层里是 `x*16+z`。
                    // Container index `y*256 + z*16 + x`; layers use `x*16+z`.
                    values[(local_y << 8) | (z << 4) | x] = u32::from(layer[x * WIDTH + z]);
                }
            }
        }
        // `Strategy.getIndex(x,y,z) = y*16 + z*4 + x`（biomes 的 bitsPerAxis=2）。
        // `Generator::biomes` 的 cells 是 `x → y → z` 压入，下标 `qx*16 + qy*4 + qz`。
        // `Strategy.getIndex(x,y,z) = y*16 + z*4 + x` for biomes;
        // `Generator::biomes` pushes cells in `x → y → z` order.
        let cells = &chunk.biomes[section];
        for qx in 0..4 {
            for qy in 0..4 {
                for qz in 0..4 {
                    cells_in_order[qy * 16 + qz * 4 + qx] = cells[qx * 16 + qy * 4 + qz];
                }
            }
        }
        let (block_palette, block_data, biome_palette, biome_data) =
            packed_worldgen_section(&values, &cells_in_order);
        sections.push(SectionParts {
            block_palette,
            block_data,
            biome_palette,
            biome_data,
        });
    }
    // `GeneratedChunk` 通常已经从最终 CARVERS 方块算好了六张高度图，其中四张就是
    // 官方 FINAL_HEIGHTMAPS。直接打包交给 `ChunkColumnParts`，省掉
    // `Chunk::from_sections` 逐格重算（24 段 × 4096 格 × 4 个谓词）。手工拼的
    // chunk 可能不带高度图，此时用同一份 `compute_heightmaps` 从 layers 现算。
    //
    // `GeneratedChunk` normally holds all six heightmaps over the final CARVERS
    // blocks, including the four vanilla FINAL_HEIGHTMAPS. Packing them here
    // avoids `Chunk::from_sections` priming every cell again. Hand-built chunks
    // may omit them; compute from the layers with the same pure function.
    let owned;
    let maps = if chunk.heightmaps.len() == HEIGHTMAP_KEYS.len()
        && HEIGHTMAP_KEYS.iter().all(|key| {
            chunk
                .heightmaps
                .get(key)
                .is_some_and(|map| map.len() == WIDTH * WIDTH)
        }) {
        &chunk.heightmaps
    } else {
        owned = compute_heightmaps(&chunk.blocks, height.min_y());
        &owned
    };
    let heightmaps: [Option<Vec<u64>>; HeightmapKind::ALL.len()] = std::array::from_fn(|index| {
        let key = [
            "WORLD_SURFACE",
            "OCEAN_FLOOR",
            "MOTION_BLOCKING",
            "MOTION_BLOCKING_NO_LEAVES",
        ][index];
        maps.get(key)
            .map(|columns| pack_heightmap_words(columns, height.min_y()))
    });
    // 光照层 None、isLightOn=false -> 运行时补算。
    // Light layers None/off -> settled at runtime.
    // 生成期方块实体补上 `id` 和坐标成为完整条目，和读盘条目一样挂进柱子并交给
    // 游戏层的表；方块状态没有这种方块实体的跳过（`ProtoChunk` 也不会留它）。
    // Generated block entities gain `id` and coordinates to become full entries,
    // attached and handed to the game tables exactly like disk entries; cells whose
    // state carries no block entity are skipped.
    let (owner, entries) = generated_block_entity_entries(chunk);
    let parts = ChunkColumnParts {
        sections,
        heightmaps,
        preserved_block_entities: entries
            .iter()
            .map(|(x, y, z, kind, tag)| (*x, *y, *z, *kind, tag.clone()))
            .collect(),
        ..ChunkColumnParts::empty_in(height, chunk.has_skylight())
    };
    let mut column = ChunkColumn::from_parts_with_biome_count(parts, biome_count)
        .map_err(|error| format!("cannot assemble generated column: {error}"))?;
    // 官方 `PostProcessing` 是每段一个 packed short 列表：
    // `(x&15) | ((y&15)<<4) | ((z&15)<<8)`，按标记顺序保留重复。
    // Official `PostProcessing`: one packed-short list per section,
    // `(x&15) | ((y&15)<<4) | ((z&15)<<8)`, duplicates kept in mark order.
    let mut post_processing: Vec<Vec<Tag>> = vec![Vec::new(); section_count];
    for &(x, y, z) in &chunk.post_processing {
        let section = (y - height.min_y()).div_euclid(16);
        if !(0..section_count as i32).contains(&section) {
            continue;
        }
        let packed = (x & 15) | ((y & 15) << 4) | ((z & 15) << 8);
        post_processing[section as usize].push(Tag::Short(packed as i16));
    }
    column
        .chunk_mut()
        .set_archive(mc_bamboo_world::chunk::ChunkArchiveMeta {
            post_processing: Some(Tag::List(
                post_processing.into_iter().map(Tag::List).collect(),
            )),
            ..Default::default()
        });
    let mut parts = RegionColumnParts {
        column: Box::new(column),
        ticks: generated_ticks(chunk),
        block_entities: Default::default(),
        redstone: Default::default(),
        containers: Default::default(),
        block_items: Default::default(),
        command_blocks: Default::default(),
        books: Default::default(),
        entities: generated_entity_box(chunk, 0),
        poi: Default::default(),
        poi_version_changed: false,
    };
    if let Some(owner) = owner {
        let tags: Vec<Tag> = entries.into_iter().map(|entry| entry.4).collect();
        let mut problems = Vec::new();
        crate::region::chunk_content::install_block_entities(
            &mut parts,
            owner,
            &tags,
            &mut problems,
        );
        if let Some(problem) = problems.first() {
            return Err(format!(
                "generated block entity at {}: {}",
                problem.at, problem.message
            ));
        }
    }
    Ok(RegionColumn::from_parts(parts))
}

/// 生成期的计划刻装成区块的计划刻盒子。官方 `ProtoChunkTicks` 存的延迟恒为 0，优先级都是
/// `NORMAL`；没有计划刻时返回 `None`。
///
/// Turn generation ticks into the chunk's tick box. Vanilla's `ProtoChunkTicks` stores a
/// delay of 0 and every one has priority `NORMAL`. `None` when there are none.
fn generated_ticks(chunk: &GeneratedChunk) -> Option<ChunkTicks> {
    if chunk.ticks.is_empty() {
        return None;
    }
    let mut out = ChunkTicks::empty();
    for tick in &chunk.ticks {
        let pos = BlockPos::new(tick.pos.0, tick.pos.1, tick.pos.2);
        let priority = TickPriority::Normal;
        match tick.kind {
            TickKind::Block(block) => out.push_block(SavedEntry::Block {
                pos,
                block: block as usize,
                priority,
                delay: 0,
            }),
            TickKind::Fluid(fluid) => out.push_fluid(SavedEntry::Fluid {
                pos,
                fluid,
                priority,
                delay: 0,
            }),
        }
    }
    Some(out)
}

/// 结构生成期的实体行转成一张 `ChunkEntities` 盒子。`world_seed` 目前只在调用方
/// 拿到世界种子时用；`build_region_column` 是纯方块入口，传 0，UUID 仍可重放，
/// 放进岛时会重新取号取种子。
///
/// Turn structure-generated entity descriptors into a `ChunkEntities` box.
/// `world_seed` is for callers that have the world seed; `build_region_column`
/// is a pure block entry point and passes 0, so UUIDs stay reproducible and
/// inserting the box into an island reassigns ids and seeds.
///
/// 官方的 UUID / 朝向来自 `RandomSource.create()` 的实体随机源，世界生成时没种子、
/// 不可逐位复现；这里按世界种子和区块坐标给每只实体派生一份可重放的种子。
/// 类型、位置、`PersistenceRequired` 和满血这几项照官方填，其他状态用新实体的缺省。
///
/// Turn structure-generated entity descriptors into a `ChunkEntities` box.
/// Vanilla's UUID / yaw come from an unseeded `RandomSource.create()` entity
/// source and cannot be replayed bit-for-bit during world generation; each entity
/// gets a reproducible random derived from the world seed and chunk position.
/// Type, position, `PersistenceRequired` and full health follow vanilla; the
/// remaining state is a fresh entity's default.
fn generated_entity_box(chunk: &GeneratedChunk, seed: i64) -> ChunkEntities {
    let owner = match chunk.entities.first() {
        Some(first) => ChunkPos::new(first.pos.0 >> 4, first.pos.2 >> 4),
        None => match chunk
            .entity_tags
            .first()
            .and_then(crate::worldgen_entities::tag_chunk)
        {
            Some(owner) => owner,
            None => return ChunkEntities::default(),
        },
    };
    let height = chunk.level_height();
    // 下界、末地：游戏层没建模的结构生物（潜影贝……）不丢，写成实体条目原样留着。
    // Nether / end: structure mobs the game does not model (shulkers, ...) are
    // kept as verbatim entries instead of being dropped.
    let other_dimension = chunk.dimension != DimId::Overworld;
    let mut entries: Vec<Tag> = Vec::new();
    let mut store = EntityStore::new();
    // 种子源从世界种子和归属区块派生，放进岛时再按行重新取号 / 取种子。
    // The seed source derives from the world seed and owning chunk; inserting
    // the box into an island assigns fresh ids and seeds in row order.
    let chunk_seed = seed
        ^ i64::from(owner.x).wrapping_mul(0x2F0F_1F25_37C5_4E1B)
        ^ i64::from(owner.z).wrapping_mul(0x5851_F42D_4C95_7F2D);
    store.set_entity_seed_source(JavaRandom::new(chunk_seed));
    let mut rows = Vec::new();
    for entity in &chunk.entities {
        let (x, y, z) = entity.pos;
        if ChunkPos::new(x >> 4, z >> 4) != owner || !height.contains(y) {
            continue;
        }
        let Some(kind) = MobType::by_entity_type(entity.entity_type) else {
            if other_dimension && let Some(tag) = crate::worldgen_entities::mob_entity_tag(entity) {
                entries.push(tag);
            }
            continue;
        };
        let mut mob = Entity::by_mob_type(
            kind,
            Vec3::new(f64::from(x) + 0.5, f64::from(y), f64::from(z) + 0.5),
        );
        mob.random = JavaRandom::new(ENTITY_RANDOM_SEED);
        // `snapTo(x+0.5, y, z+0.5, 0, 0)`：yRot / xRot 都归零。
        // `snapTo(x+0.5, y, z+0.5, 0, 0)`: both rotations are zero.
        mob.y_rot = 0.0;
        mob.with_mob(|_, state| {
            state.x_rot = 0.0;
            state.y_rot_o = 0.0;
            state.x_rot_o = 0.0;
            state.persistence_required = entity.persistence_required;
        });
        let mut prepared = store.prepare(mob);
        // `elder.heal(getMaxHealth())`：构造时本来就是满血，这里显式写一遍，
        // 以后改了属性表也不会悄悄少一截。
        // `elder.heal(getMaxHealth())`: a fresh mob is already at full health;
        // set it explicitly so an attribute-table change cannot silently reduce it.
        if entity.full_health {
            prepared.with_mob(|_, state| {
                state.health = state.attributes.value(registries::attribute::MAX_HEALTH) as f32;
            });
        }
        let row: EntityRow = prepared.split();
        rows.push(row);
    }
    entries.extend(
        chunk
            .entity_tags
            .iter()
            .filter(|tag| crate::worldgen_entities::tag_chunk(tag) == Some(owner))
            .cloned(),
    );
    if entries.is_empty() {
        let mut entities = ChunkEntities::default();
        entities.append_generated(rows);
        return entities;
    }
    let first_uid = rows
        .iter()
        .map(|row| row.public.uid)
        .max()
        .map_or(1, |uid| uid.saturating_add(1));
    let (more, preserved) = crate::worldgen_entities::instantiate(entries, seed, owner, first_uid);
    // 条目读出来的行接在后面；编号放进岛时按行的先后重取。
    // Rows read from entries follow; ids are reassigned in row order on insertion.
    rows.extend(more);
    let mut entities = ChunkEntities::from_parts(Vec::new(), preserved);
    entities.append_generated(rows);
    entities
}

/// 一条装进柱子的方块实体：区块内 `x`、世界 `y`、区块内 `z`、类型、完整条目。
type ColumnBlockEntity = (usize, i32, usize, i32, Tag);

/// 把 [`GeneratedChunk::block_entities`] 补成完整条目（`id` 按方块状态取，坐标写进去，
/// 自定义键原样跟在后面）。区块归属取第一条的坐标，坐标不在这个区块、出了世界高度、
/// 或者方块状态没有方块实体的条目跳过。
///
/// Complete [`GeneratedChunk::block_entities`] into full entries (`id` from the
/// block state, coordinates written, custom keys kept). The owning chunk comes from
/// the first entry; entries outside it, outside the world height, or on a state
/// without a block entity are skipped.
fn generated_block_entity_entries(
    chunk: &GeneratedChunk,
) -> (Option<ChunkPos>, Vec<ColumnBlockEntity>) {
    let Some(&((first_x, _, first_z), _)) = chunk.block_entities.first() else {
        return (None, Vec::new());
    };
    let owner = ChunkPos::new(first_x >> 4, first_z >> 4);
    let height = chunk.level_height();
    let mut out = Vec::new();
    for ((x, y, z), custom) in &chunk.block_entities {
        if ChunkPos::new(x >> 4, z >> 4) != owner || !height.contains(*y) {
            continue;
        }
        let (local_x, local_z) = ((x & 15) as usize, (z & 15) as usize);
        let state = chunk
            .blocks
            .get((y - height.min_y()) as usize)
            .and_then(|layer| layer.get(local_x * WIDTH + local_z))
            .map_or(blocks::AIR, |&cell| u32::from(cell));
        let Some(kind) = mc_bamboo_data::block_of_state(state).and_then(|b| b.block_entity_type)
        else {
            continue;
        };
        let Some(id) = mc_bamboo_data::registries::block_entity_type::name_of(kind) else {
            continue;
        };
        let mut fields = vec![
            ("id".to_owned(), Tag::String(id.to_owned())),
            ("x".to_owned(), Tag::Int(*x)),
            ("y".to_owned(), Tag::Int(*y)),
            ("z".to_owned(), Tag::Int(*z)),
        ];
        if let Tag::Compound(entries) = custom {
            fields.extend(
                entries
                    .iter()
                    .filter(|(key, _)| !matches!(key.as_str(), "id" | "x" | "y" | "z"))
                    .cloned(),
            );
        }
        out.push((local_x, *y, local_z, kind, Tag::Compound(fields)));
    }
    (Some(owner), out)
}

/// 把 256 列的世界高度编成官方 `LongArrayTag` 的 9 位一项、按字对齐的 long 数组。
/// Pack 256 world heights into vanilla's 9-bit word-aligned `LongArrayTag`.
fn pack_heightmap_words(columns: &[i32], min_y: i32) -> Vec<u64> {
    // `Mth.ceillog2(height + 1)`：主世界 385、下界和末地 257，都是 9 位。
    // `Mth.ceillog2(height + 1)`: 385 for the overworld, 257 for the nether
    // and the end; 9 bits either way.
    const BITS: usize = 9;
    const PER_WORD: usize = 64 / BITS;
    let mut words = vec![0u64; columns.len().div_ceil(PER_WORD)];
    for (index, &height) in columns.iter().enumerate() {
        let value = (height - min_y) as u64;
        words[index / PER_WORD] |= value << ((index % PER_WORD) * BITS);
    }
    words
}

/// 交付/存档会写出的四张 `FINAL_HEIGHTMAPS` 的打包位流（`LongArrayTag` 的内容）。
///
/// 用 [`build_region_column`] 组装后再读，和游戏写盘走的是同一条
/// `Chunk::from_sections` 重算路径，所以对拍比较的正是存档里真正写出的值。
///
/// The packed `LongArrayTag` words of the four `FINAL_HEIGHTMAPS` that delivery/save
/// writes. Assembles via [`build_region_column`] first, so the comparison covers the
/// very values the game persists through `Chunk::from_sections`.
pub fn final_heightmap_words(
    chunk: &GeneratedChunk,
) -> Result<BTreeMap<&'static str, Vec<u64>>, String> {
    let column = build_region_column(chunk)?;
    let world = column.parts().column.chunk();
    let mut out = BTreeMap::new();
    for (key, kind) in [
        ("WORLD_SURFACE", HeightmapKind::WorldSurface),
        ("OCEAN_FLOOR", HeightmapKind::OceanFloor),
        ("MOTION_BLOCKING", HeightmapKind::MotionBlocking),
        (
            "MOTION_BLOCKING_NO_LEAVES",
            HeightmapKind::MotionBlockingNoLeaves,
        ),
    ] {
        out.insert(key, world.heightmap(kind));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use mc_bamboo_world::{MIN_Y, WORLD_HEIGHT};

    use super::*;
    use crate::world_options::LevelType;

    #[test]
    fn generated_trial_spawner_keeps_resolved_config_across_chunk_save() {
        use crate::region::chunk_content;
        use mc_bamboo_blocks::{archive::field, behaviour::trial_spawner::TrialSpawnerBlockEntity};

        let mut chunk = flat_chunk(&WorldGenConfig::default());
        chunk.blocks[(64 - MIN_Y) as usize][3 * WIDTH + 5] = state_cell(blocks::TRIAL_SPAWNER);
        let key = Tag::String("minecraft:trial_chamber/breeze/normal".into());
        chunk.block_entities.push((
            (3, 64, 5),
            Tag::Compound(vec![
                ("normal_config".into(), key.clone()),
                (
                    "ominous_config".into(),
                    Tag::String("minecraft:missing".into()),
                ),
                ("unknown".into(), Tag::Int(7)),
            ]),
        ));
        let check = |column: &RegionColumn| {
            let entities = column.parts().block_entities.entities();
            let trial = entities[0]
                .as_any()
                .downcast_ref::<TrialSpawnerBlockEntity>()
                .unwrap()
                .trial_spawner();
            assert_eq!(trial.config.normal.total_mobs, 2.0);
            assert_eq!(trial.config.normal.spawn_potentials.len(), 1);
            assert!(trial.config.ominous.spawn_potentials.is_empty());
        };
        let column = build_region_column(&chunk).unwrap();
        check(&column);
        let pos = ChunkPos::new(0, 0);
        let saved = chunk_content::encode(&column, pos).unwrap();
        let Some(Tag::List(entries)) = field(&saved.chunk, "block_entities") else {
            panic!("缺少方块实体")
        };
        assert_eq!(field(&entries[0], "normal_config"), Some(&key));
        assert_eq!(field(&entries[0], "ominous_config"), None);
        assert_eq!(field(&entries[0], "unknown"), Some(&Tag::Int(7)));
        let loaded = chunk_content::decode(pos, &saved.chunk, None).unwrap();
        assert!(loaded.problems.is_empty());
        check(&loaded.column);
    }

    /// 末地城 `Sentry` 标记交出来的 `SHULKER` 描述符落成游戏层的潜影贝：钉在方块中心、
    /// 缺省贴下面、关着壳。
    ///
    /// The `SHULKER` descriptor an end city `Sentry` marker emits becomes a game shulker:
    /// pinned to the block centre, attached down by default, lid shut.
    #[test]
    fn end_city_sentry_becomes_a_shulker() {
        use mc_bamboo_blocks::entity::{KindPublic, mob::MobType};
        let mut chunk = flat_chunk(&WorldGenConfig::default());
        chunk
            .entities
            .push(mc_bamboo_worldgen::feature::GeneratedEntity {
                entity_type: registries::entity_type::SHULKER,
                pos: (3, 70, 5),
                persistence_required: false,
                full_health: false,
            });
        let entities = generated_entity_box(&chunk, 7);
        let rows = entities.rows();
        assert_eq!(rows.len(), 1);
        let KindPublic::Mob(mob) = &rows[0].public.kind else {
            panic!("the sentry is a mob");
        };
        assert_eq!(mob.mob_type, MobType::Shulker);
        assert_eq!(rows[0].public.position, Vec3::new(3.5, 70.0, 5.5));
        assert_eq!(mob.shulker.attach_face, mc_bamboo_core::Direction::Down);
        assert_eq!(mob.shulker.peek, 0);
        assert_eq!(
            rows[0].public.bounding_box(),
            mc_bamboo_blocks::Aabb::new(3.0, 70.0, 5.0, 4.0, 71.0, 6.0)
        );
    }

    fn normal(seed: i64) -> WorldGenConfig {
        WorldGenConfig {
            seed,
            level_type: LevelType::Normal,
            ..WorldGenConfig::default()
        }
    }

    /// 带 Beardifier 与不带的地形缓存键分开：同一坐标两次查询各存一份，
    /// `EMPTY` Beardifier 的方块内容和不带时逐位相同（官方 `EMPTY` 恒 0），
    /// 但两次命中必须是同一个 `Arc` 且两类键不能互相覆盖。
    ///
    /// Beardified and plain terrain use distinct cache keys. With an EMPTY
    /// Beardifier the blocks are bit-identical to the plain ones, but each
    /// variant keeps its own entry and its own `Arc`.
    #[test]
    fn beardified_and_plain_cache_entries_do_not_collide() {
        // 用独立种子，避免和其它并行测试共用的全局缓存互相清掉。
        // A distinct seed keeps this test independent of other parallel tests
        // that clear the process-wide cache.
        let cfg = normal(0x5eed_1234);
        let (x, z) = (3117, -2903);
        let empty = mc_bamboo_worldgen::beardifier::Beardifier::empty();
        let plain = cached_generate_chunk(&cfg, x, z).unwrap();
        let beard = cached_beardified_chunk(&cfg, x, z, &empty).unwrap();
        assert_eq!(plain.blocks, beard.blocks);
        assert_eq!(plain.biomes, beard.biomes);
        assert!(
            !Arc::ptr_eq(&plain, &beard),
            "the two variants must not share one cache entry"
        );
        let plain_again = cached_generate_chunk(&cfg, x, z).unwrap();
        let beard_again = cached_beardified_chunk(&cfg, x, z, &empty).unwrap();
        assert_eq!(plain.blocks, plain_again.blocks);
        assert_eq!(beard.blocks, beard_again.blocks);
        assert_eq!(plain.blocks, beard.blocks);
    }

    /// 同一个键正在算时，别的线程在同一个占位上等，只算一次；
    /// 等待方拿到的是计算方那个 `Arc`。故意让等待方拿错坐标，测试必须失败。
    ///
    /// Concurrent lookups for one key compute it once and share the same `Arc`;
    /// a test-only break that gives waiters a different coordinate must fail.
    #[test]
    fn in_flight_terrain_is_computed_once_and_shared() {
        let _test_guard = TEST_CACHE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let cfg = normal(0x5eed_9999);
        let (x, z) = (8123, -4567);
        clear_terrain_cache();
        TEST_COMPUTATIONS.store(0, Ordering::Relaxed);
        arm_test_waiters(4);
        TEST_BREAK_WAITER.store(false, Ordering::Relaxed);
        let barrier = Arc::new(std::sync::Barrier::new(4));
        let results: Vec<Arc<GeneratedChunk>> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..4)
                .map(|_| {
                    let cfg = &cfg;
                    let barrier = Arc::clone(&barrier);
                    scope.spawn(move || {
                        barrier.wait();
                        cached_generate_chunk(cfg, x, z).unwrap()
                    })
                })
                .collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });
        arm_test_waiters(0);
        for chunk in &results {
            assert!(Arc::ptr_eq(&results[0], chunk));
        }
        // 只有一条线程真正执行了生成：这个测试种子的计算闭包只跑了一次。
        // 计数只属于测试种子，不读分片里的 `computed_by`：那份记录会随淘汰和
        // 清缓存丢掉，整套并行跑时会被别的测试挤掉。
        // Only one thread computed: the closure ran once for this test seed.
        // The count belongs to the test seeds alone, not the shard's
        // `computed_by`, which eviction and clears (other tests) can drop.
        assert_eq!(
            TEST_COMPUTATIONS.load(Ordering::Relaxed),
            1,
            "the key must be computed exactly once"
        );

        // 改坏确认：清缓存后重来，让等待方拿到 x+1 的结果。
        // Break confirmation: repeat with waiters receiving x+1.
        clear_terrain_cache();
        arm_test_waiters(4);
        TEST_BREAK_WAITER.store(true, Ordering::Relaxed);
        let broken: Vec<Arc<GeneratedChunk>> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..4)
                .map(|_| {
                    let cfg = &cfg;
                    let barrier = Arc::clone(&barrier);
                    scope.spawn(move || {
                        barrier.wait();
                        cached_generate_chunk(cfg, x, z).unwrap()
                    })
                })
                .collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });
        arm_test_waiters(0);
        TEST_BREAK_WAITER.store(false, Ordering::Relaxed);
        assert!(
            broken.iter().any(|chunk| !Arc::ptr_eq(&broken[0], chunk)),
            "the deliberate break must give a waiter a different result"
        );
    }

    /// 计算闭包 panic 时：等待方必须在限时内返回（标准库会让下一位等待方
    /// 重跑闭包），之后同一个键再查一次能正常得到正确结果。用带超时的
    /// channel 收结果，避免「挂住」被当成测试通过。
    ///
    /// If the computing closure panics, waiters must finish within a time
    /// limit and a later lookup of the same key must return correct terrain.
    /// A bounded channel receive (not a hang) is what makes the test fail.
    #[test]
    fn panicking_terrain_computation_does_not_hang_waiters() {
        let _test_guard = TEST_CACHE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let cfg = Arc::new(normal(0x5eed_7777));
        let (x, z) = (9111, -8111);
        clear_terrain_cache();
        arm_test_waiters(4);
        TEST_BREAK_WAITER.store(false, Ordering::Relaxed);
        TEST_COMPUTE_PANIC.store(true, Ordering::Relaxed);
        let barrier = Arc::new(std::sync::Barrier::new(4));
        let (tx, rx) = std::sync::mpsc::channel();
        // 故意用 detached 线程：`thread::scope` 会在 join 时把「某条线程挂住」
        // 变成整个测试挂住，超时就失去意义。`recv_timeout` 才是这个测试的
        // 失败判据。
        // Deliberately detached: `thread::scope` would join a hung waiter and
        // hang the test itself; `recv_timeout` is what makes the test fail.
        for _ in 0..4 {
            let cfg = Arc::clone(&cfg);
            let barrier = Arc::clone(&barrier);
            let tx = tx.clone();
            std::thread::spawn(move || {
                barrier.wait();
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    cached_generate_chunk(&cfg, x, z)
                }));
                let _ = tx.send(outcome);
            });
        }
        drop(tx);
        let mut successes = 0;
        let mut panics = 0;
        for _ in 0..4 {
            let outcome = rx
                .recv_timeout(std::time::Duration::from_secs(60))
                .expect("a waiter hung after the computing thread panicked");
            match outcome {
                Ok(Ok(_)) => successes += 1,
                Ok(Err(error)) => panic!("unexpected generation error: {error}"),
                Err(_) => panics += 1,
            }
        }
        assert_eq!(panics, 1, "exactly one thread should panic");
        assert!(
            successes >= 1,
            "a waiter must re-run the closure and succeed"
        );
        arm_test_waiters(0);
        TEST_COMPUTE_PANIC.store(false, Ordering::Relaxed);

        // 之后再查同一个键，必须拿到正确结果，且失败占位没有残留。
        // A later lookup must return correct terrain; no stale placeholder.
        let fresh = generate_chunk(&cfg, x, z).unwrap();
        let cached = cached_generate_chunk(&cfg, x, z).unwrap();
        assert_eq!(cached.blocks, fresh.blocks);
        assert_eq!(cached.biomes, fresh.biomes);
        let key = terrain_cache_key(&cfg, x, z, false);
        let shards = terrain_shards();
        let shard = shards[shard_index(&key)].lock().expect("shard");
        assert!(shard.entries.contains_key(&key));
        assert!(shard.inflight.contains_key(&key));
    }

    /// 生成返回 `Err` 时，失败占位要从 `inflight` 移除：否则这个键以后
    /// 每次查询都拿到旧的 Err，而且不在 `order` 里、永远不会被淘汰。
    ///
    /// A failed generation must remove its placeholder, or the key would
    /// return a stale Err forever and never be evicted.
    #[test]
    fn failed_terrain_placeholder_is_removed() {
        let _test_guard = TEST_CACHE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let cfg = normal(0x5eed_6666);
        let (x, z) = (7111, -6111);
        clear_terrain_cache();
        TEST_COMPUTE_ERROR.store(true, Ordering::Relaxed);
        let error = cached_generate_chunk(&cfg, x, z).unwrap_err();
        assert!(error.contains("test-only"));
        let key = terrain_cache_key(&cfg, x, z, false);
        let shards = terrain_shards();
        {
            let shard = shards[shard_index(&key)].lock().expect("shard");
            assert!(
                !shard.inflight.contains_key(&key),
                "placeholder must be gone"
            );
            assert!(!shard.entries.contains_key(&key));
        }
        // 下一次查询必须重新算并成功。
        // The next lookup must compute again and succeed.
        let fresh = generate_chunk(&cfg, x, z).unwrap();
        let cached = cached_generate_chunk(&cfg, x, z).unwrap();
        assert_eq!(cached.blocks, fresh.blocks);
        let shard = shards[shard_index(&key)].lock().expect("shard");
        assert!(shard.entries.contains_key(&key));
        assert!(shard.inflight.contains_key(&key));
    }

    /// 失败路径只移除指向同一个 `Arc` 的占位，不能误删后来者新建的。
    /// A failed cleanup must not remove a placeholder a later call created.
    #[test]
    fn failed_placeholder_cleanup_keeps_a_newer_placeholder() {
        let _test_guard = TEST_CACHE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let cfg = normal(0x5eed_5555);
        let (x, z) = (5111, -4111);
        let key = terrain_cache_key(&cfg, x, z, false);
        let shards = terrain_shards();
        let index = shard_index(&key);
        clear_terrain_cache();
        // 手工造一个「旧占位」，再放一个新的，模拟后来者重建。
        // Place an old placeholder, then a newer one.
        let old: Inflight = Arc::new(OnceLock::new());
        let fresh: Inflight = Arc::new(OnceLock::new());
        {
            let mut shard = shards[index].lock().expect("shard");
            shard.inflight.insert(key.clone(), Arc::clone(&old));
        }
        // 用 Err 路径的清理条件（同一个 Arc 才删）验证不会删掉 fresh。
        // The cleanup condition must not delete `fresh`.
        {
            let mut shard = shards[index].lock().expect("shard");
            assert!(
                !shard
                    .inflight
                    .get(&key)
                    .is_some_and(|current| Arc::ptr_eq(current, &fresh))
            );
            shard.inflight.insert(key.clone(), Arc::clone(&fresh));
        }
        {
            let mut shard = shards[index].lock().expect("shard");
            if shard
                .inflight
                .get(&key)
                .is_some_and(|current| Arc::ptr_eq(current, &old))
            {
                shard.inflight.remove(&key);
            }
            assert!(
                shard
                    .inflight
                    .get(&key)
                    .is_some_and(|c| Arc::ptr_eq(c, &fresh)),
                "the newer placeholder must survive"
            );
        }
        clear_terrain_cache();
        let shard = shards[index].lock().expect("shard");
        assert!(
            shard.inflight.is_empty(),
            "clear_terrain_cache clears inflight"
        );
    }

    /// 掩码缓存和逐格调用原谓词逐位相同，且六张图的键各占一位。
    /// The cached mask matches the per-cell predicate bit for bit.
    #[test]
    fn heightmap_masks_match_the_six_predicates() {
        use mc_bamboo_data::facts;

        let original = |key: &str, state: u32| -> bool {
            let found = mc_bamboo_data::state_facts(state);
            let motion = found & facts::MOTION_BLOCKING != 0;
            let motion_no_leaves = found & facts::MOTION_BLOCKING_NO_LEAVES != 0;
            let fluid_nonempty =
                mc_bamboo_data::state_fluid(state).fluid != registries::fluid::EMPTY;
            match key {
                "WORLD_SURFACE_WG" | "WORLD_SURFACE" => found & facts::AIR == 0,
                "OCEAN_FLOOR_WG" | "OCEAN_FLOOR" => motion,
                "MOTION_BLOCKING" => motion || fluid_nonempty,
                "MOTION_BLOCKING_NO_LEAVES" => motion_no_leaves || fluid_nonempty,
                _ => false,
            }
        };
        for state in 0..blocks::TOTAL_STATES {
            for (index, &key) in HEIGHTMAP_KEYS.iter().enumerate() {
                assert_eq!(
                    heightmap_mask(state) & (1 << index) != 0,
                    original(key, state),
                    "state {state} {key}"
                );
            }
        }
        // 哨兵的存在不能让任何结果多出一位。
        // The sentinel must not add a spurious bit.
        for state in 0..blocks::TOTAL_STATES {
            assert_eq!(heightmap_mask(state) & !0x3f, 0, "state {state}");
        }
        assert_eq!(heightmap_mask(blocks::AIR), 0);
    }

    #[test]
    fn heightmaps_keep_the_last_nonempty_layer() {
        let mut layers = vec![vec![state_cell(blocks::AIR); WIDTH * WIDTH]; 384];
        let min = -64;
        let empty = compute_heightmaps(&layers, min);
        assert!(empty.values().flatten().all(|&y| y == min));
        for (x, y, z) in [(0, 0, 0), (1, 128, 15), (15, 383, 14)] {
            layers[y][x * WIDTH + z] = state_cell(blocks::STONE);
            let maps = compute_heightmaps(&layers, min);
            for heights in maps.values() {
                assert_eq!(heights[x + z * WIDTH], min + y as i32 + 1);
                assert_eq!(heights[7], min);
            }
        }
    }

    /// 高度图打包和 `Chunk::from_sections` 从方块重算出的四张 FINAL 字逐字相同，
    /// 对带高度图的和手工拼的（空 heightmaps）chunk 都成立。
    /// Packed heightmaps equal the four FINAL word arrays recomputed from blocks,
    /// both for generated chunks and hand-built ones with empty heightmaps.
    #[test]
    fn packed_heightmaps_match_the_assembled_words() {
        let cfg = normal(12345);
        let chunk = generate_chunk(&cfg, 5, 7).unwrap();
        let column = build_region_column(&chunk).unwrap();
        let world = column.parts().column.chunk();
        for (key, kind) in [
            ("WORLD_SURFACE", HeightmapKind::WorldSurface),
            ("OCEAN_FLOOR", HeightmapKind::OceanFloor),
            ("MOTION_BLOCKING", HeightmapKind::MotionBlocking),
            (
                "MOTION_BLOCKING_NO_LEAVES",
                HeightmapKind::MotionBlockingNoLeaves,
            ),
        ] {
            assert_eq!(
                pack_heightmap_words(&chunk.heightmaps[key], MIN_Y),
                world.heightmap(kind),
                "{key}"
            );
        }
        let mut bare = chunk.clone();
        bare.heightmaps.clear();
        let bare_column = build_region_column(&bare).unwrap();
        let bare_world = bare_column.parts().column.chunk();
        for (_, kind) in [
            ("WORLD_SURFACE", HeightmapKind::WorldSurface),
            ("OCEAN_FLOOR", HeightmapKind::OceanFloor),
            ("MOTION_BLOCKING", HeightmapKind::MotionBlocking),
            (
                "MOTION_BLOCKING_NO_LEAVES",
                HeightmapKind::MotionBlockingNoLeaves,
            ),
        ] {
            assert_eq!(bare_world.heightmap(kind), world.heightmap(kind));
        }
    }

    #[test]
    fn world_context_keeps_terrain_and_workers_local() {
        let open = |level: i32| {
            let mut root: serde_json::Value =
                serde_json::from_str(mc_bamboo_data::worldgen::WORLDGEN).unwrap();
            root["noise_settings"]["minecraft:overworld"]["sea_level"] = level.into();
            let tables = Worldgen::from_root(root.as_object().unwrap()).unwrap();
            WorldGenConfig {
                seed: 1234,
                level_type: crate::world_options::LevelType::Normal,
                generation: Some(Arc::new(GenerationContext::new(tables))),
                ..Default::default()
            }
        };
        let a = open(63_i32);
        let b = open(91);
        let sample = |config: &WorldGenConfig| cached_generate_chunk(config, 0, 0).unwrap();
        let first = sample(&a);
        let second = sample(&b);
        assert_ne!(first.blocks, second.blocks);
        assert_eq!((a.sea_level(), b.sea_level()), (63, 91));
        assert_eq!(b.for_dimension(DimId::Nether).sea_level(), 32);
        let old = Arc::downgrade(&first);
        let active = Arc::downgrade(b.generation.as_ref().unwrap());
        std::thread::scope(|scope| {
            scope.spawn(|| {
                assert!(Arc::ptr_eq(&second, &sample(&b)));
                assert!(Arc::ptr_eq(&first, &sample(&a)));
                assert_eq!(first.blocks, generate_chunk(&a, 0, 0).unwrap().blocks);
            });
        });
        drop(first);
        drop(a);
        assert!(old.upgrade().is_none());
        let reopened = open(91);
        assert_eq!(sample(&reopened).blocks, second.blocks);
        assert!(!Arc::ptr_eq(&sample(&reopened), &second));
        drop(b);
        assert!(active.upgrade().is_none());
    }

    /// 命中返回的是同一个 `Arc`（不复制 200 KiB 的方块数组），并且和现算的纯函数
    /// 逐字节相同；两次查表之间清掉缓存后重新算也还是一样（命中与否不改结果）。
    ///
    /// A hit hands back the very same `Arc` (no ~200 KiB copy), byte-identical to
    /// a fresh pure computation; clearing the cache in between changes nothing.
    #[test]
    fn shared_cache_hits_share_arcs_and_match_uncached_terrain() {
        // 会清缓存：和并发测试串行，免得清掉它们正看着的条目。
        // Clears the cache: serialize with the concurrency tests.
        let _test_guard = TEST_CACHE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let cfg = normal(12345);
        clear_terrain_cache();
        let fresh = generate_chunk(&cfg, 3, -2).expect("uncached terrain");
        let first = cached_generate_chunk(&cfg, 3, -2).expect("first cached terrain");
        let second = cached_generate_chunk(&cfg, 3, -2).expect("second cached terrain");
        assert!(
            Arc::ptr_eq(&first, &second),
            "a hit must not clone the chunk"
        );
        assert_eq!(first.blocks, fresh.blocks);
        assert_eq!(first.biomes, fresh.biomes);
        assert_eq!(first.heightmaps, fresh.heightmaps);
        clear_terrain_cache();
        let after_clear = cached_generate_chunk(&cfg, 3, -2).expect("terrain after eviction");
        assert_eq!(after_clear.blocks, fresh.blocks);
        assert_eq!(after_clear.biomes, fresh.biomes);
        assert_eq!(after_clear.heightmaps, fresh.heightmaps);
    }

    /// 几条线程同时问同一批区块：结果全部逐字节相同，且缓存占用不超过字节上限。
    ///
    /// Several threads asking for the same keys: byte-identical results and a
    /// cache that never exceeds its byte limit.
    #[test]
    fn shared_cache_is_bounded_and_order_independent() {
        // 会清缓存：和并发测试串行，免得清掉它们正看着的条目。
        // Clears the cache: serialize with the concurrency tests.
        let _test_guard = TEST_CACHE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let cfg = normal(777);
        clear_terrain_cache();
        let positions: Vec<(i32, i32)> =
            (0..40).flat_map(|x| (0..4).map(move |z| (x, z))).collect();
        let baseline: Vec<GeneratedChunk> = positions
            .iter()
            .take(8)
            .map(|&(x, z)| generate_chunk(&cfg, x, z).expect("baseline"))
            .collect();
        let cfg = std::sync::Arc::new(cfg);
        let positions = std::sync::Arc::new(positions);
        std::thread::scope(|scope| {
            for thread in 0..4 {
                let cfg = Arc::clone(&cfg);
                let positions = Arc::clone(&positions);
                scope.spawn(move || {
                    // 每条线程用不同顺序问同一批，命中 / 淘汰顺序都不同。
                    // Different per-thread order changes hit/eviction order.
                    let mut keys: Vec<usize> = (0..positions.len()).collect();
                    keys.rotate_left(thread * 7);
                    for index in keys {
                        let (x, z) = positions[index];
                        let chunk = cached_generate_chunk(&cfg, x, z).expect("cached terrain");
                        let fresh = generate_chunk(&cfg, x, z).expect("fresh terrain");
                        assert_eq!(chunk.blocks, fresh.blocks);
                        assert_eq!(chunk.biomes, fresh.biomes);
                    }
                });
            }
        });
        for (index, expected) in baseline.iter().enumerate() {
            let (x, z) = positions[index];
            let chunk = cached_generate_chunk(&cfg, x, z).expect("after concurrency");
            assert_eq!(chunk.blocks, expected.blocks);
        }
        let stats = terrain_cache_stats();
        // 160 条散到 16 片，每片热层放得下 14 条，总有几片超出：淘汰下来的进冷层，
        // 上面重查时从冷层解码回来，内容已经和现算的逐格比过。
        // 160 entries spread over 16 shards holding 14 hot ones each, so a few
        // shards overflow: evicted entries go cold and the lookups above decode
        // them back, already compared cell by cell with fresh terrain.
        assert!(
            stats.cold_hits > 0,
            "no lookup was served from the cold tier"
        );
        let limit = crate::worldgen_cache::terrain_byte_limit();
        assert_eq!(stats.byte_limit, limit);
        assert!(
            stats.bytes <= limit,
            "cache holds {} bytes, limit {}",
            stats.bytes,
            limit
        );
        // 峰值允许每条线程比上限多一条：插入后才触发淘汰，一条约 213 KiB，
        // 4 条线程可能同时各在一片里刚插入、还没淘汰。
        // The peak may exceed the limit by one entry (~213 KiB) per thread:
        // eviction runs right after the insertion that crosses the boundary and
        // the 4 threads may each be at that point in a different shard.
        assert!(
            stats.peak_bytes <= limit + 4 * 1024 * 1024,
            "cache peaked at {} bytes, limit {}",
            stats.peak_bytes,
            limit
        );
    }

    /// 测试用：`(x, z)` 不带 Beardifier 的地形在不在缓存里（热层或冷层）。
    /// Test helper: whether plain terrain at `(x, z)` is cached in either tier.
    fn terrain_is_cached(cfg: &WorldGenConfig, x: i32, z: i32) -> bool {
        let key = terrain_cache_key(cfg, x, z, false);
        let shard = terrain_shards()[shard_index(&key)].lock().unwrap();
        shard.entries.contains_key(&key) || shard.cold.contains_key(&key)
    }

    /// 按依赖释放：3×3 个中心的地物都算完、3×3 个区块都完工，这条地形才删；
    /// 少一个使用者就留着。删了以后再查，现算出来的和原来逐格相同。
    ///
    /// Dependency release: terrain goes only once all 3×3 feature runs are
    /// computed and all 3×3 chunks assembled; one missing consumer keeps it.
    /// A later lookup recomputes identical terrain.
    #[test]
    fn terrain_is_released_when_every_consumer_is_done() {
        let _test_guard = TEST_CACHE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let cfg = normal(0x5eed_de9e);
        let (x, z) = (21, -8);
        let first = cached_generate_chunk(&cfg, x, z).unwrap();
        for bit in 0..9 {
            mark_terrain_feature_run(&cfg, x, z, bit);
        }
        for bit in 0..8 {
            mark_terrain_chunk_finished(&cfg, x, z, bit);
        }
        assert!(terrain_is_cached(&cfg, x, z), "one consumer is not done");
        mark_terrain_chunk_finished(&cfg, x, z, 8);
        assert!(!terrain_is_cached(&cfg, x, z), "every consumer is done");
        let again = cached_generate_chunk(&cfg, x, z).unwrap();
        assert!(!Arc::ptr_eq(&first, &again), "recomputed after the release");
        assert_eq!(first.blocks, again.blocks);
        // 重新进缓存的条目从空位图开始，不会被旧的位带走。
        // The re-cached entry starts from an empty bitmap.
        mark_terrain_chunk_finished(&cfg, x, z, 8);
        assert!(terrain_is_cached(&cfg, x, z));
    }

    /// 真实入口：区块完工 + 地物算完的通知按位置落到正确的条目上。
    /// 以 T 为中心的 3×3 全部通知完，T 被删，隔一格的 T+2 还在。
    ///
    /// Real entry points: chunk-finished and feature-run notices reach the right
    /// entries by position. After the whole 3×3 around T, T is gone and T+2 stays.
    #[test]
    fn consumer_notices_release_by_position() {
        let _test_guard = TEST_CACHE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let cfg = normal(0x5eed_de9f);
        let (x, z) = (-30, 17);
        cached_generate_chunk(&cfg, x, z).unwrap();
        cached_generate_chunk(&cfg, x + 2, z).unwrap();
        for dz in -1..=1 {
            for dx in -1..=1 {
                crate::worldgen_cache::feature_run_computed(&cfg, x + dx, z + dz);
                crate::worldgen_cache::chunk_finished(&cfg, ChunkPos::new(x + dx, z + dz));
            }
        }
        assert!(!terrain_is_cached(&cfg, x, z));
        assert!(
            terrain_is_cached(&cfg, x + 2, z),
            "only a third of its consumers"
        );
    }

    /// 空闲释放清空两层但保留计数；之后再查，结果和原来逐格相同。
    /// The idle release empties both tiers but keeps counters; a later lookup
    /// returns identical terrain.
    #[test]
    fn idle_release_empties_the_cache_without_changing_results() {
        let _test_guard = TEST_CACHE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let cfg = normal(0x5eed_1d1e);
        let first = cached_generate_chunk(&cfg, 4, 4).unwrap();
        let misses = terrain_cache_stats().misses;
        release_terrain_cache();
        assert!(!terrain_is_cached(&cfg, 4, 4));
        // 别的测试同时也在往缓存里放东西，所以只看自己的键和只增不减的计数。
        // Other tests insert concurrently, so only this key and the monotonic
        // counter are checked.
        assert!(
            terrain_cache_stats().misses >= misses,
            "counters survive the release"
        );
        let again = cached_generate_chunk(&cfg, 4, 4).unwrap();
        assert_eq!(first.blocks, again.blocks);
        assert_eq!(first.heightmaps, again.heightmaps);
    }

    /// 放久了的热层条目压进冷层，之后才放进来的不动；再查内容逐格相同。
    ///
    /// Entries hot for too long are compacted into the cold tier while newer ones
    /// stay; a later lookup returns identical terrain.
    #[test]
    fn terrain_left_hot_for_long_is_compacted() {
        let _test_guard = TEST_CACHE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let cfg = normal(0x5eed_a6ed);
        let first = cached_generate_chunk(&cfg, 7, -3).unwrap();
        let version = terrain_version(&first);
        let between = Instant::now();
        cached_generate_chunk(&cfg, 90, 90).unwrap();
        compact_terrain_before(between);
        assert!(terrain_is_cold_for_test(&cfg, 7, -3));
        assert!(!terrain_is_cold_for_test(&cfg, 90, 90));
        let again = cached_generate_chunk(&cfg, 7, -3).unwrap();
        assert_eq!(terrain_version(&again), version);
        assert_eq!(first.blocks, again.blocks);
    }

    /// 热层淘汰下来的条目进冷层；再查时解码回热层，内容逐格相同，不算现算。
    /// An entry evicted from the hot tier goes cold; looking it up decodes it
    /// back into the hot tier with identical content and no recomputation.
    #[test]
    fn a_demoted_entry_thaws_to_the_same_terrain() {
        let _test_guard = TEST_CACHE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // 用并发测试的种子，才能数生成闭包真正跑了几次（`TEST_COMPUTATIONS`）。
        // A concurrency-test seed, so real generation runs can be counted.
        let cfg = normal(0x5eed_7777);
        let (x, z) = (909, -909);
        let first = cached_generate_chunk(&cfg, x, z).unwrap();
        let version = terrain_version(&first).expect("cached terrain has a version");
        let computations = TEST_COMPUTATIONS.load(Ordering::Relaxed);
        let key = terrain_cache_key(&cfg, x, z, false);
        let shard_lock = &terrain_shards()[shard_index(&key)];
        let chunk = shard_lock.lock().unwrap().remove_hot(&key).unwrap();
        demote_unlocked(
            shard_lock,
            vec![(key.clone(), chunk)],
            shard_byte_limits().1,
        );
        let before = {
            let shard = shard_lock.lock().unwrap();
            assert!(shard.cold.contains_key(&key) && !shard.entries.contains_key(&key));
            assert!(!shard.inflight.contains_key(&key));
            shard.cold_hits
        };
        let again = cached_generate_chunk(&cfg, x, z).unwrap();
        assert!(!Arc::ptr_eq(&first, &again));
        assert_eq!(
            terrain_version(&again),
            Some(version),
            "a thaw keeps the version"
        );
        assert_eq!(first.blocks, again.blocks);
        assert_eq!(first.biomes, again.biomes);
        assert_eq!(first.heightmaps, again.heightmaps);
        assert_eq!(first.post_processing, again.post_processing);
        let mut shard = terrain_shards()[shard_index(&key)].lock().unwrap();
        assert!(shard.entries.contains_key(&key) && !shard.cold.contains_key(&key));
        assert!(shard.cold_hits > before);
        assert_eq!(
            TEST_COMPUTATIONS.load(Ordering::Relaxed),
            computations,
            "a thaw must not regenerate"
        );
        // 解码回来的条目留着压缩副本，热层字节数把它算上；拿走条目时一并交回。
        // The thawed entry keeps its compacted copy, counted in the hot bytes, and
        // hands it back when the entry is taken out.
        let kept_bytes = shard
            .thawed
            .get(&key)
            .map(CompactTerrain::heap_bytes)
            .expect("a thawed entry keeps its compacted copy");
        let hot_bytes = shard.bytes;
        let (chunk, kept) = shard.remove_hot(&key).unwrap();
        assert_eq!(
            hot_bytes - shard.bytes,
            generated_chunk_heap_bytes(&chunk) + kept_bytes
        );
        assert!(kept.is_some() && !shard.thawed.contains_key(&key));
        drop(shard);
        // 再淘汰一次用的是留着的那份；再查到的还是同一份地形，仍然不现算。
        // The next demotion uses the kept copy; the lookup after it still returns
        // the same terrain without regenerating.
        demote_unlocked(
            shard_lock,
            vec![(key.clone(), (chunk, kept))],
            shard_byte_limits().1,
        );
        assert!(shard_lock.lock().unwrap().cold.contains_key(&key));
        let third = cached_generate_chunk(&cfg, x, z).unwrap();
        assert_eq!(terrain_version(&third), Some(version));
        assert_eq!(first.blocks, third.blocks);
        assert_eq!(first.biomes, third.biomes);
        assert_eq!(first.heightmaps, third.heightmaps);
        assert_eq!(first.post_processing, third.post_processing);
        assert_eq!(
            TEST_COMPUTATIONS.load(Ordering::Relaxed),
            computations,
            "a second thaw must not regenerate"
        );
    }

    /// 整条删掉以后重算出来的是新版本，旧快照还是旧版本；不是缓存交出的地形没有版本号。
    /// Terrain recomputed after its entry was dropped takes a new version while
    /// the old snapshot keeps its own; terrain the cache did not hand out has none.
    #[test]
    fn a_recomputed_entry_takes_a_new_version() {
        let _test_guard = TEST_CACHE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let cfg = normal(0x5eed_7777);
        let (x, z) = (911, -911);
        let first = cached_generate_chunk(&cfg, x, z).unwrap();
        let version = terrain_version(&first).expect("cached terrain has a version");
        let key = terrain_cache_key(&cfg, x, z, false);
        let removed = terrain_shards()[shard_index(&key)]
            .lock()
            .unwrap()
            .remove_entry(&key);
        assert!(removed.is_some());
        drop(removed);
        let again = cached_generate_chunk(&cfg, x, z).unwrap();
        assert_ne!(terrain_version(&again), Some(version));
        assert!(terrain_version(&again).is_some());
        assert_eq!(terrain_version(&first), Some(version));
        let outside = Arc::new((*first).clone());
        assert_eq!(terrain_version(&outside), None);
    }

    /// 锁外压缩期间这个键又被查过（回到热层或正在算），冷层就不收那份，
    /// 一个键不会同时在两层。
    /// If the key was looked up again while it was compacted outside the lock
    /// (back in the hot tier or being computed), the cold tier does not take
    /// that copy, so a key is never in both tiers.
    #[test]
    fn a_key_looked_up_again_is_not_stored_cold() {
        let cfg = WorldGenConfig::default();
        let key = terrain_cache_key(&cfg, 0, 0, false);
        let chunk = Arc::new(generate_chunk(&cfg, 0, 0).unwrap());
        let mut shard = TerrainShard::default();
        shard.entries.insert(key.clone(), Arc::clone(&chunk));
        shard.insert_cold(key.clone(), 1, CompactTerrain::encode(&chunk), usize::MAX);
        assert!(shard.cold.is_empty() && shard.cold_bytes == 0);
        shard.entries.clear();
        shard
            .inflight
            .insert(key.clone(), Arc::new(OnceLock::new()));
        shard.insert_cold(key.clone(), 1, CompactTerrain::encode(&chunk), usize::MAX);
        assert!(shard.cold.is_empty() && shard.cold_bytes == 0);
        shard.inflight.clear();
        shard.insert_cold(key.clone(), 1, CompactTerrain::encode(&chunk), usize::MAX);
        assert!(shard.cold.contains_key(&key) && shard.cold_bytes > 0);
        // 把全局字节计数还回去，别的测试看的峰值不受影响。
        // Give the global byte count back so other tests' peaks are unaffected.
        shard.remove_cold(&key);
    }

    #[test]
    fn cold_order_discards_old_incarnations_of_the_same_key() {
        let cfg = WorldGenConfig::default();
        let key = terrain_cache_key(&cfg, 0, 0, false);
        let chunk = generate_chunk(&cfg, 0, 0).unwrap();
        let mut shard = TerrainShard::default();
        shard.cold.insert(
            key.clone(),
            ColdTerrain {
                stamp: 70,
                version: 1,
                compact: CompactTerrain::encode(&chunk),
            },
        );
        shard
            .cold_order
            .extend((0..=70).map(|stamp| (key.clone(), stamp)));
        shard.compact_cold_order();
        assert_eq!(shard.cold_order.len(), 1);
        assert_eq!(shard.cold_order[0], (key, 70));
    }

    #[test]
    fn flat_chunk_matches_the_official_default_preset() {
        let cfg = WorldGenConfig::default();
        let chunk = flat_chunk(&cfg);
        assert_eq!(chunk.blocks.len(), WORLD_HEIGHT as usize);
        assert_eq!(
            chunk.blocks[0]
                .iter()
                .filter(|&&s| s == state_cell(blocks::BEDROCK))
                .count(),
            256
        );
        assert_eq!(
            chunk.blocks[1]
                .iter()
                .filter(|&&s| s == state_cell(blocks::DIRT))
                .count(),
            256
        );
        assert_eq!(
            chunk.blocks[2]
                .iter()
                .filter(|&&s| s == state_cell(blocks::DIRT))
                .count(),
            256
        );
        assert_eq!(
            chunk.blocks[3]
                .iter()
                .filter(|&&s| s == state_cell(blocks::GRASS_BLOCK))
                .count(),
            256
        );
        assert_eq!(chunk.blocks[4][0], state_cell(blocks::AIR));
        for section in &chunk.biomes {
            assert_eq!(section.len(), 64);
            assert!(
                section
                    .iter()
                    .all(|&b| b == registries::biome::PLAINS as u32)
            );
        }
    }

    #[test]
    fn flat_assembles_into_a_readable_column() {
        let cfg = WorldGenConfig::default();
        let chunk = generate_chunk(&cfg, 3, -2).unwrap();
        let column = build_region_column(&chunk).unwrap();
        let world = column.parts().column.chunk();
        assert_eq!(world.block(0, MIN_Y, 0), blocks::BEDROCK);
        assert_eq!(world.block(5, -62, 5), blocks::DIRT);
        assert_eq!(world.block(15, -61, 15), blocks::GRASS_BLOCK);
        assert_eq!(world.block(0, -60, 0), blocks::AIR);
        // 群系经 `biome_at` 读回还是 plains（下标映射正确）。
        // Biomes read back through `biome_at` are still plains (index mapping correct).
        let quart = world.biome_at(0, MIN_Y, 0);
        assert_eq!(quart, registries::biome::PLAINS as u32);
    }

    /// 回归：种子 0、区块 (644792,109695) 是恶地和沙漠的交界。官方 `buildTerrain`
    /// 的地表阶段读相邻区块里 `BIOMES` 阶段成批填好的 quart 群系格；如果改回单点
    /// 气候采样，这一列的气候参数落在 R 树最近邻的临界点上，会选到砂岩而不是陶瓦，
    /// 出现 33 处不一致（`gen-world --seeds 1 --chunk 644792 109695`）。
    ///
    /// 断言用官方给出的几个已知格子：y 66–74 的 x 12–15、z 8–12 是砂岩或沙子，
    /// 不是各色陶瓦。这样即使生成器整体退化也能定位到「真实路径没生效」。
    ///
    /// Regression: seed 0 chunk (644792,109695) sits on a badlands/desert boundary.
    /// Vanilla's `buildTerrain` surface pass reads the quart biome cells the `BIOMES`
    /// stage wrote into the neighbouring chunks. Sampling the climate per point
    /// instead lands on an R-tree nearest-neighbour tie in this column and picks
    /// sandstone instead of terracotta, giving 33 mismatches in
    /// `gen-world --seeds 1 --chunk 644792 109695`.
    #[test]
    fn badlands_desert_boundary_uses_stored_quart_biomes() {
        let cfg = normal(0);
        let chunk = generate_chunk(&cfg, 644_792, 109_695).unwrap();
        let sandstone = mc_bamboo_data::block_by_name("minecraft:sandstone")
            .expect("有砂岩")
            .default_state;
        let sand = mc_bamboo_data::block_by_name("minecraft:sand")
            .expect("有沙子")
            .default_state;
        // 这几格在修复前是各色陶瓦（13211/13212/13215/13219/13223/14759），
        // 官方是砂岩或沙子。只断言「不是陶瓦、是砂岩或沙子」。
        let terracotta: Vec<u32> = [
            "minecraft:terracotta",
            "minecraft:orange_terracotta",
            "minecraft:yellow_terracotta",
            "minecraft:brown_terracotta",
            "minecraft:white_terracotta",
            "minecraft:light_gray_terracotta",
            "minecraft:red_terracotta",
        ]
        .iter()
        .filter_map(|name| mc_bamboo_data::block_by_name(name).map(|b| b.default_state))
        .collect();
        for (y, x, z) in [
            (66, 12, 12),
            (66, 13, 12),
            (67, 13, 12),
            (68, 13, 10),
            (69, 14, 11),
            (72, 13, 8),
            (73, 13, 9),
            (74, 13, 10),
            (75, 13, 8),
            (77, 15, 11),
            (79, 15, 11),
        ] {
            let state = u32::from(chunk.blocks[(y - MIN_Y) as usize][x * WIDTH + z]);
            assert!(
                state == sandstone || state == sand,
                "({x},{y},{z}) should be sandstone or sand, got state {state}"
            );
            assert!(
                !terracotta.contains(&state),
                "({x},{y},{z}) must not be terracotta"
            );
        }
    }

    #[test]
    fn normal_generation_is_deterministic_and_nonempty() {
        let cfg = normal(12345);
        let a = generate_chunk(&cfg, 5, 7).unwrap();
        let b = generate_chunk(&cfg, 5, 7).unwrap();
        assert_eq!(a.blocks, b.blocks);
        assert_eq!(a.biomes, b.biomes);
        // 地表附近有非空气方块，且群系不止一个值（有噪声地形）。
        // Non-air blocks near the surface and more than one biome (real terrain).
        assert!(
            a.blocks
                .iter()
                .flatten()
                .any(|&s| s != state_cell(blocks::AIR))
        );
        let distinct: std::collections::HashSet<u32> = a.biomes.iter().flatten().copied().collect();
        assert!(
            distinct.len() > 1,
            "normal world should have several biomes"
        );
        let column = build_region_column(&a).unwrap();
        assert!(!column.parts().column.chunk().sections().is_empty());
    }

    #[test]
    fn large_biomes_and_amplified_are_supported() {
        for level in [LevelType::LargeBiomes, LevelType::Amplified] {
            let cfg = WorldGenConfig {
                seed: 42,
                level_type: level,
                ..WorldGenConfig::default()
            };
            let chunk = generate_chunk(&cfg, 0, 0).unwrap();
            assert!(
                chunk
                    .blocks
                    .iter()
                    .flatten()
                    .any(|&s| s != state_cell(blocks::AIR))
            );
        }
    }

    #[test]
    fn section_palettes_round_trip_the_block_states() {
        // 造一个三种方块交错的层，确认下标映射 `y*256 + z*16 + x` 没写反。
        // Interleave three block states to confirm the `y*256 + z*16 + x` mapping.
        let cfg = WorldGenConfig::default();
        let mut chunk = flat_chunk(&cfg);
        for x in 0..WIDTH {
            for z in 0..WIDTH {
                chunk.blocks[10][x * WIDTH + z] = state_cell(if (x + z) % 3 == 0 {
                    blocks::STONE
                } else if (x + z) % 3 == 1 {
                    blocks::DIRT
                } else {
                    blocks::AIR
                });
            }
        }
        let column = build_region_column(&chunk).unwrap();
        let world = column.parts().column.chunk();
        for x in 0..WIDTH {
            for z in 0..WIDTH {
                let expected = if (x + z) % 3 == 0 {
                    blocks::STONE
                } else if (x + z) % 3 == 1 {
                    blocks::DIRT
                } else {
                    blocks::AIR
                };
                assert_eq!(world.block(x, MIN_Y + 10, z), expected, "at ({x}, 10, {z})");
            }
        }
    }
}
