//! `ChunkGenerator.applyBiomeDecoration` 里「每个 decoration step 先放结构件、再放地物」
//! 的结构放置入口。
//!
//! 官方把 `structuresRegistry` 按 `structure.step().ordinal()` 分组，per-step 局部
//! `index`（从 0 起，和地物的全局 index 分开）用 `setFeatureSeed(decorationSeed,
//! index, step)` 播种，再对 `structureManager.startsForStructure(...)` 的每个起点跑
//! `StructureStart.placeInChunk`。本模块只放结构件的方块，返回每个结构放置了多少
//! 结构件供对拍统计。
//!
//! The structure-placement half of `ChunkGenerator.applyBiomeDecoration`'s per-step
//! loop: structs are grouped by `structure.step().ordinal()`, seeded with a per-step
//! local index, and `StructureStart.placeInChunk` runs before the step's features.

use std::{borrow::Cow, cell::RefCell, collections::BTreeMap, sync::Arc};

use mc_bamboo_blocks::LegacyRandom;

use crate::{
    feature::{
        FeatureChunks,
        placement::PlacementEnv,
        provider::WorldGenerationContext,
        registry::Registry,
        ticks::GeneratedTick,
        world::{FeatureWorld, HeightmapKind},
    },
    random::{Random, WorldgenRandom, XoroshiroRandom},
    structure::{
        jigsaw::{self},
        piece_place::{self, PieceLevel},
        pieces::{self, Piece, intersects},
        pipeline::{StartPieces as GeneratedPieces, WorldStructureStarts},
        post_process,
        processor::{BlockSetRef, BlockStateSpec, ProcessorListRef, ProcessorLists},
        processor_apply::{self, PlaceSettings as ProcessorPlaceSettings},
        template::StructureTemplate,
        template_place,
    },
};

// 对拍改坏确认：关掉结构件的 `SHAPE_CHECK_BLOCKS` 标记。
// Oracle break confirmation: suppress structure-piece `SHAPE_CHECK_BLOCKS` marks.
#[cfg(feature = "perf")]
thread_local! {
    static SKIP_SHAPE_CHECK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// 关掉 / 恢复结构件的 `PostProcessing` 形状检查标记；仅供对拍改坏确认。
/// Disable / restore structure-piece `PostProcessing` shape-check marks;
/// only for the oracle's break confirmation.
#[cfg(feature = "perf")]
pub fn set_skip_shape_check(skip: bool) {
    SKIP_SHAPE_CHECK.with(|slot| slot.set(skip));
}

/// 当前是否关掉了结构件的形状检查标记；`place.rs` 复用同一个开关。
/// Whether structure-piece shape-check marks are currently suppressed;
/// `place.rs` shares the switch.
#[cfg(feature = "perf")]
pub(crate) fn skip_shape_check_public() -> bool {
    SKIP_SHAPE_CHECK.with(|slot| slot.get())
}

#[cfg(not(feature = "perf"))]
pub(crate) const fn skip_shape_check_public() -> bool {
    false
}

/// 放置已经逐方块对拍过的结构类型，26.3 原版的 16 种都在里面；不在表里的类型
/// 起点和引用照官方生成，放置标 `unsupported` 跳过。
///
/// Structure types whose placement is verified block-for-block; all 16 vanilla 26.3
/// types are listed. Other types still get starts and references, but their placement is
/// skipped as `unsupported`.
pub const PLACEABLE_TYPES: &[&str] = &[
    "minecraft:jigsaw",
    "minecraft:mineshaft",
    "minecraft:stronghold",
    "minecraft:ocean_monument",
    "minecraft:woodland_mansion",
    "minecraft:igloo",
    "minecraft:shipwreck",
    "minecraft:ocean_ruin",
    "minecraft:desert_pyramid",
    "minecraft:jungle_temple",
    "minecraft:swamp_hut",
    "minecraft:buried_treasure",
    "minecraft:ruined_portal",
    "minecraft:fortress",
    "minecraft:nether_fossil",
    "minecraft:end_city",
];

/// 一次 `features` 调用里要放的结构（按 step 分组的输入 + 汇聚的统计）。
///
/// Structure placement inputs for one `features` call, grouped by step, plus the
/// accumulated statistics.
/// `FeaturePoolElement.place` 需要的地物上下文：官方把
/// `StructureStart.placeInChunk` 的那同一个 `WorldgenRandom` 传给
/// `PlacedFeature.place(level, generator, random, piecePos)`。
///
/// Context needed by `FeaturePoolElement.place`: vanilla hands the very same
/// `WorldgenRandom` from `StructureStart.placeInChunk` to `PlacedFeature.place`.
pub struct FeaturePlacementContext<'a> {
    pub registry: &'a Registry,
    pub samplers: &'a crate::settings::Samplers,
    pub biomes: &'a crate::biome_manager::BiomeManager<'a>,
    pub generation: WorldGenerationContext,
    pub flat: Option<&'a crate::feature::flat::FlatDecoration<'a>>,
    pub region_random: &'a Random,
    /// 3×3 quart 群系格，`BiomeFilter` 用。
    pub feature_chunks: &'a FeatureChunks,
}

pub struct StructurePlacement<'a> {
    groups: Vec<StepStructure<'a>>,
    processor_lists: Cow<'a, ProcessorLists>,
    seed: i64,
    /// 对拍改坏确认要跳过的结构类型 ID；正常路径为 `None`。
    /// Structure type ID to skip for the oracle's break confirmation.
    skip_type: Option<String>,
    /// 逐 step 累计的放置次数，供对拍确认每类结构真的被放到。
    pub stats: RefCell<PlaceStats>,
}

impl StructurePlacement<'_> {
    /// 逐结构类型的放置次数，对拍完成后读出来写进报告。
    ///
    /// Per-structure-type placement counts, read after the oracle run.
    pub fn placed_pieces(&self) -> BTreeMap<String, usize> {
        self.stats.borrow().placed_pieces.clone()
    }

    /// 因 unsupported 跳过的结构件次数。
    ///
    /// Number of pieces skipped as unsupported.
    pub fn unsupported_pieces(&self) -> usize {
        self.stats.borrow().unsupported_pieces
    }

    /// 汇总一份统计（游戏侧 `features_with_structures` 交回调用方）。
    ///
    /// Snapshot the accumulated stats (`features_with_structures` hands this back).
    pub fn total_stats(&self) -> PlaceStats {
        self.stats.borrow().clone()
    }
}

impl<'a> StructurePlacement<'a> {
    pub fn new(groups: Vec<StepStructure<'a>>, processor_lists: ProcessorLists, seed: i64) -> Self {
        Self::with_lists(groups, Cow::Owned(processor_lists), seed)
    }

    /// 生成任务可以直接借用只读处理器表。
    /// A generation job can borrow the read-only processor lists.
    pub fn with_lists(
        groups: Vec<StepStructure<'a>>,
        processor_lists: Cow<'a, ProcessorLists>,
        seed: i64,
    ) -> Self {
        Self {
            groups,
            processor_lists,
            seed,
            skip_type: None,
            stats: RefCell::new(PlaceStats::default()),
        }
    }

    /// 对拍改坏确认：跳过一种结构类型的结构件放置，其它结构照常。
    /// Oracle break confirmation: skip one structure type, place the rest.
    pub fn skip_type(&mut self, type_id: &str) {
        self.skip_type = Some(type_id.to_owned());
    }

