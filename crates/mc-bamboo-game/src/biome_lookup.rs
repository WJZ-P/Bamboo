//! 游戏层的 `Level.getBiome(pos)`：官方 `LevelReader.getBiome` → `BiomeManager.getBiome`
//! → `LevelReader.getNoiseBiome` 这一整条路。
//!
//! - `BiomeManager` 的种子是 `BiomeManager.obfuscateSeed(世界种子)`（`MinecraftServer.createLevels`
//!   传给 `ServerLevel` 构造器，再由 `Level` 构造器交给 `new BiomeManager(this, seed)`）；
//!   八角插值复用 `mc_bamboo_worldgen::biome_manager::fiddled_corner`。
//! - 选出的 quart 角交给 `LevelReader.getNoiseBiome`：`getChunk(qx >> 2, qz >> 2, BIOMES, false)`
//!   拿得到区块就读区块的群系调色板（quart y 夹进世界高度），拿不到就走
//!   `ServerLevel.getUncachedNoiseBiome`，直接问群系源（**不**夹高度）。
//! - 不做全分辨率的环境属性（`SNOW_GOLEM_MELTS`、`CAN_PILLAGER_PATROL_SPAWN`）走
//!   `BiomeManager.getNoiseBiomeAtPosition`：不插值，直接取这一格所在的 quart，同样经过
//!   `getNoiseBiome`。
//!
//! The game-side `Level.getBiome(pos)`: the whole vanilla path `LevelReader.getBiome` →
//! `BiomeManager.getBiome` → `LevelReader.getNoiseBiome`. The zoom seed is
//! `BiomeManager.obfuscateSeed(world seed)`; the octant interpolation reuses
//! `fiddled_corner`. The chosen quart goes to `getNoiseBiome`: a chunk obtainable with
//! `getChunk(qx >> 2, qz >> 2, BIOMES, false)` answers from its biome palette (quart y
//! clamped into the world), otherwise `ServerLevel.getUncachedNoiseBiome` asks the biome
//! source directly (no clamp). Environment attributes without full-resolution biomes go
//! through `getNoiseBiomeAtPosition`: no interpolation, the quart containing the cell.

use std::cell::{Cell, RefCell};

use mc_bamboo_core::{BlockPos, ChunkPos};
use mc_bamboo_world::{chunk::Chunk, palette::PaletteView, store::ChunkStore};
use mc_bamboo_worldgen::{biome::MultiNoiseBiomeSource, biome_manager};

use crate::world_options::{LevelType, WorldGenConfig};

pub(crate) type Sources =
    RefCell<Vec<(i64, LevelType, mc_bamboo_core::DimId, MultiNoiseBiomeSource)>>;

fn with_sources<T>(config: &WorldGenConfig, f: impl FnOnce(&Sources) -> T) -> T {
    match &config.generation {
        Some(context) => f(context.biome_sources.get_or_default()),
        None => UNCACHED_SOURCES.with(f),
    }
}

thread_local! {
    /// 上一次算过的 `(世界种子, obfuscateSeed)`。SHA-256 一次几百纳秒，查群系的热路径不能
    /// 每次算；一个进程里同时只有一个世界种子，单条缓存就够。
    ///
    /// The last `(world seed, obfuscateSeed)` computed. SHA-256 costs hundreds of
    /// nanoseconds, too much for the hot biome path; a process runs one world seed at a
    /// time, so a single entry suffices.
    static ZOOM_SEED: Cell<Option<(i64, i64)>> = const { Cell::new(None) };

    /// 八角插值的起点 quart 缓存（见 [`biome_manager::CornerCache`]），答案和不缓存时逐位相同。
    /// 自然刷怪一刻要问上千次群系，大多落在相邻几格，命中时省掉每个角九次线性同余。
    ///
    /// The base-quart cache of the octant interpolation, bit-identical to the uncached
    /// answer. Natural spawning asks biomes a thousand times a tick, mostly at
    /// neighbouring cells; a hit skips nine LCG steps per corner.
    static CORNERS: RefCell<biome_manager::CornerCache> =
        const { RefCell::new(biome_manager::CornerCache::new()) };

    /// `getUncachedNoiseBiome` 查的那份群系参数表：R 树和生成用的共用，`lastResult` 自己
    /// 一份、跨查询保留。官方 R 树的 `lastResult` 是按线程的 `ThreadLocal`，区块生成在工作
    /// 线程上推进它，主线程上只有这类单点查询推进它；平局时选哪一条取决于这串历史，所以
    /// 这里既不和生成共用槽，也不每次清零。按世界、种子、世界类型和维度存。
    ///
    /// The parameter list `getUncachedNoiseBiome` searches: the R-tree is shared with
    /// generation, the `lastResult` is its own and persists across queries. Vanilla's
    /// `lastResult` is a per-thread `ThreadLocal`; generation advances it on worker threads
    /// while only such single-point queries advance it on the main thread, and ties depend
    /// on that history, so the slot is neither shared with generation nor reset per query.
    /// Keyed by world, seed, level type and dimension.
    static UNCACHED_SOURCES: Sources =
        const { RefCell::new(Vec::new()) };
}

