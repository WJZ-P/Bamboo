//! 把 `ChunkStatus.FEATURES` 接进 Director 的 `Staged` 流水线。
//!
//! 官方这一步是 `ChunkGenerator.applyBiomeDecoration`：读中心和半径 1 的 8 个
//! 邻居（3×3）的 CARVERS 方块，写中心、也会写到邻居里。`mc_bamboo_worldgen::feature`
//! 的 [`Generator::features`] 是这段的纯函数；这里负责在游戏侧拼出 3×3 视图、
//! 调它（每个中心整个进程只跑一次，结果进全进程缓存），把本区块完工要的写增量
//! （自己的地物 + 8 个邻居溢进来的）交回世界线程。
//!
//! 世界线程把每个区块的半成品存成不可变 [`Arc<GeneratedChunk>`]：发出任务后这些
//! `Arc` 不再被改，合并增量时通过 `Arc::make_mut` 写时复制出新的 `Arc`（设计稿
//! 5.3.1、`worldgen-features-plan.md` 3.2）。计算池只读这些快照、不碰世界状态。
//!
//! Wire `ChunkStatus.FEATURES` into the Director's `Staged` pipeline. Vanilla's
//! `ChunkGenerator.applyBiomeDecoration` reads a 3×3 of CARVERS chunks and
//! writes the center plus neighbor overflow. `mc_bamboo_worldgen::feature`'s
//! `Generator::features` is the pure function; this module assembles the 3×3
//! view, calls it (once per center per process, cached), and returns the writes
//! this chunk needs (its own features + the 8 neighbors' overflow).
//! The world thread keeps each chunk's half-built column as an immutable
//! `Arc<GeneratedChunk>` and merges deltas copy-on-write via `Arc::make_mut`.

use std::{
    borrow::Cow,
    collections::HashMap,
    sync::{Arc, OnceLock},
};

use mc_bamboo_core::ChunkPos;
use mc_bamboo_nbt::Tag;
use mc_bamboo_world::light::generate::GeneratedLight;
use mc_bamboo_worldgen::{
    feature::{
        CENTER, ChunkBlocks, ChunkLayers, DECORATION_STEPS, FeatureChunks, FeatureResult,
        Heightmaps,
        ticks::{GeneratedTick, dedup_ticks},
        world::prime_heightmaps,
    },
    structure::{
        place_step::{StartInput, StartPieces as PlacePieces, StepStructure, StructurePlacement},
        processor::ProcessorLists,
    },
};

use crate::{
    region::RegionColumn,
    world_options::WorldGenConfig,
    worldgen::{
        GeneratedBlockEntity, GeneratedChunk, build_region_column_in, cached_beardified_chunk,
        cached_generate_chunk, with_generator,
    },
    worldgen_finalize::GenerationTime,
    worldgen_profile::{
        BUILD_VIEW_CALLS, BUILD_VIEW_CELLS, BUILD_VIEW_NS, BUILD_VIEW_TERRAIN_MISSES,
        FEATURE_RUN_CALLS, FEATURE_RUN_HITS, FEATURE_RUN_MISSES, FEATURES_CALLS, FEATURES_NS,
        RUN_FEATURES_CALLS, RUN_FEATURES_NS, SNAPSHOT_NONE, SNAPSHOT_SOME, TERRAIN_CALLS,
        TERRAIN_HITS, TERRAIN_LOOKUPS, TERRAIN_MISSES, TERRAIN_NS,
    },
};

/// 一次 `setBlock` 写增量：世界坐标 `(x, y, z, 状态 ID)`。
///
/// One feature `setBlock` write in world coordinates `(x, y, z, state id)`.
pub(crate) type BlockDelta = (i32, i32, i32, u32);

/// 一条 `PostProcessing` 标记的世界坐标 `(x, y, z)`。
/// The world position `(x, y, z)` of one `PostProcessing` mark.
pub type MarkPos = (i32, i32, i32);

/// 一个来源中心写进目标区块的全部地物写。`slot` 是来源中心相对目标区块的
/// 3×3 下标 `(dz+1)*3+(dx+1)`；中心自己是 4，其余按 `slot` 升序后到。
/// 只有 `features` 阶段产生这些写，完工时 `assemble_feature_column` 按 `slot`
/// 的先后合，同一格由先写的那个中心定下最终状态。
///
/// All feature writes from one source center into a target chunk. `slot` is the
/// source center's 3×3 index `(dz+1)*3+(dx+1)` relative to the target: 4 for the
/// target itself, then neighbors in ascending slot order. Only the `features`
/// stage produces these; `assemble_feature_column` merges by `slot` order, so
/// the first writer of a cell determines its final state.
#[derive(Debug, Clone, PartialEq)]
pub struct FeatureWrites {
    /// 来源中心的 3×3 下标；`assemble_feature_column` 按它升序排先后。
    /// The source center's 3×3 index; assembly orders writers by it.
    pub slot: u8,
    /// 这一中心的写增量（同一格最多一条，见 `feature::world::last_writes`）。
    /// The center's writes (at most one per cell, see `feature::world::last_writes`).
    pub deltas: Vec<BlockDelta>,
    /// 这一中心跑 `features` 时新记进目标区块的 `PostProcessing` 世界坐标，按
    /// `markPosForPostProcessing` 的调用顺序、保留重复；不含输入地形已带的标记。
    /// 官方 `WorldGenRegion.markPosForPostProcessing` 把标记记进坐标所属的区块，
    /// 所以邻居中心也会往目标区块里加。
    ///
    /// `PostProcessing` positions this center newly marked inside the target
    /// chunk during `features`, in `markPosForPostProcessing` call order with
    /// duplicates kept; marks already carried by the input terrain are excluded.
    /// Vanilla records a mark in the chunk owning the position, so neighbor
    /// centers add to the target too.
    pub marks: Vec<MarkPos>,
    /// 这一中心跑 `features` 时在目标区块里写下的方块实体（同一格最后一份）。
    /// 组装时跟着赢得该格方块的来源走，见 [`merge_feature_writes`]。
    ///
    /// Block entities this center wrote inside the target chunk during
    /// `features` (last one per cell). Assembly keeps the one from the source
    /// that won the cell's block, see [`merge_feature_writes`].
    pub block_entities: Vec<GeneratedBlockEntity>,
    /// 这一中心跑 `features` 时结构件放进目标区块的实体（远古守卫者等）。
    /// 组装时按来源中心的固定先后追加，见 [`merge_feature_writes`]。
    ///
    /// Entities structure pieces placed inside the target chunk during
    /// `features` (elder guardians and the like). Assembly appends them in
    /// fixed source-center order, see [`merge_feature_writes`].
    pub entities: Vec<mc_bamboo_worldgen::feature::GeneratedEntity>,
    /// 下界、末地这一中心放进目标区块的其余实体（末影水晶、物品展示框、模板生物），
    /// 已写成官方实体条目。组装时同样按来源先后追加。主世界恒为空。
    ///
    /// The nether's / end's other entities this center put inside the target
    /// (end crystals, item frames, template mobs) as vanilla entries; appended
    /// in source order at assembly. Always empty in the overworld.
    pub entity_tags: Vec<Tag>,
    /// 这一中心给目标区块排下的计划刻，按先后。组装时按来源先后追加，每格每种留先到的一条。
    ///
    /// Ticks this center scheduled inside the target, in call order; appended in source
    /// order at assembly, keeping the first per position and kind.
    pub ticks: Vec<GeneratedTick>,
}

fn feature_source_order(slot: u8) -> (bool, u8) {
    (slot != CENTER as u8, slot)
}

/// 按中心的固定先后合并一组写：中心自己（`CENTER`）最先，其余 8 个来源按
/// `slot` 升序，即 `(dz,dx)` 升序；同一格取最先写下的那条状态。
///
/// 游戏完工组装和 `feature-merge` 的 `isolated` 比法都调这里，保证两边合成规则
/// 只有一份。各来源之间的先后只由 `slot` 决定，与分组传入顺序无关；同一来源对
/// 同一格写了多次时，以它最后写下的那条为该中心的最终状态（真实数据里每个来源
/// 每格最多一条，见 `feature::world::last_writes`）。越界的 y 由 `apply_deltas`
/// 忽略。
///
/// Merge writes by fixed source order: the target itself (`CENTER`) first, then
/// the eight neighbors in ascending slot / `(dz,dx)` order; the first write to a
/// cell wins. Both assembly and the `isolated` oracle comparison call this, so
/// the rule lives in one place. The order between sources depends only on `slot`,
/// not on group order; repeated writes to a cell from one source resolve to its
/// last write (real data has at most one per source per cell, see
/// `feature::world::last_writes`). Out-of-range y values are ignored by
/// `apply_deltas`.
///
/// `PostProcessing` 也在这里合：`chunk.post_processing`（地形标记，或读盘恢复的表）
/// 保持在前，各来源的 `marks` 按同一个固定先后追加，组内保持调用顺序、保留重复。
/// 官方跨中心的先后取决于调度，本身不确定；这里取约定顺序，每段的多重集合与
/// 官方相同。
///
/// `PostProcessing` is merged here too: `chunk.post_processing` (terrain marks, or
/// the table restored from disk) stays first and each source's `marks` are
/// appended in the same fixed order, keeping call order and duplicates. Vanilla's
/// cross-center order depends on scheduling; this is the agreed order, with each
/// section's multiset equal to vanilla's.
pub fn merge_feature_writes(
    chunk: &mut GeneratedChunk,
    groups: impl IntoIterator<Item = FeatureWrites>,
) {
    let _scope = mc_bamboo_core::scope_profile::scope("assemble.merge_writes");
    // 稳定排序：同一来源的多组保持传入先后。
    // A stable sort keeps several groups of one source in the order they came.
    let mut groups: Vec<FeatureWrites> = groups.into_iter().collect();
    groups.sort_by_key(|group| feature_source_order(group.slot));
    // 从优先级最低的来源往前覆盖，先写的来源最后落下；同一来源内按先后落，最后一写留下。
    // 不需要按格查重。
    // Apply sources from the lowest priority up so the first writer lands last; within one
    // source writes land in order and its last one stays. No per-cell lookup is needed.
    for source in groups.chunk_by(|a, b| a.slot == b.slot).rev() {
        for group in source {
            apply_deltas(chunk, &group.deltas);
        }
    }
    merge_block_entities(chunk, &mut groups);
    // 后处理标记和结构实体按来源先后追加，组内保持调用顺序。
    // Post-processing marks and structure entities are appended in source order with call
    // order preserved inside each source.
    for group in groups {
        chunk.post_processing.extend(group.marks);
        chunk.entities.extend(group.entities);
        chunk.entity_tags.extend(group.entity_tags);
        chunk.ticks.extend(group.ticks);
    }
    dedup_ticks(&mut chunk.ticks);
}

/// 方块实体跟着赢得这一格方块的来源走：官方共享 `ProtoChunk` 里后写的方块先丢掉旧方块
/// 实体，赢家的写也带走它自己的方块实体。没有任何来源改过方块的格子，取先后顺序里第一个
/// 写了方块实体的来源。`groups` 已按来源先后排好。
///
/// A block entity follows the source that won the cell's block: in vanilla's shared
/// `ProtoChunk` a later block write drops the old block entity. Cells no source changed take
/// the first source, in order, that wrote one. `groups` is already in source order.
fn merge_block_entities(chunk: &mut GeneratedChunk, groups: &mut [FeatureWrites]) {
    if groups.iter().all(|group| group.block_entities.is_empty()) {
        return;
    }
    let height = chunk.level_height();
    let mut placed: std::collections::BTreeMap<(i32, i32, i32), Tag> = Default::default();
    let mut wanted: std::collections::BTreeMap<(i32, i32, i32), Option<u8>> = groups
        .iter()
        .flat_map(|group| group.block_entities.iter().map(|(at, _)| (*at, None)))
        .collect();
    // 写很多、方块实体很少：先用列位图筛掉不相干的写。
    // Writes are many and block entities few: a column bitmap rejects unrelated writes.
    let mut columns = [0_u16; 16];
    for &(x, _, z) in wanted.keys() {
        columns[(x & 15) as usize] |= 1 << (z & 15);
    }
    for group in groups.iter() {
        for &(x, y, z, _) in &group.deltas {
            if columns[(x & 15) as usize] & (1 << (z & 15)) != 0
                && height.contains(y)
                && let Some(winner) = wanted.get_mut(&(x, y, z))
            {
                winner.get_or_insert(group.slot);
            }
        }
    }
    for source in groups.chunk_by_mut(|a, b| a.slot == b.slot) {
        let slot = source[0].slot;
        // 同一来源对同一格的多份留最后一份。 / One source's last entry for a cell stays.
        let mut own: std::collections::BTreeMap<(i32, i32, i32), Tag> = Default::default();
        for group in source {
            own.extend(std::mem::take(&mut group.block_entities));
        }
        for (at, tag) in own {
            if wanted[&at].is_none_or(|winner| winner == slot) {
                placed.entry(at).or_insert(tag);
            }
        }
    }
    chunk
        .block_entities
        .retain(|(at, _)| !placed.contains_key(at));
    chunk.block_entities.extend(placed);
}

/// 一个生成阶段的产物。
///
/// Output of one generation stage.
pub(crate) struct GenerateOutput {
    /// 中心推进到这一阶段后的盒子。
    pub(crate) column: Box<RegionColumn>,
    /// `terrain` 阶段的 CARVERS 纯数据，供世界线程的邻居快照缓存用。
    /// 与全进程地形缓存共用同一个 `Arc`，回执搬回世界线程时不深拷贝。
    /// Clean CARVERS data from the `terrain` stage, for the world-thread
    /// neighbor snapshot cache; shares the global cache's `Arc` without a copy.
    pub(crate) terrain: Option<Arc<GeneratedChunk>>,
    /// 给邻居（和中心自身）的地物写，按目标区块坐标分组，组内按来源中心分组。
    /// Feature writes grouped by target chunk and, inside, by source center.
    pub(crate) deltas: Vec<(ChunkPos, Vec<FeatureWrites>)>,
    /// `light` 阶段算出的生成期光照（中心柱的天空光 + 方块光）。`None` 表示
    /// 这一阶段不算光；世界线程在完工组装时装进交付盒子。
    /// Generation-time light for the center column from the `light` stage (sky +
    /// block layers). `None` means this stage computes no light; the world
    /// thread installs it into the delivered column at final assembly.
    pub(crate) light: Option<GeneratedLight>,
    /// `structure_references` 阶段算好的 `structures` 顶层标签（`starts` + `References`）。
    /// 世界线程在完工组装时把它装进交付盒子，下一次写盘原样带回。
    /// The `structures` tag from `structure_references` (starts + References);
    /// the world thread installs it into the delivered column at assembly.
    pub(crate) structures: Option<Tag>,
}

impl GenerateOutput {
    /// 没有增量、没有快照、没有光照的阶段（透传）。
    /// A pass-through stage: no snapshot, no deltas, no light.
    fn passthrough(column: Box<RegionColumn>) -> Self {
        Self {
            column,
            terrain: None,
            deltas: Vec::new(),
            light: None,
            structures: None,
        }
    }
}