    /// 跑当前 step 的结构件放置，统计合进 [`Self::stats`]。
    ///
    /// Place this step's structures and merge the counts into `stats`.
    pub fn place(
        &self,
        world: &mut FeatureWorld<'_>,
        input: &FeatureChunks,
        step: usize,
        feature_ctx: Option<&FeaturePlacementContext<'_>>,
    ) -> Result<(), String> {
        let partial = place_step(
            world,
            input,
            self.seed,
            step,
            &self.groups,
            &self.processor_lists,
            self.skip_type.as_deref(),
            feature_ctx,
        )?;
        let mut stats = self.stats.borrow_mut();
        for (kind, count) in partial.placed_pieces {
            *stats.placed_pieces.entry(kind).or_default() += count;
        }
        for (kind, count) in partial.placed_blocks {
            *stats.placed_blocks.entry(kind).or_default() += count;
        }
        stats.unsupported_pieces += partial.unsupported_pieces;
        Ok(())
    }
}

/// 一个结构起点（按官方 `StructureStart.placeInChunk` 的输入）。
///
/// One structure start (the input of vanilla `StructureStart.placeInChunk`).
#[derive(Debug, Clone)]
pub struct StartInput {
    pub structure: String,
    /// 结构注册表条目的 `type` 字段（决定 `postProcess` 分派）。
    pub type_id: String,
    /// 起点所在区块；海底神殿要用它重建房间图。
    /// The source chunk; the ocean monument needs it to rebuild its room graph.
    pub source_x: i32,
    pub source_z: i32,
    /// 结构件列表。jigsaw 走模板链，其余走布局 `Piece`。
    pub pieces: StartPieces,
}

/// 一次 `place_start` 调用的公共输入与对拍开关。
/// Shared inputs and oracle-only switches for one `place_start` call.
#[derive(Clone, Copy)]
pub struct PlaceOptions<'a> {
    pub seed: i64,
    pub random: &'a WorldgenRandom,
    pub processor_lists: &'a ProcessorLists,
    /// 对拍改坏确认要跳过的结构类型 ID；正常路径为 `None`。
    /// Structure type ID to skip for break confirmation.
    pub skip_type: Option<&'a str>,
    /// `FeaturePoolElement` 的地物上下文。
    pub feature_ctx: Option<&'a FeaturePlacementContext<'a>>,
    live_level: bool,
}

/// 放置阶段看到的结构件集合。
///
/// The piece collection the placement stage sees.
#[derive(Debug, Clone)]
pub enum StartPieces {
    Layout(Vec<Piece>),
    Jigsaw(Vec<jigsaw::Piece>),
    /// 生成期共享来源区块的起点，按 `StartInput::structure` 取出原始结构件列表。
    /// Share the source chunk's starts and resolve the original list by structure name.
    Shared(Arc<WorldStructureStarts>),
    /// 读盘只恢复了基类字段：不能放，标 unsupported 跳过。
    Sparse,
}

enum PieceView<'a> {
    Layout(&'a [Piece]),
    Jigsaw(&'a [jigsaw::Piece]),
    Sparse,
}

impl StartInput {
    fn pieces(&self) -> PieceView<'_> {
        match &self.pieces {
            StartPieces::Layout(pieces) => PieceView::Layout(pieces),
            StartPieces::Jigsaw(pieces) => PieceView::Jigsaw(pieces),
            StartPieces::Sparse => PieceView::Sparse,
            StartPieces::Shared(starts) => match starts.get(&self.structure).map(|s| &s.pieces) {
                Some(GeneratedPieces::Layout(pieces)) => PieceView::Layout(pieces),
                Some(GeneratedPieces::Jigsaw(pieces)) => PieceView::Jigsaw(pieces),
                Some(GeneratedPieces::Sparse(_)) | None => PieceView::Sparse,
            },
        }
    }
}

/// 一个 step 的结构放置统计，对拍用它确认每类结构至少真的被放了一次。
///
/// Per-step placement counts; the oracle uses them to prove each structure type
/// really got placed.
#[derive(Debug, Default, Clone)]
pub struct PlaceStats {
    /// `structure type -> 跑过 postProcess 的结构件次数`。
    pub placed_pieces: BTreeMap<String, usize>,
    /// `structure type -> 结构件写过的方块次数`（含写空气、含重复写）。
    /// `structure type -> block writes made by its pieces`.
    pub placed_blocks: BTreeMap<String, usize>,
    /// 因 unsupported 跳过的结构件次数。
    pub unsupported_pieces: usize,
}

/// 一个结构在 `structuresByStep` 里的条目。
///
/// One entry in `structuresByStep`.
pub struct StepStructure<'a> {
    pub structure: &'a str,
    /// `structure.step()` 的 `Decoration` 序号。
    pub step: usize,
    pub starts: &'a [StartInput],
}