#[cfg(test)]
thread_local! {
    /// 基准打开时记下每次 `getBiome` 的位置，用真实的刷怪查询序列量单次耗时。
    ///
    /// When the benchmark turns it on, records every `getBiome` position so the
    /// per-query cost is measured on the real spawn query sequence.
    pub(crate) static BIOME_TRACE: RefCell<Option<Vec<BlockPos>>> = const { RefCell::new(None) };
}

/// `BiomeManager.obfuscateSeed(seed)`，按线程记住上一次的结果。
///
/// `BiomeManager.obfuscateSeed(seed)`, remembering the last result per thread.
pub fn zoom_seed(seed: i64) -> i64 {
    ZOOM_SEED.with(|cell| match cell.get() {
        Some((cached, zoom)) if cached == seed => zoom,
        _ => {
            let zoom = biome_manager::obfuscate_seed(seed);
            cell.set(Some((seed, zoom)));
            zoom
        }
    })
}

/// 一个维度的群系查询：区块表加上世界生成参数（种子、群系源）。
///
/// Biome queries for one dimension: the chunk table plus the world-generation
/// parameters (seed, biome source).
#[derive(Clone, Copy)]
pub struct LevelBiomes<'a> {
    chunks: &'a ChunkStore,
    world_gen: &'a WorldGenConfig,
    zoom_seed: i64,
}

// 两个候选高度按 Chunk::noise_biome 夹进世界，涉及的段都要只有同一个群系。
// Clamp both heights as in Chunk::noise_biome. Every section touched must be uniform.
fn uniform_biome(chunk: &Chunk, y: i32) -> Option<u32> {
    let min = chunk.height().min_y() >> 2;
    let max = min + (chunk.height().height() >> 2) - 1;
    let section = |qy: i32| ((qy.clamp(min, max) - min) >> 2) as usize;
    let lower = section(y);
    let upper = section(y + 1);
    let palette = |index: usize| chunk.sections()[index].biomes().palette();
    let PaletteView::Single(id) = palette(lower) else {
        return None;
    };
    (lower == upper || palette(upper) == PaletteView::Single(id)).then_some(id)
}

impl<'a> LevelBiomes<'a> {
    pub(crate) fn climate(
        &self,
        pos: BlockPos,
    ) -> mc_bamboo_worldgen::biome_temperature::BiomeClimate {
        let id = self.biome(pos);
        match self.world_gen.biomes() {
            Some(table) => table.climate(id).unwrap_or_default(),
            None => mc_bamboo_worldgen::biome_temperature::BiomeClimate::of(id as i32),
        }
    }

    pub(crate) fn snow_golem_melts(&self, pos: BlockPos, base: bool) -> bool {
        if let Some(table) = self.world_gen.biomes() {
            return table
                .gameplay(self.noise_biome_at(pos))
                .and_then(|s| s.snow_golem_melts)
                .unwrap_or(base);
        }
        base || mc_bamboo_data::spawning::SNOW_GOLEM_MELTS
            .get(self.noise_biome_at(pos) as usize)
            .copied()
            .unwrap_or(false)
    }

    pub fn new(chunks: &'a ChunkStore, world_gen: &'a WorldGenConfig) -> Self {
        Self::with_zoom_seed(chunks, world_gen, zoom_seed(world_gen.seed))
    }