/// 邻居只读视图：目标是哪些区块、各自不可变的 CARVERS 快照。
/// `None` 表示世界线程还没有这个位置的快照，计算线程用纯函数现算 —— 现算的
/// 必须和 `terrain` 阶段交回的快照是同一份（带本格 Beardifier），否则有没有
/// 快照（调度先后）会改变结果。
///
/// Read-only neighbor view: target positions and their immutable CARVERS
/// snapshots; `None` means the compute thread regenerates it purely, and the
/// regenerated cell must equal the `terrain` stage snapshot (with the cell's
/// Beardifier), otherwise snapshot presence (scheduling) changes the result.
pub(crate) type SnapshotView<'a> = &'a [(ChunkPos, Option<Arc<GeneratedChunk>>)];

/// `ChunkGenerator.applyBiomeDecoration`，纯函数：只依赖配置、坐标和 3×3 视图。视图只读，
/// 地物写到的层才复制。返回结果和中心自己的写（见 [`center_writes`]），结果里的 `blocks`
/// 留空。
///
/// `ChunkGenerator.applyBiomeDecoration` as a pure function of config, position and the 3×3
/// view. The view is read-only and only layers features write are copied. Returns the result
/// with empty `blocks`, plus the center's own writes (see [`center_writes`]).
pub(crate) fn run_features(
    config: &WorldGenConfig,
    cx: i32,
    cz: i32,
    view: &[Arc<GeneratedChunk>; 9],
) -> Result<(FeatureResult, Vec<BlockDelta>), String> {
    let _profile_timer = crate::worldgen_profile::timer(&RUN_FEATURES_NS);
    crate::worldgen_profile::count(&RUN_FEATURES_CALLS);
    let steps = (1 << DECORATION_STEPS) - 1;
    run_features_filtered(config, cx, cz, view, None, steps, None, |layers| {
        let _scope = mc_bamboo_core::scope_profile::scope("features.center_writes");
        center_writes(cx, cz, &view[CENTER], &layers[CENTER])
    })
    .map(|(result, _, own)| (result, own))
}

/// 处理器列表与生成表同时冻结，每个世界只解析一次。
/// Parse processor lists once per frozen set of generation tables.
pub(crate) fn processor_lists(config: &WorldGenConfig) -> Result<&ProcessorLists, String> {
    static LISTS: OnceLock<Result<ProcessorLists, String>> = OnceLock::new();
    config
        .generation
        .as_ref()
        .map_or(&LISTS, |world| &world.features.processors)
        .get_or_init(|| {
            let worldgen = config.worldgen()?;
            let raw = worldgen
                .raw()
                .get("processor_list")
                .ok_or("missing processor_list")?;
            ProcessorLists::parse(raw)
        })
        .as_ref()
        .map_err(Clone::clone)
}

/// 每块地形刚到 CARVERS 时的高度图（地物视图的起点），按地形快照共享。
static PRIMED_HEIGHTS: crate::worldgen_side_cache::TerrainSideCache<Heightmaps> =
    crate::worldgen_side_cache::TerrainSideCache::new(256);

// CARVERS 快照已从最终方块算过六张图。地形按 x+16*z 存首个空位，地物按
// 16*x+z 存地面。手工构造的视图可能缺图，仍从方块重算。
// CARVERS already computed all six maps. Convert first-free heights in x+16*z
// order to ground heights in 16*x+z order. Synthetic views can omit the maps.
fn terrain_heights(terrain: &GeneratedChunk) -> Option<Heightmaps> {
    let read = |name| {
        let map: &[i32; 256] = terrain.heightmaps.get(name)?.as_slice().try_into().ok()?;
        Some(std::array::from_fn(|i| map[(i % 16) * 16 + i / 16] - 1))
    };
    Some(Heightmaps {
        world_surface_wg: read("WORLD_SURFACE_WG")?,
        world_surface: read("WORLD_SURFACE")?,
        ocean_floor_wg: read("OCEAN_FLOOR_WG")?,
        ocean_floor: read("OCEAN_FLOOR")?,
        motion_blocking: read("MOTION_BLOCKING")?,
        motion_blocking_no_leaves: read("MOTION_BLOCKING_NO_LEAVES")?,
    })
}

fn primed_heights(
    config: &WorldGenConfig,
    x: i32,
    z: i32,
    terrain: &Arc<GeneratedChunk>,
) -> Result<Arc<Heightmaps>, String> {
    let level = config.level_height();
    let prime = || prime_heightmaps(&terrain.blocks, level.min_y(), level.height());
    if mc_bamboo_worldgen::perf::heightmap_break().is_some() {
        return Ok(Arc::new(prime()));
    }
    let cache = config
        .generation
        .as_ref()
        .map_or(&PRIMED_HEIGHTS, |world| &world.features.heights);
    cache.get_or_compute(config, x, z, terrain, || {
        Ok(terrain_heights(terrain).unwrap_or_else(prime))
    })
}

// 地物只读取群系并集和按高度夹取的格子。顶段每个水平位置的四层全等于下段
// 顶层时，复用下段顶层既保留首次出现顺序，也保留所有高度的查询结果。
// Decoration only collects distinct biomes and clamps quart reads. A top section
// repeating the layer below adds no new biome and can reuse that layer for all reads.
fn feature_biomes(mut sections: &[Vec<u32>]) -> Vec<Vec<u32>> {
    while let [.., below, top] = sections {
        if below.len() != 64
            || top.len() != 64
            || !(0..4).all(|x| {
                let start = x * 16;
                let row = &below[start + 12..start + 16];
                (0..4).all(|y| top[start + 4 * y..start + 4 * y + 4] == *row)
            })
        {
            break;
        }
        sections = &sections[..sections.len() - 1];
    }
    sections.to_vec()
}