/// 把结构按 `step` 分组，组的遍历序是结构注册名（官方 `Registry.stream()` 顺序），
/// 组内保持注册顺序；局部 index 从 0 起，和地物的全局 index 无关。
///
/// Group structures by `step`; group order is the structure registry name order
/// (`Registry.stream()`), with a per-step local index independent of features.
// 参数是官方 `applyBiomeDecoration` 在这条路径上的全部输入，拆开只会掩盖调用关系。
#[allow(clippy::too_many_arguments)]
pub fn place_step(
    world: &mut FeatureWorld<'_>,
    input: &FeatureChunks,
    seed: i64,
    step: usize,
    structures: &[StepStructure<'_>],
    processor_lists: &ProcessorLists,
    skip_type: Option<&str>,
    feature_ctx: Option<&FeaturePlacementContext<'_>>,
) -> Result<PlaceStats, String> {
    let mut stats = PlaceStats::default();
    // `applyBiomeDecoration` 的那一个随机源是
    // `new WorldgenRandom(new XoroshiroRandomSource(RandomSupport.generateUniqueSeed()))`
    // （字节码 90-104）；结构分支和地物分支共用它。不是 LegacyRandomSource：
    // 后者会让 `nextInt` / `nextFloat` 走另一条 LCG 序列。
    let random = WorldgenRandom::new(Random::Xoroshiro(XoroshiroRandom::new(0)));
    let decoration_seed =
        random.set_decoration_seed(seed, input.center_x * 16, input.center_z * 16);
    let options = PlaceOptions {
        seed,
        random: &random,
        processor_lists,
        skip_type,
        feature_ctx,
        live_level: false,
    };
    let mut local_index = 0_i32;
    for group in structures {
        // 官方按 `structure.step().ordinal()` 分组，所以这里只跑属于当前 step 的。
        if group.step != step {
            continue;
        }
        random.set_feature_seed(decoration_seed, local_index, step as i32);
        local_index += 1;
        for start in group.starts {
            place_start(world, input, start, &mut stats, options, None)?;
        }
    }
    Ok(stats)
}

/// 以实时世界的随机源和区块范围放置一个命令起点。
///
/// Place a command start with the live level's random source and chunk bounds.
pub fn place_command_start(
    world: &mut FeatureWorld<'_>,
    input: &FeatureChunks,
    start: &StartInput,
    layout: &mut [Piece],
    random: &WorldgenRandom,
    processor_lists: &ProcessorLists,
    context: &FeaturePlacementContext<'_>,
) -> Result<(), String> {
    let mut stats = PlaceStats::default();
    place_start(
        world,
        input,
        start,
        &mut stats,
        PlaceOptions {
            seed: world.seed,
            random,
            processor_lists,
            skip_type: None,
            feature_ctx: Some(context),
            live_level: true,
        },
        Some(layout),
    )?;
    if stats.unsupported_pieces > 0 {
        return Err(format!("unsupported structure {}", start.structure));
    }
    Ok(())
}

/// `generateJigsaw` 在无限包围盒内放置单个拼图件。
///
/// `generateJigsaw` places each jigsaw piece without a clipping box.
pub fn place_command_jigsaw(
    world: &mut FeatureWorld<'_>,
    piece: &jigsaw::Piece,
    reference: (i32, i32, i32),
    random: &WorldgenRandom,
    processor_lists: &ProcessorLists,
    context: &FeaturePlacementContext<'_>,
    keep_jigsaws: bool,
) -> Result<(), String> {
    let bounds = [i32::MIN, i32::MIN, i32::MIN, i32::MAX, i32::MAX, i32::MAX];
    let inputs = JigsawPlaceInputs {
        keep_jigsaws,
        seed: world.seed,
        chunk_bb: &bounds,
        processor_lists,
        position: piece.position,
        rotation: piece.rotation.index() as u32,
        reference,
        random,
        feature_ctx: Some(context),
    };
    place_pool_element(world, &piece.element, &inputs)
}

/// `ChunkGenerator.getWritableArea(chunk)`：`FEATURES` 阶段传给 `placeInChunk` 的盒。
/// 用中心区块的整列盒（minY+1 起是官方 ProtoChunk 的 `getMinBuildHeight()+1`）。
///
/// `ChunkGenerator.getWritableArea(chunk)`: the box passed to `placeInChunk` during
/// FEATURES, the center chunk's full column.
fn writable_area(input: &FeatureChunks) -> [i32; 6] {
    [
        input.center_x * 16,
        input.min_y + 1,
        input.center_z * 16,
        input.center_x * 16 + 15,
        input.min_y + input.height - 1,
        input.center_z * 16 + 15,
    ]
}

/// 官方 `StructureStart.placeInChunk`：对每个与 `chunkBB` 相交的结构件跑
/// `postProcess`，最后 `structure.afterPlace`。
///
/// Vanilla `StructureStart.placeInChunk`: run `postProcess` on every piece whose box
/// intersects `chunkBB`, then `structure.afterPlace`.
fn place_start(
    world: &mut FeatureWorld<'_>,
    input: &FeatureChunks,
    start: &StartInput,
    stats: &mut PlaceStats,
    options: PlaceOptions<'_>,
    mut placed_layout: Option<&mut [Piece]>,
) -> Result<(), String> {
    if options.skip_type == Some(start.type_id.as_str()) {
        return Ok(());
    }
    let _scope = mc_bamboo_core::scope_profile::scope_with_prefix("place:", start.type_id.as_str());
    let mut chunk_bb = writable_area(input);
    if options.live_level {
        chunk_bb[1] -= 1;
        chunk_bb[4] += 1;
    }
    match start.pieces() {
        PieceView::Jigsaw(pieces) => {
            // `StructureStart.placeInChunk`：`referencePos` 是第一件包围盒的中心 X/Z 加它的
            // `minY`，所有结构件共用；`AxisAlignedLinearPosTest`（堡垒遗迹的 `high_rampart`）
            // 按它算距离。
            // `StructureStart.placeInChunk`: `referencePos` is the first piece's box centre
            // X/Z at its `minY`, shared by every piece; `AxisAlignedLinearPosTest` (the
            // bastion's `high_rampart`) measures distances from it.
            let reference = pieces.first().map(|piece| {
                let bb = piece.bounding_box;
                (
                    bb.min_x + (bb.max_x - bb.min_x + 1) / 2,
                    bb.min_y,
                    bb.min_z + (bb.max_z - bb.min_z + 1) / 2,
                )
            });
            for piece in pieces {
                if !jigsaw_intersects(piece, &chunk_bb) {
                    continue;
                }
                if !PLACEABLE_TYPES.contains(&start.type_id.as_str()) {
                    stats.unsupported_pieces += 1;
                    continue;
                }
                let before = world.write_count;
                let inputs = JigsawPlaceInputs {
                    keep_jigsaws: false,
                    seed: options.seed,
                    chunk_bb: &chunk_bb,
                    processor_lists: options.processor_lists,
                    position: piece.position,
                    rotation: piece.rotation.index() as u32,
                    reference: reference.unwrap_or(piece.position),
                    random: options.random,
                    feature_ctx: options.feature_ctx,
                };
                place_pool_element(world, &piece.element, &inputs)?;
                *stats
                    .placed_pieces
                    .entry(start.type_id.clone())
                    .or_default() += 1;
                *stats
                    .placed_blocks
                    .entry(start.type_id.clone())
                    .or_default() += world.write_count.saturating_sub(before);
            }
        }
        PieceView::Layout(pieces) => {
            let kind = layout_kind(&start.type_id);
            if kind.is_none() || !PLACEABLE_TYPES.contains(&start.type_id.as_str()) {
                stats.unsupported_pieces += pieces.len();
                return Ok(());
            }
            let kind = kind.unwrap_or_default();
            // 海底神殿的清单里只有 `MonumentBuilding` 一项，房间图/子件是它的私有
            // 字段，放置必须按 seed + 起点区块重建完整布局；`place_code_piece`
            // 对 `monument` 直接返回，就是为了避免按单个 `Piece` 反复放。
            // The monument's list holds only `MonumentBuilding`; its room graph and
            // children are private, so placement must rebuild the full layout from
            // the seed and source chunk instead of iterating pieces one by one.
            if kind == "monument" {
                let layout_random =
                    pieces::make_random(options.seed, start.source_x, start.source_z);
                let dir = pieces::HDir::random(&layout_random);
                let layout = pieces::ocean_monument::monument_layout(
                    &layout_random,
                    start.source_x * 16 - 29,
                    start.source_z * 16 - 29,
                    dir,
                );
                let place_random =
                    pieces::make_random(options.seed ^ 0x5DEECE66D, input.center_x, input.center_z);
                let before = world.write_count;
                // 海底神殿的件走 `StructurePiece.placeBlock` / `generateBox`（`flags=2`）。
                // Monument pieces use `StructurePiece.placeBlock` / `generateBox` (`flags=2`).
                let mut level = FeaturePieceLevel {
                    world,
                    world_random: WorldgenRandom::new(Random::Legacy(LegacyRandom::new(0))),
                    mark_shape_check: true,
                };
                let sea_level = level.world.sea_level;
                pieces::ocean_monument_place::place_in_chunk(
                    &layout,
                    &mut level,
                    chunk_bb,
                    sea_level,
                    if options.live_level {
                        options.random
                    } else {
                        &place_random
                    },
                );
                *stats
                    .placed_pieces
                    .entry(start.type_id.clone())
                    .or_default() += 1;
                *stats
                    .placed_blocks
                    .entry(start.type_id.clone())
                    .or_default() += level.world.write_count.saturating_sub(before);
                return Ok(());
            }
            let mut pyramid_after: Option<post_process::pyramid_after::PyramidAfterData> = None;
            for (index, original) in pieces.iter().enumerate() {
                let updated = placed_layout
                    .as_deref_mut()
                    .and_then(|pieces| pieces.get_mut(index));
                let bb = updated.as_ref().map_or(original.bb, |piece| piece.bb);
                if !intersects(&bb, &chunk_bb) {
                    continue;
                }
                let before = world.write_count;
                if let Some(data) = place_layout_piece(
                    world,
                    original,
                    updated,
                    kind,
                    &chunk_bb,
                    options.random,
                    options
                        .feature_ctx
                        .and_then(|ctx| ctx.registry.biomes.as_deref()),
                )? {
                    pyramid_after = Some(data);
                }
                *stats
                    .placed_pieces
                    .entry(start.type_id.clone())
                    .or_default() += 1;
                *stats
                    .placed_blocks
                    .entry(start.type_id.clone())
                    .or_default() += world.write_count.saturating_sub(before);
            }
            // `StructureStart.placeInChunk` 在所有件的 `postProcess` 之后调
            // `structure.afterPlace`。沙漠神殿用它放可疑的沙子 / 塌陷屋顶，
            // 只有落在写区里的位置才生效，所以只在起点区块看得到差异。
            // `StructureStart.placeInChunk` calls `structure.afterPlace` after all
            // pieces. The desert pyramid uses it for suspicious sand / the collapsed
            // roof, which only lands inside the writable area on the start chunk.
            if let Some(data) = pyramid_after {
                post_process::pyramid_after::after_place(world, options.seed, &chunk_bb, &data);
            }
            if start.type_id == "minecraft:woodland_mansion" {
                let world_random = WorldgenRandom::new(Random::Legacy(LegacyRandom::new(0)));
                world_random.set_large_feature_seed(
                    world.seed,
                    world.center_x * 16,
                    world.center_z * 16,
                );
                let mut adapter = FeaturePieceLevel {
                    world,
                    world_random,
                    mark_shape_check: false,
                };
                pieces::woodland_mansion::after_place(pieces, &mut adapter, &chunk_bb);
            }
        }
        PieceView::Sparse => stats.unsupported_pieces += 1,
    }
    Ok(())
}

fn jigsaw_intersects(piece: &jigsaw::Piece, chunk_bb: &[i32; 6]) -> bool {
    let bb = [
        piece.bounding_box.min_x,
        piece.bounding_box.min_y,
        piece.bounding_box.min_z,
        piece.bounding_box.max_x,
        piece.bounding_box.max_y,
        piece.bounding_box.max_z,
    ];
    intersects(&bb, chunk_bb)
}

/// 递归 `place_pool_element` 时不变的调用上下文。
/// Shared context for a recursive `place_pool_element` call.
struct JigsawPlaceInputs<'a> {
    keep_jigsaws: bool,
    seed: i64,
    chunk_bb: &'a [i32; 6],
    processor_lists: &'a ProcessorLists,
    position: (i32, i32, i32),
    rotation: u32,
    reference: (i32, i32, i32),
    /// `StructureStart.placeInChunk` 传下来的同一个随机源。
    random: &'a WorldgenRandom,
    feature_ctx: Option<&'a FeaturePlacementContext<'a>>,
}