    /// 调用方已经有 `obfuscateSeed` 的结果时用这个，省一次线程本地读。
    ///
    /// For callers that already hold the `obfuscateSeed` result.
    pub fn with_zoom_seed(
        chunks: &'a ChunkStore,
        world_gen: &'a WorldGenConfig,
        zoom_seed: i64,
    ) -> Self {
        Self {
            chunks,
            world_gen,
            zoom_seed,
        }
    }

    /// `Level.getBiome(pos)` 的群系注册表 ID。
    ///
    /// The registry id of `Level.getBiome(pos)`.
    pub fn biome(&self, pos: BlockPos) -> u32 {
        #[cfg(test)]
        BIOME_TRACE.with(|trace| {
            if let Some(trace) = trace.borrow_mut().as_mut() {
                trace.push(pos);
            }
        });
        let corner = || {
            CORNERS.with(|corners| match corners.try_borrow_mut() {
                Ok(mut corners) => corners.fiddled_corner(self.zoom_seed, pos.x, pos.y, pos.z),
                Err(_) => biome_manager::fiddled_corner(self.zoom_seed, pos.x, pos.y, pos.z),
            })
        };
        // 跨柱时也要核对对角柱。少一柱就要先选角，未加载处的群系源
        // 仍须按原顺序更新 lastResult。
        // Check the diagonal too. A missing column requires the selected corner
        // so the uncached biome source updates lastResult in the original order.
        let x = pos.x.wrapping_sub(2) >> 2;
        let y = pos.y.wrapping_sub(2) >> 2;
        let z = pos.z.wrapping_sub(2) >> 2;
        let base = ChunkPos::new(x >> 2, z >> 2);
        if let Some(chunk) = self.chunks.edited(base) {
            let cross_x = x & 3 == 3;
            let cross_z = z & 3 == 3;
            if let Some(id) = uniform_biome(chunk, y) {
                let agrees = |dx, dz| {
                    self.chunks
                        .edited(ChunkPos::new(base.x + dx, base.z + dz))
                        .and_then(|other| uniform_biome(other, y))
                        == Some(id)
                };
                if (!cross_x || agrees(1, 0))
                    && (!cross_z || agrees(0, 1))
                    && (!cross_x || !cross_z || agrees(1, 1))
                {
                    return id;
                }
            }
            if !cross_x && !cross_z {
                let (qx, qy, qz) = corner();
                return chunk.noise_biome(qx, qy, qz);
            }
        }
        let (qx, qy, qz) = corner();
        self.noise_biome(qx, qy, qz)
    }

    /// `LevelReader.getNoiseBiome(quartX, quartY, quartZ)`。
    pub fn noise_biome(&self, quart_x: i32, quart_y: i32, quart_z: i32) -> u32 {
        match self.chunks.noise_biome(quart_x, quart_y, quart_z) {
            Some(id) => id,
            None => uncached_noise_biome(self.world_gen, quart_x, quart_y, quart_z),
        }
    }

    /// `BiomeManager.getNoiseBiomeAtPosition(pos)`：这一格所在的 quart，不插值。
    ///
    /// `BiomeManager.getNoiseBiomeAtPosition(pos)`: the quart containing the cell, no
    /// interpolation.
    pub fn noise_biome_at(&self, pos: BlockPos) -> u32 {
        self.noise_biome(pos.x >> 2, pos.y >> 2, pos.z >> 2)
    }
}