/// [`run_features`] 加一个地物白名单；游戏里恒为 `None`，只有对拍工具会传。`read` 从跑完的
/// 9 份方块视图里取调用方要的东西，结果里的 `blocks` 留空。
///
/// [`run_features`] with a feature allow list; the game always passes `None`,
/// only the oracle tool narrows it. `read` takes what the caller needs out of the nine
/// finished block views; the result's own `blocks` stay empty.
#[allow(clippy::too_many_arguments)]
fn run_features_filtered<T>(
    config: &WorldGenConfig,
    cx: i32,
    cz: i32,
    view: &[Arc<GeneratedChunk>; 9],
    allowed_kinds: Option<&[String]>,
    steps_mask: i32,
    skip_structure: Option<&str>,
    read: impl FnOnce(&[ChunkLayers<'_>; 9]) -> T,
) -> Result<
    (
        FeatureResult,
        Option<mc_bamboo_worldgen::structure::place_step::PlaceStats>,
        T,
    ),
    String,
> {
    // 世界生成读内置标签（不管是哪条线程、替哪个世界来算）：结果进的是进程里各个世界共用
    // 的缓存，键里没有世界也没有标签的代。
    // World generation reads the built-in tags, whichever thread computes it and for
    // whichever world: the results go into caches shared by every world of the process and
    // keyed by neither world nor tag generation.
    let _built_in = mc_bamboo_data::world_data::bind_built_in();
    let _scope = mc_bamboo_core::scope_profile::scope("features.setup");
    if !config.is_flat() {
        crate::worldgen_structures::reset_generator_biome_state(config)?;
    }
    let level = config.level_height();
    let clone_scope = mc_bamboo_core::scope_profile::scope("features.clone_view");
    let biomes: [Vec<Vec<u32>>; 9] = view.each_ref().map(|chunk| feature_biomes(&chunk.biomes));
    let post_processing: [Vec<(i32, i32, i32)>; 9] =
        view.each_ref().map(|chunk| chunk.post_processing.clone());
    drop(clone_scope);
    let heights_scope = mc_bamboo_core::scope_profile::scope("features.prime_heightmaps");
    let mut heights = [Heightmaps::new(level.min_y()); 9];
    for (index, chunk) in view.iter().enumerate() {
        let (x, z) = (cx + index as i32 % 3 - 1, cz + index as i32 / 3 - 1);
        heights[index] = *primed_heights(config, x, z, chunk)?;
    }
    drop(heights_scope);
    let input = FeatureChunks {
        center_x: cx,
        center_z: cz,
        min_y: level.min_y(),
        height: level.height(),
        // 方块直接从共享视图读，见 `Generator::decorate`。
        // Blocks are read from the shared view, see `Generator::decorate`.
        blocks: Default::default(),
        biomes,
        heights,
        post_processing,
    };
    // `applyBiomeDecoration` 的结构分支：按中心区块的 `References` 反查每个起点，
    // 按 `structure.step()` 分组；`generate-structures=false` 时整段跳过。
    // Vanilla's structure branch: resolve the starts referenced by the center,
    // group by `structure.step()`; skipped when `generate-structures=false`.
    let references = if config.generate_structures {
        crate::worldgen_structures::structure_references_stage(config, cx, cz)?
    } else {
        Default::default()
    };
    let mut by_name = std::collections::BTreeMap::<&str, Vec<StartInput>>::new();
    if config.generate_structures {
        for (structure, keys) in &references {
            let Some(type_id) = crate::worldgen_structures::structure_type(config, structure)
            else {
                continue;
            };
            for &packed in keys {
                let (sx, sz) = crate::worldgen_structures::unpack_chunk_pos(packed);
                let rich = crate::worldgen_structures::structure_starts(config, sx, sz)?;
                if rich.get(structure).is_none() {
                    continue;
                }
                by_name.entry(structure).or_default().push(StartInput {
                    structure: structure.clone(),
                    type_id: type_id.clone(),
                    source_x: sx,
                    source_z: sz,
                    pieces: PlacePieces::Shared(rich),
                });
            }
        }
    }
    // 官方 `structuresByStep` 是**整张** `STRUCTURE` 注册表按 `step().ordinal()`
    // 分组：per-step 局部 index 数的是该 step 的所有结构，不管这个区块有没有引用它。
    // 因此这里给每个注册结构都建一组（没有引用的组 starts 为空）。
    // Vanilla's `structuresByStep` groups the **whole** STRUCTURE registry by
    // `step().ordinal()`: the local index counts every structure at the step,
    // referenced or not, so every registry structure gets a group.
    // 没有起点时，整个结构分支都不会写方块或消耗地物的随机源。
    // With no starts, structure placement writes nothing and uses no feature randoms.
    let names = if by_name.is_empty() {
        Vec::new()
    } else {
        crate::worldgen_structures::structure_names(config)
    };
    let placement = if names.is_empty() {
        None
    } else {
        let groups = names
            .iter()
            .map(|name| StepStructure {
                structure: name,
                step: crate::worldgen_structures::structure_step(config, name).unwrap_or(4),
                starts: by_name.get(name.as_str()).map_or(&[], Vec::as_slice),
            })
            .collect();
        let mut placement = StructurePlacement::with_lists(
            groups,
            Cow::Borrowed(processor_lists(config)?),
            config.seed,
        );
        if let Some(skip) = skip_structure {
            placement.skip_type(skip);
        }
        Some(placement)
    };
    // 上面反查起点 / 引用会改写一个群的系 R 树 `lastResult`；`BiomeManager`
    // 在 features 里按同样顺序查它，进主循环前清到确定状态。
    // Resolving starts/references above mutates the shared biome R-tree
    // `lastResult`; clear it before the feature loop reads it.
    if !config.is_flat() {
        crate::worldgen_structures::reset_generator_biome_state(config)?;
    }
    with_generator(config, |generator| {
        let flat = &config.flat;
        let decoration =
            config
                .is_flat()
                .then_some(mc_bamboo_worldgen::feature::flat::FlatDecoration {
                    biome: flat.biome,
                    features: flat.features,
                    lakes: flat.lakes,
                    layers: &flat.layers,
                });
        let (result, layers, stats) = generator.decorate(
            &input,
            view.each_ref().map(|chunk| &chunk.blocks),
            steps_mask,
            allowed_kinds,
            placement.as_ref(),
            decoration.as_ref(),
        )?;
        Ok((result, stats, read(&layers)))
    })
}

/// 9 个区块跑完 `features` 之后的完整方块，只有对拍工具和测试要。
/// All nine chunks' full blocks after `features`; only oracle tools and tests need them.
fn full_blocks(layers: &[ChunkLayers<'_>; 9]) -> [ChunkBlocks; 9] {
    layers.each_ref().map(ChunkLayers::to_blocks)
}

/// `gen-world --through features` 对拍入口：只用配置和坐标，把 3×3 CARVERS
/// 视图拼好、调游戏里同一份 [`run_features`]，返回 9 宫格结果给工具逐方块比较。
///
/// `gen-world --through features` oracle entry: from config + position alone,
/// build the 3×3 CARVERS view and call the game's own [`run_features`], returning
/// the 9-chunk result for block-by-block comparison.
///
/// `allowed_kinds` 和 Java 侧 `--feature-types` 是同一份白名单：官方那边只留
/// 这些地物时，这里也只跑这些，两边的集合才一样。
/// `allowed_kinds` is the same allow list as Java's `--feature-types`, so both
/// sides run the same set of features.
pub fn game_features(
    config: &WorldGenConfig,
    cx: i32,
    cz: i32,
    allowed_kinds: Option<&[String]>,
) -> Result<FeatureResult, String> {
    game_features_with_mask(config, cx, cz, allowed_kinds, (1 << DECORATION_STEPS) - 1)
}

/// [`game_features`] 加上过渡期的 `--steps` 掩码，只有对拍工具用；
/// 游戏里恒为全部 11 步。
///
/// [`game_features`] with the transitional `--steps` mask; only the oracle uses
/// a narrowed mask, the game always runs all eleven steps.
pub fn game_features_with_mask(
    config: &WorldGenConfig,
    cx: i32,
    cz: i32,
    allowed_kinds: Option<&[String]>,
    steps_mask: i32,
) -> Result<FeatureResult, String> {
    game_features_with_mask_skipping(config, cx, cz, allowed_kinds, steps_mask, None)
}

/// 对拍改坏确认用：额外跳过一个结构类型的结构件放置，确认逐方块比较会报差异。
/// 正常路径（游戏和干净对拍）永远传 `None`。
///
/// Break confirmation for the oracle: skip one structure type's piece placement
/// to prove the block comparator detects it. The game and clean runs pass `None`.
pub fn game_features_with_mask_skipping(
    config: &WorldGenConfig,
    cx: i32,
    cz: i32,
    allowed_kinds: Option<&[String]>,
    steps_mask: i32,
    skip_structure: Option<&str>,
) -> Result<FeatureResult, String> {
    let view = build_view(config, cx, cz)?;
    run_features_filtered(
        config,
        cx,
        cz,
        &view,
        allowed_kinds,
        steps_mask,
        skip_structure,
        full_blocks,
    )
    .map(|(mut result, _, blocks)| {
        result.blocks = blocks;
        result
    })
}

/// [`game_features_with_mask_skipping`] 连同结构放置的统计（每种结构放了几个结构件、写了多少
/// 方块、有没有没移植的结构件）。`gen-world --dimension --structures` 用它汇总覆盖面。
///
/// [`game_features_with_mask_skipping`] plus the structure placement stats
/// (pieces and blocks per structure type, unsupported pieces), which
/// `gen-world --dimension --structures` totals for coverage.
pub fn game_features_with_stats(
    config: &WorldGenConfig,
    cx: i32,
    cz: i32,
    allowed_kinds: Option<&[String]>,
    steps_mask: i32,
    skip_structure: Option<&str>,
) -> Result<
    (
        FeatureResult,
        mc_bamboo_worldgen::structure::place_step::PlaceStats,
    ),
    String,
> {
    let view = build_view(config, cx, cz)?;
    run_features_filtered(
        config,
        cx,
        cz,
        &view,
        allowed_kinds,
        steps_mask,
        skip_structure,
        full_blocks,
    )
    .map(|(mut result, stats, blocks)| {
        result.blocks = blocks;
        (result, stats.unwrap_or_default())
    })
}

/// 一次「游戏里的完整生成流水线」结果，给 `gen-world --through structures` 对拍用。
/// 走的是游戏里同一批阶段纯函数：`structure_starts` / `structure_references` /
/// `terrain`（带 Beardifier）/ `features`（先结构后地物），最后按 Director 完工时的
/// 来源固定先后合并增量（先写的赢）。
///
/// Result of the game's full generation pipeline for `gen-world --through structures`.
/// It runs the same stage pure functions the game uses, then merges deltas the way
/// the Director does at assembly.
#[derive(Debug, Clone)]
pub struct GamePipelineResult {
    /// 9 宫格最终方块（每格「维度高度 × 256」）。
    pub blocks: [Vec<Vec<u16>>; 9],
    /// 中心区块的 `structures` 标签（`starts` + `References`）。
    pub structures: mc_bamboo_nbt::Tag,
    /// 中心区块引用里的 `(结构名, 起点 packed 键)` 列表，对拍逐项比。
    pub references: Vec<(String, i64)>,
    /// 中心区块起点里的 `(结构名, 结构件数)` 列表，对拍逐项比。
    pub starts: Vec<(String, usize)>,
    /// 各结构类型实际放置的结构件次数（每个 step 累计）。
    pub placed_pieces: std::collections::BTreeMap<String, usize>,
    /// 各结构类型的结构件写过的方块次数。
    pub placed_blocks: std::collections::BTreeMap<String, usize>,
    /// 对拍没涉及但游戏里标 unsupported 的放置次数。
    pub unsupported_pieces: usize,
}

/// `gen-world` 端到端入口：按 Director 的 `ChunkStatus` 顺序走同一批纯函数，
/// 返回 3×3 九宫格跑完 FEATURES 之后的方块与结构数据。
///
/// End-to-end `gen-world` entry: follow the Director's `ChunkStatus` order through
/// the same pure functions, returning the 3x3 blocks after FEATURES.
pub fn game_pipeline(
    config: &WorldGenConfig,
    cx: i32,
    cz: i32,
) -> Result<GamePipelineResult, String> {
    use mc_bamboo_worldgen::feature::CENTER;

    // 1. `STRUCTURE_STARTS` / `STRUCTURE_REFERENCES`（纯函数重算 + 缓存）。
    let data = crate::worldgen_structures::structure_data(config, cx, cz)?;
    // 2. `BIOMES` / `TERRAIN`：3×3 每个区块都按自己的 references 注入 Beardifier。
    let mut blocks: [Vec<Vec<u16>>; 9] = std::array::from_fn(|_| Vec::new());
    let mut biomes: [Vec<Vec<u32>>; 9] = std::array::from_fn(|_| Vec::new());
    for dz in -1..=1 {
        for dx in -1..=1 {
            let x = cx + dx;
            let z = cz + dz;
            let index = ((dz + 1) * 3 + dx + 1) as usize;
            let refs = crate::worldgen_structures::structure_references_stage(config, x, z)?;
            let beard = crate::worldgen_structures::beardifier_for_chunk(config, x, z, &refs)?;
            let chunk =
                crate::worldgen::generate_chunk_with_beardifier(config, x, z, beard.as_ref())?;
            blocks[index] = chunk.blocks;
            biomes[index] = chunk.biomes;
        }
    }
    // 3. `FEATURES`：先结构后地物，中心这一遍要拿到写增量统计。
    let view: [Arc<GeneratedChunk>; 9] = std::array::from_fn(|index| {
        Arc::new(GeneratedChunk {
            dimension: config.dimension,
            blocks: blocks[index].clone(),
            biomes: biomes[index].clone(),
            heightmaps: Default::default(),
            post_processing: Vec::new(),
            block_entities: Vec::new(),
            entities: Vec::new(),
            entity_tags: Vec::new(),
            ticks: Vec::new(),
        })
    });
    let steps = (1 << DECORATION_STEPS) - 1;
    let (_, stats, ()) = run_features_filtered(config, cx, cz, &view, None, steps, None, |_| ())?;
    let mut final_blocks = blocks;
    // 4. Director 完工时的合并规则：中心自己的写 + 8 个邻居中心溢进来的写，
    //    按中心固定先后合、同格先写的赢（和正式组装路径用同一个函数）。
    //    单中心 3×3 跑出的 `result.deltas[CENTER]` 是给邻居的增量，中心格要用
    //    「相对干净地形变了哪些格」那一份；邻居的溢出由纯函数重算（带缓存）。
    // 4. Assembly rule: the center's own writes plus 8 neighbor centers' spills,
    //    merged by fixed center order with first-writer-wins (same function as the
    //    real assembly path). `result.deltas[CENTER]` from this single 3×3 run is
    //    the center's writes into other chunks; the center cell needs the diff
    //    against clean terrain. Neighbor spills come from the cached pure runs.
    let terrain = cached_generate_chunk_with_structures(config, cx, cz)?;
    let mut chunk = (*terrain).clone();
    merge_feature_writes(&mut chunk, feature_writes_into(config, cx, cz)?);
    final_blocks[CENTER] = chunk.blocks;
    // 这一步还交回单中心 3×3 的结构放置统计；方块取上面 9 个中心合出来的结果，
    // `_result.blocks` / `_result.deltas` 不再用于交付盒子。
    // This run also supplies the structure placement stats; blocks come from the
    // merged 9-center result above, so the single-center blocks / deltas are not
    // used for the delivered box.
    let references: Vec<(String, i64)> = data
        .references
        .iter()
        .flat_map(|(name, keys)| keys.iter().map(move |&key| (name.clone(), key)))
        .collect();
    let starts: Vec<(String, usize)> = data
        .starts
        .by_structure
        .iter()
        .map(|(name, start)| {
            let count = match &start.pieces {
                mc_bamboo_worldgen::structure::pipeline::StartPieces::Layout(p) => p.len(),
                mc_bamboo_worldgen::structure::pipeline::StartPieces::Jigsaw(p) => p.len(),
                mc_bamboo_worldgen::structure::pipeline::StartPieces::Sparse(p) => p.len(),
            };
            (name.clone(), count)
        })
        .collect();
    Ok(GamePipelineResult {
        blocks: final_blocks,
        structures: data.tag,
        references,
        starts,
        placed_pieces: stats
            .as_ref()
            .map(|s| s.placed_pieces.clone())
            .unwrap_or_default(),
        placed_blocks: stats
            .as_ref()
            .map(|s| s.placed_blocks.clone())
            .unwrap_or_default(),
        unsupported_pieces: stats.as_ref().map_or(0, |s| s.unsupported_pieces),
    })
}

mod packed_center;
use packed_center::PackedCenter;

/// 一次 `applyBiomeDecoration` 里需要复用的紧凑结果：给 3×3 九宫格各格的
/// 写增量。中心那格是中心自己的地物写（[`center_writes`]，相对干净 CARVERS 地形
/// 变了的格子），8 个邻居格是溢出去的写。
///
/// Compact reusable result of one `applyBiomeDecoration`: write deltas for each
/// of the 9 grid cells. The center cell holds the center's own feature writes
/// ([`center_writes`], cells changed against clean CARVERS terrain); the other
/// eight hold the overflow into the neighbors.
struct FeatureRun {
    // 中心写在压缩成功时只存一份，邻柱溢出和放不下的中心仍用原坐标。
    // Packed centers replace the middle vector. Spills and unrepresentable centers stay verbatim.
    center: Option<PackedCenter>,
    deltas: [Vec<BlockDelta>; 9],
    /// 这次运行写下的方块实体，按目标格（3×3 下标）分开。
    /// Block entities this run wrote, split by target cell (3×3 index).
    block_entities: [Vec<GeneratedBlockEntity>; 9],
    /// 这次运行新记的 `PostProcessing` 标记，按目标格（3×3 下标）分开，组内保持
    /// 调用顺序；不含输入地形已带的标记。
    ///
    /// `PostProcessing` marks newly recorded by this run, split by target cell
    /// (3×3 index) in call order; input terrain marks are excluded.
    marks: [Vec<MarkPos>; 9],
    /// 地物缓存跨世界共用，只保留未按难度和月相初始化的生物。
    /// The cache is shared across worlds. Apply difficulty and moon phase after lookup.
    entities: Vec<mc_bamboo_worldgen::feature::GeneratedEntity>,
    templates: Vec<mc_bamboo_worldgen::structure::jigsaw::place::PlacedEntity>,
    /// 下界、末地的其余实体条目，按目标格（3×3 下标）分开，组内保持调用顺序。
    ///
    /// The nether's / end's other entity entries, split by target cell with
    /// call order preserved.
    entity_tags: [Vec<Tag>; 9],
    /// 3×3 里排下的计划刻，按先后。条数很少，用到时按位置筛。
    /// Ticks scheduled across the 3×3, in call order; few enough to filter by position.
    ticks: Vec<GeneratedTick>,
}

impl FeatureRun {
    fn center_writes(&self) -> Vec<BlockDelta> {
        match &self.center {
            Some(packed) => packed.iter().collect(),
            None => self.deltas[CENTER].clone(),
        }
    }
}

pub(crate) type FeatureCacheKey = (
    i64,
    Option<&'static str>,
    i32,
    i32,
    bool,
    Option<crate::world_options::FlatSettings>,
);
/// 一个中心的地物结果，或正在算它的线程占位。等待方在 `OnceLock` 上等，
/// 拿到的是计算方放进来的同一个 `Arc`。
/// A center's feature result, or the in-flight placeholder. Waiters block on
/// the same `OnceLock` and receive the computing thread's very same `Arc`.
type FeatureSlot = Arc<OnceLock<Result<Arc<FeatureRun>, String>>>;
/// 全进程一份，按分片加锁。条目和占位一起按插入顺序淘汰，字节预算按实测
/// 写增量大小算。结果只有写增量（中心自己的写 + 8 份溢出），比一整份 CARVERS
/// 地形小得多。
///
/// One process-wide cache with sharded locks. Entries and placeholders are
/// evicted together in insertion order under a measured byte budget. A result
/// holds only write deltas (the center's own + 8 overflow lists), far smaller
/// than a full CARVERS chunk.
#[derive(Default)]
struct FeatureShard {
    entries: HashMap<FeatureCacheKey, Arc<FeatureRun>>,
    inflight: HashMap<FeatureCacheKey, FeatureSlot>,
    order: std::collections::VecDeque<FeatureCacheKey>,
    bytes: usize,
    /// 每条条目「3×3 里哪些区块已经完工」的位图，满了就删（见 `worldgen_cache`）。
    ///
    /// Per-entry bitmap of assembled chunks in its 3×3; the entry is dropped
    /// once it is full (see `worldgen_cache`).
    finished: HashMap<FeatureCacheKey, u32>,
}

impl FeatureShard {
    /// 删掉一条条目和它的占位、位图，更新字节数；删掉的结果交回调用方，
    /// 好在放开分片锁以后再释放。
    /// Remove an entry with its placeholder and bitmap and update the bytes;
    /// the removed result is handed back so it can be freed after the shard
    /// lock is released.
    fn remove_entry(&mut self, key: &FeatureCacheKey) -> Option<Arc<FeatureRun>> {
        let removed = self.entries.remove(key)?;
        self.inflight.remove(key);
        self.finished.remove(key);
        self.bytes = self.bytes.saturating_sub(feature_run_heap_bytes(&removed));
        Some(removed)
    }
}

const FEATURE_CACHE_SHARDS: usize = 16;
static FEATURE_CACHE: OnceLock<Vec<std::sync::Mutex<FeatureShard>>> = OnceLock::new();

fn feature_shards() -> &'static [std::sync::Mutex<FeatureShard>] {
    FEATURE_CACHE.get_or_init(new_feature_shards)
}

pub(crate) struct FeatureCaches {
    processors: OnceLock<Result<ProcessorLists, String>>,
    shards: OnceLock<Vec<std::sync::Mutex<FeatureShard>>>,
    heights: crate::worldgen_side_cache::TerrainSideCache<Heightmaps>,
}
impl Default for FeatureCaches {
    fn default() -> Self {
        Self {
            processors: OnceLock::new(),
            shards: OnceLock::new(),
            heights: crate::worldgen_side_cache::TerrainSideCache::new(256),
        }
    }
}
fn world_features(config: &WorldGenConfig) -> &[std::sync::Mutex<FeatureShard>] {
    match &config.generation {
        Some(context) => context.features.shards.get_or_init(new_feature_shards),
        None => feature_shards(),
    }
}
fn new_feature_shards() -> Vec<std::sync::Mutex<FeatureShard>> {
    (0..FEATURE_CACHE_SHARDS)
        .map(|_| std::sync::Mutex::new(FeatureShard::default()))
        .collect()
}

fn feature_shard_index(key: &FeatureCacheKey) -> usize {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    key.hash(&mut hasher);
    (hasher.finish() as usize) % FEATURE_CACHE_SHARDS
}

/// 一条地物结果的实测堆字节数（9 份写增量的容量之和）。
/// Measured heap bytes held by one feature result (sum of 9 delta capacities).
fn feature_run_heap_bytes(run: &FeatureRun) -> usize {
    let deltas: usize = run
        .deltas
        .iter()
        .map(|deltas| deltas.capacity() * size_of::<BlockDelta>())
        .sum();
    let marks: usize = run
        .marks
        .iter()
        .map(|marks| marks.capacity() * size_of::<(i32, i32, i32)>())
        .sum();
    // 方块实体的标签大小不好精确量，按每条 256 字节估。
    // Block entity tags are hard to measure exactly; estimate 256 bytes each.
    let block_entities: usize = run
        .block_entities
        .iter()
        .map(|list| list.capacity() * (size_of::<GeneratedBlockEntity>() + 256))
        .sum();
    deltas
        + marks
        + block_entities
        + run.entities.capacity() * size_of::<mc_bamboo_worldgen::feature::GeneratedEntity>()
        + run.templates.capacity()
            * (size_of::<mc_bamboo_worldgen::structure::jigsaw::place::PlacedEntity>() + 256)
        + run.ticks.capacity() * size_of::<GeneratedTick>()
        + run.center.as_ref().map_or(0, PackedCenter::bytes)
}

pub(crate) fn feature_cache_key(config: &WorldGenConfig, cx: i32, cz: i32) -> FeatureCacheKey {
    (
        config.seed,
        config.noise_settings_id(),
        cx,
        cz,
        config.generate_structures,
        config.is_flat().then(|| config.flat.clone()),
    )
}

/// `(cx, cz)` 的 3×3 里第 `bit` 个区块已经完工；9 个都完工就删掉这条地物结果。
/// 条目不在缓存里时什么都不做。
///
/// Chunk `bit` of the 3×3 around `(cx, cz)` has been assembled; drop this
/// feature result once all nine are. Missing entries are left alone. The removed
/// result is freed outside the lock.
pub(crate) fn mark_feature_chunk_finished(config: &WorldGenConfig, cx: i32, cz: i32, bit: u32) {
    let key = feature_cache_key(config, cx, cz);
    let Ok(mut shard) = world_features(config)[feature_shard_index(&key)].lock() else {
        return;
    };
    if !shard.entries.contains_key(&key) {
        return;
    }
    let done = shard.finished.entry(key.clone()).or_default();
    *done |= 1 << bit;
    if *done != crate::worldgen_cache::ALL_3X3 {
        return;
    }
    let removed = shard.remove_entry(&key);
    // `order` 里的旧键留给淘汰循环跳过；攒多了压一遍。
    // The stale key in `order` is skipped by eviction; compact when many.
    if shard.order.len() > 2 * shard.entries.len() + 64 {
        let FeatureShard { entries, order, .. } = &mut *shard;
        order.retain(|key| entries.contains_key(key));
    }
    drop(shard);
    drop(removed);
}

/// 空闲释放：清空全部条目；正在算的占位留着，计算方算完照常提交。
/// Idle release: drop every entry; in-flight placeholders stay so a computing
/// thread still commits.
pub(crate) fn release_feature_cache() {
    for shard in feature_shards() {
        let Ok(mut shard) = shard.lock() else {
            continue;
        };
        let keys: Vec<FeatureCacheKey> = shard.entries.keys().cloned().collect();
        // 删掉的结果攒起来，放开这一片的锁以后再释放。
        // Collect the removed results and free them after this shard's lock is released.
        let removed: Vec<Arc<FeatureRun>> = keys
            .iter()
            .filter_map(|key| shard.remove_entry(key))
            .collect();
        shard.order.clear();
        shard.order.shrink_to_fit();
        shard.entries.shrink_to_fit();
        shard.inflight.shrink_to_fit();
        shard.finished.shrink_to_fit();
        drop(shard);
        drop(removed);
    }
}

/// 地物结果缓存现在的条目数和实测字节数（压测 / 测试用）。
/// Current entry count and measured bytes of the feature cache (benchmarks / tests).
#[doc(hidden)]
pub fn feature_cache_usage() -> (usize, usize) {
    let mut usage = (0, 0);
    for shard in feature_shards() {
        if let Ok(shard) = shard.lock() {
            usage.0 += shard.entries.len();
            usage.1 += shard.bytes;
        }
    }
    usage
}

/// 测量 / 冷启动用：清掉整份地物结果缓存。
/// Clear the whole feature-result cache (measurements / cold starts).
pub fn clear_feature_cache() {
    for shard in feature_shards() {
        if let Ok(mut shard) = shard.lock() {
            *shard = FeatureShard::default();
        }
    }
    crate::worldgen_light::clear_light_base_cache();
    clear_primed_heights();
}

/// 清掉按地形快照留着的高度图（冷启动计时、空闲释放）。
///
/// Drop the heightmaps kept per terrain snapshot (cold-start timing, idle release).
pub(crate) fn clear_primed_heights() {
    PRIMED_HEIGHTS.clear();
}

/// 丢掉放久了的那些，见 `TerrainSideCache::release_stale`。
/// Drop the ones kept too long, see `TerrainSideCache::release_stale`.
pub(crate) fn release_stale_primed_heights() {
    PRIMED_HEIGHTS.release_stale();
}

/// 以 `(cx, cz)` 为中心造 3×3 的 CARVERS 视图（纯函数，带全进程共享缓存）。
/// Build a 3×3 CARVERS view centered on `(cx, cz)` (pure, globally cached).
fn build_view(
    config: &WorldGenConfig,
    cx: i32,
    cz: i32,
) -> Result<[Arc<GeneratedChunk>; 9], String> {
    let _scope = mc_bamboo_core::scope_profile::scope("features.build_view");
    let _profile_timer = crate::worldgen_profile::timer(&BUILD_VIEW_NS);
    crate::worldgen_profile::count(&BUILD_VIEW_CALLS);
    crate::worldgen_profile::count_by(&BUILD_VIEW_CELLS, 9);
    let mut view: [Option<Arc<GeneratedChunk>>; 9] = std::array::from_fn(|_| None);
    for dz in -1..=1 {
        for dx in -1..=1 {
            let index = ((dz + 1) * 3 + (dx + 1)) as usize;
            // 每个格子都按「官方 createNoiseChunk」注入自己的 Beardifier。
            // `terrain` 阶段的依赖表已保证半径 8 的 `structure_starts` 与中心的
            // `structure_references` 完成，所以这里读到的起点数据是定稿的；
            // 计算池任务完成先后不再影响结果。
            // Every cell injects its own Beardifier like vanilla's
            // `createNoiseChunk`. The dependency table guarantees the radius-8
            // starts and center references, so this data is final and task
            // completion order cannot change the result.
            let x = cx + dx;
            let z = cz + dz;
            let instrumented = crate::worldgen_profile::enabled();
            let counts_before = instrumented
                .then(crate::worldgen::terrain_lookup_counts)
                .unwrap_or((0, 0));
            let chunk = cached_generate_chunk_with_structures(config, x, z)?;
            if instrumented {
                crate::worldgen_profile::count(&TERRAIN_LOOKUPS);
                let (hits, misses) = crate::worldgen::terrain_lookup_counts();
                if hits > counts_before.0 {
                    crate::worldgen_profile::count(&TERRAIN_HITS);
                } else if misses > counts_before.1 {
                    crate::worldgen_profile::count(&TERRAIN_MISSES);
                    crate::worldgen_profile::count(&BUILD_VIEW_TERRAIN_MISSES);
                }
            }
            view[index] = Some(chunk);
        }
    }
    Ok(view.map(Option::unwrap))
}

/// 地形 + 本区块 Beardifier 的确定性快照。`structure_references_stage` 的结果
/// 按 (seed,x,z) 全局缓存，任何线程、任何调用顺序读到的都是同一份。
///
/// Deterministic terrain + Beardifier snapshot. References are cached globally
/// by (seed,x,z), so every thread and call order sees the same data.
pub(crate) fn cached_generate_chunk_with_structures(
    config: &WorldGenConfig,
    x: i32,
    z: i32,
) -> Result<Arc<GeneratedChunk>, String> {
    let beardifier = terrain_beardifier(config, x, z)?;
    cached_terrain_with(config, x, z, beardifier.as_ref())
}

/// [`cached_generate_chunk_with_structures`] 给这一格用的 Beardifier：不开结构、超平坦
/// 时没有。
///
/// The Beardifier [`cached_generate_chunk_with_structures`] uses for this cell:
/// none without structures or in a superflat world.
pub(crate) fn terrain_beardifier(
    config: &WorldGenConfig,
    x: i32,
    z: i32,
) -> Result<Option<mc_bamboo_worldgen::beardifier::Beardifier>, String> {
    if !config.generate_structures || config.is_flat() {
        return Ok(None);
    }
    crate::worldgen_structures::beardifier_for(config, x, z)
}

/// 用 [`terrain_beardifier`] 给的 Beardifier 取缓存的地形。
/// Cached terrain with the Beardifier [`terrain_beardifier`] gave.
pub(crate) fn cached_terrain_with(
    config: &WorldGenConfig,
    x: i32,
    z: i32,
    beardifier: Option<&mc_bamboo_worldgen::beardifier::Beardifier>,
) -> Result<Arc<GeneratedChunk>, String> {
    match beardifier {
        Some(beardifier) => cached_beardified_chunk(config, x, z, beardifier),
        None => cached_generate_chunk(config, x, z),
    }
}

/// 以某区块为中心跑一遍 `applyBiomeDecoration`，结果按中心缓存复用。
/// Run `applyBiomeDecoration` centered on a chunk, cached per center.
fn cached_feature_run(
    config: &WorldGenConfig,
    cx: i32,
    cz: i32,
) -> Result<Arc<FeatureRun>, String> {
    let _scope = mc_bamboo_core::scope_profile::scope("features.cache");
    crate::worldgen_profile::count(&FEATURE_RUN_CALLS);
    crate::worldgen_profile::record_feature_center(config.seed, cx, cz);
    crate::worldgen_cache::touch();
    let key = feature_cache_key(config, cx, cz);
    let shards = world_features(config);
    let index = feature_shard_index(&key);
    // 锁内只查表 / 放占位；地物在锁外算。同一个中心只有一条线程真正在算，
    // 其它线程在同一个 OnceLock 上等，拿到的是同一个 Arc。
    // Hold the lock only for lookup / placeholder insertion; features run
    // outside it. Only one thread computes a center; the rest wait on it.
    let mut waiting = false;
    let slot = {
        let Ok(mut shard) = shards[index].lock() else {
            return compute_feature_run(config, cx, cz);
        };
        if let Some(run) = shard.entries.get(&key) {
            crate::worldgen_profile::count(&FEATURE_RUN_HITS);
            return Ok(Arc::clone(run));
        }
        if let Some(existing) = shard.inflight.get(&key) {
            crate::worldgen_profile::count(&FEATURE_RUN_HITS);
            waiting = true;
            Arc::clone(existing)
        } else {
            crate::worldgen_profile::count(&FEATURE_RUN_MISSES);
            let slot = Arc::new(OnceLock::new());
            shard.inflight.insert(key.clone(), Arc::clone(&slot));
            slot
        }
    };
    let wait_scope =
        waiting.then(|| mc_bamboo_core::scope_profile::scope("features.wait_inflight"));
    let compute = || slot.get_or_init(|| compute_feature_run(config, cx, cz));
    let result = if waiting {
        crate::compute_pool::while_waiting(compute)
    } else {
        compute()
    };
    drop(wait_scope);
    let run = match result {
        Ok(run) => Arc::clone(run),
        Err(error) => {
            // 失败的占位要移除，否则这个键以后一直拿旧的 Err。
            // Remove a failed placeholder or the key returns the stale Err forever.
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
    // 只有计算方提交条目；等待方直接返回，避免重复计字节。
    // Only the computing thread commits; waiters just return.
    let limit = crate::worldgen_cache::feature_byte_limit() / FEATURE_CACHE_SHARDS;
    let committed = commit_feature_run(&shards[index], key, &slot, &run, limit);
    if committed {
        // 这个中心算完了：它读过的 3×3 地形各少一个使用者（锁外做）。
        // This center is done: its 3×3 terrain has one consumer fewer (done
        // outside the feature shard lock).
        crate::worldgen_cache::feature_run_computed(config, cx, cz);
    }
    Ok(run)
}

/// 一次 LIGHT 作业只查询目标 3×3 内的地物中心。
///
/// One LIGHT job looks up feature runs only for centers inside its 3×3.
pub(crate) struct LightFeatureRuns([Arc<FeatureRun>; 9]);

impl LightFeatureRuns {
    pub(crate) fn load(config: &WorldGenConfig, cx: i32, cz: i32) -> Result<Self, String> {
        let mut runs = std::array::from_fn(|_| None);
        for (slot, run) in runs.iter_mut().enumerate() {
            let x = cx + (slot as i32 % 3 - 1);
            let z = cz + (slot as i32 / 3 - 1);
            *run = Some(cached_feature_run(config, x, z)?);
        }
        Ok(Self(runs.map(Option::unwrap)))
    }

    /// 视图格 `dest` 自己那次运行写进自己的写，即全部来源里 `CENTER` 那一组。
    ///
    /// The writes the run of view cell `dest` made into that cell: the `CENTER`
    /// group of all its sources.
    pub(crate) fn own<'a>(
        &'a self,
        dest: usize,
        scratch: &'a mut Vec<BlockDelta>,
    ) -> &'a [BlockDelta] {
        match &self.0[dest].center {
            Some(center) => {
                scratch.clear();
                scratch.extend(center.iter());
                scratch.as_slice()
            }
            None => &self.0[dest].deltas[CENTER],
        }
    }

    /// 视图格 `dest` 交集内的来源，`CENTER` 那一组留空，即邻居溢出进来的写。
    ///
    /// The sources of view cell `dest` within the intersection with the `CENTER`
    /// group left empty: the writes neighbours spilled in.
    pub(crate) fn neighbor_sources(&self, dest: usize) -> [&[BlockDelta]; 9] {
        std::array::from_fn(|slot| {
            let x = dest as i32 % 3 + slot as i32 % 3 - 1;
            let z = dest as i32 / 3 + slot as i32 / 3 - 1;
            if slot != CENTER && (0..3).contains(&x) && (0..3).contains(&z) {
                self.0[(z * 3 + x) as usize].deltas[8 - slot].as_slice()
            } else {
                &[]
            }
        })
    }

    /// 对一个视图格，用相对该格的来源下标借用交集内的全部写（含 `CENTER`），给参照实现
    /// 和测试用；游戏里分成 [`own`](Self::own) 和 [`neighbor_sources`](Self::neighbor_sources)。
    ///
    /// For one view cell, borrow all writes from the intersection (`CENTER`
    /// included), indexed by the source slot relative to that cell; for the
    /// reference fold and tests. The game uses [`own`](Self::own) and
    /// [`neighbor_sources`](Self::neighbor_sources) separately.
    #[cfg(test)]
    pub(crate) fn sources<'a>(
        &'a self,
        dest: usize,
        scratch: &'a mut Vec<BlockDelta>,
    ) -> [&'a [BlockDelta]; 9] {
        let mut groups = self.neighbor_sources(dest);
        groups[CENTER] = self.own(dest, scratch);
        groups
    }
}

/// 光照输入叠地物写的先后：来源逆序、来源内正序，最高优先级的来源最后覆盖，
/// 组内最后一写仍然赢。返回按这个先后排好的 9 组写。
///
/// The order light input stacks feature writes in: reverse source priority, not
/// each source's writes, so the best source overwrites last and its last write
/// to each cell still wins. Returns the nine groups in that order.
pub(crate) fn light_write_order(sources: [&[BlockDelta]; 9]) -> [&[BlockDelta]; 9] {
    let mut slots: [u8; 9] = std::array::from_fn(|slot| slot as u8);
    slots.sort_unstable_by_key(|&slot| feature_source_order(slot));
    slots.reverse();
    slots.map(|slot| sources[usize::from(slot)])
}

/// 按 [`light_write_order`] 把写叠到逐层方块上。游戏里光照直接在光照段上叠
/// （`worldgen_light`），这里是测试用的参照实现。
///
/// Fold the writes into block layers in [`light_write_order`]. The game stacks
/// them on light sections directly (`worldgen_light`); this is the reference
/// implementation tests compare against.
#[cfg(test)]
pub(crate) fn fold_light_blocks(
    terrain: &[Vec<u16>],
    min_y: i32,
    sources: [&[BlockDelta]; 9],
) -> Vec<Vec<u16>> {
    let mut blocks = terrain.to_vec();
    for group in light_write_order(sources) {
        apply_block_deltas(&mut blocks, min_y, group);
    }
    blocks
}

#[cfg(test)]
mod light_fold_tests;

/// 把算好的地物结果放进分片，按这一片的字节上限 `limit`（`bamboo.toml` 的
/// `worldgen_feature_cache_mb` 均分到各片）淘汰最旧的；返回这次是不是新放进去的。
///
/// Insert a computed feature result and evict the oldest past this shard's
/// byte limit `limit` (`worldgen_feature_cache_mb` in `bamboo.toml` split
/// across shards); returns whether it was newly inserted.
fn commit_feature_run(
    shard: &std::sync::Mutex<FeatureShard>,
    key: FeatureCacheKey,
    slot: &FeatureSlot,
    run: &Arc<FeatureRun>,
    limit: usize,
) -> bool {
    let Ok(mut shard) = shard.lock() else {
        return false;
    };
    if shard.entries.contains_key(&key) {
        return false;
    }
    if limit == 0 {
        // 上限为 0 不留条目：自己的占位也要拿掉，否则它带着结果一直留在
        // `inflight` 里，既不计字节也不会被淘汰或空闲释放清掉。
        // A zero limit keeps no entry: drop our placeholder too, or it would
        // keep the result in `inflight` forever, uncounted and never evicted
        // or idle-released.
        if shard
            .inflight
            .get(&key)
            .is_some_and(|current| Arc::ptr_eq(current, slot))
        {
            shard.inflight.remove(&key);
        }
        return false;
    }
    shard.order.push_back(key.clone());
    shard.entries.insert(key, Arc::clone(run));
    shard.bytes += feature_run_heap_bytes(run);
    if shard.bytes > limit {
        while shard.bytes > limit * 3 / 4 {
            let Some(oldest) = shard.order.pop_front() else {
                break;
            };
            shard.remove_entry(&oldest);
        }
    }
    true
}

/// 真正跑一遍 `applyBiomeDecoration`：拼视图、调纯函数、只保留 9 份写增量
/// （中心格换成中心自己的写）。
/// Actually run `applyBiomeDecoration`: build the view, call the pure function,
/// keep only the 9 delta lists (the center cell replaced by its own writes).
fn compute_feature_run(
    config: &WorldGenConfig,
    cx: i32,
    cz: i32,
) -> Result<Arc<FeatureRun>, String> {
    let _scope = mc_bamboo_core::scope_profile::scope("features.compute_other");
    let view = build_view(config, cx, cz)?;
    let terrain = Arc::clone(&view[CENTER]);
    let input_marks: usize = view.iter().map(|chunk| chunk.post_processing.len()).sum();
    let (result, own) = run_features(config, cx, cz, &view)?;
    drop(view);
    let mut deltas = result.deltas;
    let center = PackedCenter::pack(cx, cz, terrain.level_height().min_y(), &own);
    deltas[CENTER] = if center.is_some() { Vec::new() } else { own };
    let marks = split_new_marks(cx, cz, &result.post_processing, input_marks);
    let mut block_entities: [Vec<GeneratedBlockEntity>; 9] = std::array::from_fn(|_| Vec::new());
    for ((x, y, z), tag) in result.block_entities {
        let dx = (x >> 4) - cx;
        let dz = (z >> 4) - cz;
        if (-1..=1).contains(&dx) && (-1..=1).contains(&dz) {
            block_entities[((dz + 1) * 3 + dx + 1) as usize].push(((x, y, z), tag));
        }
    }
    let mut entity_tags: [Vec<Tag>; 9] = std::array::from_fn(|_| Vec::new());
    let tags = result
        .object_entities
        .iter()
        .map(crate::worldgen_entities::object_entity_tag);
    for tag in tags {
        let Some(owner) = crate::worldgen_entities::tag_chunk(&tag) else {
            continue;
        };
        let dx = owner.x - cx;
        let dz = owner.z - cz;
        if (-1..=1).contains(&dx) && (-1..=1).contains(&dz) {
            entity_tags[((dz + 1) * 3 + dx + 1) as usize].push(tag);
        }
    }
    Ok(Arc::new(FeatureRun {
        center,
        deltas,
        block_entities,
        marks,
        entities: result.entities,
        templates: result.template_entities,
        entity_tags,
        ticks: result.ticks,
    }))
}

/// 把一次运行的 `PostProcessing` 去掉输入地形带的前缀，按目标格（3×3 下标）分开。
/// `FeatureWorld::new` 把 9 格输入标记按格序摊平放在最前，新标记只往后追加。
///
/// Drop the input-terrain prefix from one run's `PostProcessing` and split the
/// new marks by target cell. `FeatureWorld::new` flattens the 9 inputs first in
/// cell order; new marks are only appended.
fn split_new_marks(
    cx: i32,
    cz: i32,
    all: &[(i32, i32, i32)],
    input_marks: usize,
) -> [Vec<(i32, i32, i32)>; 9] {
    let mut out: [Vec<(i32, i32, i32)>; 9] = std::array::from_fn(|_| Vec::new());
    for &(x, y, z) in all.get(input_marks..).unwrap_or(&[]) {
        let dx = (x >> 4) - cx;
        let dz = (z >> 4) - cz;
        if (-1..=1).contains(&dx) && (-1..=1).contains(&dz) {
            out[((dz + 1) * 3 + dx + 1) as usize].push((x, y, z));
        }
    }
    out
}

/// 测试用：只用纯函数（`build_view` 的 3×3 + 8 个邻居中心的溢出）算出一个区块
/// 完工后的方块，和 Director 交付的盒子逐格比。
/// Test-only: a chunk's finished blocks from pure functions alone, to compare
/// cell by cell with what the Director delivers.
#[cfg(test)]
pub(crate) fn pure_feature_blocks_for_test(
    config: &WorldGenConfig,
    cx: i32,
    cz: i32,
) -> Result<Vec<Vec<u16>>, String> {
    let terrain = cached_generate_chunk_with_structures(config, cx, cz)?;
    let mut chunk = (*terrain).clone();
    merge_feature_writes(&mut chunk, feature_writes_into(config, cx, cz)?);
    Ok(chunk.blocks)
}

/// 9 个来源中心各自写进目标区块 `(cx,cz)` 的地物写，按来源下标分组。
///
/// 官方里这些写来自各区块跑到 `FEATURES` 的 `WorldGenRegion`；Bamboo 的调度不保证
/// 邻居都在本区块组装前完成，所以在中心这次 `features` 里纯函数重算一遍（带缓存），
/// 保证本区块需要的写集合**从自己的 features 结果就齐**，与邻居任务落地先后无关。
/// 组装按中心的固定先后合，1/4 线程、缓存命中与否都逐字节相同。
///
/// The 9 source centers' writes into `(cx,cz)`, grouped by source index. Vanilla
/// gets these from each center's `WorldGenRegion`; Bamboo's scheduler does not
/// guarantee neighbors finish first, so this center's `features` task recomputes
/// them purely (cached) and the chunk's write set is complete from its own task.
/// Assembly merges in fixed center order, byte-identical for 1/4 threads and
/// cache hits.
pub fn feature_writes_into(
    config: &WorldGenConfig,
    cx: i32,
    cz: i32,
) -> Result<Vec<FeatureWrites>, String> {
    feature_writes_at(config, cx, cz, GenerationTime::default())
}

fn feature_writes_at(
    config: &WorldGenConfig,
    cx: i32,
    cz: i32,
    time: GenerationTime,
) -> Result<Vec<FeatureWrites>, String> {
    let _scope = mc_bamboo_core::scope_profile::scope("features.collect_writes");
    let target = ChunkPos::new(cx, cz);
    let mut out = Vec::with_capacity(9);
    for slot in std::iter::once(CENTER).chain((0..9).filter(|&i| i != CENTER)) {
        let x = cx + (slot % 3) as i32 - 1;
        let z = cz + (slot / 3) as i32 - 1;
        let run = cached_feature_run(config, x, z)?;
        out.push(run.writes(config, target, slot, time));
    }
    Ok(out)
}

impl FeatureRun {
    fn writes(
        &self,
        config: &WorldGenConfig,
        target: ChunkPos,
        slot: usize,
        time: GenerationTime,
    ) -> FeatureWrites {
        // 目标在来源中心的反方向。一个来源的生物共用一条随机序列，先按来源顺序初始化再按位置筛选。
        // The target lies opposite the source. Draw for the entire source in order before filtering by owner.
        let index = 8 - slot;
        let owns = |(x, _, z): (i32, i32, i32)| x >> 4 == target.x && z >> 4 == target.z;
        let mut writes = FeatureWrites {
            slot: slot as u8,
            deltas: if index == CENTER {
                self.center_writes()
            } else {
                self.deltas[index].clone()
            },
            marks: self.marks[index].clone(),
            block_entities: self.block_entities[index].clone(),
            entities: Vec::new(),
            entity_tags: self.entity_tags[index].clone(),
            ticks: self
                .ticks
                .iter()
                .filter(|tick| owns(tick.pos))
                .copied()
                .collect(),
        };
        if self.entities.iter().any(|mob| owns(mob.pos))
            || self
                .templates
                .iter()
                .any(|mob| owns((mob.x.floor() as i32, 0, mob.z.floor() as i32)))
        {
            let (mut kept, entries) = crate::worldgen_finalize::structure_entries_at(
                config,
                target.x + (slot % 3) as i32 - 1,
                target.z + (slot / 3) as i32 - 1,
                &self.entities,
                &self.templates,
                time,
            );
            kept.retain(|mob| owns(mob.pos));
            writes.entities = kept;
            writes.entity_tags.extend(
                entries
                    .into_iter()
                    .filter(|tag| crate::worldgen_entities::tag_chunk(tag) == Some(target)),
            );
        }
        writes
    }
}

/// 中心「自己的地物」写增量：跑完后相对 CARVERS 地形变了的格子。
///
/// 官方 `applyBiomeDecoration` 把中心自己的地物写进中心 ProtoChunk；把它表示成
/// 增量，好和邻居溢出的增量一起按来源中心的固定先后合并（设计稿 5.3.1、
/// `performance-optimizations.md` 18.10）。
///
/// The center's own feature writes: cells that differ from the clean CARVERS
/// terrain afterwards. Expressed as deltas so they merge with neighbor
/// overflow in fixed source-center order (design 5.3.1, section 18.10).
fn center_writes(
    cx: i32,
    cz: i32,
    terrain: &GeneratedChunk,
    after: &ChunkLayers<'_>,
) -> Vec<BlockDelta> {
    let mut out = Vec::new();
    for (y, layer) in after.written() {
        let before = &terrain.blocks[y];
        let world_y = terrain.level_height().min_y() + y as i32;
        // 只展开改动行，仍按 y、x、z 的顺序输出增量。
        // Expand changed rows only, preserving y, x, z order.
        for (x, (old, new)) in before
            .as_chunks::<16>()
            .0
            .iter()
            .zip(layer.as_chunks::<16>().0)
            .enumerate()
        {
            if old == new {
                continue;
            }
            for (z, (&old, &state)) in old.iter().zip(new).enumerate() {
                if old != state {
                    let state = u32::from(state);
                    out.push((cx * 16 + x as i32, world_y, cz * 16 + z as i32, state));
                }
            }
        }
    }
    out
}

/// 跑一次 `features`：返回中心盒子（干净 CARVERS）+ 本区块完工需要的全部写增量。
///
/// 本区块的方块是纯函数 F(C) = CARVERS(C) + 固定先后合并 { C 自己的地物写，
/// 8 个邻居中心溢进 C 的写 }，同格先写的赢。每一项都以对应中心的干净 3×3 视图算出，
/// 取自全进程地物缓存 [`cached_feature_run`]：每个中心整个进程只算一次，不管它是作为
/// 本区块还是作为谁的邻居被问到。所以任务只交回 `(C, 按来源分组的写)` 一条，不再给
/// 邻居发增量（邻居自己的任务会从同一份缓存取到同样的写）。结果与线程数、回执先后、
/// 邻居是不是从盘上读回都无关（`docs/performance-optimizations.md` 18.6）。
///
/// Run one `features` stage: return the center column (clean CARVERS) plus every
/// write this chunk needs at assembly. The chunk's blocks are the pure function
/// F(C) = CARVERS(C) + fixed-order merge { C's own feature writes, the 8 neighbor
/// centers' spills into C }, first writer wins per cell. Each item is computed on
/// that center's clean 3×3 view and taken from the process-wide
/// [`cached_feature_run`], so every center runs once per process whether asked for
/// as itself or as someone's neighbor. The task returns only `(C, writes grouped
/// by source)` and no longer sends deltas to neighbors (their own tasks read the
/// same cached writes). The result does not depend on thread count, receipt order
/// or whether neighbors were loaded from disk.
pub(crate) fn generate_features_stage(
    config: &WorldGenConfig,
    cx: i32,
    cz: i32,
    center: Option<Arc<GeneratedChunk>>,
    // 宿主照常附上 8 个邻居的快照（对应官方的依赖表），但 features 任务现在不读它：
    // 地物一律在干净的 3×3 视图上从全进程缓存取。
    // The host still attaches the 8 neighbor snapshots (vanilla's dependency
    // table), but the features task no longer reads them: features always run on
    // the clean 3×3 view from the process-wide cache.
    _neighbors: SnapshotView<'_>,
    time: GenerationTime,
) -> Result<GenerateOutput, String> {
    let _scope = mc_bamboo_core::scope_profile::scope("features.stage");
    let _profile_timer = crate::worldgen_profile::timer(&FEATURES_NS);
    crate::worldgen_profile::count(&FEATURES_CALLS);
    // 中心快照就是 terrain 阶段交回的那份（同一个缓存入口）；没有就现算同一份。
    // The center snapshot is the terrain stage's (same cache entry); recompute
    // the very same one if absent.
    let terrain = match center {
        Some(snapshot) => {
            crate::worldgen_profile::count(&SNAPSHOT_SOME);
            snapshot
        }
        None => {
            crate::worldgen_profile::count(&SNAPSHOT_NONE);
            cached_generate_chunk_with_structures(config, cx, cz)?
        }
    };

    // `structures` 顶层标签（`starts` + `References`）由本阶段交回世界线程，
    // 完工组装时写进交付盒子，下一次存盘原样带回。
    // The `structures` tag (starts + References) goes back to the world thread
    // here; assembly installs it into the delivered column.
    let structures = if config.generate_structures {
        let references = crate::worldgen_structures::structure_references_stage(config, cx, cz)?;
        let starts = crate::worldgen_structures::structure_starts(config, cx, cz)?;
        Some(crate::worldgen_structures::encode_structures(
            config,
            &starts,
            &references,
        )?)
    } else {
        None
    };

    #[allow(unused_mut)]
    let mut groups = feature_writes_at(config, cx, cz, time)?;
    #[cfg(feature = "oracle-samples")]
    oracle_merge::apply_break(config, cx, cz, &mut groups)?;

    // 中心盒子先回到 CARVERS 地形，写增量由世界线程按来源分组收集，完工再组装。
    // The center column returns to CARVERS terrain here; the world thread
    // collects the source-grouped writes and assembles them at completion.
    let column = build_carvers_column(config, &terrain)?;
    Ok(GenerateOutput {
        column,
        terrain: None,
        deltas: vec![(ChunkPos::new(cx, cz), groups)],
        light: None,
        structures,
    })
}

/// 邻居溢出合并对拍（`mc-bamboo-vanilla feature-merge`）用的入口和改坏开关，
/// 只在 `oracle-samples` 下编进来。
///
/// Entry points and break switches for the neighbor-spill merge oracle
/// (`mc-bamboo-vanilla feature-merge`), compiled only with `oracle-samples`.
#[cfg(feature = "oracle-samples")]
pub mod oracle_merge {
    use std::sync::Mutex;

    use super::{
        CENTER, FeatureWrites, MarkPos, WorldGenConfig,
        feature_writes_into as game_feature_writes_into,
    };

    /// 故意改坏合并，确认对拍抓得到。
    /// A deliberate merge corruption, to prove the oracle catches it.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum MergeBreak {
        /// 丢掉 `(cx+dx, cz+dz)` 这个邻居溢进本区块的写。
        /// Drop the spill from the neighbor at `(cx+dx, cz+dz)`.
        DropNeighbor { dx: i32, dz: i32 },
        /// 同格冲突退回旧规则：状态 ID 最大的赢。
        /// Revert same-cell conflicts to the old rule: the largest state id wins.
        LargestStateWins,
        /// 只丢掉 `(cx+dx, cz+dz)` 这个邻居记进本区块的 `PostProcessing` 标记，
        /// 方块写照旧。
        /// Drop only the `PostProcessing` marks from the neighbor at
        /// `(cx+dx, cz+dz)`; its block writes stay.
        DropNeighborMarks { dx: i32, dz: i32 },
        /// 组装时丢掉全部来源写下的方块实体（方块照旧），确认方块实体比较器会报。
        /// Drop every source's block entities at assembly (blocks stay), so the
        /// block entity comparison must report it.
        DropBlockEntities,
    }

    /// 开关只对这一个种子生效，别的世界不受影响。
    /// The switch is scoped to one seed; other worlds are unaffected.
    static MERGE_BREAK: Mutex<Option<(i64, MergeBreak)>> = Mutex::new(None);

    /// 设置或清掉改坏开关。
    /// Set or clear the break switch.
    pub fn set_merge_break(setting: Option<(i64, MergeBreak)>) {
        if let Ok(mut slot) = MERGE_BREAK.lock() {
            *slot = setting;
        }
    }

    pub(super) fn apply_break(
        config: &WorldGenConfig,
        _cx: i32,
        _cz: i32,
        groups: &mut Vec<FeatureWrites>,
    ) -> Result<(), String> {
        let setting = MERGE_BREAK.lock().ok().and_then(|slot| *slot);
        let Some((seed, mode)) = setting else {
            return Ok(());
        };
        if seed != config.seed {
            return Ok(());
        }
        match mode {
            MergeBreak::DropNeighbor { dx, dz } => {
                let slot = ((dz + 1) * 3 + dx + 1) as u8;
                groups.retain(|group| group.slot != slot);
            }
            MergeBreak::DropNeighborMarks { dx, dz } => {
                let slot = ((dz + 1) * 3 + dx + 1) as u8;
                for group in groups.iter_mut().filter(|group| group.slot == slot) {
                    group.marks.clear();
                }
            }
            MergeBreak::DropBlockEntities => {
                for group in groups.iter_mut() {
                    group.block_entities.clear();
                }
            }
            MergeBreak::LargestStateWins => {
                // 旧规则：按 `(x,y,z,state)` 排序后同格最后一条（状态 ID 最大）生效。
                // 把全部写混进一个来源组，组内后面的写覆盖前面的，效果与旧规则一致。
                // Old rule: after sorting `(x,y,z,state)` the last entry (largest
                // state id) wins. Mixing all writes into one group in that sorted
                // order gives the same result, since later in-group writes win.
                let mut all: Vec<super::BlockDelta> = groups
                    .iter()
                    .flat_map(|group| group.deltas.iter().copied())
                    .collect();
                all.sort_unstable();
                for group in groups.iter_mut() {
                    group.deltas.clear();
                }
                groups[CENTER].deltas = all;
            }
        }
        Ok(())
    }

    /// 写进 `(cx, cz)` 的全部地物写，按来源中心分 9 份：下标 `(dz+1)*3 + (dx+1)`
    /// 是以 `(cx+dx, cz+dz)` 为中心那一遍写进本区块的（中心格是本区块自己的）。
    /// 取自 Director 用的同一份全进程地物缓存。
    ///
    /// Every feature write into `(cx, cz)`, split by source center: index
    /// `(dz+1)*3 + (dx+1)` holds the writes of the run centered on
    /// `(cx+dx, cz+dz)` (the center cell is the chunk's own). Taken from the same
    /// process-wide feature cache the Director uses.
    pub fn feature_writes_into(
        config: &WorldGenConfig,
        cx: i32,
        cz: i32,
    ) -> Result<[Vec<super::BlockDelta>; 9], String> {
        let groups = game_feature_writes_into(config, cx, cz)?;
        let mut out: [Vec<super::BlockDelta>; 9] = std::array::from_fn(|_| Vec::new());
        for group in groups {
            out[group.slot as usize] = group.deltas;
        }
        Ok(out)
    }

    /// 记进 `(cx, cz)` 的新 `PostProcessing` 标记，按来源中心分 9 份，下标同
    /// [`feature_writes_into`]；组内保持调用顺序。
    ///
    /// New `PostProcessing` marks recorded into `(cx, cz)`, split by source center
    /// with the same indexing as [`feature_writes_into`], in call order.
    pub fn feature_marks_into(
        config: &WorldGenConfig,
        cx: i32,
        cz: i32,
    ) -> Result<[Vec<MarkPos>; 9], String> {
        let groups = game_feature_writes_into(config, cx, cz)?;
        let mut out: [Vec<MarkPos>; 9] = std::array::from_fn(|_| Vec::new());
        for group in groups {
            out[group.slot as usize] = group.marks;
        }
        Ok(out)
    }
}