fn place_pool_element(
    world: &mut FeatureWorld<'_>,
    element: &jigsaw::PoolElement,
    inputs: &JigsawPlaceInputs<'_>,
) -> Result<(), String> {
    match element {
        jigsaw::PoolElement::Empty => Ok(()),
        jigsaw::PoolElement::Feature { feature, .. } => {
            place_feature_pool_element(world, feature, inputs)
        }
        jigsaw::PoolElement::List { elements, .. } => {
            for child in elements {
                place_pool_element(world, child, inputs)?;
            }
            Ok(())
        }
        jigsaw::PoolElement::Single { .. } => place_single_pool_element(world, element, inputs),
    }
}

/// `FeaturePoolElement.place`：`feature.value().place(level, generator, random, piecePos)`。
/// `piecePos` 是 `StructurePiece.position`（`PoolElementStructurePiece.place` 传的第 5 个参数），
/// 不是包围盒中心；随机源是 `StructureStart.placeInChunk` 传下来的同一个 `WorldgenRandom`。
///
/// `FeaturePoolElement.place`: calls `PlacedFeature.place` with the structure piece's
/// position and the very same random source handed to `StructureStart.placeInChunk`.
fn place_feature_pool_element(
    world: &mut FeatureWorld<'_>,
    feature: &str,
    inputs: &JigsawPlaceInputs<'_>,
) -> Result<(), String> {
    let Some(ctx) = inputs.feature_ctx else {
        return Ok(());
    };
    let placed = ctx
        .registry
        .placed_id(feature)
        .and_then(|id| ctx.registry.placed(id));
    let Some(placed) = placed else {
        return Ok(());
    };
    let generation = ctx.generation;
    // `BiomeFilter.shouldPlace` 问 `WorldGenLevel.getBiome(pos)`：先按
    // `obfuscateSeed(worldSeed)` 做八角 fiddled distance 选 quart 角，再读 3×3
    // 的 quart 格；越界才回退单点气候重算。与主地物循环用同一条路径。
    let biomes = &ctx.feature_chunks.biomes;
    let center_x = ctx.feature_chunks.center_x;
    let center_z = ctx.feature_chunks.center_z;
    let min_y = ctx.feature_chunks.min_y;
    let zoom_seed = crate::biome_manager::obfuscate_seed(world.seed);
    let mut density_context = crate::sampler::Context::uncached();
    let mut biome_at = |x: i32, y: i32, z: i32| -> u32 {
        if let Some(flat) = ctx.flat {
            return flat.biome;
        }
        let corner = crate::biome_manager::fiddled_corner(zoom_seed, x, y, z);
        match crate::feature::world::noise_biome_in(
            biomes, center_x, center_z, min_y, corner.0, corner.1, corner.2,
        ) {
            Some(id) => id,
            None => ctx.biomes.noise_biome(
                ctx.samplers,
                &mut density_context,
                corner.0,
                corner.1,
                corner.2,
            ),
        }
    };
    let mut env = PlacementEnv {
        flat: ctx.flat,
        generation,
        biome_at: &mut biome_at,
        registry: ctx.registry,
        top_feature: Some(ctx.registry.placed_id(feature).unwrap_or(u32::MAX)),
        region_random: ctx.region_random,
    };
    let outcome = crate::feature::composition::place_placed(
        ctx.registry,
        &placed.feature,
        &placed.placement,
        world,
        &mut env,
        inputs.random,
        inputs.position,
    );
    if !outcome.supported {
        // 未移植的 placed feature 不能静默当作 0 不一致；交给上层的
        // `unsupported` 统计与对拍报错。
        return Err(format!("unsupported FeaturePoolElement {feature}"));
    }
    Ok(())
}

