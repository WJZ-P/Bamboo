//! 按维度把结构的三段纯函数串起来：`structure_starts`（半径 8 的起点）、
//! `structure_references`（17×17 邻域的引用）、terrain 的 `Beardifier`，以及
//! `features` 阶段 `applyBiomeDecoration` 的结构放置输入。
//!
//! 游戏层（`mc-bamboo-game::worldgen_structures`）只有主世界那一份，带线程缓存和
//! 存档读回；这里是不依赖游戏层的同一套编排，给下界 / 末地的对拍和以后接运行时用。
//! 主世界用它也得到同样的结果，只是没有游戏层那些缓存上限和读盘路径。
//!
//! Chains the structure pure functions for one dimension: `structure_starts` (starts
//! within radius 8), `structure_references` (references over the 17×17 neighbourhood),
//! the terrain `Beardifier`, and the structure placement input of
//! `applyBiomeDecoration`. The game layer (`mc-bamboo-game::worldgen_structures`) only
//! has the overworld, with its thread caches and save read-back; this is the same
//! orchestration without the game layer, used by the nether / end oracles and, later,
//! by the runtime.

use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap},
    sync::Arc,
};

use crate::{
    Worldgen,
    beardifier::{self, Beardifier, PieceInput, PieceKind, PoolProjection, StructureStartInput},
    chunk::Generator,
    dimension::Dimension,
    settings::SeededRouter,
    structure::{
        StructureStarts,
        pipeline::{StartPieces, WorldStructureStart, WorldStructureStarts, WorldStructureState},
        place_step::{self, StartInput},
        rings::BiomeResolver,
        start::{References, structure_references},
    },
};

/// 一个维度、一个种子的结构生成状态（只读部分 + 按区块的缓存）。
///
/// 单线程使用：`SeededRouter` 和缓存都在 `RefCell` 里。
///
/// The structure generation state of one dimension and seed (the read-only part plus
/// per-chunk caches). Single-threaded: the `SeededRouter` and caches live in `RefCell`s.
pub struct StructureWorld<'g> {
    generator: &'g Generator<'g>,
    state: WorldStructureState,
    router: RefCell<SeededRouter>,
    /// `(minY, height, seaLevel)`：区块（`DimensionType`）的高度范围和噪声设置的海平面。
    ///
    /// `(minY, height, seaLevel)`: the chunk's (`DimensionType`) height range and the
    /// noise settings' sea level.
    dims: (i32, i32, i32),
    starts: RefCell<HashMap<(i32, i32), Arc<WorldStructureStarts>>>,
    references: RefCell<HashMap<(i32, i32), References>>,
}

impl<'g> StructureWorld<'g> {
    /// 照 `ChunkGeneratorStructureState.createForNormal` 建：结构集按这个维度群系源的
    /// `possibleBiomes()` 过滤。`generator` 必须是同一维度、同一种子的。
    ///
    /// Build as `ChunkGeneratorStructureState.createForNormal`: structure sets are
    /// filtered by this dimension's `possibleBiomes()`. `generator` must be for the same
    /// dimension and seed.
    pub fn new(
        worldgen: &Worldgen,
        generator: &'g Generator<'g>,
        dimension: Dimension,
    ) -> Result<Self, String> {
        let settings = generator.settings();
        let seed = generator.seed();
        let mut router = SeededRouter::new(settings, seed);
        let source = generator.biome_source();
        let state = {
            let mut resolver = BiomeResolver {
                router: &mut router,
                source: &source,
            };
            WorldStructureState::for_dimension(worldgen, dimension, seed, &mut resolver)?
        };
        let (min_y, height) = generator.level_bounds();
        Ok(Self {
            generator,
            state,
            router: RefCell::new(router),
            dims: (min_y, height, settings.sea_level),
            starts: RefCell::new(HashMap::new()),
            references: RefCell::new(HashMap::new()),
        })
    }

    pub fn state(&self) -> &WorldStructureState {
        &self.state
    }

    pub fn generator(&self) -> &'g Generator<'g> {
        self.generator
    }

