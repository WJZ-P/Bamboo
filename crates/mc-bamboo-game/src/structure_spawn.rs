//! `ChunkGenerator.getMobsAt` 的结构刷怪覆盖：位置落在某结构的覆盖盒里时，用该结构
//! 的加权表替换群系表（掠夺者前哨站、女巫小屋等）。
//!
//! 官方先取该区块的 `STRUCTURE_REFERENCES`（`getAllStructuresAt`），再逐个引用区块读
//! `STRUCTURE_STARTS`，按 `StructureSpawnOverride.boundingBox` 判断位置：`STRUCTURE`
//! 用整个起点的包围盒（含 `terrainAdaptation` 外扩），`PIECE` 要求落在某个结构件里。
//! 命中就返回覆盖表，没命中回退群系表。
//!
//! 结构是种子的纯函数，所以按区块把「覆盖行 + 包围盒 + 结构件盒」预先算好存进
//! [`StructureSpawnIndex`]，之后每次查询只查表，不再克隆引用表、也不再逐次重进
//! 结构阶段（那条路径的缓存命中也会 reset 群系 R 树 / 采样器上下文）。
//!
//! The structure spawn override of `ChunkGenerator.getMobsAt`: inside a structure's
//! override box the structure's weighted list replaces the biome table (pillager
//! outposts, swamp huts, ...). Vanilla reads the chunk's `STRUCTURE_REFERENCES`
//! (`getAllStructuresAt`), then each referenced chunk's `STRUCTURE_STARTS`, and checks the
//! position against `StructureSpawnOverride.boundingBox`: `STRUCTURE` uses the start's
//! whole bounding box (with the `terrainAdaptation` inflation), `PIECE` requires a piece
//! box. A hit returns the override list, otherwise the biome table is used.
//!
//! Structure data is a pure function of the seed, so the per-chunk
//! (override row + boxes + piece boxes) is precomputed into [`StructureSpawnIndex`];
//! later queries only look up that table.

use std::{cell::RefCell, collections::HashMap, sync::Arc};

use mc_bamboo_core::{BlockPos, ChunkPos};
use mc_bamboo_data::{
    registries::entity_type,
    spawning::{self, MobCategory, MobSpawnerDef, SpawnOverrideBox},
};
use mc_bamboo_nbt::Tag;
use mc_bamboo_world::store::ChunkMap;
use mc_bamboo_worldgen::structure::{
    pipeline::{StartPieces, WorldStructureStart},
    start::{BoundingBox, StructurePiece},
};

use crate::world_options::WorldGenConfig;

const FORTRESS: &str = "minecraft:fortress";
static FORTRESS_ENEMIES: &[MobSpawnerDef] = &[
    MobSpawnerDef {
        entity_type: entity_type::BLAZE,
        weight: 10,
        min: 2,
        max: 3,
    },
    MobSpawnerDef {
        entity_type: entity_type::ZOMBIFIED_PIGLIN,
        weight: 5,
        min: 4,
        max: 4,
    },
    MobSpawnerDef {
        entity_type: entity_type::WITHER_SKELETON,
        weight: 8,
        min: 5,
        max: 5,
    },
    MobSpawnerDef {
        entity_type: entity_type::SKELETON,
        weight: 2,
        min: 5,
        max: 5,
    },
    MobSpawnerDef {
        entity_type: entity_type::MAGMA_CUBE,
        weight: 3,
        min: 4,
        max: 4,
    },
];

/// 一个区块里所有可能命中的结构覆盖行，按官方引用遍历序排好。
///
/// All structure override rows that can hit a chunk, in vanilla reference order.
#[derive(Debug, Clone, Default)]
pub(crate) struct ChunkSpawnRows {
    rows: Vec<SpawnRow>,
}

impl PartialEq for ChunkSpawnRows {
    fn eq(&self, other: &Self) -> bool {
        self.rows == other.rows
    }
}

impl Eq for ChunkSpawnRows {}

/// 显式的空表仍算覆盖。只有保留要塞盒的占位行没有下标。
/// An explicit empty list still overrides. Only a fortress box marker lacks an index.
#[derive(Debug, Clone, PartialEq, Eq)]
struct SpawnRow {
    rule: Option<usize>,
    structure: &'static str,
    category: MobCategory,
    bounding: SpawnOverrideBox,
    whole: [i32; 6],
    pieces: Vec<[i32; 6]>,
}

impl SpawnRow {
    fn contains(&self, pos: BlockPos) -> bool {
        match self.bounding {
            SpawnOverrideBox::Structure => box_contains(&self.whole, pos),
            SpawnOverrideBox::Piece => self.pieces.iter().any(|piece| box_contains(piece, pos)),
        }
    }
}

pub(crate) struct SpawnRule<T> {
    pub(crate) structure: &'static str,
    pub(crate) category: MobCategory,
    pub(crate) bounding: SpawnOverrideBox,
    pub(crate) spawns: T,
}

pub(crate) type OwnedRules = Vec<SpawnRule<Box<[MobSpawnerDef]>>>;

fn owned_rules(config: &WorldGenConfig) -> Option<&OwnedRules> {
    config.generation.as_ref()?.spawn_overrides.as_ref()
}

fn rules(config: &WorldGenConfig) -> impl Iterator<Item = (usize, SpawnRule<&[MobSpawnerDef]>)> {
    let owned = owned_rules(config);
    let core = owned
        .is_none()
        .then(|| spawning::STRUCTURE_SPAWN_OVERRIDES.iter());
    core.into_iter()
        .flatten()
        .map(|row| SpawnRule {
            structure: row.structure,
            category: row.category,
            bounding: row.bounding,
            spawns: row.spawns,
        })
        .chain(owned.into_iter().flatten().map(|row| SpawnRule {
            structure: row.structure,
            category: row.category,
            bounding: row.bounding,
            spawns: row.spawns.as_ref(),
        }))
        .enumerate()
}

fn box_contains(box_: &[i32; 6], pos: BlockPos) -> bool {
    box_[0] <= pos.x
        && pos.x <= box_[3]
        && box_[1] <= pos.y
        && pos.y <= box_[4]
        && box_[2] <= pos.z
        && pos.z <= box_[5]
}

fn box_of(bb: BoundingBox) -> [i32; 6] {
    [bb.min_x, bb.min_y, bb.min_z, bb.max_x, bb.max_y, bb.max_z]
}

fn piece_box(piece: &StructurePiece) -> [i32; 6] {
    box_of(piece.bounding_box)
}

/// 按岛维护的结构刷怪索引：区块第一次被问到时建一次，之后直接查表。
///
/// Per-island structure spawn index: built when a chunk is first queried, then
/// reused.
#[derive(Debug, Clone, Default)]
pub struct StructureSpawnIndex {
    chunks: ChunkMap<ChunkSpawnRows>,
    /// 被引用过的起点的盒子，按起点所在区块和结构名记；`None` 表示那里没有有效起点。
    /// 只有已加载路径（[`override_at_loaded`]）用。
    ///
    /// The boxes of referenced starts by start chunk and structure name; `None`
    /// means no valid start there. Used by the loaded path
    /// ([`override_at_loaded`]) only.
    starts: HashMap<ChunkPos, HashMap<String, Option<Arc<StartBoxes>>>>,
    /// 已经按这份配置算过索引的区块；`None` 表示还没有配置（索引空）。
    config: Option<WorldGenConfig>,
}

impl StructureSpawnIndex {
    /// 世界生成配置换了（读档改种子）时清掉按旧配置算出的行。
    ///
    /// Drop rows computed under a different world-generation config.
    fn ensure_config(&mut self, config: &WorldGenConfig) {
        if self.config.as_ref() != Some(config) {
            self.chunks.clear();
            self.starts.clear();
            self.config = Some(config.clone());
        }
    }

    /// 登记一个区块的拍平行；`None` 表示这个区块没有任何结构覆盖（空行永真）。
    ///
    /// Store a chunk's flattened rows; `None` means no structure override at all.
    #[cfg(test)]
    pub(crate) fn insert(
        &mut self,
        config: &WorldGenConfig,
        chunk: ChunkPos,
        rows: ChunkSpawnRows,
    ) {
        self.ensure_config(config);
        self.chunks.insert(chunk, rows);
    }

    /// 岛拆分：把 `chunks` 里的条目搬到新索引里，两边都不保留多余的行。结果是纯函数，
    /// 留下来的任何一边都能按需重算，所以这里不搬也不会改变答案。
    ///
    /// Island split: move the entries of `chunks` into the new index. The result is a
    /// pure function, so leaving entries in the old index cannot change the answer.
    pub fn split_off(&mut self, chunks: &std::collections::BTreeSet<ChunkPos>) -> Self {
        // 起点盒子两边各留一份（`Arc`，很小）：两边的区块都可能引用同一个起点。
        // Both sides keep the start boxes (`Arc`s, tiny): chunks on either side may
        // reference the same start.
        let mut moved = Self {
            chunks: ChunkMap::default(),
            starts: self.starts.clone(),
            config: self.config.clone(),
        };
        for &chunk in chunks {
            if let Some(rows) = self.chunks.remove(&chunk) {
                moved.chunks.insert(chunk, rows);
            }
        }
        moved
    }

    /// 岛合并：把另一份索引的行并进来；配置不同时保留自己的行（纯函数重算）。
    ///
    /// Island merge: absorb another index's rows; rows computed under a different
    /// config are dropped and recomputed on demand.
    pub fn absorb(&mut self, mut other: Self) {
        if self.config.is_none() {
            self.config = other.config.clone();
        }
        if self.config == other.config {
            self.chunks.extend(std::mem::take(&mut other.chunks));
            for (chunk, starts) in std::mem::take(&mut other.starts) {
                self.starts.entry(chunk).or_default().extend(starts);
            }
        }
    }

    /// 这个索引里已经算过多少个区块（压测 / 单测用）。
    ///
    /// How many chunks have been computed (used by benchmarks and tests).
    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.chunks.len()
    }

    /// 索引是否为空。
    ///
    /// Whether the index is empty.
    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.chunks.is_empty()
    }
}