/// `ServerLevel.getUncachedNoiseBiome`：直接问这一局的群系源。超平坦是固定群系；噪声世界
/// 在这个线程的生成器上算气候参数再查表，quart y 不夹。
///
/// `ServerLevel.getUncachedNoiseBiome`: ask this session's biome source directly. Superflat
/// has a fixed biome; noise worlds sample the climate on this thread's generator and look
/// the parameter list up, without clamping the quart y.
pub fn uncached_noise_biome(
    config: &WorldGenConfig,
    quart_x: i32,
    quart_y: i32,
    quart_z: i32,
) -> u32 {
    if config.is_flat() {
        return config.flat.biome;
    }
    crate::worldgen::with_generator(config, |generator| {
        // 末地的 `TheEndBiomeSource` 没有 R 树的 `lastResult`，直接问群系源。
        // The end's `TheEndBiomeSource` has no R-tree `lastResult`; ask it directly.
        let Some(multi_noise) = generator.biome_source().multi_noise() else {
            return Ok(generator.uncached_noise_biome(quart_x, quart_y, quart_z));
        };
        with_sources(config, |sources| {
            let mut sources = sources.borrow_mut();
            let key = (config.seed, config.level_type, config.dimension);
            let index = match sources
                .iter()
                .position(|(seed, level, dim, _)| (*seed, *level, *dim) == key)
            {
                Some(index) => index,
                None => {
                    sources.push((key.0, key.1, key.2, multi_noise.fork()));
                    sources.len() - 1
                }
            };
            Ok(generator.uncached_noise_biome_in(&sources[index].3, quart_x, quart_y, quart_z))
        })
    })
    .unwrap_or_else(|_| {
        config
            .biomes()
            .and_then(|table| table.id("minecraft:plains"))
            .unwrap_or(mc_bamboo_data::registries::biome::PLAINS as u32)
    })
}

/// 对拍用：清掉这个线程上 `getUncachedNoiseBiome` 那份 R 树的 `lastResult`，让两边从同一个
/// 起点按同样的顺序查。
///
/// For oracles: clear this thread's `lastResult` of the `getUncachedNoiseBiome` R-tree so
/// both sides query in the same order from the same start.
#[doc(hidden)]
pub fn reset_uncached_biome_state(config: &WorldGenConfig) {
    with_sources(config, |sources| {
        for (seed, level, dim, source) in sources.borrow().iter() {
            if (*seed, *level, *dim) == (config.seed, config.level_type, config.dimension) {
                source.reset();
            }
        }
    });
}

/// 对拍和基准用：按正式流水线的 `biomes` 阶段（[`crate::worldgen::generate_biomes`] →
/// [`crate::worldgen::build_region_column`]）生成这些区块，装进一张已加载模式的区块表。
/// 不在表里的位置就是「没加载」。
///
/// For oracles and benchmarks: generate these chunks through the production `biomes`
/// stage and install them into a loaded-mode chunk table. Positions not in the table are
/// "not loaded".
#[doc(hidden)]
pub fn generated_biome_store(
    config: &WorldGenConfig,
    chunks: &[mc_bamboo_core::ChunkPos],
) -> Result<ChunkStore, String> {
    let mut store = ChunkStore::loaded();
    for &pos in chunks {
        let generated = crate::worldgen::generate_biomes(config, pos.x, pos.z)?;
        let column = crate::worldgen::build_region_column_in(&generated, config.biome_count())?;
        store.mark_loaded(pos);
        store
            .insert_column(pos, Box::new(column.chunk_column().clone()))
            .map_err(|_| format!("chunk {pos:?} could not be installed while light is pending"))?;
    }
    Ok(store)
}

#[cfg(test)]
mod tests {
    use mc_bamboo_data::registries::biome;

    use super::*;

    fn normal(seed: i64) -> WorldGenConfig {
        WorldGenConfig {
            seed,
            level_type: LevelType::Normal,
            ..WorldGenConfig::default()
        }
    }

    #[test]
    fn the_zoom_seed_is_the_obfuscated_world_seed() {
        for seed in [0, -1, 20_261_130, i64::MIN] {
            assert_eq!(zoom_seed(seed), biome_manager::obfuscate_seed(seed));
            // 第二次读缓存，答案不变。 / The cached second read agrees.
            assert_eq!(zoom_seed(seed), biome_manager::obfuscate_seed(seed));
        }
    }