    /// `ChunkStatus.STRUCTURE_STARTS`：这个区块上的全部起点。
    ///
    /// `ChunkStatus.STRUCTURE_STARTS`: every start in this chunk.
    pub fn starts(&self, x: i32, z: i32) -> Result<Arc<WorldStructureStarts>, String> {
        if let Some(cached) = self.starts.borrow().get(&(x, z)) {
            return Ok(Arc::clone(cached));
        }
        // 和游戏层一样，每次都把群系 R 树 / 采样器状态清到同一起点，结果不依赖调用顺序。
        // Like the game layer, reset the biome R-tree / sampler state every time so the
        // result does not depend on call order.
        let source = self.generator.biome_source();
        source.reset();
        self.generator.reset_biome_state();
        let mut router = self.router.borrow_mut();
        router.reset_context();
        let starts = crate::structure::pipeline::create_structures(
            &self.state,
            self.generator,
            &mut router,
            &source,
            self.dims,
            (x, z),
            &WorldStructureStarts::default(),
        )?;
        drop(router);
        let starts = Arc::new(starts);
        self.starts.borrow_mut().insert((x, z), Arc::clone(&starts));
        Ok(starts)
    }

    /// `ChunkStatus.STRUCTURE_REFERENCES`：17×17 邻域里与本区块相交的起点。
    ///
    /// `ChunkStatus.STRUCTURE_REFERENCES`: starts in the 17×17 neighbourhood that
    /// intersect this chunk.
    pub fn references(&self, x: i32, z: i32) -> Result<References, String> {
        if let Some(cached) = self.references.borrow().get(&(x, z)) {
            return Ok(cached.clone());
        }
        let mut sparse: Vec<(i32, i32, StructureStarts)> = Vec::with_capacity(17 * 17);
        for dx in -8..=8 {
            for dz in -8..=8 {
                let starts = self.starts(x + dx, z + dz)?;
                sparse.push((x + dx, z + dz, starts.as_sparse()));
            }
        }
        let neighbors: Vec<(i32, i32, &StructureStarts)> = sparse
            .iter()
            .map(|(sx, sz, starts)| (*sx, *sz, starts))
            .collect();
        let result = structure_references(x, z, &neighbors);
        self.references.borrow_mut().insert((x, z), result.clone());
        Ok(result)
    }

    /// `Beardifier.forStructuresInChunk`：只收 `terrainAdaptation != NONE` 的引用起点。
    /// 没有这样的起点时返回 `None`（官方 `Beardifier.EMPTY`）。
    ///
    /// `Beardifier.forStructuresInChunk`: only referenced starts with
    /// `terrainAdaptation != NONE`. `None` (vanilla `Beardifier.EMPTY`) when there are none.
    pub fn beardifier(&self, x: i32, z: i32) -> Result<Option<Beardifier>, String> {
        let references = self.references(x, z)?;
        let mut inputs = Vec::new();
        for (structure, keys) in &references {
            let Some(def) = self.state.structures.get(structure) else {
                continue;
            };
            let adjustment = beardifier::TerrainAdjustment::parse(&def.terrain_adaptation)
                .unwrap_or(beardifier::TerrainAdjustment::None);
            if adjustment == beardifier::TerrainAdjustment::None {
                continue;
            }
            for &packed in keys {
                let (sx, sz) = unpack(packed);
                let starts = self.starts(sx, sz)?;
                if let Some(start) = starts.get(structure) {
                    inputs.push(beardifier_input(start, adjustment));
                }
            }
        }
        if inputs.is_empty() {
            return Ok(None);
        }
        Ok(Some(Beardifier::for_structures_in_chunk(x, z, &inputs)))
    }

    /// `applyBiomeDecoration` 的结构分支输入：按中心区块的 `References` 反查起点，
    /// **整张** `STRUCTURE` 注册表每个名字一组（没有引用的组为空，局部 index 照数）。
    ///
    /// The structure branch input of `applyBiomeDecoration`: the starts referenced by
    /// the centre chunk, one group per name of the **whole** `STRUCTURE` registry (groups
    /// without references stay empty but still count towards the local index).
    pub fn placement_groups(&self, x: i32, z: i32) -> Result<PlacementGroups, String> {
        let references = self.references(x, z)?;
        let mut by_name: BTreeMap<String, Vec<StartInput>> = BTreeMap::new();
        for (structure, keys) in &references {
            let Some(def) = self.state.structures.get(structure) else {
                continue;
            };
            for &packed in keys {
                let (sx, sz) = unpack(packed);
                let starts = self.starts(sx, sz)?;
                let Some(start) = starts.get(structure) else {
                    continue;
                };
                let pieces = match &start.pieces {
                    StartPieces::Layout(pieces) => place_step::StartPieces::Layout(pieces.clone()),
                    StartPieces::Jigsaw(pieces) => place_step::StartPieces::Jigsaw(pieces.clone()),
                    StartPieces::Sparse(_) => place_step::StartPieces::Sparse,
                };
                by_name
                    .entry(structure.clone())
                    .or_default()
                    .push(StartInput {
                        structure: structure.clone(),
                        type_id: def.type_id.clone(),
                        source_x: sx,
                        source_z: sz,
                        pieces,
                    });
            }
        }
        let groups = self
            .state
            .structures
            .names()
            .into_iter()
            .map(|name| {
                let step = self
                    .state
                    .structures
                    .get(&name)
                    .map(WorldStructureState::step_of)
                    .unwrap_or(4);
                let starts = by_name.remove(&name).unwrap_or_default();
                (name, step, starts)
            })
            .collect();
        // 反查起点会改写群系 R 树的 `lastResult`；进地物主循环前清回确定状态。
        // Resolving starts mutates the biome R-tree `lastResult`; reset it before the
        // feature loop.
        self.generator.biome_source().reset();
        self.generator.reset_biome_state();
        Ok(PlacementGroups { groups })
    }
}