/// 拍平一个区块的全部结构起点：按 `STRUCTURE_SPAWN_OVERRIDES` 的注册顺序、引用里
/// packed 键的顺序，把命中类别的行的两种盒都存下来。
///
/// Flatten all structure starts for one chunk: in registry and reference order, store
/// both kinds of boxes for every row whose category has an override.
fn build_rows(
    config: &WorldGenConfig,
    references: &mc_bamboo_worldgen::structure::References,
    starts: impl Fn(
        i32,
        i32,
    ) -> Option<
        std::sync::Arc<mc_bamboo_worldgen::structure::pipeline::WorldStructureStarts>,
    >,
) -> ChunkSpawnRows {
    let mut rows = Vec::new();
    for (structure, keys) in references {
        for (id, row) in rules(config).filter(|(_, row)| row.structure == structure) {
            for &packed in keys {
                let (x, z) = crate::worldgen_structures::unpack_chunk_pos(packed);
                let Some(all) = starts(x, z) else {
                    continue;
                };
                let Some(start) = all.get(structure) else {
                    continue;
                };
                if !start.is_valid() {
                    continue;
                }
                rows.push(flat_row(id, &row, start));
            }
        }
    }
    ChunkSpawnRows { rows }
}

fn flat_row(id: usize, row: &SpawnRule<&[MobSpawnerDef]>, start: &WorldStructureStart) -> SpawnRow {
    let whole = box_of(start.bounding_box());
    let pieces = match &start.pieces {
        mc_bamboo_worldgen::structure::pipeline::StartPieces::Layout(pieces) => pieces
            .iter()
            .map(|piece| {
                [
                    piece.bb[0],
                    piece.bb[1],
                    piece.bb[2],
                    piece.bb[3],
                    piece.bb[4],
                    piece.bb[5],
                ]
            })
            .collect(),
        mc_bamboo_worldgen::structure::pipeline::StartPieces::Jigsaw(pieces) => pieces
            .iter()
            .map(|piece| box_of(piece.bounding_box))
            .collect(),
        mc_bamboo_worldgen::structure::pipeline::StartPieces::Sparse(pieces) => {
            pieces.iter().map(piece_box).collect()
        }
    };
    SpawnRow {
        rule: Some(id),
        structure: row.structure,
        category: row.category,
        bounding: row.bounding,
        whole,
        pieces,
    }
}

/// 纯查表：按注册顺序返回第一条覆盖这个位置的行的刷怪表。
///
/// Pure table lookup: the first row covering the position, in registry order.
fn resolve_rows<'w>(
    config: &'w WorldGenConfig,
    rows: &ChunkSpawnRows,
    pos: BlockPos,
    category: MobCategory,
) -> Option<&'w [MobSpawnerDef]> {
    let id = rows
        .rows
        .iter()
        .find(|row| row.category == category && row.rule.is_some() && row.contains(pos))?
        .rule?;
    match owned_rules(config) {
        Some(rules) => rules.get(id).map(|row| row.spawns.as_ref()),
        None => spawning::STRUCTURE_SPAWN_OVERRIDES
            .get(id)
            .map(|row| row.spawns),
    }
}

/// 压测 / 差分用的同一条正式路径，从别的 crate 也能量到真实的结构查询。
///
/// The same production path, exposed for benchmarks and differential tests in
/// other crates.
#[doc(hidden)]
pub fn override_at_indexed_for_bench<'w>(
    config: &'w WorldGenConfig,
    index: &RefCell<StructureSpawnIndex>,
    pos: BlockPos,
    category: MobCategory,
) -> Option<&'w [MobSpawnerDef]> {
    override_at_indexed(config, index, pos, category)
}

/// 按位置和类别查结构刷怪覆盖（正式路径：先取 / 后建按区块的索引，再查表）。
/// 结构数据由世界生成按种子重算（和交付区块时是同一份纯函数），所以不需要读
/// 区块里存的 `structures` 标签。
///
/// The structure override at a position and category (production path: look up or
/// build the per-chunk index, then read the table).
pub(crate) fn override_at_indexed<'w>(
    config: &'w WorldGenConfig,
    index: &RefCell<StructureSpawnIndex>,
    pos: BlockPos,
    category: MobCategory,
) -> Option<&'w [MobSpawnerDef]> {
    // 查询只写「还没算过的区块」，所有 `&Level` 的调用都是同一世界线程上的单线程借用；
    // 借用冲突时按没有结构覆盖处理（回退群系表），不会 panic。
    //
    // Queries only fill in not-yet-computed chunks; all `&Level` callers are on the
    // world thread. A borrow conflict falls back to the biome table instead of panicking.
    let Ok(mut index) = index.try_borrow_mut() else {
        return None;
    };
    override_at_indexed_mut(config, &mut index, pos, category)
}

/// 一个区块位置在岛里的状态：没加载，或者加载了并带着（也可能没有）`structures` 标签。
///
/// What the island holds at a chunk position: nothing, or a loaded chunk with or
/// without a `structures` tag.
#[derive(Debug, Clone, Copy)]
pub(crate) enum ChunkStructures<'a> {
    NotLoaded,
    Loaded(Option<&'a Tag>),
}

/// 正式路径：照官方 `ChunkGenerator.getMobsAt` 读区块自己存的数据。
/// `StructureManager.getAllStructuresAt` 读位置所在区块的 `References`，
/// `fillStartsForStructure` 再读每个被引用区块的 `starts`。绝大多数区块的引用里没有
/// 带刷怪覆盖的结构，这时一行都不建，也不碰世界生成；被引用的区块加载着时只解它的
/// 标签，同样不碰世界生成。
///
/// 和官方不同的两处：
/// - 位置所在区块没加载时官方会同步加载它，这里回退群系表（返回 `None`，不记进索引）。
/// - 被引用的区块没加载时官方同步加载到 `STRUCTURE_STARTS`，这里按种子重算那一个区块的
///   起点（和生成时写进标签的是同一个纯函数）。重算要用全进程一份的结构状态；它还在
///   后台预热时这一次先回退群系表、不记进索引，预热好了再建（见
///   [`crate::worldgen_structures::warm_up_in_background`]）。
///   读盘解码引用它的区块时计算线程会先把这个起点算进共享表
///   （[`SpawnStartWarmup`]）；那一次还没算完时同样先回退群系表、不记进索引、不等。
///
/// The production path: read the chunk's own stored data like vanilla
/// `ChunkGenerator.getMobsAt`. `StructureManager.getAllStructuresAt` reads the
/// `References` of the chunk holding the position and `fillStartsForStructure`
/// reads the `starts` of every referenced chunk. Nearly every chunk references no
/// structure with a spawn override; then no row is built and world generation is
/// never entered. A loaded referenced chunk only has its tag decoded, which does
/// not enter world generation either.
///
/// Two differences from vanilla:
/// - When the chunk holding the position is not loaded vanilla loads it
///   synchronously; this falls back to the biome table (`None`, not recorded).
/// - When a referenced chunk is not loaded vanilla loads it to
///   `STRUCTURE_STARTS`; this recomputes that one chunk's starts from the seed
///   (the same pure function that wrote the tag). That needs the process-wide
///   structure state; while it is still warming up in the background this query
///   falls back to the biome table without recording, and the rows are built once
///   it is ready (see [`crate::worldgen_structures::warm_up_in_background`]).
///   Decoding a saved chunk that references the start generates it into the
///   shared table on a compute thread first ([`SpawnStartWarmup`]); while that is
///   still running the query likewise falls back without recording or waiting.
pub(crate) fn override_at_loaded<'a, 'w>(
    config: &'w WorldGenConfig,
    index: &RefCell<StructureSpawnIndex>,
    pos: BlockPos,
    category: MobCategory,
    nether_bricks_below: impl FnOnce() -> bool,
    structures_of: impl Fn(ChunkPos) -> ChunkStructures<'a>,
) -> Option<&'w [MobSpawnerDef]> {
    // 核心试炼密室覆盖全部类别，逐次扫描全局表无法排除任何查询。
    // Core trial chambers cover every category, so a global scan cannot skip a lookup.
    let Ok(mut index) = index.try_borrow_mut() else {
        return None;
    };
    let chunk = pos.chunk();
    let rows = if let Some(rows) = index.chunks.get(&chunk) {
        rows
    } else {
        let rows = match structures_of(chunk) {
            ChunkStructures::NotLoaded => return None,
            ChunkStructures::Loaded(None) => ChunkSpawnRows::default(),
            ChunkStructures::Loaded(Some(tag)) => {
                index.ensure_config(config);
                index.rows_from_tag(config, chunk, tag, &structures_of)?
            }
        };
        index.ensure_config(config);
        index.chunks.entry(chunk).or_insert(rows)
    };
    // 下界砖上的要塞总盒优先于结构件覆盖，且使用固定怪物表。
    // On nether bricks the fortress's whole box takes precedence over piece overrides.
    if category == MobCategory::Monster
        && rows
            .rows
            .iter()
            .any(|row| row.structure == FORTRESS && box_contains(&row.whole, pos))
        && nether_bricks_below()
    {
        return Some(FORTRESS_ENEMIES);
    }
    resolve_rows(config, rows, pos, category)
}