    #[test]
    fn uniform_sections_and_boundaries_match_the_selected_corner() {
        use mc_bamboo_world::column::ChunkColumn;

        let config = WorldGenConfig::default();
        let mut store = ChunkStore::loaded();
        let pos = ChunkPos::new(-1, -1);
        store.load(pos, Box::new(ChunkColumn::from_template()));
        store.resolve_biomes(pos, |cell, _| {
            if cell.y < 0 || (cell.x == -8 && cell.y == 4) {
                biome::PLAINS as u32
            } else {
                biome::DESERT as u32
            }
        });
        let biomes = LevelBiomes::new(&store, &config);
        for y in [
            i32::MIN,
            -65,
            -63,
            -32,
            -2,
            -1,
            0,
            1,
            4,
            6,
            15,
            16,
            18,
            319,
            322,
            i32::MAX,
        ] {
            for x in -18..=2 {
                for z in -18..=2 {
                    let (qx, qy, qz) = biome_manager::fiddled_corner(biomes.zoom_seed, x, y, z);
                    let pos = BlockPos::new(x, y, z);
                    assert_eq!(biomes.biome(pos), biomes.noise_biome(qx, qy, qz), "{pos:?}");
                }
            }
        }
    }

    #[test]
    fn uniform_neighbors_include_the_diagonal_and_upper_section() {
        use mc_bamboo_world::column::ChunkColumn;

        let config = WorldGenConfig::default();
        let mut store = ChunkStore::loaded();
        for x in -1..=0 {
            for z in -1..=0 {
                store.load(ChunkPos::new(x, z), Box::new(ChunkColumn::from_template()));
            }
        }
        let diagonal = ChunkPos::new(0, 0);
        for changed in [false, true] {
            if changed {
                store.resolve_biomes(
                    diagonal,
                    |pos, id| {
                        if pos.y >= 0 { biome::DESERT as u32 } else { id }
                    },
                );
            }
            let biomes = LevelBiomes::new(&store, &config);
            let mut found_desert = false;
            for x in -2..=1 {
                for z in -2..=1 {
                    for y in -2..=5 {
                        let pos = BlockPos::new(x, y, z);
                        let (qx, qy, qz) = biome_manager::fiddled_corner(biomes.zoom_seed, x, y, z);
                        let expected = biomes.noise_biome(qx, qy, qz);
                        assert_eq!(biomes.biome(pos), expected, "{pos:?}");
                        found_desert |= expected == biome::DESERT as u32;
                    }
                }
            }
            assert_eq!(found_desert, changed);
        }
    }

    /// 已加载区块里的 `getBiome` 和 `WorldGenRegion` 那条路（同一套插值、同样夹高度、
    /// 群系源直接算）逐格一致：区块调色板就是生成器在这些 quart 上的答案。
    ///
    /// `getBiome` over loaded chunks matches the `WorldGenRegion` path (same
    /// interpolation, same clamp, the biome source answering directly) cell by cell.
    #[test]
    fn loaded_chunks_answer_like_the_world_gen_region() {
        let config = normal(20_261_130);
        let center = ChunkPos::new(-60, 20);
        let chunks: Vec<_> = (-1..=1)
            .flat_map(|dx| (-1..=1).map(move |dz| ChunkPos::new(center.x + dx, center.z + dz)))
            .collect();
        let store = generated_biome_store(&config, &chunks).unwrap();
        let biomes = LevelBiomes::new(&store, &config);
        crate::worldgen::with_generator(&config, |generator| {
            for y in [-70, -64, -61, 0, 61, 62, 63, 64, 65, 200, 319, 320, 330] {
                for x in (center.x * 16..center.x * 16 + 16).step_by(3) {
                    for z in (center.z * 16..center.z * 16 + 16).step_by(5) {
                        let pos = BlockPos::new(x, y, z);
                        assert_eq!(
                            biomes.biome(pos),
                            generator.region_biome(x, y, z),
                            "{pos:?}"
                        );
                    }
                }
            }
            Ok(())
        })
        .unwrap();
    }