fn place_single_pool_element(
    world: &mut FeatureWorld<'_>,
    element: &jigsaw::PoolElement,
    inputs: &JigsawPlaceInputs<'_>,
) -> Result<(), String> {
    let Some(location) = element.location() else {
        return Ok(());
    };
    let template = StructureTemplate::load(location)?;
    let configured = match element {
        jigsaw::PoolElement::Single { processors, .. } => match processors {
            // `processor_list` 注册表键带 `minecraft:` 前缀，解析器保留原名；
            // 早期代码剥掉前缀会让所有具名 processor 链静默变成空链
            // （试炼密室铜灯氧化等规则完全不生效）。
            // Registry keys keep their `minecraft:` prefix; stripping it here made
            // every named processor list resolve to an empty chain.
            ProcessorListRef::Named(name) => inputs
                .processor_lists
                .get(name.as_str())
                .unwrap_or_default(),
            ProcessorListRef::Inline(processors) => processors.as_slice(),
        },
        _ => &[],
    };
    // `SinglePoolElement.getSettings` 的 processor 链（含 legacy 的 pop-then-append）。
    let chain = jigsaw::place::assemble_processors(element, configured, inputs.keep_jigsaws)
        .unwrap_or_default();
    let settings = ProcessorPlaceSettings {
        piece_position: inputs.position,
        reference_pos: inputs.reference,
        chunk_bb: Some(crate::structure::BoundingBox {
            min_x: inputs.chunk_bb[0],
            min_y: inputs.chunk_bb[1],
            min_z: inputs.chunk_bb[2],
            max_x: inputs.chunk_bb[3],
            max_y: inputs.chunk_bb[4],
            max_z: inputs.chunk_bb[5],
        }),
        level_seed: inputs.seed,
        explicit_random: None,
    };
    // 官方 `StructureTemplate.placeInWorld` 从 `StructureStart.placeInChunk`
    // 传下来的那同一个 `WorldgenRandom` 里为随机容器取 `nextLong()` 覆盖
    // `LootTableSeed`。用一份独立的 `bare` 随机源会让后续 `FeaturePoolElement`
    // 的随机序列整体错位（南瓜堆半径、植被位置都会偏）。
    // Vanilla's `StructureTemplate.placeInWorld` draws `nextLong()` from the same
    // `WorldgenRandom` handed to `StructureStart.placeInChunk`. A separate `bare`
    // source shifts the random stream for every later `FeaturePoolElement`.
    let prepared = jigsaw::place::prepare_piece(
        &template,
        inputs.position,
        &chain,
        &FeatureProcessorLevel { view: world },
        settings,
        0,
        inputs.rotation,
    )?;
    let placed = prepared.write(inputs.random.source(), Some(inputs.random), world)?;
    // 模板实体（村民、堡垒遗迹的猪灵 / 疣猪兽……）随放置交出去；创建实体、`finalizeSpawn`
    // 和归属区块由调用方按 `PlacedEntity` 做。
    // Template entities (villagers, bastion piglins / hoglins, ...) are handed out with
    // the placement; creating them, `finalizeSpawn` and chunk ownership are up to the
    // caller.
    world.add_template_entities(placed.entities, true);
    Ok(())
}

/// `structure` 注册名 → 布局结构件的放置分派。
///
/// Structure type → layout piece placement dispatch.
fn layout_kind(type_id: &str) -> Option<&'static str> {
    Some(match type_id {
        "minecraft:mineshaft" => "mineshaft",
        "minecraft:stronghold" => "stronghold",
        "minecraft:ocean_monument" => "monument",
        "minecraft:woodland_mansion" => "mansion",
        "minecraft:igloo" => "igloo",
        "minecraft:shipwreck" => "shipwreck",
        "minecraft:ocean_ruin" => "ocean_ruin",
        "minecraft:desert_pyramid" => "desert_pyramid",
        "minecraft:jungle_temple" => "jungle_temple",
        "minecraft:swamp_hut" => "swamp_hut",
        "minecraft:buried_treasure" => "buried_treasure",
        "minecraft:ruined_portal" => "ruined_portal",
        "minecraft:fortress" => "fortress",
        "minecraft:nether_fossil" => "nether_fossil",
        "minecraft:end_city" => "end_city",
        _ => return None,
    })
}

fn place_layout_piece(
    world: &mut FeatureWorld<'_>,
    piece: &Piece,
    updated: Option<&mut Piece>,
    kind: &str,
    chunk_bb: &[i32; 6],
    random: &WorldgenRandom,
    biomes: Option<&crate::biome_registry::BiomeRegistry>,
) -> Result<Option<post_process::pyramid_after::PyramidAfterData>, String> {
    // 模板结构件的 `postProcess` 已经在 `FeatureWorld` 上跑（它们就按这个类型写的）；
    // 多件式结构的 `postProcess` 走 `PieceLevel`，这里给 `FeatureWorld` 加一层适配。
    let world_random = WorldgenRandom::new(Random::Legacy(LegacyRandom::new(0)));
    world_random.set_large_feature_seed(world.seed, world.center_x * 16, world.center_z * 16);
    let mut adapter = FeaturePieceLevel {
        world,
        world_random,
        mark_shape_check: kind != "mansion",
    };
    match kind {
        "igloo" | "shipwreck" | "ocean_ruin" => {
            let mut scratch;
            let piece = if let Some(updated) = updated {
                updated
            } else {
                scratch = piece.clone();
                &mut scratch
            };
            match kind {
                "igloo" => post_process::igloo::igloo(world, piece, *chunk_bb, random)?,
                "shipwreck" => post_process::shipwreck::shipwreck(world, piece, *chunk_bb, random)?,
                _ => post_process::ocean_ruin::ocean_ruin(world, piece, *chunk_bb, random)?,
            };
            // 这三种 `postProcess` 已经直接写进 `FeatureWorld`（`outcome.writes` 只是日志）。
            // 不能再按日志重放一遍：重放里的 `BARRIER` → 方块实体方块会再走一次
            // `removeBlockEntity`，把刚写好的战利品表丢掉。
            // These `postProcess` calls already wrote straight into `FeatureWorld`
            // (`outcome.writes` is only a log). Replaying it would run the
            // `BARRIER` → block-entity sequence again and drop the loot table just written.
            Ok(None)
        }
        "mineshaft" | "stronghold" | "monument" | "mansion" => {
            place_code_piece(&mut adapter, piece, kind, chunk_bb, random, biomes)?;
            Ok(None)
        }
        "end_city" => {
            post_process::end_city::end_city(world, piece, *chunk_bb, random)?;
            Ok(None)
        }
        "nether_fossil" => {
            let seed = world.seed;
            post_process::nether_fossil::nether_fossil(world, piece, *chunk_bb, random, seed)?;
            Ok(None)
        }
        "fortress" => {
            pieces::nether_fortress_place::post_process(piece, &mut adapter, chunk_bb, random)?;
            Ok(None)
        }
        "desert_pyramid" | "jungle_temple" | "swamp_hut" | "buried_treasure" | "ruined_portal" => {
            place_single_piece(world, piece, kind, chunk_bb, random)
        }
        _ => Ok(None),
    }
}

/// 四个代码生成单件结构 + 废弃传送门的 `postProcess`（已由
/// `structure-post-process` / `structure-templated-place` 逐方块对拍 0 不一致）。
///
/// `postProcess` of the four code-built single-piece structures and ruined portals
/// (verified block-for-block by the corresponding oracles).
fn place_single_piece(
    world: &mut FeatureWorld<'_>,
    piece: &Piece,
    kind: &str,
    chunk_bb: &[i32; 6],
    random: &WorldgenRandom,
) -> Result<Option<post_process::pyramid_after::PyramidAfterData>, String> {
    let orientation = (piece.o >= 0).then(|| pieces::HDir::from_2d(piece.o));
    match kind {
        "buried_treasure" => {
            let (x, z) = (piece.bb[0], piece.bb[2]);
            let bb = [x, 90, z, x, 90, z];
            if let Some((chest, _)) = post_process::buried_treasure(world, &bb, None)
                && let Some(state) = post_process::create_chest(
                    world,
                    chunk_bb,
                    chest,
                    None,
                    random,
                    Some("minecraft:chests/buried_treasure"),
                )
            {
                let _ = state;
            }
        }
        "swamp_hut" => {
            post_process::swamp_hut::swamp_hut(
                world,
                &piece.bb,
                chunk_bb,
                orientation,
                piece.rot,
                piece.mirror,
                None,
            )?;
        }
        "jungle_temple" => {
            post_process::jungle_temple::jungle_temple(
                world,
                &piece.bb,
                chunk_bb,
                orientation,
                piece.rot,
                piece.mirror,
                random,
                None,
            );
        }
        "desert_pyramid" => {
            let mut after = post_process::pyramid_after::PyramidAfterData::default();
            post_process::pyramid::desert_pyramid(
                world,
                &piece.bb,
                chunk_bb,
                orientation,
                piece.rot,
                piece.mirror,
                world.seed,
                false,
                world.center_x,
                world.center_z,
                random,
                None,
                &mut after,
            );
            return Ok(Some(after));
        }
        "ruined_portal" => {
            let mut piece = piece.clone();
            let mut box_ = *chunk_bb;
            // 同上：已直接写进 `FeatureWorld`，不重放日志。
            // As above: already written into `FeatureWorld`; do not replay the log.
            post_process::ruined_portal::ruined_portal(world, &mut piece, &mut box_, random)?;
        }
        _ => {}
    }
    Ok(None)
}