/// `#minecraft:cats_spawn_as_black`（官方标签只含 `minecraft:swamp_hut`）的结构件判定：
/// 复用 [`StructureSpawnIndex`]（`minecraft:swamp_hut` 的 `Creature` 覆盖行本身就是
/// `SpawnOverrideBox::Piece`），热路径零额外解标签。
///
/// Structure-piece check for `#minecraft:cats_spawn_as_black` (only `minecraft:swamp_hut`
/// in vanilla): reuses [`StructureSpawnIndex`], where `swamp_hut`'s `Creature` override row
/// already carries `SpawnOverrideBox::Piece`.
pub(crate) fn cats_spawn_as_black_at_loaded<'a>(
    config: &WorldGenConfig,
    index: &RefCell<StructureSpawnIndex>,
    pos: BlockPos,
    structures_of: impl Fn(ChunkPos) -> ChunkStructures<'a>,
) -> bool {
    if owned_rules(config).is_some() {
        return structure_piece_at_loaded(config, index, pos, "minecraft:swamp_hut", structures_of);
    }
    let Ok(mut index) = index.try_borrow_mut() else {
        return false;
    };
    let chunk = pos.chunk();
    if !index.chunks.contains_key(&chunk) {
        let rows = match structures_of(chunk) {
            ChunkStructures::NotLoaded => return false,
            ChunkStructures::Loaded(None) => ChunkSpawnRows::default(),
            ChunkStructures::Loaded(Some(tag)) => {
                index.ensure_config(config);
                let Some(rows) = index.rows_from_tag(config, chunk, tag, &structures_of) else {
                    return false;
                };
                rows
            }
        };
        index.ensure_config(config);
        index.chunks.insert(chunk, rows);
    }
    index.chunks[&chunk].rows.iter().any(|row| {
        row.structure == "minecraft:swamp_hut"
            && row.category == MobCategory::Creature
            && row.contains(pos)
    })
}

/// 官方 `StructureManager.getStructureWithPieceAt` 对单个结构的判定：位置所在区块的
/// `structures.References` 里这个结构的每个起点，看有没有结构件的盒子含这一格。区块没加载时
/// 是 `false`（运行时不为这次查询去读盘）。
///
/// Official `StructureManager.getStructureWithPieceAt` for one structure: for each start of the
/// structure in the `structures.References` of the position's chunk, whether a piece box contains
/// the position. An unloaded chunk answers `false` (no disk read for this query at run time).
pub(crate) fn structure_piece_at_loaded<'a>(
    config: &WorldGenConfig,
    index: &RefCell<StructureSpawnIndex>,
    pos: BlockPos,
    structure: &str,
    structures_of: impl Fn(ChunkPos) -> ChunkStructures<'a>,
) -> bool {
    let Ok(mut index) = index.try_borrow_mut() else {
        return false;
    };
    let ChunkStructures::Loaded(Some(Tag::Compound(entries))) = structures_of(pos.chunk()) else {
        return false;
    };
    let Some((_, Tag::Compound(references))) = entries.iter().find(|(key, _)| key == "References")
    else {
        return false;
    };
    let Some((_, Tag::LongArray(keys))) = references.iter().find(|(name, _)| name == structure)
    else {
        return false;
    };
    index.ensure_config(config);
    keys.iter().any(|&packed| {
        let (x, z) = crate::worldgen_structures::unpack_chunk_pos(packed);
        match index.referenced_start(config, structure, ChunkPos::new(x, z), &structures_of) {
            ReferencedStart::Valid(boxes) => {
                boxes.pieces.iter().any(|piece| box_contains(piece, pos))
            }
            ReferencedStart::Absent | ReferencedStart::NotReady => false,
        }
    })
}

/// 一个结构起点的盒子：结构件的并集（还没做 `terrainAdaptation` 的外扩）和各结构件的盒。
///
/// One structure start's boxes: the union of its pieces (before the
/// `terrainAdaptation` inflation) and each piece's box.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StartBoxes {
    pub(crate) union: [i32; 6],
    pub(crate) pieces: Vec<[i32; 6]>,
}

impl StartBoxes {
    fn of(start: &WorldStructureStart) -> Self {
        let pieces = match &start.pieces {
            StartPieces::Layout(pieces) => pieces.iter().map(|piece| piece.bb).collect(),
            StartPieces::Jigsaw(pieces) => pieces
                .iter()
                .map(|piece| box_of(piece.bounding_box))
                .collect(),
            StartPieces::Sparse(pieces) => pieces.iter().map(piece_box).collect(),
        };
        Self {
            union: box_of(start.pieces.union()),
            pieces,
        }
    }
}

/// 一个被引用的起点查出来的结果。
///
/// What looking up a referenced start gave.
enum ReferencedStart {
    /// 有效起点的盒子。
    /// The boxes of a valid start.
    Valid(Arc<StartBoxes>),
    /// 那个区块里没有这个结构的有效起点。
    /// That chunk holds no valid start of the structure.
    Absent,
    /// 现在还答不了（区块没加载，结构状态还在预热）。
    /// Not answerable yet (the chunk is not loaded and the structure state is
    /// still warming up).
    NotReady,
}

impl StructureSpawnIndex {
    /// 从一个区块的 `structures` 标签建拍平行。`None` 表示现在还建不全（见
    /// [`ReferencedStart::NotReady`]），调用方这一次回退群系表。
    ///
    /// Build a chunk's flattened rows from its `structures` tag. `None` means the
    /// rows cannot be completed yet (see [`ReferencedStart::NotReady`]); the
    /// caller falls back to the biome table this time.
    fn rows_from_tag<'a>(
        &mut self,
        config: &WorldGenConfig,
        chunk: ChunkPos,
        tag: &Tag,
        structures_of: &impl Fn(ChunkPos) -> ChunkStructures<'a>,
    ) -> Option<ChunkSpawnRows> {
        let mut rows = Vec::new();
        for (structure, keys) in override_references(config, tag) {
            for packed in keys {
                let (x, z) = crate::worldgen_structures::unpack_chunk_pos(packed);
                let from = ChunkPos::new(x, z);
                let boxes = match self.referenced_start(config, &structure, from, structures_of) {
                    ReferencedStart::Valid(boxes) => boxes,
                    ReferencedStart::Absent => continue,
                    ReferencedStart::NotReady => return None,
                };
                let before = rows.len();
                rows.extend(
                    rules(config)
                        .filter(|(_, row)| row.structure == structure)
                        .map(|(id, row)| chunk_row(id, &row, &boxes, chunk)),
                );
                if rows.len() == before && structure == FORTRESS {
                    rows.push(SpawnRow {
                        rule: None,
                        structure: FORTRESS,
                        category: MobCategory::Monster,
                        bounding: SpawnOverrideBox::Structure,
                        whole: boxes.union,
                        pieces: Vec::new(),
                    });
                }
            }
        }
        Some(ChunkSpawnRows { rows })
    }

    /// 被引用区块 `from` 里结构 `structure` 的起点。结果按「区块 + 结构」记在索引里：
    /// 一个大结构被几十个区块引用，标签只解一遍。
    ///
    /// The start of `structure` in the referenced chunk `from`. Results are kept
    /// per (chunk, structure): a large structure is referenced by dozens of
    /// chunks and its tag is decoded once.
    fn referenced_start<'a>(
        &mut self,
        config: &WorldGenConfig,
        structure: &str,
        from: ChunkPos,
        structures_of: &impl Fn(ChunkPos) -> ChunkStructures<'a>,
    ) -> ReferencedStart {
        let found = self
            .starts
            .get(&from)
            .and_then(|starts| starts.get(structure));
        if let Some(known) = found {
            return known
                .clone()
                .map_or(ReferencedStart::Absent, ReferencedStart::Valid);
        }
        let boxes = match structures_of(from) {
            ChunkStructures::Loaded(Some(tag)) => {
                crate::worldgen_structures::start_boxes_from_tag(tag, structure)
            }
            // 官方 `getStartForStructure` 在没有起点的区块上返回 null。
            // Vanilla `getStartForStructure` returns null on a chunk without starts.
            ChunkStructures::Loaded(None) => None,
            ChunkStructures::NotLoaded => {
                match crate::worldgen_structures::structure_starts_if_ready(config, from.x, from.z)
                {
                    Some(starts) => starts
                        .get(structure)
                        .filter(|start| start.is_valid())
                        .map(StartBoxes::of),
                    None => return ReferencedStart::NotReady,
                }
            }
        };
        let boxes = boxes.map(Arc::new);
        self.starts
            .entry(from)
            .or_default()
            .insert(structure.to_owned(), boxes.clone());
        boxes.map_or(ReferencedStart::Absent, ReferencedStart::Valid)
    }
}

/// 把一个起点的盒子拍成区块 `chunk` 的一行。`STRUCTURE` 行用整个起点的盒
/// （`StructureStart.getBoundingBox`：并集，`terrainAdaptation != NONE` 时外扩 12）；
/// `PIECE` 行用结构件。位置一定落在 `chunk` 里，所以结构件只留水平方向和这个区块相交
/// 的：判定结果不变，热路径上每次查询少扫几百个盒子。
///
/// Flatten a start's boxes into a row of chunk `chunk`. A `STRUCTURE` row uses
/// the whole start box (`StructureStart.getBoundingBox`: the union, inflated by
/// 12 when `terrainAdaptation != NONE`); a `PIECE` row uses the pieces. A queried
/// position is always inside `chunk`, so only the pieces that meet the chunk
/// horizontally are kept: the answers are the same and the hot path scans far
/// fewer boxes.
fn chunk_row(
    id: usize,
    row: &SpawnRule<&[MobSpawnerDef]>,
    boxes: &StartBoxes,
    chunk: ChunkPos,
) -> SpawnRow {
    let (min_x, min_z) = (chunk.x * 16, chunk.z * 16);
    let meets_chunk = |piece: &&[i32; 6]| {
        piece[0] <= min_x + 15 && piece[3] >= min_x && piece[2] <= min_z + 15 && piece[5] >= min_z
    };
    let (whole, pieces) = match row.bounding {
        SpawnOverrideBox::Structure => (whole_box(row.structure, boxes.union), Vec::new()),
        SpawnOverrideBox::Piece => (
            boxes.union,
            boxes.pieces.iter().filter(meets_chunk).copied().collect(),
        ),
    };
    SpawnRow {
        rule: Some(id),
        structure: row.structure,
        category: row.category,
        bounding: row.bounding,
        whole,
        pieces,
    }
}

/// `Structure.adjustBoundingBox`：`terrainAdaptation != NONE` 的结构把并集外扩 12。
///
/// `Structure.adjustBoundingBox`: a structure whose `terrainAdaptation` is not
/// `NONE` inflates the union by 12.
pub(crate) fn whole_box(structure: &str, union: [i32; 6]) -> [i32; 6] {
    if !crate::worldgen_structures::adapts_terrain(structure) {
        return union;
    }
    let [min_x, min_y, min_z, max_x, max_y, max_z] = union;
    [
        min_x - 12,
        min_y - 12,
        min_z - 12,
        max_x + 12,
        max_y + 12,
        max_z + 12,
    ]
}