    /// 区块没加载时问群系源（不夹高度），区块在的时候读调色板（夹进世界）。主世界的
    /// `depth` 是 `y_clamped_gradient`，世界外的气候和边界上一样，所以两条路在这片
    /// 采样里答案相同；这里核对的是每一格走了哪条路。（`with_generator` 不能重入，
    /// 期望值先在外面算好。）
    ///
    /// Without the chunk the biome source answers (no clamp); with it the palette
    /// answers (clamped). The overworld `depth` is a `y_clamped_gradient`, so climate
    /// outside the world equals the boundary's and both paths agree here; this checks
    /// which path each cell takes. (`with_generator` is not re-entrant, so the
    /// expected values are computed first.)
    #[test]
    fn unloaded_chunks_ask_the_biome_source_without_clamping() {
        let config = normal(20_261_130);
        let loaded = ChunkPos::new(0, 0);
        // 加载区块附近逐格，外面每 4 个 quart 取一个；高度含世界上下界两边。
        // Every quart near the loaded chunk, every fourth farther out; heights straddle
        // both world limits.
        let columns: Vec<(i32, i32)> = (-8..8)
            .flat_map(|x| (-8..8).map(move |z| (x, z)))
            .chain(
                (-96..96)
                    .step_by(4)
                    .flat_map(|x| (-96..96).step_by(4).map(move |z| (x, z))),
            )
            .collect();
        let quarts: Vec<(i32, i32, i32)> = [-60, -40, -20, -17, -16, 0, 16, 79, 80, 100, 200]
            .into_iter()
            .flat_map(|y| columns.iter().map(move |&(x, z)| (x, y, z)))
            .collect();
        let inside = |&(x, _, z): &(i32, i32, i32)| x >> 2 == loaded.x && z >> 2 == loaded.z;
        // 区块里的答案夹高度；外面的答案按查询顺序走一份从空状态开始的 R 树（官方
        // `lastResult` 只被这些单点查询推进）。
        // Inside answers are clamped; outside answers walk an R-tree state starting empty
        // in query order (vanilla's `lastResult` only advances on these single queries).
        let clamped: Vec<u32> = crate::worldgen::with_generator(&config, |generator| {
            Ok(quarts
                .iter()
                .filter(|quart| inside(quart))
                .map(|&(x, y, z)| generator.region_noise_biome(x, y, z))
                .collect())
        })
        .unwrap();
        let unclamped: Vec<u32> = crate::worldgen::with_generator(&config, |generator| {
            Ok(quarts
                .iter()
                .filter(|quart| !inside(quart))
                .map(|&(x, y, z)| generator.uncached_noise_biome(x, y, z))
                .collect())
        })
        .unwrap();
        let store = generated_biome_store(&config, &[loaded]).unwrap();
        let biomes = LevelBiomes::new(&store, &config);
        reset_uncached_biome_state(&config);
        let (mut clamped, mut unclamped) = (clamped.into_iter(), unclamped.into_iter());
        for &(x, y, z) in &quarts {
            let inside = inside(&(x, y, z));
            let ours = biomes.noise_biome(x, y, z);
            let wanted = if inside {
                clamped.next()
            } else {
                unclamped.next()
            };
            assert_eq!(Some(ours), wanted, "quart ({x}, {y}, {z})");
            assert_eq!(
                store.noise_biome(x, y, z).is_some(),
                inside,
                "quart ({x}, {y}, {z})"
            );
        }
    }

    /// 超平坦的群系源是固定群系：没加载的区块也回答预设里的群系。
    ///
    /// Superflat's biome source is fixed: unloaded chunks answer the preset biome.
    #[test]
    fn superflat_answers_its_fixed_biome_everywhere() {
        let mut config = WorldGenConfig::default();
        config.flat.biome = biome::DESERT as u32;
        let store = ChunkStore::loaded();
        let biomes = LevelBiomes::new(&store, &config);
        for pos in [BlockPos::new(0, -64, 0), BlockPos::new(-1000, 500, 77)] {
            assert_eq!(biomes.biome(pos), biome::DESERT as u32);
            assert_eq!(biomes.noise_biome_at(pos), biome::DESERT as u32);
        }
    }

    /// `getNoiseBiomeAtPosition` 不插值：就是这一格所在的 quart。
    ///
    /// `getNoiseBiomeAtPosition` does not interpolate: the quart containing the cell.
    #[test]
    fn noise_biome_at_reads_the_containing_quart() {
        let config = normal(7);
        let store = generated_biome_store(&config, &[ChunkPos::new(0, 0)]).unwrap();
        let biomes = LevelBiomes::new(&store, &config);
        for (x, y, z) in [(0, 64, 0), (5, -64, 13), (15, 319, 15), (8, 400, 3)] {
            let pos = BlockPos::new(x, y, z);
            assert_eq!(
                biomes.noise_biome_at(pos),
                store.noise_biome(x >> 2, y >> 2, z >> 2).unwrap()
            );
        }
    }
}