fn place_code_piece(
    level: &mut FeaturePieceLevel<'_, '_>,
    piece: &Piece,
    kind: &str,
    chunk_bb: &[i32; 6],
    random: &WorldgenRandom,
    biomes: Option<&crate::biome_registry::BiomeRegistry>,
) -> Result<(), String> {
    if kind == "mansion" {
        let mut collected = Vec::new();
        pieces::woodland_mansion::place_piece_with_entities(
            piece,
            level,
            chunk_bb,
            random,
            Some(&mut collected),
        )?;
        for (pos, tag) in collected {
            level.world.set_block_entity(pos.0, pos.1, pos.2, &tag);
        }
        return Ok(());
    }
    if kind == "monument" {
        // 海底神殿的房间图需要从 seed / chunk 重建；放置阶段每个区块只跑一次，
        // 这里交给 `place_start`（整份 layout 的第 0 项是 MonumentBuilding）。
        return Ok(());
    }
    let orientation = (piece.o >= 0).then(|| pieces::HDir::from_2d(piece.o));
    let ctx = piece_place::PieceCtx::new(piece.bb, orientation);
    if kind == "stronghold" {
        let mut sp = pieces::stronghold_place::StrongholdPiece {
            ctx,
            level,
            chunk_bb: *chunk_bb,
        };
        dispatch_stronghold(&mut sp, piece, random)?;
    } else {
        let shaft = if piece.id.contains("mesa") || is_mesa(piece) {
            pieces::mineshaft_place::ShaftType::Mesa
        } else {
            pieces::mineshaft_place::ShaftType::Normal
        };
        let biome_blocking = mineshaft_biome_blocking(level.world, &piece.bb, chunk_bb, biomes)?;
        let mut sp = pieces::mineshaft_place::ShaftPiece {
            ctx: ctx.with_can_replace(shaft.can_replace_fn()),
            shaft,
            level,
            chunk_bb: *chunk_bb,
            biome_blocking,
        };
        dispatch_mineshaft(&mut sp, piece, random)?;
    }
    Ok(())
}

/// `MineShaftPiece.isInInvalidLocation` 第 136-152 行：
/// `level.getBiome(probe).is(BiomeTags.MINESHAFT_BLOCKING)`。`getBiome` 是
/// `BiomeManager.getBiome`（`obfuscateSeed` 的八角 fiddled 选 quart 角，再读 3×3 里
/// BIOMES 阶段存好的 quart 格）；探测点裁在中心区块里，选中的角总在 3×3 之内。
///
/// `MineShaftPiece.isInInvalidLocation` lines 136-152:
/// `level.getBiome(probe).is(BiomeTags.MINESHAFT_BLOCKING)`, where `getBiome` is the
/// fiddled `BiomeManager.getBiome` over the stored 3x3 quart cells. The probe is clipped
/// to the centre chunk, so the chosen corner always lies inside the 3x3.
fn mineshaft_biome_blocking(
    world: &FeatureWorld<'_>,
    piece_bb: &[i32; 6],
    chunk_bb: &[i32; 6],
    biomes: Option<&crate::biome_registry::BiomeRegistry>,
) -> Result<bool, String> {
    thread_local! {
        static BLOCKING: Vec<i32> = crate::structure::registry::resolve_biome_holders(
            &serde_json::json!("#minecraft:mineshaft_blocking"),
        )
        .unwrap_or_default();
    }
    let (x, y, z) = pieces::mineshaft_place::invalid_location_probe(piece_bb, chunk_bb);
    let zoom_seed = crate::biome_manager::obfuscate_seed(world.seed);
    let corner = crate::biome_manager::fiddled_corner(zoom_seed, x, y, z);
    let biome = world
        .get_noise_biome(corner.0, corner.1, corner.2)
        .ok_or_else(|| format!("mineshaft biome probe ({x},{y},{z}) left the 3x3"))?;
    if let Some(table) = biomes {
        return Ok(table
            .tag("minecraft:mineshaft_blocking")
            .is_some_and(|ids| ids.contains(&(biome as i32))));
    }
    Ok(BLOCKING.with(|ids| ids.contains(&(biome as i32))))
}

fn is_mesa(piece: &Piece) -> bool {
    piece.extras.get("MST").is_some_and(|v| v.token() == "Mesa")
}

fn dispatch_mineshaft(
    sp: &mut pieces::mineshaft_place::ShaftPiece<'_>,
    piece: &Piece,
    random: &WorldgenRandom,
) -> Result<(), String> {
    use pieces::mineshaft_place as place;
    let int = |key: &str| {
        piece
            .extras
            .get(key)
            .and_then(|v| v.token().strip_prefix("I:").and_then(|s| s.parse().ok()))
            .unwrap_or(0)
    };
    let flag = |key: &str| piece.extras.get(key).is_some_and(|v| v.token() == "B:1");
    match piece.id.as_str() {
        "minecraft:mscorridor" => {
            let mut state = place::CorridorPlace {
                num_sections: int("Num"),
                has_rails: flag("hr"),
                spider_corridor: flag("sc"),
                has_placed_spider: false,
            };
            place::corridor_post_process(sp, random, &mut state);
        }
        "minecraft:mscrossing" => place::crossing_post_process(sp, flag("tf")),
        "minecraft:msstairs" => place::stairs_post_process(sp),
        "minecraft:msroom" => {
            let entrances: Vec<[i32; 6]> = piece.entrances.clone();
            place::room_post_process(sp, &entrances);
        }
        _ => {}
    }
    Ok(())
}