/// 一个区块最多预热几个外部起点。带刷怪覆盖的结构在一个区块里通常只有一两处引用；
/// 封顶是为了让坏存档里成百上千个引用不变成成百上千次生成。
///
/// How many external starts one chunk may warm. A chunk normally references one
/// or two structures with a spawn override; the cap keeps a damaged save's
/// hundreds of references from turning into hundreds of generations.
const WARMUP_STARTS_PER_CHUNK: usize = 4;

/// 读盘时在计算池上预热跨区块的结构刷怪查询。自然刷怪问到一个引用了外部起点的区块、
/// 而起点区块又不在岛上时，[`StructureSpawnIndex::referenced_start`] 要按种子重算那个
/// 起点；拼图结构重算一次要几十毫秒，落在岛的 tick 线程上就是一次长刻。这里趁解码
/// 引用它的区块时先在计算线程上算进全进程共享的起点表。
///
/// Warm cross-chunk structure spawn lookups on the compute pool while reading
/// saved chunks. When natural spawning asks about a chunk referencing a start
/// whose chunk is not on the island, [`StructureSpawnIndex::referenced_start`]
/// recomputes that start from the seed; a jigsaw start takes tens of
/// milliseconds, a long tick when paid on the island's tick thread. Decoding a
/// chunk that references it generates it into the process-wide starts table
/// first, on a compute thread.
pub(crate) struct SpawnStartWarmup {
    pub(crate) config: Arc<WorldGenConfig>,
}

impl SpawnStartWarmup {
    /// 只填全进程的起点表，不碰岛的索引；岛照旧优先读已加载的起点区块。从不等别的
    /// 线程（见 [`crate::worldgen_structures::warm_structure_starts`]）。
    ///
    /// Only fills the process-wide starts table and never touches an island's
    /// index; the island still prefers a loaded start chunk. Never waits for
    /// another thread (see [`crate::worldgen_structures::warm_structure_starts`]).
    pub(crate) fn run(&self, chunk: ChunkPos, tag: &Tag) {
        for start in warmup_targets(&self.config, chunk, tag) {
            crate::worldgen_structures::warm_structure_starts(&self.config, start.x, start.z);
        }
    }
}

/// 区块 `chunk` 的标签里值得预热的外部起点：带刷怪覆盖的结构的引用，去掉指向自己的
/// （它的起点就在这份标签里）和半径 8 以外的（官方引用不会超过这个距离，超过的只能是
/// 坏数据），按结构名、再按引用顺序取前几个。
///
/// The external starts worth warming for chunk `chunk`: references of structures
/// with a spawn override, minus the chunk itself (its start is in this very tag)
/// and anything beyond radius 8 (vanilla references never reach further, so that
/// is damaged data), the first few by structure name and then reference order.
fn warmup_targets(config: &WorldGenConfig, chunk: ChunkPos, tag: &Tag) -> Vec<ChunkPos> {
    let mut targets = Vec::new();
    for keys in override_references(config, tag).into_values() {
        for key in keys {
            let (x, z) = crate::worldgen_structures::unpack_chunk_pos(key);
            let start = ChunkPos::new(x, z);
            if start == chunk
                || mc_bamboo_world::director::chebyshev(start, chunk) > 8
                || targets.contains(&start)
            {
                continue;
            }
            targets.push(start);
            if targets.len() == WARMUP_STARTS_PER_CHUNK {
                return targets;
            }
        }
    }
    targets
}

fn references_tag(tag: &Tag) -> &[(String, Tag)] {
    let Tag::Compound(entries) = tag else {
        return &[];
    };
    match entries.iter().find(|(key, _)| key == "References") {
        Some((_, Tag::Compound(references))) => references,
        _ => &[],
    }
}

/// `structures.References` 里带刷怪覆盖的结构的引用，按结构名排序。
///
/// The `structures.References` entries of structures with a spawn override, sorted
/// by structure name.
fn override_references(
    config: &WorldGenConfig,
    tag: &Tag,
) -> mc_bamboo_worldgen::structure::References {
    references_tag(tag)
        .iter()
        .filter(|(name, _)| name == FORTRESS || rules(config).any(|(_, row)| row.structure == name))
        .filter_map(|(name, keys)| match keys {
            Tag::LongArray(keys) if !keys.is_empty() => Some((name.clone(), keys.clone())),
            _ => None,
        })
        .collect()
}

fn override_at_indexed_mut<'w>(
    config: &'w WorldGenConfig,
    index: &mut StructureSpawnIndex,
    pos: BlockPos,
    category: MobCategory,
) -> Option<&'w [MobSpawnerDef]> {
    if !config.generate_structures {
        return None;
    }
    let chunk = pos.chunk();
    // 热路径只做一次哈希查表。配置换了的时候 `Global::publish` 会清空整张索引，
    // 所以这里不必每次查询都比较整份 `WorldGenConfig`（含超平坦地层数组）。
    //
    // The hot path is a single hash lookup. `Global::publish` clears the whole
    // index when the config changes, so no per-query config comparison here.
    if !index.chunks.contains_key(&chunk) {
        index.ensure_config(config);
        let rows = build_rows_from_worldgen(config, chunk);
        index.chunks.insert(chunk, rows);
    }
    resolve_rows(config, &index.chunks[&chunk], pos, category)
}

fn build_rows_from_worldgen(config: &WorldGenConfig, chunk: ChunkPos) -> ChunkSpawnRows {
    let Ok(references) =
        crate::worldgen_structures::structure_references_stage(config, chunk.x, chunk.z)
    else {
        return ChunkSpawnRows::default();
    };
    build_rows(config, &references, |x, z| {
        crate::worldgen_structures::structure_starts(config, x, z).ok()
    })
}

/// 朴素实现，供单测差分和压测 A/B 用：每次查询都重新走引用 → 起点 → 盒判定。
///
/// Naive implementation for differential tests and benchmark A/B runs.
#[doc(hidden)]
pub fn override_at_naive_for_bench(
    config: &WorldGenConfig,
    pos: BlockPos,
    category: MobCategory,
) -> Option<&[MobSpawnerDef]> {
    if !config.generate_structures {
        return None;
    }
    let chunk = pos.chunk();
    let references =
        crate::worldgen_structures::structure_references_stage(config, chunk.x, chunk.z).ok()?;
    for (structure, keys) in &references {
        let Some((_, row)) =
            rules(config).find(|(_, row)| row.structure == structure && row.category == category)
        else {
            continue;
        };
        for &packed in keys {
            let (x, z) = crate::worldgen_structures::unpack_chunk_pos(packed);
            let Ok(starts) = crate::worldgen_structures::structure_starts(config, x, z) else {
                continue;
            };
            let Some(start) = starts.get(structure) else {
                continue;
            };
            if start.is_valid() && contains(row.bounding, start, pos) {
                return Some(row.spawns);
            }
        }
    }
    None
}

/// 对拍用的正式路径：把 `starts` 各自编进一个已加载区块的 `structures` 标签，位置所在
/// 区块的标签引用它们，然后走 [`override_at_loaded`]（和服务端同一条路：读引用、解起点
/// 标签、按结构定义外扩、按区块裁剪结构件）。`starts` 里的 `terrain_adaptation` 不用，
/// 外扩与否由结构定义决定，和官方数据对得上才会一致。
///
/// The production path for the oracle: every start is encoded into the
/// `structures` tag of its own loaded chunk, the tag of the chunk holding the
/// position references them, and [`override_at_loaded`] answers (the server's
/// path: read the references, decode the start tags, inflate per the structure
/// definition, trim pieces to the chunk). The starts' `terrain_adaptation` is not
/// used; the structure definition decides the inflation, so it only agrees when
/// that matches the official data.
#[doc(hidden)]
pub fn override_from_chunk_tags_for_oracle<'w>(
    config: &'w WorldGenConfig,
    starts: &[WorldStructureStart],
    pos: BlockPos,
    category: MobCategory,
) -> Result<Option<&'w [MobSpawnerDef]>, String> {
    use mc_bamboo_worldgen::structure::{
        pipeline::WorldStructureStarts,
        start::{StructurePiece, chunk_pos_pack},
    };

    let here = pos.chunk();
    let mut references = mc_bamboo_worldgen::structure::References::new();
    let mut tags = HashMap::new();
    for (index, start) in starts.iter().enumerate() {
        // 起点各放一个离得很远的区块；存档只认注册过的结构件 id。
        // Each start gets its own far-away chunk; saves only keep registered
        // piece ids.
        let home = ChunkPos::new(here.x + 4096 + index as i32, here.z);
        let pieces = start
            .as_sparse()
            .pieces
            .into_iter()
            .map(|piece| StructurePiece {
                piece_type: "minecraft:shstart".to_owned(),
                ..piece
            });
        let mut stored = WorldStructureStarts::default();
        stored.insert(WorldStructureStart {
            chunk_x: home.x,
            chunk_z: home.z,
            pieces: StartPieces::Sparse(pieces.collect()),
            ..start.clone()
        });
        let own = [(
            start.structure.clone(),
            vec![chunk_pos_pack(home.x, home.z)],
        )]
        .into();
        tags.insert(
            home,
            crate::worldgen_structures::encode_structures(config, &stored, &own)?,
        );
        references
            .entry(start.structure.clone())
            .or_default()
            .push(chunk_pos_pack(home.x, home.z));
    }
    let none = WorldStructureStarts::default();
    tags.insert(
        here,
        crate::worldgen_structures::encode_structures(config, &none, &references)?,
    );
    let index = RefCell::new(StructureSpawnIndex::default());
    Ok(override_at_loaded(
        config,
        &index,
        pos,
        category,
        || false,
        |chunk| {
            tags.get(&chunk).map_or(ChunkStructures::NotLoaded, |tag| {
                ChunkStructures::Loaded(Some(tag))
            })
        },
    ))
}