/// `terrain` 阶段：算 CARVERS 方块，并把纯数据作为邻居快照交回世界线程。
///
/// `terrain` stage: compute CARVERS blocks and hand the clean data back for the
/// world-thread neighbor snapshot cache.
pub(crate) fn generate_terrain_stage(
    config: &WorldGenConfig,
    cx: i32,
    cz: i32,
) -> Result<GenerateOutput, String> {
    let _scope = mc_bamboo_core::scope_profile::scope("terrain.stage");
    let _profile_timer = crate::worldgen_profile::timer(&TERRAIN_NS);
    crate::worldgen_profile::count(&TERRAIN_CALLS);
    // 官方 `createNoiseChunk` 把 `Beardifier.forStructuresInChunk` 注进
    // finalDensity。依赖表（`GENERATION[4].requires = [(S,8),(B,1)]`）保证半径 8
    // 的 `structure_starts` 与本区块的 `structure_references` 已完成；Beardifier
    // 只从这些定稿数据算，并按 (seed,x,z) 全局缓存，计算池的完成顺序不影响结果。
    // Vanilla `createNoiseChunk` injects `Beardifier.forStructuresInChunk`.
    // The dependency table guarantees the radius-8 starts and center references;
    // the Beardifier is derived only from those and cached by (seed,x,z).
    let chunk = cached_generate_chunk_with_structures(config, cx, cz)?;
    let column = build_carvers_column(config, &chunk)?;
    Ok(GenerateOutput {
        column,
        terrain: Some(chunk),
        deltas: Vec::new(),
        light: None,
        structures: None,
    })
}