fn dispatch_stronghold(
    sp: &mut pieces::stronghold_place::StrongholdPiece<'_>,
    piece: &Piece,
    random: &WorldgenRandom,
) -> Result<(), String> {
    use pieces::stronghold_place as sp_place;
    let int = |key: &str| {
        piece
            .extras
            .get(key)
            .and_then(|v| v.token().strip_prefix("I:").and_then(|s| s.parse().ok()))
            .unwrap_or(0)
    };
    let flag = |key: &str| piece.extras.get(key).is_some_and(|v| v.token() == "B:1");
    // `randomSmallDoor` 在结构件的**构造器**（拼图布局阶段）里取一次 `nextInt(5)`
    // 并把结果存进 `EntryDoor`；`postProcess` 只读这个字段，不再取随机数。
    // 放置阶段重新取一次会让同一个 `WorldgenRandom` 后续所有 `nextFloat` 错位，
    // 石砖变体整片不同（`structure-place` 的合成地形用自建随机源，看不出来）。
    // `randomSmallDoor` is called in the piece constructor during layout and
    // stored as `EntryDoor`; `postProcess` only reads it. Drawing again here
    // shifts every later `nextFloat` of the shared `WorldgenRandom`.
    let door = sp_place::door_type_from_name(
        piece
            .extras
            .get("EntryDoor")
            .map(|v| v.token())
            .as_deref()
            .unwrap_or("OPENING"),
    );
    let orientation = (piece.o >= 0).then(|| pieces::HDir::from_2d(piece.o));
    match piece.id.as_str() {
        "minecraft:shcc" => {
            let mut chest = false;
            sp_place::chest_corridor_post_process(sp, random, door, &mut chest);
        }
        "minecraft:shfc" => sp_place::filler_corridor_post_process(sp, int("Steps")),
        "minecraft:shs" => {
            sp_place::straight_post_process(sp, random, door, flag("Left"), flag("Right"))
        }
        "minecraft:shph" => sp_place::prison_hall_post_process(sp, random, door),
        "minecraft:shrt" => sp_place::right_turn_post_process(sp, random, door, orientation),
        "minecraft:shlt" => sp_place::left_turn_post_process(sp, random, door, orientation),
        "minecraft:shrc" => sp_place::room_crossing_post_process(sp, random, door, int("Type")),
        "minecraft:shsd" | "minecraft:shstart" => {
            sp_place::stairs_down_post_process(sp, random, door)
        }
        "minecraft:shssd" => sp_place::straight_stairs_down_post_process(sp, random, door),
        "minecraft:sh5c" => sp_place::five_crossing_post_process(
            sp,
            random,
            door,
            (
                flag("leftLow"),
                flag("leftHigh"),
                flag("rightLow"),
                flag("rightHigh"),
            ),
        ),
        "minecraft:shli" => sp_place::library_post_process(sp, random, door, flag("Tall")),
        "minecraft:shpr" => {
            let mut spawner = false;
            sp_place::portal_room_post_process(sp, random, &mut spawner);
        }
        _ => {}
    }
    Ok(())
}

/// `FeatureWorld` 当 `PieceLevel` 用：读写方块、冻结的 OCEAN_FLOOR_WG 高度图。
///
/// `FeatureWorld` as `PieceLevel`: block reads/writes plus the frozen
/// `OCEAN_FLOOR_WG` heightmap.
struct FeaturePieceLevel<'w, 'a> {
    world: &'w mut FeatureWorld<'a>,
    world_random: WorldgenRandom,
    /// 为真时 `set_block` 是 `StructurePiece.placeBlock`（`flags=2`：记
    /// `SHAPE_CHECK_BLOCKS`、跑 `getPostProcessPos`）；为假时是府邸模板的
    /// `StructureTemplate.placeInWorld`（`flags=820`，含 bit 16，两样都不记）。
    /// When true, `set_block` is `StructurePiece.placeBlock` (`flags=2`: marks
    /// `SHAPE_CHECK_BLOCKS` and runs `getPostProcessPos`); when false it is the
    /// mansion templates' `StructureTemplate.placeInWorld` (`flags=820`, bit 16
    /// set, neither).
    mark_shape_check: bool,
}

impl PieceLevel for FeaturePieceLevel<'_, '_> {
    fn get_block(&self, x: i32, y: i32, z: i32) -> u32 {
        self.world.get_block(x, y, z)
    }

    fn set_block(&mut self, x: i32, y: i32, z: i32, state: u32) -> bool {
        // `StructurePiece.placeBlock`：写入后若方块在
        // `SHAPE_CHECK_BLOCKS`（各种栅栏、火把、梯子、铁栏杆）里就记进
        // `PostProcessing`，供加载后的形状更新重跑。
        // `StructurePiece.placeBlock`: after the write, mark the position when
        // the block is in `SHAPE_CHECK_BLOCKS` (fences, torches, ladder, iron
        // bars) so a later load can redo the shape update.
        if self.mark_shape_check
            && !skip_shape_check_public()
            && let Some(block) = mc_bamboo_data::block_of_state(state)
            && super::place::shape_check_block(block.name)
        {
            self.world.mark_pos_for_post_processing(x, y, z);
        }
        if self.mark_shape_check {
            let placed = self.world.set_block_with_heightmaps(x, y, z, state);
            // `placeBlock` 写完接着给这一格的流体排刻：要塞的岩浆柱、海底神殿的水、含水方块。
            // `placeBlock` then schedules the fluid at the position: fortress lava, ocean
            // monument water, waterlogged blocks.
            if let Some(tick) = GeneratedTick::fluid((x, y, z), state) {
                self.world.record_tick(tick);
            }
            placed
        } else {
            self.world.set_structure_block(x, y, z, state)
        }
    }

    /// 结构件直接 `level.setBlock(..., 2)` 的写入，不记 `SHAPE_CHECK_BLOCKS`；
    /// `flags=2` 不含 bit 16，`WorldGenRegion.setBlock` 照常跑 `getPostProcessPos`。
    /// A direct `level.setBlock(..., 2)` write: no `SHAPE_CHECK_BLOCKS` mark, but
    /// `flags=2` lacks bit 16, so `WorldGenRegion.setBlock` still runs
    /// `getPostProcessPos`.
    fn set_block_direct(&mut self, x: i32, y: i32, z: i32, state: u32) -> bool {
        self.world.set_block_with_heightmaps(x, y, z, state)
    }

    fn schedule_generated(&mut self, tick: GeneratedTick) {
        self.world.record_tick(tick);
    }

    fn set_block_entity(&mut self, x: i32, y: i32, z: i32, nbt: &mc_bamboo_nbt::Tag) {
        self.world.set_block_entity(x, y, z, nbt);
    }

    // 每组只记一次，等前一组逐只初始化后才从同一随机源抽数量。
    // Record one marker and draw the group size after the preceding mobs have finalized.
    fn mansion_allay_count(&self) -> i32 {
        1
    }

    fn add_generated_entity(&mut self, entity: crate::feature::GeneratedEntity) {
        self.world.entities.push(entity);
    }

    fn min_y(&self) -> i32 {
        self.world.min_y
    }

    fn max_y(&self) -> i32 {
        self.world.min_y + self.world.height - 1
    }

    fn ocean_floor_height(&self, x: i32, z: i32) -> i32 {
        self.world.get_height(HeightmapKind::OceanFloorWg, x, z) - 1
    }

    fn level_random(&self) -> &WorldgenRandom {
        // `WorldGenRegion.getRandom()` 是位置随机源。`FeaturePieceLevel` 自带一份
        // 按世界种子 + 中心区块原点派生、只给实体数量这类非方块分支使用的源。
        // `WorldGenRegion.getRandom()` is a positional source. This adapter owns one
        // derived from the world seed and center origin for non-block branches only.
        &self.world_random
    }
}

/// `FeatureWorld` 当 `ProcessorLevel` 用：模板 processor 读世界方块、判标签、取高度。
///
/// `FeatureWorld` as `ProcessorLevel`: template processors read world blocks, tags
/// and heightmaps.
struct FeatureProcessorLevel<'a, 'w> {
    view: &'a FeatureWorld<'w>,
}

impl processor_apply::ProcessorLevel for FeatureProcessorLevel<'_, '_> {
    fn block_state(&self, pos: (i32, i32, i32)) -> BlockStateSpec {
        let state = view_get_block(self.view, pos.0, pos.1, pos.2);
        BlockStateSpec::parse_str(
            mc_bamboo_data::block_of_state(state)
                .map(|block| block.name)
                .unwrap_or("minecraft:air"),
        )
        .unwrap_or_else(|_| {
            BlockStateSpec::parse_str("minecraft:air").unwrap_or(BlockStateSpec {
                name: "minecraft:air".to_owned(),
                properties: Vec::new(),
            })
        })
    }