/// 纯判定，供单测和对拍用：给定 `(结构名, 起点)` 对，返回命中的覆盖表。
///
/// Pure check for unit tests and the oracle: given `(structure, start)` pairs, return
/// the override list that covers the position.
pub fn resolve_override<'a>(
    starts: impl IntoIterator<Item = (&'a str, &'a WorldStructureStart)>,
    pos: BlockPos,
    category: MobCategory,
) -> Option<&'static [MobSpawnerDef]> {
    for (structure, start) in starts {
        let Some(row) = spawning::structure_spawn_override_row(structure, category) else {
            continue;
        };
        if start.is_valid() && contains(row.bounding, start, pos) {
            return Some(row.spawns);
        }
    }
    None
}

/// `StructureSpawnOverride` 的盒判定。
///
/// The box check of `StructureSpawnOverride`.
fn contains(bounding: SpawnOverrideBox, start: &WorldStructureStart, pos: BlockPos) -> bool {
    match bounding {
        SpawnOverrideBox::Structure => start.bounding_box().contains(pos.x, pos.y, pos.z),
        SpawnOverrideBox::Piece => start.pieces.has_piece_at(pos.x, pos.y, pos.z),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use mc_bamboo_data::registries::entity_type;
    use mc_bamboo_worldgen::structure::{
        pipeline::{StartPieces, WorldStructureStart, WorldStructureStarts},
        start::{BoundingBox, StructurePiece, chunk_pos_pack},
    };

    use super::*;
    use crate::world_options::{LevelType, WorldGenConfig};
    use crate::worldgen_structures::{
        clear_disk_structures, encode_structures, install_disk_structures,
    };

    /// 一个只有一件、包围盒固定的起点。
    ///
    /// A one-piece start with a fixed box.
    fn start(structure: &str, bb: [i32; 6], adaptation: bool) -> WorldStructureStart {
        WorldStructureStart {
            structure: structure.to_owned(),
            chunk_x: 0,
            chunk_z: 0,
            references: 1,
            pieces: StartPieces::Sparse(vec![StructurePiece {
                // 读盘重建只认注册表里的结构件 id（`load_pieces` 会跳过未知 id），
                // `minecraft:shstart` 是女巫小屋的起始件。
                // Save reload only keeps known piece ids (`load_pieces` drops unknown
                // ones); `minecraft:shstart` is the swamp-hut start piece.
                piece_type: "minecraft:shstart".to_owned(),
                bounding_box: BoundingBox {
                    min_x: bb[0],
                    min_y: bb[1],
                    min_z: bb[2],
                    max_x: bb[3],
                    max_y: bb[4],
                    max_z: bb[5],
                },
                orientation: -1,
                ground_level_delta: 0,
            }]),
            terrain_adaptation: adaptation,
        }
    }

    /// 前哨站用整个起点的盒，并且 `terrainAdaptation` 外扩 12；女巫小屋只认结构件。
    ///
    /// Outposts use the whole start box inflated by 12; swamp huts only piece boxes.
    #[test]
    fn structure_and_piece_boxes_differ() {
        let outpost = start("minecraft:pillager_outpost", [0, 60, 0, 10, 80, 10], true);
        let inside = BlockPos::new(5, 70, 5);
        let inflated = BlockPos::new(-11, 70, 5);
        assert_eq!(
            resolve_override(
                [("minecraft:pillager_outpost", &outpost)],
                inside,
                MobCategory::Monster
            )
            .map(|table| table[0].entity_type),
            Some(entity_type::PILLAGER)
        );
        assert!(
            resolve_override(
                [("minecraft:pillager_outpost", &outpost)],
                inflated,
                MobCategory::Monster
            )
            .is_some()
        );
        assert!(
            resolve_override(
                [("minecraft:pillager_outpost", &outpost)],
                BlockPos::new(-13, 70, 5),
                MobCategory::Monster
            )
            .is_none()
        );
        // `PIECE` 只看结构件，不吃外扩。
        let hut = start("minecraft:swamp_hut", [0, 60, 0, 10, 80, 10], false);
        assert!(
            resolve_override(
                [("minecraft:swamp_hut", &hut)],
                BlockPos::new(5, 70, 5),
                MobCategory::Monster
            )
            .is_some()
        );
        assert!(
            resolve_override(
                [("minecraft:swamp_hut", &hut)],
                BlockPos::new(-11, 70, 5),
                MobCategory::Monster
            )
            .is_none()
        );
    }

    /// 类别没有注册覆盖时回退群系表（这里返回 `None`）。
    ///
    /// A category without a registered override yields `None` (the biome table).
    #[test]
    fn category_without_override_falls_back() {
        let outpost = start("minecraft:pillager_outpost", [0, 60, 0, 10, 80, 10], true);
        assert!(
            resolve_override(
                [("minecraft:pillager_outpost", &outpost)],
                BlockPos::new(5, 70, 5),
                MobCategory::Creature
            )
            .is_none()
        );
        assert!(
            resolve_override(
                [("minecraft:swamp_hut", &outpost)],
                BlockPos::new(20, 70, 5),
                MobCategory::Monster
            )
            .is_none()
        );
    }

    /// 活路径：读盘来的 `structures` 标签 → 引用 → 起点 → 覆盖表。用一个人造的女巫
    /// 小屋起点，避免为测试扫几万个区块找真结构。
    ///
    /// The live path: an on-disk `structures` tag → references → starts → override.
    #[test]
    fn override_at_follows_stored_structure_references() {
        let config = WorldGenConfig {
            seed: 20261122,
            level_type: LevelType::Normal,
            ..WorldGenConfig::default()
        };
        install_test_hut(&config);
        let index = RefCell::new(StructureSpawnIndex::default());
        assert_eq!(
            override_at_indexed(
                &config,
                &index,
                BlockPos::new(5, 65, 5),
                MobCategory::Monster
            )
            .map(|table| table[0].entity_type),
            Some(entity_type::WITCH)
        );
        assert_eq!(
            override_at_indexed(
                &config,
                &index,
                BlockPos::new(5, 65, 5),
                MobCategory::Creature
            )
            .map(|table| table[0].entity_type),
            Some(entity_type::CAT)
        );
        clear_disk_structures();
    }

    /// 覆盖表是静态数据：两条路径要么都是 `None`，要么是同一张静态表的同一个指针。
    ///
    /// Override lists are static: both paths must return `None` or the same pointer.
    fn same_table(a: Option<&[MobSpawnerDef]>, b: Option<&[MobSpawnerDef]>) -> bool {
        match (a, b) {
            (None, None) => true,
            (Some(a), Some(b)) => std::ptr::eq(a, b),
            _ => false,
        }
    }

    #[test]
    fn loaded_override_hits_use_the_index_for_every_spawn_category() {
        let config = WorldGenConfig::default();
        let index = RefCell::new(StructureSpawnIndex::default());
        for (i, name) in [
            "minecraft:stronghold",
            FORTRESS,
            "minecraft:monument",
            "minecraft:swamp_hut",
            "minecraft:pillager_outpost",
        ]
        .into_iter()
        .enumerate()
        {
            let x = (i as i32 - 3) * 16;
            let start = start(name, [x, 60, 0, x + 9, 73, 9], false);
            let rows = rules(&config)
                .filter(|(_, row)| row.structure == name)
                .map(|(id, row)| flat_row(id, &row, &start))
                .collect();
            let pos = BlockPos::new(x + 5, 64, 5);
            index
                .borrow_mut()
                .insert(&config, pos.chunk(), ChunkSpawnRows { rows });
            for category in MobCategory::SPAWNING {
                for bricks in [false, true] {
                    let expected = if name == FORTRESS && bricks && category == MobCategory::Monster
                    {
                        Some(FORTRESS_ENEMIES)
                    } else {
                        resolve_override([(name, &start)], pos, category)
                    };
                    let found = override_at_loaded(
                        &config,
                        &index,
                        pos,
                        category,
                        || bricks,
                        |_| panic!("cached {name} should not read the archive"),
                    );
                    assert!(
                        same_table(found, expected),
                        "{name} {category:?} bricks={bricks}"
                    );
                }
            }
        }
    }

    fn install_test_hut(config: &WorldGenConfig) {
        let hut = start("minecraft:swamp_hut", [2, 60, 2, 8, 70, 8], false);
        let mut starts = WorldStructureStarts::default();
        starts.insert(hut);
        let references = std::collections::BTreeMap::from([(
            "minecraft:swamp_hut".to_owned(),
            vec![chunk_pos_pack(0, 0)],
        )]);
        let tag = encode_structures(config, &starts, &references).unwrap();
        install_disk_structures(config, 0, 0, Some(&tag));
    }

    /// 索引路径和朴素路径逐位相同：同一区块里扫一批位置 × 全部类别，且索引只在该
    /// 区块构建一次。
    ///
    /// Indexed and naive paths are bit-identical over a grid of positions and all
    /// categories; the index builds the chunk exactly once.
    #[test]
    fn index_matches_naive_bit_for_bit() {
        let config = WorldGenConfig {
            seed: 20261122,
            level_type: LevelType::Normal,
            ..WorldGenConfig::default()
        };
        install_test_hut(&config);
        let index = RefCell::new(StructureSpawnIndex::default());
        for x in -14..=24 {
            for z in -14..=24 {
                for y in [58, 60, 65, 70, 72] {
                    let pos = BlockPos::new(x, y, z);
                    for category in MobCategory::ALL {
                        assert!(
                            same_table(
                                override_at_indexed(&config, &index, pos, category),
                                override_at_naive_for_bench(&config, pos, category),
                            ),
                            "位置 {pos:?} 类别 {category:?}"
                        );
                    }
                }
            }
        }
        assert_eq!(index.borrow().len(), 9, "x/z 都横跨 -1、0、1 三个区块");
        clear_disk_structures();
    }

    /// 拍平行对 `Layout` / `Jigsaw` / `Sparse` 三种结构件都保留逐位相同的盒判定。
    ///
    /// Flattened rows keep the same box checks for all three piece representations.
    #[test]
    fn flattened_rows_match_start_box_checks() {
        let outpost = start("minecraft:pillager_outpost", [0, 60, 0, 10, 80, 10], true);
        let mut starts = WorldStructureStarts::default();
        starts.insert(outpost.clone());
        let references = std::collections::BTreeMap::from([(
            "minecraft:pillager_outpost".to_owned(),
            vec![chunk_pos_pack(0, 0)],
        )]);
        let config = WorldGenConfig::default();
        let rows = build_rows(&config, &references, |x, z| {
            (x == 0 && z == 0).then(|| Arc::new(starts.clone()))
        });
        for x in -14..=24 {
            for z in -14..=24 {
                let pos = BlockPos::new(x, 70, z);
                let naive = resolve_override(
                    [("minecraft:pillager_outpost", &outpost)],
                    pos,
                    MobCategory::Monster,
                );
                assert!(same_table(
                    resolve_rows(&config, &rows, pos, MobCategory::Monster),
                    naive,
                ));
            }
        }
    }

    /// 拆岛 / 并岛只搬行，不改答案。
    ///
    /// Splitting and merging an island moves rows without changing answers.
    #[test]
    fn split_and_absorb_keep_rows() {
        let config = WorldGenConfig::default();
        let mut index = StructureSpawnIndex::default();
        index.insert(&config, ChunkPos::new(1, 2), ChunkSpawnRows::default());
        let moved = index.split_off(&[ChunkPos::new(1, 2)].into_iter().collect());
        assert!(index.is_empty());
        assert_eq!(moved.len(), 1);
        index.absorb(moved);
        assert_eq!(index.len(), 1);
    }

    /// 一个结构件是 `bb` 的起点连同引用编成的 `structures` 标签。
    ///
    /// A `structures` tag holding a one-piece start with box `bb` plus references.
    fn tag_with_start(
        config: &WorldGenConfig,
        structure: &str,
        bb: [i32; 6],
        references: &mc_bamboo_worldgen::structure::References,
    ) -> Tag {
        let mut starts = WorldStructureStarts::default();
        starts.insert(start(structure, bb, false));
        encode_structures(config, &starts, references).unwrap()
    }

    fn references_to(
        structure: &str,
        chunks: &[(i32, i32)],
    ) -> mc_bamboo_worldgen::structure::References {
        let keys = chunks.iter().map(|&(x, z)| chunk_pos_pack(x, z)).collect();
        std::collections::BTreeMap::from([(structure.to_owned(), keys)])
    }

    fn only_references(
        config: &WorldGenConfig,
        references: &mc_bamboo_worldgen::structure::References,
    ) -> Tag {
        encode_structures(config, &WorldStructureStarts::default(), references).unwrap()
    }

    #[test]
    fn trial_chamber_rows_suppress_every_spawn_category() {
        let config = WorldGenConfig::default();
        let structure = "minecraft:trial_chambers";
        let tag = tag_with_start(
            &config,
            structure,
            [1, 60, 1, 5, 70, 5],
            &references_to(structure, &[(0, 0)]),
        );
        let index = RefCell::new(StructureSpawnIndex::default());
        for category in MobCategory::ALL {
            let lookup = |x| {
                override_at_loaded(
                    &config,
                    &index,
                    BlockPos::new(x, 62, 2),
                    category,
                    || false,
                    |_| ChunkStructures::Loaded(Some(&tag)),
                )
            };
            assert!(lookup(1).is_some_and(<[_]>::is_empty), "{category:?}");
            assert!(lookup(0).is_none(), "{category:?}");
        }
    }

    #[test]
    fn fortress_and_hut_checks_survive_removed_overrides() {
        let mut context =
            crate::worldgen::GenerationContext::new(mc_bamboo_worldgen::Worldgen::load().unwrap());
        context.spawn_overrides = Some(Vec::new());
        let config = WorldGenConfig {
            generation: Some(Arc::new(context)),
            ..Default::default()
        };
        let pos = BlockPos::new(1, 62, 2);
        for structure in [FORTRESS, "minecraft:swamp_hut"] {
            let index = RefCell::new(StructureSpawnIndex::default());
            let tag = tag_with_start(
                &config,
                structure,
                [0, 60, 0, 5, 70, 5],
                &references_to(structure, &[(0, 0)]),
            );
            let lookup = |_| ChunkStructures::Loaded(Some(&tag));
            let mobs = |bricks| {
                override_at_loaded(
                    &config,
                    &index,
                    pos,
                    MobCategory::Monster,
                    || bricks,
                    lookup,
                )
            };
            assert!(mobs(false).is_none());
            assert_eq!(
                mobs(true).map(|list| list[0].entity_type),
                (structure == FORTRESS).then_some(entity_type::BLAZE)
            );
            assert_eq!(
                cats_spawn_as_black_at_loaded(&config, &index, pos, lookup),
                structure == "minecraft:swamp_hut"
            );
        }
    }

    /// 预热目标：只有带刷怪覆盖的结构、只有外部起点、只在半径 8 内、去重并封顶。
    ///
    /// Warm-up targets: only structures with a spawn override, only external
    /// starts, only within radius 8, deduplicated and capped.
    #[test]
    fn warmup_targets_are_nearby_external_starts_of_override_structures() {
        let config = WorldGenConfig {
            level_type: LevelType::Normal,
            ..WorldGenConfig::default()
        };
        let chunk = ChunkPos::new(-7, 1);
        let chamber = "minecraft:trial_chambers";
        let targets = |references: &mc_bamboo_worldgen::structure::References| {
            warmup_targets(&config, chunk, &only_references(&config, references))
        };
        let of = |chunks: &[(i32, i32)]| -> Vec<ChunkPos> {
            chunks.iter().map(|&(x, z)| ChunkPos::new(x, z)).collect()
        };
        assert_eq!(
            targets(&references_to(chamber, &[(-15, 3)])),
            of(&[(-15, 3)])
        );
        // 自己、半径 8 以外、坐标极端的坏数据都不预热。
        // The chunk itself, anything beyond radius 8 and extreme coordinates are skipped.
        assert_eq!(
            targets(&references_to(
                chamber,
                &[
                    (-7, 1),
                    (-16, 1),
                    (-7, 10),
                    (i32::MAX, 0),
                    (i32::MIN, i32::MIN)
                ]
            )),
            of(&[])
        );
        // 没有刷怪覆盖的结构不预热。
        // A structure without a spawn override is not warmed.
        assert_eq!(
            targets(&references_to("minecraft:mineshaft", &[(-10, 2)])),
            of(&[])
        );
        // 几个结构的引用按结构名排，重复的只算一次，总数封顶。
        // Several structures go in name order, repeats count once, the total is capped.
        let mut references = references_to(chamber, &[(-10, 2), (-11, 2), (-10, 2)]);
        references.extend(references_to("minecraft:monument", &[(-11, 2), (-3, 5)]));
        references.extend(references_to("minecraft:mineshaft", &[(-8, 1)]));
        assert_eq!(targets(&references), of(&[(-11, 2), (-3, 5), (-10, 2)]));
        let many: Vec<(i32, i32)> = (0..8).map(|i| (-6 + i, 2)).collect();
        assert_eq!(
            targets(&references_to(chamber, &many)),
            of(&many[..WARMUP_STARTS_PER_CHUNK])
        );
    }

    /// 计算线程正在预热一个起点时，岛的查询不等它：这一次回退群系表、不记进索引；
    /// 预热完了再问就直接拿到，岛自己不再生成。
    ///
    /// While a compute thread is warming a start the island's lookup does not wait
    /// for it: this query falls back to the biome table and records nothing. Once
    /// the warm-up is done the next query takes the result and the island itself
    /// generates nothing.
    #[test]
    fn lookups_do_not_wait_for_a_start_being_warmed() {
        use crate::worldgen_structures::{
            starts_generated_on_this_thread, structure_starts, warm_gate, warm_up,
        };

        // 这个种子只有这条测试用：共享表里这几个起点只可能是这里放进去的。
        // Only this test uses this seed, so only it can fill these shared slots.
        let config = Arc::new(WorldGenConfig {
            seed: 2026121407,
            level_type: LevelType::Normal,
            ..WorldGenConfig::default()
        });
        let _built_in = mc_bamboo_data::world_data::bind_built_in();
        warm_up(&config).unwrap();
        // 这个种子在 (11, 17) 有一个试炼密室起点。
        // This seed has a trial chamber start at (11, 17).
        let (home, neighbour) = (ChunkPos::new(11, 17), ChunkPos::new(12, 17));
        let tag = only_references(
            &config,
            &references_to("minecraft:trial_chambers", &[(home.x, home.z)]),
        );
        let lookup = |pos: ChunkPos| {
            if pos == neighbour {
                ChunkStructures::Loaded(Some(&tag))
            } else {
                ChunkStructures::NotLoaded
            }
        };
        let index = RefCell::new(StructureSpawnIndex::default());
        let ask = || {
            let pos = BlockPos::new(neighbour.x * 16 + 8, -20, neighbour.z * 16 + 8);
            let _ =
                override_at_loaded(&config, &index, pos, MobCategory::Monster, || false, lookup);
            index.borrow().len()
        };

        // 断言失败时也把闸门放开，别把别的用例卡在闸门前。
        // Release the gate on a failed assertion too, so no other test stays held.
        struct Release;
        impl Drop for Release {
            fn drop(&mut self) {
                warm_gate::release();
            }
        }
        warm_gate::hold();
        let _release = Release;
        let warming = {
            let (config, tag) = (Arc::clone(&config), tag.clone());
            std::thread::spawn(move || {
                let warmup = SpawnStartWarmup { config };
                warmup.run(neighbour, &tag);
                starts_generated_on_this_thread()
            })
        };
        warm_gate::wait_for(1);
        // 第二个预热请求看到占位就跳过，不排队。
        // A second warm-up request sees the claim and skips instead of queueing.
        assert!(!crate::worldgen_structures::warm_structure_starts(
            &config, home.x, home.z
        ));
        let before = starts_generated_on_this_thread();
        assert_eq!(
            ask(),
            0,
            "the lookup recorded rows while the start was warming"
        );
        assert_eq!(starts_generated_on_this_thread(), before);
        warm_gate::release();
        assert_eq!(
            warming.join().unwrap(),
            1,
            "the warm-up generated the start"
        );

        assert_eq!(ask(), 1, "the lookup still fell back after the warm-up");
        assert_eq!(
            starts_generated_on_this_thread(),
            before,
            "the lookup generated a start the warm-up had already produced"
        );
        // 已有结果的格子不再预热；岛拿到的和直接生成的是同一份。
        // A filled slot is not warmed again, and it holds what generation returns.
        assert!(!crate::worldgen_structures::warm_structure_starts(
            &config, home.x, home.z
        ));
        let direct = structure_starts(&config, home.x, home.z).unwrap();
        assert_eq!(starts_generated_on_this_thread(), before);
        let expected = direct
            .get("minecraft:trial_chambers")
            .filter(|start| start.is_valid())
            .map(StartBoxes::of);
        assert!(expected.is_some(), "the seed no longer has a chamber here");
        assert_eq!(
            index.borrow().starts[&home]["minecraft:trial_chambers"].as_deref(),
            expected.as_ref()
        );
    }

    /// 回归（岛被判死的卡顿），照用户存档的样子摆：一个试炼密室的起点区块，旁边的区块
    /// 引用它，另外还引用一个没有刷怪覆盖的矿井。自然刷怪第一次问到这些区块时不能进世界
    /// 生成：既不生成结构起点，也不去建全进程一份的结构状态（建它要算要塞环，调试构建
    /// 要十几秒到一分钟）。修之前每个区块第一次被问到都要重算 17×17 个区块的起点，第一刻
    /// 还要在岛的 tick 线程上把结构状态建出来，岛因此被判死。
    ///
    /// Regression (the stall that got an island declared dead), laid out like the
    /// user's save: the start chunk of a trial chamber, a neighbour referencing it
    /// and also a mineshaft, which has no spawn override. The first natural-spawn
    /// queries of these chunks must not enter world generation: no structure start
    /// is generated and the process-wide structure state is not built (building it
    /// places the stronghold rings, ten seconds to a minute in a debug build).
    /// Before the fix the first query of every chunk recomputed the starts of 17x17
    /// chunks, and the first tick also built the structure state on the island's
    /// tick thread, which got the island declared dead.
    #[test]
    fn loaded_chunks_answer_from_their_tags_without_world_generation() {
        use mc_bamboo_blocks::Level;

        // 这个种子只有这条测试用：结构状态如果建了，一定是这里的查询建的。
        // Only this test uses this seed: if the structure state gets built, these
        // queries built it.
        let config = WorldGenConfig {
            seed: 2026112801,
            level_type: LevelType::Normal,
            ..WorldGenConfig::default()
        };
        let keys = crate::secure_chat::empty_keys();
        let mut region = crate::region::Region::with_keys(8, 20, false, false, keys);
        region.global.world_gen = config.clone();
        let (home, neighbour) = (ChunkPos::new(-33, 38), ChunkPos::new(-32, 39));
        let chamber = "minecraft:trial_chambers";
        // 密室的结构件横跨两个区块：x -520..=-500，z 615..=630。
        // The chamber piece spans both chunks: x -520..=-500, z 615..=630.
        let piece = [-520, -20, 615, -500, 0, 630];
        let mut references = references_to(chamber, &[(home.x, home.z)]);
        let home_tag = tag_with_start(&config, chamber, piece, &references);
        references.extend(references_to("minecraft:mineshaft", &[(-30, 40)]));
        let neighbour_tag = only_references(&config, &references);
        for (pos, tag) in [(home, home_tag), (neighbour, neighbour_tag)] {
            let mut column = Box::new(crate::region::RegionColumn::from_template());
            column.set_structures(tag);
            region
                .deliver_column(pos, column)
                .unwrap_or_else(|_| unreachable!("a fresh region accepts deliveries"));
        }
        let before = crate::worldgen_structures::starts_generated_on_this_thread();
        {
            let (level, _) = region.block_level();
            for category in MobCategory::ALL {
                let table =
                    |x, y, z| level.structure_spawn_override(BlockPos::new(x, y, z), category);
                assert!(
                    table(-515, -10, 620).is_some(),
                    "inside the piece, start chunk"
                );
                assert!(
                    table(-505, -10, 626).is_some(),
                    "inside the piece, neighbour"
                );
                assert!(table(-505, -10, 635).is_none(), "beside the piece");
                assert!(table(-505, 10, 626).is_none(), "above the piece");
                // 没加载的区块回退群系表。
                // An unloaded chunk falls back to the biome table.
                assert!(table(4000, 40, 4000).is_none());
            }
        }
        assert_eq!(
            crate::worldgen_structures::starts_generated_on_this_thread(),
            before,
            "the override lookup generated structure starts"
        );
        assert!(
            !crate::worldgen_structures::structure_state_is_ready(&config),
            "the override lookup built the shared structure state"
        );
        let index = region.structure_spawn_index.borrow();
        assert_eq!(
            index.len(),
            2,
            "both loaded chunks are indexed, the unloaded one is not"
        );
        assert_eq!(index.starts.len(), 1, "the chamber start is decoded once");
    }

    type Lookup<'a> = &'a dyn Fn(ChunkPos) -> ChunkStructures<'a>;

    fn witch_at(
        config: &WorldGenConfig,
        index: &RefCell<StructureSpawnIndex>,
        pos: BlockPos,
        lookup: Lookup<'_>,
    ) -> bool {
        override_at_loaded(config, index, pos, MobCategory::Monster, || false, lookup)
            .is_some_and(|table| table[0].entity_type == entity_type::WITCH)
    }

    /// 已加载路径照区块自己的标签走：引用指向的区块加载着就读它的 `starts`，
    /// 那个区块没有标签就没有起点（官方 `getStartForStructure` 返回 null）。
    ///
    /// The loaded path follows the tags stored on the chunks: a loaded referenced
    /// chunk supplies its `starts`; one without a tag has no start (vanilla
    /// `getStartForStructure` returns null).
    #[test]
    fn the_loaded_path_reads_references_and_starts_from_chunk_tags() {
        let config = WorldGenConfig {
            seed: 2026112802,
            level_type: LevelType::Normal,
            ..WorldGenConfig::default()
        };
        let references = references_to("minecraft:swamp_hut", &[(0, 0)]);
        let home = tag_with_start(
            &config,
            "minecraft:swamp_hut",
            [2, 60, 2, 20, 70, 8],
            &references,
        );
        let neighbour = only_references(&config, &references);
        let with_home = |chunk: ChunkPos| match (chunk.x, chunk.z) {
            (0, 0) => ChunkStructures::Loaded(Some(&home)),
            (1, 0) => ChunkStructures::Loaded(Some(&neighbour)),
            (2, 0) => ChunkStructures::Loaded(None),
            _ => ChunkStructures::NotLoaded,
        };
        let index = RefCell::new(StructureSpawnIndex::default());
        assert!(witch_at(
            &config,
            &index,
            BlockPos::new(5, 65, 5),
            &with_home
        ));
        assert!(
            witch_at(&config, &index, BlockPos::new(18, 65, 5), &with_home),
            "the neighbour reads the start stored in the referenced chunk"
        );
        assert!(!witch_at(
            &config,
            &index,
            BlockPos::new(18, 65, 12),
            &with_home
        ));
        assert!(!witch_at(
            &config,
            &index,
            BlockPos::new(40, 65, 5),
            &with_home
        ));
        assert!(!witch_at(
            &config,
            &index,
            BlockPos::new(-5, 65, 5),
            &with_home
        ));
        assert_eq!(index.borrow().len(), 3, "an unloaded chunk is not recorded");
        // 被引用的区块加载着但没有标签：没有起点。
        // The referenced chunk is loaded without a tag: no start.
        let home_without_tag = |chunk: ChunkPos| match (chunk.x, chunk.z) {
            (0, 0) => ChunkStructures::Loaded(None),
            (1, 0) => ChunkStructures::Loaded(Some(&neighbour)),
            _ => ChunkStructures::NotLoaded,
        };
        let index = RefCell::new(StructureSpawnIndex::default());
        let pos = BlockPos::new(18, 65, 5);
        assert!(!witch_at(&config, &index, pos, &home_without_tag));
        assert_eq!(index.borrow().len(), 1);
        assert!(!crate::worldgen_structures::structure_state_is_ready(
            &config
        ));
    }

    /// `STRUCTURE` 行（前哨站）用整个起点的盒并按结构定义外扩 12；`PIECE` 行只留和
    /// 这个区块相交的结构件，答案和不裁剪时一样。
    ///
    /// A `STRUCTURE` row (the outpost) uses the whole start box inflated by 12 per
    /// the structure definition; a `PIECE` row keeps only the pieces meeting the
    /// chunk, with the same answers as the untrimmed list.
    #[test]
    fn rows_from_tags_inflate_whole_boxes_and_trim_pieces() {
        let config = WorldGenConfig {
            seed: 2026112803,
            level_type: LevelType::Normal,
            ..WorldGenConfig::default()
        };
        let outpost = "minecraft:pillager_outpost";
        let references = references_to(outpost, &[(0, 0)]);
        let home = tag_with_start(&config, outpost, [0, 60, 0, 10, 80, 10], &references);
        let west = only_references(&config, &references);
        let lookup = |chunk: ChunkPos| match (chunk.x, chunk.z) {
            (0, 0) => ChunkStructures::Loaded(Some(&home)),
            (-1, 0) => ChunkStructures::Loaded(Some(&west)),
            _ => ChunkStructures::NotLoaded,
        };
        let index = RefCell::new(StructureSpawnIndex::default());
        let pillagers = |x, y, z| {
            let pos = BlockPos::new(x, y, z);
            override_at_loaded(&config, &index, pos, MobCategory::Monster, || false, lookup)
                .is_some_and(|table| table[0].entity_type == entity_type::PILLAGER)
        };
        assert!(pillagers(5, 70, 5));
        assert!(
            pillagers(-12, 70, 5),
            "12 blocks outside the pieces, in the west chunk"
        );
        assert!(!pillagers(-13, 70, 5));
        assert!(pillagers(5, 92, 5) && !pillagers(5, 93, 5));
        // 裁剪：两件的小屋，区块 (1, 0) 只留伸进来的那一件。
        // Trimming: of a two-piece hut, chunk (1, 0) keeps only the piece reaching it.
        let boxes = StartBoxes {
            union: [2, 60, 2, 20, 70, 8],
            pieces: vec![[2, 60, 2, 8, 70, 8], [12, 60, 2, 20, 70, 8]],
        };
        let config = WorldGenConfig::default();
        let (id, hut) = rules(&config)
            .find(|(_, row)| {
                row.structure == "minecraft:swamp_hut" && row.category == MobCategory::Monster
            })
            .unwrap();
        assert_eq!(
            chunk_row(id, &hut, &boxes, ChunkPos::new(0, 0)).pieces,
            boxes.pieces
        );
        assert_eq!(
            chunk_row(id, &hut, &boxes, ChunkPos::new(1, 0)).pieces,
            [[12, 60, 2, 20, 70, 8]]
        );
        assert!(
            chunk_row(id, &hut, &boxes, ChunkPos::new(0, 1))
                .pieces
                .is_empty()
        );
    }

    /// 被引用的区块没加载：结构状态还没建好时这一次回退群系表、不记进索引、不等；
    /// 建好以后按种子重算那一个区块的起点（这里由读盘覆盖表给出）。
    ///
    /// The referenced chunk is not loaded: while the structure state is not built
    /// the query falls back to the biome table, records nothing and does not wait;
    /// once built, that one chunk's starts are recomputed from the seed (supplied
    /// here by the disk-override table).
    #[test]
    fn an_unloaded_referenced_chunk_waits_for_the_warm_up_without_blocking() {
        let references = references_to("minecraft:swamp_hut", &[(0, 0)]);
        let pos = BlockPos::new(18, 65, 5);
        let cold = WorldGenConfig {
            seed: 2026112804,
            level_type: LevelType::Normal,
            ..WorldGenConfig::default()
        };
        let neighbour = only_references(&cold, &references);
        let lookup = |chunk: ChunkPos| match (chunk.x, chunk.z) {
            (1, 0) => ChunkStructures::Loaded(Some(&neighbour)),
            _ => ChunkStructures::NotLoaded,
        };
        let index = RefCell::new(StructureSpawnIndex::default());
        let started = std::time::Instant::now();
        assert!(!witch_at(&cold, &index, pos, &lookup));
        assert!(
            index.borrow().is_empty(),
            "nothing is recorded before the warm-up"
        );
        assert!(!crate::worldgen_structures::structure_state_is_ready(&cold));
        assert!(started.elapsed() < std::time::Duration::from_secs(1));
        // 和本模块别的测试共用种子 20261122 的结构状态，只建一次。
        // Shares the structure state of seed 20261122 with this module's other
        // tests, so it is built once.
        let warm = WorldGenConfig {
            seed: 20261122,
            level_type: LevelType::Normal,
            ..WorldGenConfig::default()
        };
        crate::worldgen_structures::warm_up(&warm).unwrap();
        let home = tag_with_start(
            &warm,
            "minecraft:swamp_hut",
            [2, 60, 2, 20, 70, 8],
            &references,
        );
        install_disk_structures(&warm, 0, 0, Some(&home));
        let index = RefCell::new(StructureSpawnIndex::default());
        assert!(witch_at(&warm, &index, pos, &lookup));
        assert!(!witch_at(&warm, &index, BlockPos::new(18, 65, 12), &lookup));
        assert_eq!(index.borrow().len(), 1);
        clear_disk_structures();
    }

    /// 结构查询单价的压测（`#[ignore]`）：同一份盘上女巫小屋，索引路径查表 vs 朴素路径
    /// 每次克隆引用 + reset 线程状态。数字写进 `docs/performance-optimizations.md` 第 30 节。
    ///
    /// Ignored micro-benchmark of structure query cost: indexed lookup vs the naive
    /// per-query reference clone and thread-state reset.
    #[cfg(test)]
    #[test]
    #[ignore = "timing run, not a check"]
    fn structure_query_cost() {
        use std::time::Instant;

        let config = WorldGenConfig {
            seed: 20261122,
            level_type: LevelType::Normal,
            ..WorldGenConfig::default()
        };
        install_test_hut(&config);
        let index = RefCell::new(StructureSpawnIndex::default());
        let pos = BlockPos::new(5, 65, 5);
        // 先把两条路径的线程本地缓存都热起来。
        for _ in 0..128 {
            let _ = override_at_indexed_for_bench(&config, &index, pos, MobCategory::Monster);
            let _ = override_at_naive_for_bench(&config, pos, MobCategory::Monster);
        }
        const ROUNDS: usize = 3;
        const QUERIES: usize = 200_000;
        let mut indexed = Vec::new();
        let mut naive = Vec::new();
        for round in 0..ROUNDS {
            // 每轮交替顺序，抵掉机器负载漂移。
            let order = if round % 2 == 0 {
                [false, true]
            } else {
                [true, false]
            };
            for is_naive in order {
                let start = Instant::now();
                let mut hits = 0_usize;
                for _ in 0..QUERIES {
                    let table = if is_naive {
                        override_at_naive_for_bench(&config, pos, MobCategory::Monster)
                    } else {
                        override_at_indexed_for_bench(&config, &index, pos, MobCategory::Monster)
                    };
                    hits += usize::from(table.is_some());
                }
                let ns = start.elapsed().as_nanos() as f64 / QUERIES as f64;
                assert_eq!(hits, QUERIES, "全部查询都要命中女巫小屋");
                if is_naive {
                    naive.push(ns);
                } else {
                    indexed.push(ns);
                }
            }
        }
        let median = |mut values: Vec<f64>| {
            values.sort_by(f64::total_cmp);
            values[1]
        };
        let a = median(indexed);
        let b = median(naive);
        println!(
            "structure-query (disk hut): indexed {a:.1} ns/query naive {b:.1} ns/query ratio {:.2}x",
            b / a
        );
        clear_disk_structures();

        // 没有盘上标签的纯生成区块：朴素路径不再逐次解析 NBT，只剩引用表克隆和
        // 线程状态 reset，量这一项的单价。
        let index = RefCell::new(StructureSpawnIndex::default());
        for _ in 0..128 {
            let _ = override_at_indexed_for_bench(&config, &index, pos, MobCategory::Monster);
            let _ = override_at_naive_for_bench(&config, pos, MobCategory::Monster);
        }
        let mut indexed = Vec::new();
        let mut naive = Vec::new();
        for round in 0..ROUNDS {
            let order = if round % 2 == 0 {
                [false, true]
            } else {
                [true, false]
            };
            for is_naive in order {
                let start = Instant::now();
                for _ in 0..QUERIES {
                    let _ = if is_naive {
                        override_at_naive_for_bench(&config, pos, MobCategory::Monster)
                    } else {
                        override_at_indexed_for_bench(&config, &index, pos, MobCategory::Monster)
                    };
                }
                let ns = start.elapsed().as_nanos() as f64 / QUERIES as f64;
                if is_naive {
                    naive.push(ns);
                } else {
                    indexed.push(ns);
                }
            }
        }
        let a = median(indexed);
        let b = median(naive);
        println!(
            "structure-query (generated): indexed {a:.1} ns/query naive {b:.1} ns/query ratio {:.2}x",
            b / a
        );
    }

    /// 女巫小屋结构件内运行时刷出的猫（`Cat.finalizeSpawn`）在新月下也必为黑猫
    /// （`minecraft:all_black`），结构件外则按普通新月池选花色。
    ///
    /// Cats finalized inside a swamp hut piece at runtime always get
    /// `minecraft:all_black` even on a new moon, while cats outside use the
    /// normal new-moon pool.
    #[test]
    fn swamp_hut_runtime_cat_spawns_all_black() {
        use mc_bamboo_blocks::entity::{
            Entity,
            mob::{MobType, spawn},
        };
        use mc_bamboo_core::Vec3;

        let config = WorldGenConfig {
            seed: 20261202,
            level_type: LevelType::Normal,
            ..WorldGenConfig::default()
        };
        let references = references_to("minecraft:swamp_hut", &[(0, 0)]);
        let tag = tag_with_start(
            &config,
            "minecraft:swamp_hut",
            [2, 60, 2, 8, 70, 8],
            &references,
        );

        let keys = crate::secure_chat::empty_keys();
        let mut region = crate::region::Region::with_keys(8, 20, false, false, keys);
        region.global.world_gen = config;
        // 新月（第 4 天的 0 刻：moon_brightness == 0.0）。 / New moon (day 4: brightness 0.0).
        region.global.clock.set_total_ticks(24_000 * 4);
        let mut column = Box::new(crate::region::RegionColumn::from_template());
        column.set_structures(tag);
        region
            .deliver_column(ChunkPos::new(0, 0), column)
            .unwrap_or_else(|_| unreachable!("a fresh region accepts deliveries"));

        let (mut level, ticks) = region.block_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        for _ in 0..20 {
            let mut inside = Entity::by_mob_type(MobType::Cat, Vec3::new(5.5, 65.0, 5.5));
            spawn::finalize_spawn(
                &mut world,
                MobType::Cat,
                &mut inside,
                spawn::SpawnReason::Natural,
            );
            let variant = inside.kind.mob().unwrap().cat.variant_name();
            assert_eq!(variant, "minecraft:all_black", "女巫小屋内应刷黑猫");
        }
        for _ in 0..40 {
            let mut outside = Entity::by_mob_type(MobType::Cat, Vec3::new(12.5, 65.0, 12.5));
            spawn::finalize_spawn(
                &mut world,
                MobType::Cat,
                &mut outside,
                spawn::SpawnReason::Natural,
            );
            let variant = outside.kind.mob().unwrap().cat.variant_name();
            assert_ne!(
                variant, "minecraft:all_black",
                "新月下女巫小屋结构件外不应刷黑猫"
            );
        }
    }
}