/// `terrain` / `features` 交回的中心盒子：CARVERS 地形，存档阶段如实标成 `Terrain`。
///
/// 地物写另外交回、完工组装时才合进去，所以这个盒子里的方块停在 CARVERS。
/// 任务被取消时它会被停放（关服时写盘、票回来时读回）：标成默认的 `Full` 的话，
/// 读回时会被当成完工区块直接交付，写盘时写成 `minecraft:full`，区块永远没有
/// 地物和光照。标成 `Terrain` 后读回时从 `features` 接着跑，和读盘的半成品一样。
/// 完工组装另造盒子（或把这一个抬到 `Full`），正常路径的结果不变。
///
/// The center box returned by `terrain` / `features`: CARVERS terrain whose
/// persisted stage truthfully says `Terrain`.
///
/// Feature writes travel separately and are merged at assembly, so this box's
/// blocks stop at CARVERS. A cancelled task leaves it parked (written at
/// shutdown, read back when a ticket returns). With the default `Full` it is
/// delivered as a finished chunk and saved as `minecraft:full`, so the chunk
/// never gets features or light. Marked `Terrain` it resumes from `features`
/// like any half-generated chunk read from disk. Assembly builds its own box
/// (or raises this one to `Full`), so the normal path is unchanged.
fn build_carvers_column(
    config: &WorldGenConfig,
    terrain: &GeneratedChunk,
) -> Result<Box<RegionColumn>, String> {
    let mut column = build_region_column_in(terrain, config.biome_count())?;
    column.set_persisted_status(mc_bamboo_world::ticket::ChunkStatus::Terrain);
    Ok(column)
}