/// [`StructureWorld::placement_groups`] 的结果：自己持有起点，再借给
/// [`place_step::StructurePlacement`]。
///
/// The result of [`StructureWorld::placement_groups`]: owns the starts and lends them
/// to [`place_step::StructurePlacement`].
pub struct PlacementGroups {
    groups: Vec<(String, usize, Vec<StartInput>)>,
}

impl PlacementGroups {
    /// 按 `structure.step()` 分组的放置输入。
    ///
    /// The placement input grouped by `structure.step()`.
    pub fn step_structures(&self) -> Vec<place_step::StepStructure<'_>> {
        self.groups
            .iter()
            .map(|(name, step, starts)| place_step::StepStructure {
                structure: name.as_str(),
                step: *step,
                starts: starts.as_slice(),
            })
            .collect()
    }

    /// 引用到的起点个数。 The number of referenced starts.
    pub fn start_count(&self) -> usize {
        self.groups.iter().map(|(_, _, starts)| starts.len()).sum()
    }
}

/// `ChunkPos.unpack(long)`：低 32 位是 x，高 32 位是 z。
///
/// `ChunkPos.unpack(long)`: low 32 bits are x, high 32 bits z.
fn unpack(packed: i64) -> (i32, i32) {
    (packed as i32, (packed >> 32) as i32)
}

/// 一个起点在 `Beardifier.forStructuresInChunk` 里的输入：布局件是 `Rigid(box, 0)`，
/// jigsaw 件按 projection 和 junction 分。
///
/// One start's input to `Beardifier.forStructuresInChunk`: layout pieces are
/// `Rigid(box, 0)`, jigsaw pieces split by projection and junctions.
pub fn beardifier_input(
    start: &WorldStructureStart,
    adjustment: beardifier::TerrainAdjustment,
) -> StructureStartInput {
    let plain = |bb: [i32; 6], ground_level_delta: i32| PieceInput {
        bounding_box: beardifier::Box3 {
            min_x: bb[0],
            min_y: bb[1],
            min_z: bb[2],
            max_x: bb[3],
            max_y: bb[4],
            max_z: bb[5],
        },
        ground_level_delta,
        kind: PieceKind::Plain,
    };
    let pieces = match &start.pieces {
        StartPieces::Layout(pieces) => pieces.iter().map(|p| plain(p.bb, p.gd)).collect(),
        StartPieces::Jigsaw(pieces) => pieces
            .iter()
            .map(|p| {
                let projection =
                    if p.element.projection() == crate::structure::jigsaw::Projection::Rigid {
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
                let bb = p.bounding_box;
                PieceInput {
                    kind: PieceKind::Pool {
                        projection,
                        junctions,
                    },
                    ..plain(
                        [bb.min_x, bb.min_y, bb.min_z, bb.max_x, bb.max_y, bb.max_z],
                        p.ground_level_delta,
                    )
                }
            })
            .collect(),
        StartPieces::Sparse(pieces) => pieces
            .iter()
            .map(|p| {
                let bb = p.bounding_box;
                plain(
                    [bb.min_x, bb.min_y, bb.min_z, bb.max_x, bb.max_y, bb.max_z],
                    p.ground_level_delta,
                )
            })
            .collect(),
    };
    StructureStartInput {
        terrain_adjustment: adjustment,
        pieces,
    }
}