    fn in_block_set(&self, state: &BlockStateSpec, set: &BlockSetRef) -> bool {
        match set {
            BlockSetRef::Tag(tag) => {
                let name = tag.strip_prefix('#').unwrap_or(tag);
                let id = mc_bamboo_data::block_by_name(&state.name)
                    .map(|block| block.default_state)
                    .unwrap_or(0);
                template_place::in_tag(id, name)
            }
            BlockSetRef::Blocks(ids) => ids.contains(&state.name),
        }
    }

    fn height(&self, heightmap: &str, x: i32, z: i32) -> Option<i32> {
        let kind = match heightmap {
            "WORLD_SURFACE_WG" => HeightmapKind::WorldSurfaceWg,
            "WORLD_SURFACE" => HeightmapKind::WorldSurface,
            "OCEAN_FLOOR_WG" => HeightmapKind::OceanFloorWg,
            "OCEAN_FLOOR" => HeightmapKind::OceanFloor,
            _ => return None,
        };
        Some(view_get_height(self.view, kind, x, z))
    }
}

impl FeatureWorld<'_> {
    pub(crate) fn add_template_entities(
        &mut self,
        entities: Vec<crate::structure::jigsaw::place::PlacedEntity>,
        finalize: bool,
    ) {
        let preceding_mobs = self.entities.len();
        self.template_entities
            .extend(entities.into_iter().map(|mut entity| {
                entity.preceding_mobs = preceding_mobs;
                entity.finalize = finalize;
                entity
            }));
    }
}

// 保持原快照的 3×3 边界，不访问实时世界或外圈回退值。
// Keep the original 3×3 snapshot bounds without consulting the live world or fallbacks.
fn view_index(view: &FeatureWorld<'_>, x: i32, y: i32, z: i32) -> Option<(usize, usize)> {
    if y < view.min_y || y >= view.min_y + view.height {
        return None;
    }
    let dx = (x >> 4) - view.center_x;
    let dz = (z >> 4) - view.center_z;
    if !(-1..=1).contains(&dx) || !(-1..=1).contains(&dz) {
        return None;
    }
    let index = ((dz + 1) * 3 + dx + 1) as usize;
    let local_y = (y - view.min_y) as usize;
    let local = ((x & 15) as usize) * 16 + (z & 15) as usize;
    Some((index, local_y * 256 + local))
}

fn view_get_block(view: &FeatureWorld<'_>, x: i32, y: i32, z: i32) -> u32 {
    view_index(view, x, y, z)
        .map(|(chunk, index)| view.blocks[chunk].get(index / 256, index % 256))
        .unwrap_or(mc_bamboo_data::blocks::AIR)
}

fn view_get_height(view: &FeatureWorld<'_>, kind: HeightmapKind, x: i32, z: i32) -> i32 {
    let dx = (x >> 4) - view.center_x;
    let dz = (z >> 4) - view.center_z;
    if !(-1..=1).contains(&dx) || !(-1..=1).contains(&dz) {
        return view.min_y;
    }
    let index = ((dz + 1) * 3 + dx + 1) as usize;
    let column = (x & 15) as usize * 16 + (z & 15) as usize;
    let heights = &view.heights[index];
    let value = match kind {
        HeightmapKind::WorldSurfaceWg => heights.world_surface_wg[column],
        HeightmapKind::WorldSurface => heights.world_surface[column],
        HeightmapKind::OceanFloorWg => heights.ocean_floor_wg[column],
        HeightmapKind::OceanFloor => heights.ocean_floor[column],
        HeightmapKind::MotionBlocking => heights.motion_blocking[column],
        HeightmapKind::MotionBlockingNoLeaves => heights.motion_blocking_no_leaves[column],
    };
    value + 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placeable_list_includes_every_verified_structure_type() {
        for id in [
            "minecraft:desert_pyramid",
            "minecraft:jungle_temple",
            "minecraft:swamp_hut",
            "minecraft:buried_treasure",
            "minecraft:ruined_portal",
            "minecraft:jigsaw",
            "minecraft:mineshaft",
            "minecraft:igloo",
        ] {
            assert!(PLACEABLE_TYPES.contains(&id), "{id} must be placeable");
        }
    }

    #[test]
    fn placement_reads_the_original_piece_list() {
        use crate::structure::pipeline::WorldStructureStart;

        let mut starts = WorldStructureStarts::default();
        let layout = vec![Piece::plain("room", [0; 6], 0)];
        let original = layout.as_ptr();
        starts.insert(WorldStructureStart {
            structure: "mine".into(),
            chunk_x: 4,
            chunk_z: 0,
            references: 0,
            terrain_adaptation: false,
            pieces: GeneratedPieces::Layout(layout),
        });
        let start = StartInput {
            structure: "mine".into(),
            type_id: "minecraft:mineshaft".into(),
            source_x: 4,
            source_z: 0,
            pieces: StartPieces::Shared(Arc::new(starts)),
        };
        let PieceView::Layout(pieces) = start.pieces() else {
            panic!("expected a layout");
        };
        assert_eq!(pieces.as_ptr(), original);
        assert_eq!(pieces[0].id, "room");
    }

    #[test]
    fn placement_borrows_the_shared_lists() {
        let lists = ProcessorLists::parse(&serde_json::json!({"empty": []})).unwrap();
        let placement = StructurePlacement::with_lists(Vec::new(), Cow::Borrowed(&lists), 0);
        assert!(std::ptr::eq(&*placement.processor_lists, &lists));
        assert_eq!(placement.processor_lists.get("empty").unwrap().len(), 0);
    }

    #[test]
    fn processor_view_reads_current_cells_and_stops_at_the_snapshot_edge() {
        use mc_bamboo_data::blocks;
        use processor_apply::ProcessorLevel;
        let mut input = feature_chunks_stub(-1, 2);
        input.blocks[0] = vec![vec![mc_bamboo_data::state_cell(blocks::AIR); 256]];
        input.heights[0].world_surface_wg[15] = 12;
        let mut world = FeatureWorld::new(&input, 63, 0).unwrap();
        world.blocks[0].set(0, 15, blocks::STONE);
        let level = FeatureProcessorLevel { view: &world };
        assert_eq!(level.block_state((-32, -64, 31)).name, "minecraft:stone");
        assert_eq!(level.block_state((-33, -64, 31)).name, "minecraft:air");
        assert_eq!(level.height("WORLD_SURFACE_WG", -32, 31), Some(13));
        assert_eq!(level.height("WORLD_SURFACE_WG", -33, 31), Some(-64));
    }

    #[test]
    fn writable_area_is_the_center_chunks_full_column() {
        let input = feature_chunks_stub(3, -2);
        assert_eq!(writable_area(&input), [48, -63, -32, 63, 319, -17]);
    }

    fn feature_chunks_stub(cx: i32, cz: i32) -> FeatureChunks {
        let blocks: [Vec<Vec<u16>>; 9] = std::array::from_fn(|_| Vec::new());
        let biomes: [Vec<Vec<u32>>; 9] = std::array::from_fn(|_| Vec::new());
        let heights: [crate::feature::Heightmaps; 9] =
            std::array::from_fn(|_| crate::feature::Heightmaps::new(-64));
        FeatureChunks {
            center_x: cx,
            center_z: cz,
            min_y: -64,
            height: 384,
            blocks,
            biomes,
            heights,
            post_processing: std::array::from_fn(|_| Vec::new()),
        }
    }
}