/// 透传阶段（群系、光照、刷怪、完工）：盒子原样交回。
///
/// Pass-through stages: return the box unchanged.
pub(crate) fn passthrough_stage(center: Option<Box<RegionColumn>>) -> GenerateOutput {
    GenerateOutput::passthrough(center.unwrap_or_else(|| Box::new(RegionColumn::from_template())))
}

/// 把一组世界坐标的写增量落进 `GeneratedChunk` 的方块数组。
///
/// Apply world-coordinate deltas into a `GeneratedChunk`'s block arrays.
pub(crate) fn apply_deltas(chunk: &mut GeneratedChunk, deltas: &[BlockDelta]) {
    let min_y = chunk.level_height().min_y();
    apply_block_deltas(&mut chunk.blocks, min_y, deltas);
}

/// `blocks` 的第 0 层是 `min_y`；落在层外的写忽略。
///
/// Layer 0 of `blocks` is `min_y`; writes outside the layers are ignored.
fn apply_block_deltas(blocks: &mut [Vec<u16>], min_y: i32, deltas: &[BlockDelta]) {
    for &(x, y, z, state) in deltas {
        let Some(layer) = usize::try_from(y - min_y)
            .ok()
            .and_then(|index| blocks.get_mut(index))
        else {
            continue;
        };
        let column = (x & 15) as usize * 16 + (z & 15) as usize;
        layer[column] = mc_bamboo_data::state_cell(state);
    }
}

/// 完工时用「CARVERS 地形 + 按来源分组的地物写」组装交付盒子。
///
/// [`merge_feature_writes`] 按来源中心的固定先后合、同格先写的赢：追加顺序
/// （`TaskId` 批处理顺序、1 线程还是 4 线程）不影响最终方块，结果逐字节确定。
///
/// Assemble the delivered box from CARVERS terrain + source-grouped feature
/// writes. [`merge_feature_writes`] merges in a fixed center order with
/// first-writer-wins, so append order (`TaskId` batching, 1 vs 4 threads) cannot
/// change the final blocks; results are byte-identical.
pub(crate) fn assemble_feature_column(
    config: &WorldGenConfig,
    terrain: &GeneratedChunk,
    groups: &mut Vec<FeatureWrites>,
) -> Result<Box<RegionColumn>, String> {
    let clone_scope = mc_bamboo_core::scope_profile::scope("assemble.clone_terrain");
    let mut chunk = terrain.clone();
    drop(clone_scope);
    merge_feature_writes(&mut chunk, groups.drain(..));
    build_region_column_in(&chunk, config.biome_count())
}

#[cfg(test)]
mod tests {
    use mc_bamboo_world::{MIN_Y, WORLD_HEIGHT};

    use super::*;
    use crate::world_options::LevelType;

    fn normal(seed: i64) -> WorldGenConfig {
        WorldGenConfig {
            seed,
            level_type: LevelType::Normal,
            ..WorldGenConfig::default()
        }
    }

    #[test]
    fn cached_template_cats_read_the_dispatched_moon_phase() {
        let cat = mc_bamboo_worldgen::structure::jigsaw::place::PlacedEntity {
            preceding_mobs: 0,
            finalize: true,
            block_pos: (1, 64, 1),
            x: 1.5,
            y: 64.0,
            z: 1.5,
            y_rot: 0.0,
            x_rot: 0.0,
            raw_y_rot: 0.0,
            tag: Tag::Compound(vec![("id".into(), Tag::String("minecraft:cat".into()))]),
        };
        let run = FeatureRun {
            deltas: Default::default(),
            marks: Default::default(),
            block_entities: Default::default(),
            entities: Vec::new(),
            templates: vec![cat; 64],
            entity_tags: Default::default(),
            ticks: Default::default(),
            center: None,
        };
        let config = normal(4);
        let from_cache = |clock| {
            run.writes(
                &config,
                ChunkPos::new(0, 0),
                CENTER,
                GenerationTime {
                    clock,
                    ..Default::default()
                },
            )
            .entity_tags
        };
        let black = |tags: &[Tag]| {
            tags.iter().filter(|tag| matches!(tag, Tag::Compound(fields)
            if fields.iter().any(|(k, v)| k == "variant" && matches!(v, Tag::String(name) if name == "minecraft:all_black")))).count()
        };
        let full = from_cache(0);
        let new_moon = from_cache(96_000);
        assert_eq!((full.len(), new_moon.len()), (64, 64));
        assert!(black(&full) > 0);
        assert_eq!(black(&new_moon), 0);
        assert_eq!(black(&from_cache(192_000)), black(&full));
    }

    /// 缓存的 processor_list 与每次重新解析逐项相同，且解析只发生一次。
    /// The cached processor list matches a fresh parse item for item.
    #[test]
    fn cached_processor_lists_match_a_fresh_parse() {
        let fresh = ProcessorLists::parse(
            mc_bamboo_worldgen::Worldgen::load()
                .unwrap()
                .raw()
                .get("processor_list")
                .unwrap(),
        )
        .unwrap();
        let config = WorldGenConfig::default();
        let cached = processor_lists(&config).unwrap();
        assert_eq!(
            cached.names().collect::<Vec<_>>(),
            fresh.names().collect::<Vec<_>>()
        );
        for name in fresh.names() {
            assert_eq!(
                format!("{:?}", cached.get(name)),
                format!("{:?}", fresh.get(name)),
                "{name}"
            );
        }
        // 两次调用拿到同一个进程级实例。
        // Two calls return the same process-wide instance.
        assert!(std::ptr::eq(cached, processor_lists(&config).unwrap()));
    }

    #[test]
    fn repeated_top_biomes_keep_all_quart_reads_and_first_occurrences() {
        use mc_bamboo_worldgen::feature::world::noise_biome_in;
        let mut sections = vec![(0..64).map(|i| i / 16 * 4 + i % 4).collect::<Vec<u32>>(); 24];
        sections[0][1] = 101;
        sections[4][63] = 102;
        let full = std::array::from_fn(|_| sections.clone());
        let compact = full.each_ref().map(|v| feature_biomes(v));
        assert_eq!(compact[CENTER].len(), 6);
        let distinct = |sections: &[Vec<u32>]| {
            let mut ids = Vec::new();
            for &id in sections.iter().flatten() {
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
            ids
        };
        assert_eq!(distinct(&full[CENTER]), distinct(&compact[CENTER]));
        for x in -4..8 {
            for y in -20..88 {
                for z in -4..8 {
                    assert_eq!(
                        noise_biome_in(&full, 0, 0, -64, x, y, z),
                        noise_biome_in(&compact, 0, 0, -64, x, y, z)
                    );
                }
            }
        }
    }

    #[test]
    fn converted_terrain_heights_match_a_fresh_scan() {
        let mut chunk = crate::worldgen::generate_chunk(&normal(42), 2, -3).unwrap();
        for row in &mut chunk.blocks {
            row.fill(mc_bamboo_data::state_cell(mc_bamboo_data::blocks::AIR));
        }
        for i in 1..256 {
            chunk.blocks[i][i] = mc_bamboo_data::state_cell(mc_bamboo_data::blocks::STONE);
            chunk.blocks[i + 1][i] = mc_bamboo_data::state_cell(mc_bamboo_data::blocks::OAK_LEAVES);
            chunk.blocks[i + 2][i] = mc_bamboo_data::state_cell(mc_bamboo_data::blocks::WATER);
        }
        for (name, map) in &mut chunk.heightmaps {
            let top = match *name {
                "OCEAN_FLOOR" | "OCEAN_FLOOR_WG" => 1,
                _ => 2,
            };
            map[0] = MIN_Y;
            for i in 1..256 {
                map[(i % 16) * 16 + i / 16] = MIN_Y + i as i32 + top + 1;
            }
        }
        let expected = prime_heightmaps(&chunk.blocks, MIN_Y, WORLD_HEIGHT);
        let actual = terrain_heights(&chunk).unwrap();
        assert_eq!(actual.world_surface_wg, expected.world_surface_wg);
        assert_eq!(actual.world_surface, expected.world_surface);
        assert_eq!(actual.ocean_floor_wg, expected.ocean_floor_wg);
        assert_eq!(actual.ocean_floor, expected.ocean_floor);
        assert_eq!(actual.motion_blocking, expected.motion_blocking);
        assert_eq!(
            actual.motion_blocking_no_leaves,
            expected.motion_blocking_no_leaves
        );
        chunk.heightmaps.get_mut("WORLD_SURFACE").unwrap().pop();
        assert!(terrain_heights(&chunk).is_none());
        chunk.heightmaps.clear();
        assert!(terrain_heights(&chunk).is_none());
    }

    /// 同一输入跑两遍 features，输出逐字节一致（随机源只从种子和坐标派生）。
    /// Two runs of `features` on the same input are byte-identical.
    #[test]
    fn features_are_deterministic() {
        let config = normal(2026);
        let view: [Arc<GeneratedChunk>; 9] = std::array::from_fn(|i| {
            let dz = i as i32 / 3 - 1;
            let dx = i as i32 % 3 - 1;
            cached_generate_chunk(&config, dx, dz).unwrap()
        });
        let (a, a_own) = run_features(&config, 0, 0, &view).unwrap();
        let (b, b_own) = run_features(&config, 0, 0, &view).unwrap();
        assert_eq!(a_own, b_own);
        assert_eq!(a.deltas, b.deltas);
    }

    /// 种子 42 的两座海底神殿：每座三只远古守卫者，类型 / 位置 / 持久 / 满血
    /// 都随交付盒子落到实体行里；方块结果不受影响。
    ///
    /// Seed 42's two ocean monuments: three elder guardians each, whose type,
    /// position, persistence and full health reach the delivered column's entity
    /// rows without changing any block.
    #[test]
    fn monument_elders_arrive_with_the_chunk() {
        use mc_bamboo_blocks::entity::store::KindPublic;
        use mc_bamboo_data::registries::entity_type;

        let config = normal(42);
        let mut total = 0;
        for (cx, cz) in [(-12, -148), (49, -11)] {
            // 官方景点 `spawnElder` 只把落点写进它所在的区块，所以扫整座神殿
            // 的 4×4 区块盒。每只实体恰好被一个中心记下一次。
            // `spawnElder` writes into the chunk owning the block position, so
            // scan the monument's 4×4 chunk box; each elder is recorded once.
            let mut seen = std::collections::BTreeSet::new();
            for dx in -2..=2 {
                for dz in -2..=2 {
                    let result = game_features(&config, cx + dx, cz + dz, None).unwrap();
                    for entity in &result.entities {
                        assert_eq!(entity.entity_type, entity_type::ELDER_GUARDIAN);
                        assert!(entity.persistence_required);
                        assert!(entity.full_health);
                        assert!(
                            seen.insert(entity.pos),
                            "elder recorded twice: {:?}",
                            entity.pos
                        );
                    }
                }
            }
            assert_eq!(seen.len(), 3, "monument at ({cx},{cz}) has three elders");
            total += seen.len();
            // 交付盒子按归属区块分组：每只都写进它所在那格的实体表。
            // The delivered column groups by owning chunk: each elder lands
            // in the entity box of its own chunk.
            let mut by_chunk: std::collections::BTreeMap<
                ChunkPos,
                Vec<mc_bamboo_worldgen::feature::GeneratedEntity>,
            > = std::collections::BTreeMap::new();
            for &(x, y, z) in &seen {
                by_chunk
                    .entry(ChunkPos::new(x >> 4, z >> 4))
                    .or_default()
                    .push(mc_bamboo_worldgen::feature::GeneratedEntity {
                        entity_type: entity_type::ELDER_GUARDIAN,
                        pos: (x, y, z),
                        persistence_required: true,
                        full_health: true,
                    });
            }
            for entities in by_chunk.values() {
                let column = crate::worldgen::build_region_column(&GeneratedChunk {
                    blocks: vec![
                        vec![mc_bamboo_data::state_cell(mc_bamboo_data::blocks::AIR); 256];
                        WORLD_HEIGHT as usize
                    ],
                    biomes: vec![vec![0; 64]; mc_bamboo_world::SECTION_COUNT],
                    heightmaps: Default::default(),
                    post_processing: Vec::new(),
                    block_entities: Vec::new(),
                    entities: entities.clone(),
                    dimension: mc_bamboo_core::DimId::Overworld,
                    entity_tags: Vec::new(),
                    ticks: Vec::new(),
                })
                .unwrap();
                let rows = column.parts().entities.rows();
                assert_eq!(rows.len(), entities.len());
                for row in rows {
                    let KindPublic::Mob(mob) = &row.public.kind else {
                        panic!("structure entity is not a mob");
                    };
                    assert_eq!(
                        mob.mob_type,
                        mc_bamboo_blocks::entity::mob::MobType::ElderGuardian
                    );
                    assert!(mob.persistence_required);
                    assert_eq!(mob.health, 80.0);
                }
            }
        }
        assert_eq!(total, 6);
    }

    /// 结构区块跑完游戏里完整流水线不报错：起点/引用/Beardifier/features 全链路。
    /// The full game pipeline runs on a structure chunk without errors.
    #[test]
    fn game_pipeline_runs_on_a_structure_chunk() {
        let config = normal(42);
        let result = game_pipeline(&config, 4, 0).unwrap();
        assert!(
            !result.starts.is_empty(),
            "chunk (4,0) has a mineshaft start"
        );
        assert_eq!(result.blocks.len(), 9);
        assert_eq!(result.blocks[4].len(), WORLD_HEIGHT as usize);
    }

    /// 同一个中心，输入视图用 EMPTY 地形与真实 Beardifier 地形时，`run_features`
    /// 给出的写增量不同：所有视图都必须走同一个带 Beardifier 的地形入口，否则
    /// 哪一份先到（调度）会改变结果。
    #[test]
    fn neighbor_spills_depend_on_which_terrain_snapshot_arrives() {
        use mc_bamboo_worldgen::beardifier::Beardifier;
        let config = normal(42);
        // 一个有 trial_chambers 起点的区块，Beardifier 非空。
        let (cx, cz) = (17, 7);
        let refs = crate::worldgen_structures::structure_references_stage(&config, cx, cz).unwrap();
        let beard = crate::worldgen_structures::beardifier_for_chunk(&config, cx, cz, &refs)
            .unwrap()
            .unwrap_or_else(|| Beardifier::for_structures_in_chunk(cx, cz, &[]));
        let empty = crate::worldgen::generate_chunk(&config, cx, cz).unwrap();
        let real =
            crate::worldgen::generate_chunk_with_beardifier(&config, cx, cz, Some(&beard)).unwrap();
        let mut differing = 0usize;
        for (a, b) in empty.blocks.iter().zip(&real.blocks) {
            differing += a.iter().zip(b).filter(|(x, y)| x != y).count();
        }
        assert!(
            differing > 0,
            "the Beardifier must change terrain on a structure chunk"
        );
        // 若把真实地形喂给邻居重算、EMPTY 地形喂给中心，两侧的结果必然不同：
        // 这就是必须由依赖表固定下来的读写竞争。
        let view_empty = std::array::from_fn(|_| {
            Arc::new(GeneratedChunk {
                blocks: empty.blocks.clone(),
                biomes: empty.biomes.clone(),
                heightmaps: Default::default(),
                post_processing: Vec::new(),
                block_entities: Vec::new(),
                entities: Vec::new(),
                dimension: mc_bamboo_core::DimId::Overworld,
                entity_tags: Vec::new(),
                ticks: Vec::new(),
            })
        });
        let view_real = std::array::from_fn(|_| {
            Arc::new(GeneratedChunk {
                blocks: real.blocks.clone(),
                biomes: real.biomes.clone(),
                heightmaps: Default::default(),
                post_processing: Vec::new(),
                block_entities: Vec::new(),
                entities: Vec::new(),
                dimension: mc_bamboo_core::DimId::Overworld,
                entity_tags: Vec::new(),
                ticks: Vec::new(),
            })
        });
        let (a, _) = run_features(&config, cx, cz, &view_empty).unwrap();
        let (b, _) = run_features(&config, cx, cz, &view_real).unwrap();
        assert_ne!(
            a.deltas, b.deltas,
            "different terrain snapshots must produce different neighbor deltas"
        );
    }

    /// 全进程地物结果缓存：命中给的写增量和现算一遍逐条相同。种子只在这条测试里
    /// 用，别的测试并行跑也碰不到这些键。
    /// The shared feature cache returns exactly what a fresh run computes. The
    /// seed is private to this test, so parallel tests never touch these keys.
    #[test]
    fn feature_cache_hit_equals_a_fresh_run() {
        let config = normal(0x0fea_7c0c);
        let (cx, cz) = (5, -3);
        let view = build_view(&config, cx, cz).unwrap();
        let (fresh, own) = run_features(&config, cx, cz, &view).unwrap();
        let first = cached_feature_run(&config, cx, cz).unwrap();
        let again = cached_feature_run(&config, cx, cz).unwrap();
        for index in 0..9 {
            if index == CENTER {
                continue;
            }
            assert_eq!(first.deltas[index], fresh.deltas[index], "cell {index}");
            assert_eq!(again.deltas[index], fresh.deltas[index], "cell {index}");
        }
        // 中心格是中心自己的地物写，等于对干净地形逐格比出来的那份。
        // The center cell holds the center's own writes against clean terrain.
        let full = game_features(&config, cx, cz, None).unwrap().blocks;
        let mut expected = Vec::new();
        for (y, (before, after)) in view[CENTER].blocks.iter().zip(&full[CENTER]).enumerate() {
            for column in (0..256).filter(|&column| before[column] != after[column]) {
                let (x, z) = (column as i32 / 16, column as i32 % 16);
                let y = MIN_Y + y as i32;
                expected.push((cx * 16 + x, y, cz * 16 + z, u32::from(after[column])));
            }
        }
        assert_eq!(own, expected);
        assert!(!own.is_empty(), "the test center must write into itself");
        assert_eq!(first.center_writes(), own);
        assert_eq!(again.center_writes(), own);
        assert!(
            (0..9).any(|index| index != CENTER && !fresh.deltas[index].is_empty()),
            "the test center must spill into some neighbor"
        );
    }

    /// 按依赖释放：3×3 个区块都完工，这个中心的地物结果才删；删了再要，
    /// 现算出来的和原来逐条相同。
    ///
    /// Dependency release: a center's feature result goes only once all 3×3
    /// chunks are assembled; asking again recomputes identical writes.
    #[test]
    fn feature_run_is_released_when_its_3x3_is_assembled() {
        let config = normal(0x0fea_7c0e);
        let (cx, cz) = (12, 6);
        let cached = |config: &WorldGenConfig| {
            let key = feature_cache_key(config, cx, cz);
            let shard = feature_shards()[feature_shard_index(&key)].lock().unwrap();
            shard.entries.contains_key(&key)
        };
        let first = cached_feature_run(&config, cx, cz).unwrap();
        let positions: Vec<ChunkPos> = (-1..=1)
            .flat_map(|dz| (-1..=1).map(move |dx| ChunkPos::new(cx + dx, cz + dz)))
            .collect();
        crate::worldgen_cache::chunk_finished(&config, ChunkPos::new(cx + 2, cz));
        for &pos in &positions[..8] {
            crate::worldgen_cache::chunk_finished(&config, pos);
        }
        assert!(cached(&config), "one chunk of the 3x3 is not assembled");
        crate::worldgen_cache::chunk_finished(&config, positions[8]);
        assert!(!cached(&config), "the whole 3x3 is assembled");
        let again = cached_feature_run(&config, cx, cz).unwrap();
        assert!(!Arc::ptr_eq(&first, &again), "recomputed after the release");
        assert_eq!(first.deltas, again.deltas);
        assert_eq!(first.center_writes(), again.center_writes());
        assert_eq!(first.marks, again.marks);
    }

    /// 上限为 0 时不留条目，计算方自己的占位也拿掉；别人的新占位不动。
    /// A zero limit keeps no entry and drops the computer's own placeholder,
    /// but leaves a newer placeholder from someone else alone.
    #[test]
    fn a_zero_limit_keeps_neither_entry_nor_placeholder() {
        let key = feature_cache_key(&normal(0x0fea_0000), 3, -4);
        let run = Arc::new(FeatureRun {
            center: None,
            deltas: Default::default(),
            marks: Default::default(),
            block_entities: Default::default(),
            entities: Default::default(),
            templates: Default::default(),
            entity_tags: Default::default(),
            ticks: Default::default(),
        });
        let shard = std::sync::Mutex::new(FeatureShard::default());
        let ours: FeatureSlot = Arc::new(OnceLock::new());
        shard
            .lock()
            .unwrap()
            .inflight
            .insert(key.clone(), Arc::clone(&ours));
        assert!(!commit_feature_run(&shard, key.clone(), &ours, &run, 0));
        {
            let shard = shard.lock().unwrap();
            assert!(shard.entries.is_empty() && shard.inflight.is_empty());
        }
        let newer: FeatureSlot = Arc::new(OnceLock::new());
        shard
            .lock()
            .unwrap()
            .inflight
            .insert(key.clone(), Arc::clone(&newer));
        assert!(!commit_feature_run(&shard, key.clone(), &ours, &run, 0));
        assert!(shard.lock().unwrap().inflight.contains_key(&key));
        assert!(commit_feature_run(
            &shard,
            key.clone(),
            &newer,
            &run,
            1 << 20
        ));
        assert!(shard.lock().unwrap().entries.contains_key(&key));
    }

    /// 多条线程同时要同一个中心：只有一条真正去算，其余等它，拿到的是同一个
    /// `Arc`（各算各的会是不同的分配）。
    /// Threads asking for the same center at once share one computation: every
    /// caller gets the very same `Arc`.
    #[test]
    fn concurrent_feature_runs_share_one_computation() {
        let config = normal(0x0fea_7c0d);
        let barrier = std::sync::Barrier::new(6);
        let runs: Vec<Arc<FeatureRun>> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..6)
                .map(|_| {
                    scope.spawn(|| {
                        barrier.wait();
                        cached_feature_run(&config, -7, 11).unwrap()
                    })
                })
                .collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });
        for run in &runs[1..] {
            assert!(Arc::ptr_eq(run, &runs[0]), "a caller recomputed the center");
        }
    }

    /// 写增量落进方块数组后能读回来。
    /// Deltas round-trip through the block arrays.
    #[test]
    fn apply_deltas_writes_the_expected_cells() {
        let config = normal(1);
        let mut chunk = (*cached_generate_chunk(&config, 0, 0).unwrap()).clone();
        apply_deltas(&mut chunk, &[(3, 40, 5, 12345), (0, MIN_Y, 0, 999)]);
        assert_eq!(chunk.blocks[(40 - MIN_Y) as usize][3 * 16 + 5], 12345);
        assert_eq!(chunk.blocks[0][0], 999);
    }

    /// `features` 阶段真的会放地物：中心自己的方块相对 CARVERS 地形有变化，
    /// 写增量非空（否则整条 features 接入就是空转）。
    /// The `features` stage really places features: the center's blocks differ
    /// from CARVERS terrain and the writes are non-empty (guard against a no-op).
    #[test]
    fn features_stage_places_blocks() {
        let config = normal(2026);
        let view = build_view(&config, 0, 0).unwrap();
        let (result, writes) = run_features(&config, 0, 0, &view).unwrap();
        assert!(
            !writes.is_empty(),
            "ores should change some center blocks (unsupported={})",
            result.unsupported
        );
    }

    #[test]
    fn center_deltas_preserve_sparse_and_dense_layer_order() {
        let config = normal(2026);
        let (cx, cz) = (-2, 5);
        let view = build_view(&config, cx, cz).unwrap();
        let terrain = Arc::clone(&view[CENTER]);
        let mut layers = ChunkLayers::new(&terrain.blocks);
        layers.set(7, 9, u32::from(terrain.blocks[7][9]));
        assert!(center_writes(cx, cz, &terrain, &layers).is_empty());
        let top = terrain.blocks.len() - 1;
        let mut expected = Vec::new();
        for y in [0, 3, top] {
            for column in 0..256 {
                if y != 3 && ![0, 15, 16, 247, 255].contains(&column) {
                    continue;
                }
                let state = u32::from(terrain.blocks[y][column]) ^ 1;
                layers.set(y, column, state);
                expected.push((
                    cx * 16 + (column / 16) as i32,
                    terrain.level_height().min_y() + y as i32,
                    cz * 16 + (column % 16) as i32,
                    state,
                ));
            }
        }
        assert_eq!(center_writes(cx, cz, &terrain, &layers), expected);
    }

    /// 同一格多次写按来源中心的固定先后、先写的赢：中心自己最先，邻居按
    /// `(dz,dx)`；追加顺序不同不改变最终方块；同一来源对同一格写两次时以它
    /// 最后写下的那条为该中心的最终状态。
    /// First-writer-wins by source order: the center first, then neighbors in
    /// `(dz,dx)`; append order does not change the final blocks, and repeated
    /// writes from one source resolve to its last write.
    #[test]
    fn assemble_resolves_conflicts_by_first_writer() {
        let config = normal(7);
        let terrain = cached_generate_chunk(&config, 0, 0).unwrap();
        let groups = |order: &[u8]| {
            order
                .iter()
                .map(|&slot| FeatureWrites {
                    slot,
                    deltas: vec![(3, 0, 5, 100 + slot as u32), (slot as i32, 1, 6, 222)],
                    marks: Vec::new(),
                    block_entities: Vec::new(),
                    entities: Vec::new(),
                    entity_tags: Vec::new(),
                    ticks: Vec::new(),
                })
                .collect::<Vec<_>>()
        };
        let mut a = groups(&[CENTER as u8, 0, 8]);
        let mut b = groups(&[8, 0, CENTER as u8]);
        let mut c = groups(&[0, 8, CENTER as u8]);
        // 一个中心对同一格写了两次：以它最后写下的为准。
        // One center wrote the same cell twice: its last write is the final one.
        c.push(FeatureWrites {
            slot: CENTER as u8,
            deltas: vec![(3, 0, 5, 999)],
            marks: Vec::new(),
            block_entities: Vec::new(),
            entities: Vec::new(),
            entity_tags: Vec::new(),
            ticks: Vec::new(),
        });
        let ca = assemble_feature_column(&config, &terrain, &mut a).unwrap();
        let cb = assemble_feature_column(&config, &terrain, &mut b).unwrap();
        let cc = assemble_feature_column(&config, &terrain, &mut c).unwrap();
        assert_eq!(
            ca.parts().column.chunk().block(3, 0, 5),
            100 + CENTER as u32,
            "the center writes first even when appended last"
        );
        assert_eq!(
            cb.parts().column.chunk().block(3, 0, 5),
            100 + CENTER as u32,
            "group order does not matter"
        );
        assert_eq!(
            cc.parts().column.chunk().block(3, 0, 5),
            999,
            "a source's last write to a cell is its final state"
        );
        assert_eq!(
            ca.parts().column.chunk().block(3, 0, 5),
            cb.parts().column.chunk().block(3, 0, 5)
        );
        for (wa, wb) in [(ca.parts().column.chunk(), cb.parts().column.chunk())] {
            for y in MIN_Y..MIN_Y + WORLD_HEIGHT {
                for x in 0..16 {
                    for z in 0..16 {
                        assert_eq!(wa.block(x, y, z), wb.block(x, y, z), "at ({x},{y},{z})");
                    }
                }
            }
        }
    }

    /// 同一个中心的写增量（中心自己的写、8 份溢出）每格最多一条：中心写由
    /// 逐格比对得出，溢出由 `feature::world::last_writes` 收敛成最后一次写。
    /// Each source center's deltas contain at most one write per cell.
    #[test]
    fn feature_writes_have_one_write_per_source_and_cell() {
        let config = normal(0x0fea_7c0e);
        for &(cx, cz) in &[(5, -3), (6, -3), (5, -2)] {
            let groups = feature_writes_into(&config, cx, cz).unwrap();
            assert_eq!(groups.len(), 9);
            for group in &groups {
                let mut cells: std::collections::HashSet<(i32, i32, i32)> =
                    std::collections::HashSet::new();
                for &(x, y, z, _) in &group.deltas {
                    assert!(
                        cells.insert((x, y, z)),
                        "slot {} wrote a cell twice",
                        group.slot
                    );
                }
            }
        }
        assert!(
            feature_writes_into(&config, 5, -3)
                .unwrap()
                .iter()
                .any(|group| !group.deltas.is_empty()),
            "the test area must have feature writes"
        );
    }

    /// 合并规则和「按来源先后逐条写、同格只在第一次写时落下」等价，
    /// 且对分组顺序、缓存命中与否都不敏感（真实数据每个来源每格只有一条写）。
    /// The merge equals a literal sequential first-writer-wins pass and is
    /// insensitive to group order and cache hits (real data has one write per
    /// source per cell).
    #[test]
    fn merge_feature_writes_matches_a_sequential_first_pass() {
        let config = normal(0x0fea_7c0f);
        let terrain = cached_generate_chunk(&config, 0, 0).unwrap();
        let groups = feature_writes_into(&config, 0, 0).unwrap();
        let mut chunk = (*terrain).clone();
        merge_feature_writes(&mut chunk, groups.iter().cloned());
        let mut expected = (*terrain).clone();
        let mut written = std::collections::HashSet::new();
        let mut ordered = groups.clone();
        ordered.sort_by_key(|group| (u8::from(group.slot != CENTER as u8), group.slot));
        for group in ordered {
            for &(x, y, z, state) in &group.deltas {
                if written.insert((x, y, z)) {
                    apply_deltas(&mut expected, &[(x, y, z, state)]);
                }
            }
        }
        assert_eq!(chunk.blocks, expected.blocks);
        let mut reversed = groups;
        reversed.reverse();
        let mut again = (*terrain).clone();
        merge_feature_writes(&mut again, reversed);
        assert_eq!(again.blocks, expected.blocks);
    }

    /// 方块和方块实体的归属和逐格定义一致：每格取排在最前的来源的最后一次写，方块实体
    /// 只留赢家的；没人改过方块的格子取排在最前的方块实体。含同一来源分几组、重复写、越界
    /// 的 y 和原有的方块实体。
    ///
    /// Blocks and block entities follow the per-cell definition: each cell takes the last write
    /// of the first source in order and keeps only the winner's block entity; cells without a
    /// block write take the first block entity in order. Covers several groups per source,
    /// repeated writes, out-of-range y and block entities already present.
    #[test]
    fn merge_feature_writes_matches_the_per_cell_definition() {
        let mut state = 0x9E37_79B9_u64;
        let mut next = |bound: u64| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            (state >> 33) % bound
        };
        for _ in 0..200 {
            let cell = |next: &mut dyn FnMut(u64) -> u64| {
                (
                    next(3) as i32 - 16,
                    MIN_Y - 1 + next(4) as i32,
                    next(3) as i32 + 32,
                )
            };
            let groups: Vec<FeatureWrites> = (0..12)
                .map(|_| FeatureWrites {
                    slot: next(9) as u8,
                    deltas: (0..next(8))
                        .map(|_| {
                            let (x, y, z) = cell(&mut next);
                            (x, y, z, next(1000) as u32 + 1)
                        })
                        .collect(),
                    marks: Vec::new(),
                    block_entities: (0..next(3))
                        .map(|_| (cell(&mut next), Tag::Int(next(1000) as i32)))
                        .collect(),
                    entities: Vec::new(),
                    entity_tags: Vec::new(),
                    ticks: Vec::new(),
                })
                .collect();
            let kept = (cell(&mut next), Tag::Int(-1));
            let mut chunk = GeneratedChunk {
                blocks: vec![vec![0_u16; 256]; WORLD_HEIGHT as usize],
                biomes: Vec::new(),
                heightmaps: Default::default(),
                post_processing: Vec::new(),
                block_entities: vec![kept.clone()],
                entities: Vec::new(),
                dimension: mc_bamboo_core::DimId::Overworld,
                entity_tags: Vec::new(),
                ticks: Vec::new(),
            };
            merge_feature_writes(&mut chunk, groups.iter().cloned());

            let mut entities = std::collections::BTreeMap::from([kept]);
            for x in -16..-13 {
                for y in MIN_Y - 1..MIN_Y + 3 {
                    for z in 32..35 {
                        let at = (x, y, z);
                        let order = std::iter::once(CENTER as u8).chain((0..9).filter(|&s| s != 4));
                        let writes = |slot: u8| {
                            let mine = groups.iter().filter(move |group| group.slot == slot);
                            mine.flat_map(|group| &group.deltas)
                                .rfind(|write| y >= MIN_Y && (write.0, write.1, write.2) == at)
                        };
                        let entity = |slot: u8| {
                            let mine = groups.iter().filter(move |group| group.slot == slot);
                            mine.flat_map(|group| &group.block_entities)
                                .rfind(|(pos, _)| *pos == at)
                        };
                        let winner = order.clone().find(|&slot| writes(slot).is_some());
                        if y >= MIN_Y {
                            let state = winner.map_or(0, |slot| writes(slot).unwrap().3);
                            let layer = &chunk.blocks[(y - MIN_Y) as usize];
                            assert_eq!(
                                u32::from(layer[((x & 15) * 16 + (z & 15)) as usize]),
                                state
                            );
                        }
                        let placed = match winner {
                            Some(slot) => entity(slot),
                            None => order.clone().find_map(entity),
                        };
                        if let Some((_, tag)) = placed {
                            entities.insert(at, tag.clone());
                        }
                    }
                }
            }
            let mut result = chunk.block_entities;
            result.sort_by_key(|(at, _)| *at);
            assert_eq!(result, entities.into_iter().collect::<Vec<_>>());
        }
    }

    /// `PostProcessing` 合并：已有的表在前，来源按「中心先、slot 升序」追加，
    /// 组内保持顺序和重复，与分组传入顺序无关。
    /// PostProcessing merge: the existing table first, sources appended center
    /// first then ascending slot, in-group order and duplicates kept, independent
    /// of the order groups arrive in.
    #[test]
    fn merge_feature_writes_appends_marks_in_source_order() {
        let base = GeneratedChunk {
            blocks: vec![vec![0_u16; 256]; WORLD_HEIGHT as usize],
            biomes: Vec::new(),
            heightmaps: Default::default(),
            post_processing: vec![(0, 1, 0)],
            block_entities: Vec::new(),
            entities: Vec::new(),
            dimension: mc_bamboo_core::DimId::Overworld,
            entity_tags: Vec::new(),
            ticks: Vec::new(),
        };
        let group = |slot: u8, marks: Vec<(i32, i32, i32)>| FeatureWrites {
            slot,
            deltas: Vec::new(),
            marks,
            block_entities: Vec::new(),
            entities: Vec::new(),
            entity_tags: Vec::new(),
            ticks: Vec::new(),
        };
        let groups = vec![
            group(7, vec![(7, 0, 0)]),
            group(0, vec![(0, 0, 0), (0, 0, 0)]),
            group(CENTER as u8, vec![(4, 2, 0), (4, 1, 0)]),
            group(2, Vec::new()),
        ];
        let expected = vec![
            (0, 1, 0),
            (4, 2, 0),
            (4, 1, 0),
            (0, 0, 0),
            (0, 0, 0),
            (7, 0, 0),
        ];
        let mut chunk = base.clone();
        merge_feature_writes(&mut chunk, groups.iter().cloned());
        assert_eq!(chunk.post_processing, expected);
        let mut reversed = base;
        merge_feature_writes(&mut reversed, groups.into_iter().rev());
        assert_eq!(reversed.post_processing, expected);
    }

    /// 每个来源记进目标区块的标记都落在目标区块里，且不重复带上输入地形的标记。
    /// Every source's marks land inside the target chunk and never repeat the
    /// input terrain marks.
    #[test]
    fn feature_marks_land_in_the_target_chunk() {
        let config = normal(0x0fea_7c10);
        let (cx, cz) = (3, -2);
        let groups = feature_writes_into(&config, cx, cz).unwrap();
        let terrain = cached_generate_chunk(&config, cx, cz).unwrap();
        let mut total = 0;
        for group in &groups {
            for &(x, _, z) in &group.marks {
                assert_eq!((x >> 4, z >> 4), (cx, cz), "slot {}", group.slot);
            }
            total += group.marks.len();
        }
        let mut chunk = (*terrain).clone();
        merge_feature_writes(&mut chunk, groups);
        assert_eq!(
            chunk.post_processing.len(),
            terrain.post_processing.len() + total
        );
        assert_eq!(
            &chunk.post_processing[..terrain.post_processing.len()],
            terrain.post_processing.as_slice()
        );
    }
}
