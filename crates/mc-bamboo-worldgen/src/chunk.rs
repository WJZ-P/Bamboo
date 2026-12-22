//! 区块生成到 `terrain` 步里 `doFill` 跑完为止的那一部分。
//!
//! 官方 26.3 把噪声、地表规则和雕刻器合在同一个 `terrain` 状态里；这里把噪声那一段单独
//! 拿出来，叫 `NOISE` 阶段，方便对拍和以后接进区块流程。两个入口都是纯函数：
//! 种子 + 设置 + 区块坐标进，段数组和群系出，不碰世界状态。
//!
//! 一个区块有两步：
//!
//! * [`Generator::biomes`]：`ChunkStatus.BIOMES`，六个气候函数在 quart 网格上成批求值，
//!   再查群系参数表填进 4×4×4 的格子里；
//! * [`Generator::noise`]：`doFill`，最终密度在整个 16×高度×16 的体积上成批求值，
//!   含水层自顶向下把每个方块换成石头、水、岩浆或空气。
//!
//! 两步各自用一个 [`Context`]，和官方 `ChunkGenerator.doCreateBiomes` / `NoiseChunk` 一样：
//! `cache` 的记忆不跨步，但 `biomes` 那一步的成批结果会留在 R 树的 `lastResult` 里，
//! 所以查询顺序和平局时选哪条都跟着官方。

use std::{collections::HashMap, sync::Arc};

use mc_bamboo_data::{block_by_name, blocks, state_cell};
use serde_json::Value;

use crate::{
    Worldgen,
    aquifer::Aquifer,
    beardifier::Beardifier,
    biome::BiomeSource,
    biome_manager::BiomeManager,
    biome_region::{BiomeGetter, BiomeSections, ChunkBiomes, RegionBiomes},
    carver::Carvers,
    climate::TargetPoint,
    density::{self, FunctionRegistry, NoiseRegistry, Ref},
    dimension::{BiomeSourceKind, Dimension},
    material::MaterialRules,
    math::{java_floor_div, quart_to_block},
    sampler::{Compiler, Context, Sampler},
    settings::Settings,
    volume::Volume,
};

/// `terrain` 状态里依次做的三件事。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Stage {
    /// `doFill` 跑完那一刻。
    Noise,
    /// `MaterialSystem.buildSurface` 跑完那一刻。
    Surface,
    /// `generateCarvers` 跑完那一刻。
    Carvers,
}

/// `terrain` 的方块层，加上 `doFill` 期间按官方 `markPosForPostProcessing`
/// 记下的世界坐标（带流体更新的含水层格）。
///
/// Terrain block layers plus the world positions `doFill` marks via the official
/// `markPosForPostProcessing` (aquifer cells that schedule a fluid update).
#[derive(Debug, Clone)]
pub struct TerrainOutput {
    pub blocks: Vec<Vec<u16>>,
    pub post_processing: Vec<(i32, i32, i32)>,
}

/// 一个区块 16×16 个柱子。
pub const CHUNK_WIDTH: usize = 16;
/// 群系容器里一个 section 每边 4 个 quart 格。
pub const BIOME_CELLS: usize = 4;

/// `minecraft:overworld` 的设置和群系预设。
pub const OVERWORLD_SETTINGS: &str = "minecraft:overworld";
pub const OVERWORLD_PRESET: &str = "minecraft:overworld";

#[derive(Debug)]
enum Biomes {
    MultiNoise(Arc<crate::biome::MultiNoiseBiomeSource>),
    TheEnd(Arc<crate::biome::TheEndBiomeSource>),
}

/// 一个维度的生成参数，按种子建一次，可以反复生成区块。
///
/// 对应官方一个 `NoiseGeneratorSettings` 加一个 `RandomState`：八个路由采样器、含水层的
/// 六条密度函数和所有噪声实例共用一个 [`Compiler`]，所以 `cache` 编号也共用。
#[derive(Debug)]
pub struct Generator {
    flat_columns: Option<(std::borrow::Cow<'static, str>, i32, i32)>,
    noises: Arc<NoiseRegistry>,
    settings: Arc<Settings>,
    biomes: Biomes,
    /// 算过的区块群系格（只给多噪声群系源用），见 [`crate::biome_cache`]。
    /// Computed chunk biome cells (multi-noise sources only), see [`crate::biome_cache`].
    biome_cache: crate::biome_cache::BiomeCache,
    /// 多噪声参数表每个条目的群系注册表 ID，第一次用到时建；名字不在注册表里的记成
    /// `None`，查到它时再报错。
    ///
    /// The biome registry id of every multi-noise parameter entry, built on first
    /// use; names missing from the registry are `None` and only fail when hit.
    biome_leaf_ids: std::sync::OnceLock<Vec<Option<u32>>>,
    /// 区块（`ProtoChunk`）的最低方块和高度，来自 `DimensionType`。主世界和噪声设置
    /// 一样；下界、末地的噪声只有 128 格，区块却有 256 格。
    ///
    /// The chunk's (`ProtoChunk`) lowest block and height, from `DimensionType`. Equal
    /// to the noise settings in the overworld; the nether and end noise is 128 tall
    /// while their chunks are 256 tall.
    level_min_y: i32,
    level_height: i32,
    /// 地物用哪个维度的 `featuresPerStep`。
    /// Which dimension's `featuresPerStep` the features use.
    feature_dimension: Dimension,
    router: crate::settings::Samplers,
    aquifer: Option<AquiferFunctions>,
    /// `RandomState.getOrCreateRandomFactory("minecraft:aquifer")`。
    aquifer_random: crate::random::PositionalFactory,
    /// `RandomState.getOrCreateRandomFactory("minecraft:worldgen_region_random")`。
    /// `WorldGenRegion.random` 用它按中心区块原点建一个随机源，`MossyCarpetBlock.placeAt`
    /// 之类的 `level.getRandom()` 调用读的是它，不是地物的 `random` 参数。
    ///
    /// `RandomState.getOrCreateRandomFactory("minecraft:worldgen_region_random")`; the
    /// source behind `WorldGenRegion.random`. `level.getRandom()` calls such as
    /// `MossyCarpetBlock.placeAt` read it instead of the feature's own `random`.
    region_random: crate::random::PositionalFactory,
    cache_count: usize,
    /// 最终密度只求到可能为正的最高一行，之后的求值读不出区别，见
    /// [`Sampler::height_is_free`]。
    ///
    /// The final density is sampled only up to the highest row that may be positive; nothing
    /// evaluated later can tell, see [`Sampler::height_is_free`].
    trim_density: bool,
    material: MaterialRules,
    carvers: Carvers,
    carver_climate: crate::biome_manager::CarverClimate,
    /// `RandomState.random`，`MaterialSystem` 用同一个 positional factory 造噪声。
    positional: crate::random::PositionalFactory,
    seed: i64,
    // 换群系源时沿用同一份扰动种子。 / Keep the zoom seed across biome source changes.
    zoom_seed: i64,
    default_block: u32,
    default_fluid: u32,
    disable_mob_generation: bool,
    empty: u32,
    features: Arc<crate::feature::registry::Registry>,
}

/// 含水层用的六条密度函数，编译顺序和 `NoiseBasedAquifer` 的构造器一样。
#[derive(Debug)]
pub struct AquiferFunctions {
    pub barrier: Sampler,
    pub fluid_level_floodedness: Sampler,
    pub fluid_level_spread: Sampler,
    pub lava: Sampler,
    pub exclusion: Sampler,
    pub surface_level: Sampler,
}

impl AquiferFunctions {
    fn samplers(&self) -> [&Sampler; 6] {
        [
            &self.barrier,
            &self.fluid_level_floodedness,
            &self.fluid_level_spread,
            &self.lava,
            &self.exclusion,
            &self.surface_level,
        ]
    }
}

impl Generator {
    /// 从官方数据和种子建一个主世界生成器。
    ///
    /// 官方的 `RandomState` 只按维度建一次；这里也一样，`generate` 不会重新编译采样器。
    pub fn new(worldgen: &Worldgen, seed: i64) -> Result<Self, String> {
        Self::with_settings(worldgen, OVERWORLD_SETTINGS, OVERWORLD_PRESET, seed)
    }

    /// 按 ID 取一套噪声设置和一个多噪声预设，区块高度和噪声设置一样。
    ///
    /// 主世界的三种预设（普通、巨型群系、放大化）都走这里。按维度生成（区块高度来自
    /// `DimensionType`、末地用 `TheEndBiomeSource`）用 [`Self::for_dimension`]。
    ///
    /// A noise settings ID plus a multi-noise preset, with the chunk as tall as the noise
    /// settings. The three overworld presets (normal, large biomes, amplified) use this;
    /// per-dimension generation (chunk height from `DimensionType`, `TheEndBiomeSource`
    /// for the end) uses [`Self::for_dimension`].
    pub fn with_settings(
        worldgen: &Worldgen,
        settings_id: &str,
        preset: &str,
        seed: i64,
    ) -> Result<Self, String> {
        let settings = worldgen
            .settings(settings_id)
            .ok_or_else(|| format!("unknown noise settings {settings_id}"))?;
        let biomes = worldgen
            .presets
            .get(preset)
            .cloned()
            .ok_or_else(|| format!("unknown biome preset {preset}"))?;
        // 旧的 `--settings nether` 路径（区块和噪声一样高）也按下界预设取地物顺序。
        // The legacy `--settings nether` path (chunk as tall as the noise) still takes
        // the nether feature order from the nether preset.
        let feature_dimension = if preset == "minecraft:nether" {
            Dimension::Nether
        } else {
            Dimension::Overworld
        };
        Self::build(
            worldgen,
            settings_id,
            Biomes::MultiNoise(biomes),
            (settings.min_y, settings.height),
            feature_dimension,
            seed,
        )
    }

    /// 照 `WorldPresets$Bootstrap` 建某个维度 `LevelStem` 的生成器：噪声设置、群系源
    /// 和区块高度（`DimensionType`）都按维度取。主世界和 [`Self::new`] 逐位相同。
    ///
    /// Build the generator of one dimension's `LevelStem` as `WorldPresets$Bootstrap`
    /// does: noise settings, biome source and chunk height (`DimensionType`) all follow
    /// the dimension. The overworld is bit-identical to [`Self::new`].
    pub fn for_dimension(
        worldgen: &Worldgen,
        dimension: Dimension,
        seed: i64,
    ) -> Result<Self, String> {
        let biomes = match dimension.biome_source() {
            BiomeSourceKind::MultiNoise(preset) => Biomes::MultiNoise(
                worldgen
                    .presets
                    .get(preset)
                    .cloned()
                    .ok_or_else(|| format!("unknown biome preset {preset}"))?,
            ),
            BiomeSourceKind::TheEnd => Biomes::TheEnd(Arc::clone(&worldgen.end_biomes)),
        };
        let kind = dimension.dimension_type();
        Self::build(
            worldgen,
            dimension.noise_settings(),
            biomes,
            (kind.min_y, kind.height),
            dimension,
            seed,
        )
    }

    fn build(
        worldgen: &Worldgen,
        settings_id: &str,
        biomes: Biomes,
        (level_min_y, level_height): (i32, i32),
        feature_dimension: Dimension,
        seed: i64,
    ) -> Result<Self, String> {
        let settings = worldgen
            .settings
            .get(settings_id)
            .ok_or_else(|| format!("unknown noise settings {settings_id}"))?;
        if settings.min_y < level_min_y
            || settings.min_y + settings.height > level_min_y + level_height
            || level_height % 16 != 0
        {
            return Err(format!(
                "noise settings {settings_id} ({}..{}) do not fit the chunk ({level_min_y}+{level_height})",
                settings.min_y,
                settings.min_y + settings.height
            ));
        }
        let raw = parse_settings(worldgen, settings_id)?;
        let mut compiler = Compiler::new(seed, settings.legacy_random_source);

        // 编译顺序要和官方一样，编译顺序决定 cache 的编号，不过编号只要自洽就不影响结果。
        let router = crate::settings::Samplers {
            temperature: compiler.compile(&settings.router.temperature),
            vegetation: compiler.compile(&settings.router.vegetation),
            continents: compiler.compile(&settings.router.continents),
            erosion: compiler.compile(&settings.router.erosion),
            depth: compiler.compile(&settings.router.depth),
            ridges: compiler.compile(&settings.router.ridges),
            chunk_surface_level: compiler.compile(&settings.router.chunk_surface_level),
            final_density: compiler.compile(&settings.router.final_density),
        };

        let noises = worldgen.noises();
        let functions = worldgen.functions();
        let aquifer = raw
            .get("aquifers")
            .map(|value| parse_aquifer(value, noises, functions, &mut compiler))
            .transpose()?;
        let aquifer_random = compiler.random_factory("minecraft:aquifer");
        let region_random = compiler.random_factory("minecraft:worldgen_region_random");
        let raw_functions = worldgen
            .raw()
            .get("density_function")
            .and_then(Value::as_object)
            .ok_or("missing density_function")?;
        let material_rule = raw
            .get("material_rule")
            .ok_or("noise settings has no material_rule")?;
        let mut material = MaterialRules::compile_holder(
            worldgen.raw(),
            raw_functions,
            worldgen.noises(),
            worldgen.functions(),
            &mut compiler,
            material_rule,
            worldgen.features.biomes.as_ref(),
        )
        .map_err(|error| format!("material rules: {error}"))?;
        let carvers = Carvers::compile_with_biomes(worldgen.raw(), worldgen.biome_registry())
            .map_err(|error| format!("carvers: {error}"))?;
        // 地形这一趟里，最终密度之后还会用同一个上下文求值的全部采样器。
        // Every other sampler evaluated in the terrain pass's context after the final density.
        let shared = [
            &router.temperature,
            &router.vegetation,
            &router.continents,
            &router.erosion,
            &router.depth,
            &router.ridges,
            &router.chunk_surface_level,
        ];
        let shared = shared
            .into_iter()
            .chain(aquifer.iter().flat_map(AquiferFunctions::samplers));
        material.isolate_veins(shared.clone().chain([&router.final_density]));
        let trim_density = router
            .final_density
            .height_is_free(shared.chain(material.samplers()));
        let cache_count = compiler.cache_count();
        let positional = compiler.positional_factory();
        material.prepare(worldgen.noises(), positional, settings)?;
        let default_block = block_state(raw.get("default_block"))?;
        let default_fluid = block_state(raw.get("default_fluid"))?;
        Ok(Self {
            flat_columns: None,
            noises: Arc::clone(&worldgen.noises),
            settings: Arc::clone(settings),
            biomes,
            biome_cache: crate::biome_cache::BiomeCache::default(),
            biome_leaf_ids: std::sync::OnceLock::new(),
            level_min_y,
            level_height,
            feature_dimension,
            router,
            aquifer,
            aquifer_random,
            region_random,
            cache_count,
            trim_density,
            material,
            carvers,
            carver_climate: Default::default(),
            positional,
            seed,
            zoom_seed: crate::biome_manager::obfuscate_seed(seed),
            default_block,
            default_fluid,
            disable_mob_generation: raw
                .get("disable_mob_generation")
                .and_then(Value::as_bool)
                .ok_or("missing disable_mob_generation")?,
            empty: blocks::AIR,
            features: Arc::clone(&worldgen.features),
        })
    }

    /// 生成区块时是否跳过生物生成。
    /// Whether this generator skips the original mob population.
    pub fn disable_mob_generation(&self) -> bool {
        self.disable_mob_generation
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// 结构生成与地形共用的群系表。
    /// The biome table shared by terrain and structure generation.
    pub fn biome_registry(&self) -> Option<&crate::biome_registry::BiomeRegistry> {
        self.features.biomes.as_deref()
    }

    /// 本生成器使用的群系源和编号。
    /// The source and registry ids used by this generator.
    pub fn biome_manager(&self) -> BiomeManager<'_> {
        BiomeManager::from_zoom_seed(self.biome_source(), self.zoom_seed)
            .with_registry(self.features.biomes.as_deref())
            .with_leaf_ids(self.biome_leaf_ids.get().map_or(&[], Vec::as_slice))
    }

    fn biome_id(&self, name: &str) -> Result<u32, String> {
        self.features
            .biome_id(name)
            .ok_or_else(|| format!("unknown biome {name}"))
    }

    /// 供诊断和对拍用的群系来源：等价于 `BiomeManager::new(preset, seed)`。
    ///
    /// A biome source for diagnostics and oracles; equals `BiomeManager::new(preset, seed)`.
    pub fn biome_source(&self) -> BiomeSource<'_> {
        match &self.biomes {
            Biomes::MultiNoise(source) => BiomeSource::MultiNoise(source),
            Biomes::TheEnd(source) => BiomeSource::TheEnd(source),
        }
    }

    /// 区块的最低方块（`DimensionType.minY`）。
    /// The chunk's lowest block (`DimensionType.minY`).
    pub fn level_min_y(&self) -> i32 {
        self.level_min_y
    }

    /// 区块高度（`DimensionType.height`）。
    /// The chunk height (`DimensionType.height`).
    pub fn level_height(&self) -> i32 {
        self.level_height
    }

    /// 路由采样器（六条气候函数在这里）。
    /// The router samplers (the six climate functions live here).
    pub fn samplers(&self) -> &crate::settings::Samplers {
        &self.router
    }

    /// 世界种子。
    /// The world seed.
    pub fn seed(&self) -> i64 {
        self.seed
    }

    /// 建一个区块的 quart 群系格（`ChunkStatus.BIOMES` 的产物），用来拼 3×3 region。
    ///
    /// Build one chunk's quart biome cells (the `ChunkStatus.BIOMES` output), for
    /// assembling the 3×3 region.
    pub fn chunk_biomes(&self, chunk_x: i32, chunk_z: i32) -> Result<ChunkBiomes, String> {
        let sections = self.biome_sections(chunk_x, chunk_z)?;
        Ok(ChunkBiomes::from_sections(
            chunk_x,
            chunk_z,
            self.level_min_y,
            sections,
        ))
    }

    /// 造中心加 8 个邻居的 3×3 群系视图，和官方 `buildTerrain` 的 `WorldGenRegion` 一样。
    ///
    /// 邻居的 `biomes()` 一定先于中心算：官方 `buildTerrain` 的 `collectPossibleBiomes`
    /// 和 `region.getBiomeManager()` 都要读它们的 quart 格。查询顺序只影响 R 树的
    /// `lastResult`，而这里每个区块的气候值都是成批 `sampleVolume` 出来的，和官方一致。
    ///
    /// Build the centre plus eight neighbours' 3×3 biome view, like vanilla
    /// `buildTerrain`'s `WorldGenRegion`. Neighbours are filled first because
    /// `collectPossibleBiomes` and `region.getBiomeManager()` read their quart cells.
    /// Query order only affects the R-tree `lastResult`, and every chunk here samples
    /// the climate in one batch, matching vanilla.
    pub fn biome_region(&self, chunk_x: i32, chunk_z: i32) -> Result<RegionBiomes, String> {
        let center = self.chunk_biomes(chunk_x, chunk_z)?;
        let mut neighbors = Vec::with_capacity(8);
        // 顺序照 `ChunkgenOracle.buildRealTerrain`：`dx` 外层、`dz` 内层、跳过中心。
        // 顺序决定 `ParameterList` 的 `lastResult` 链，进而决定平局时选哪条。
        //
        // Same order as `ChunkgenOracle.buildRealTerrain`: `dx` outer, `dz` inner,
        // skipping the centre. The order drives the `ParameterList` `lastResult` chain
        // and therefore which entry wins a tie.
        for dx in -1..=1 {
            for dz in -1..=1 {
                if dx == 0 && dz == 0 {
                    continue;
                }
                neighbors.push(self.chunk_biomes(chunk_x + dx, chunk_z + dz)?);
            }
        }
        Ok(RegionBiomes::new(self.zoom_seed, center, neighbors))
    }

    /// `ChunkStatus.BIOMES`：`ChunkGenerator.doCreateBiomes` 加 `fillBiomesFromNoise`。
    ///
    /// 返回每个 section 的 64 个 quart 格（下标 `y*16 + z*4 + x`）的群系注册表 ID。
    /// 多噪声群系源算过的区块留在 [`crate::biome_cache`] 里：结果和查完之后 R 树的
    /// 「上一次命中」都和每次从头算相同。
    ///
    /// Returns the biome registry ids of each section's 64 quart cells. Chunks a
    /// multi-noise source has computed stay in [`crate::biome_cache`]: both the
    /// result and the R-tree's last hit afterwards equal a from-scratch run.
    pub fn biomes(&self, chunk_x: i32, chunk_z: i32) -> Result<Vec<Vec<u32>>, String> {
        self.biome_sections(chunk_x, chunk_z)
            .map(|sections| match sections {
                BiomeSections::Shared(sections) => std::sync::Arc::unwrap_or_clone(sections),
                BiomeSections::Owned(sections) => sections,
            })
    }

    fn biome_sections(&self, chunk_x: i32, chunk_z: i32) -> Result<BiomeSections, String> {
        crate::perf::mark(crate::perf::Phase::Biomes);
        // 群系格填满整个区块（`DimensionType` 的高度），不是噪声设置那一截。
        // Biome cells cover the whole chunk (`DimensionType` height), not just the noise.
        let sections = (self.level_height / 16) as usize;
        let quart_y = java_floor_div(self.level_min_y, 4);
        let result = match self.biome_source() {
            BiomeSource::MultiNoise(source) => self
                .biome_cache
                .get_or_compute(source.parameters(), chunk_x, chunk_z, || {
                    self.multi_noise_biomes(source, chunk_x, chunk_z)
                })
                .map(BiomeSections::Shared),
            BiomeSource::TheEnd(end) => self
                .end_biomes(end, chunk_x, chunk_z, quart_y, sections)
                .map(BiomeSections::Owned),
        };
        crate::perf::pause();
        result
    }

    /// 多噪声群系源的 `ChunkStatus.BIOMES`，每次都从头算：成批采六条气候函数，再逐格查
    /// 参数表。连同第一格的目标点和它命中的叶子一起交回，供缓存按它们存。
    ///
    /// `ChunkStatus.BIOMES` for a multi-noise source, always from scratch: sample
    /// the six climate functions in one batch, then look every cell up in the
    /// parameter list. Also returns the first cell's target and the leaf it hit,
    /// which key the cache.
    fn multi_noise_biomes(
        &self,
        source: &crate::biome::MultiNoiseBiomeSource,
        chunk_x: i32,
        chunk_z: i32,
    ) -> Result<crate::biome_cache::Computed, String> {
        let min_y = self.level_min_y;
        let height = self.level_height;
        let sections = (height / 16) as usize;
        let quart_y = java_floor_div(min_y, 4);
        let quart_height = height / 4;
        // 官方 `createResolverForChunk` 用 (4, height/4, 4)、步长都是 4 的一块体积。
        let volume = Volume::new(
            (4, quart_height, 4),
            (
                quart_to_block(java_floor_div(chunk_x * 16, 4)),
                quart_to_block(quart_y),
                quart_to_block(java_floor_div(chunk_z * 16, 4)),
            ),
            (4, 4, 4),
        );
        let mut context = Context::take_terrain(self.cache_count);
        let columns = [
            &self.router.temperature,
            &self.router.vegetation,
            &self.router.continents,
            &self.router.erosion,
            &self.router.depth,
            &self.router.ridges,
        ]
        .map(|sampler| {
            let mut buffer = context.acquire(volume.len());
            sampler.sample_volume(&mut context, &mut buffer, &volume);
            buffer
        });

        let parameters = source.parameters();
        // 逐格按名字查注册表要做上万次字符串哈希；条目是固定的，先按条目下标排好。
        // Looking every cell's name up costs tens of thousands of string hashes;
        // the entries are fixed, so index the ids by entry once.
        let ids = self.biome_leaf_ids.get_or_init(|| {
            parameters
                .entries()
                .map(|(_, name)| self.biome_id(name).ok())
                .collect()
        });
        let mut first = None;
        let mut result = Vec::with_capacity(sections);
        // 一列里通常只有 `depth` 随高度变（别的维度带三维噪声时不是），这时按列查。
        // Usually only `depth` changes up a column (not when another dimension uses 3D noise); then
        // look up by column.
        let rows = quart_height as usize;
        let flat = [0, 1, 2, 3, 5].into_iter().all(|dimension: usize| {
            columns[dimension]
                .chunks_exact(rows)
                .all(|column| column.iter().all(|value| *value == column[0]))
        });
        let lookup = flat
            .then(|| {
                let targets = (0..16).map(|column| {
                    TargetPoint::of(std::array::from_fn(|dimension| {
                        columns[dimension][column * rows]
                    }))
                });
                parameters.columns(targets)
            })
            .flatten();
        let mut previous = parameters.last_leaf();
        for section_y in 0..sections {
            // section 从下到上；x 外、y 中、z 内，和 `LevelChunkSection.fillBiomesFromNoise` 一样。
            let mut cells = Vec::with_capacity(64);
            for x in 0..4 {
                for y in 0..4 {
                    for z in 0..4 {
                        let quart_y = quart_y + section_y as i32 * 4 + y;
                        let index = volume.index(x, quart_y - java_floor_div(min_y, 4), z);
                        let target = TargetPoint::of([
                            columns[0][index],
                            columns[1][index],
                            columns[2][index],
                            columns[3][index],
                            columns[4][index],
                            columns[5][index],
                        ]);
                        let leaf = match &lookup {
                            Some(lookup) => {
                                lookup.find((x + z * 4) as usize, target.depth, previous)
                            }
                            None => parameters.find_leaf(target),
                        };
                        previous = Some(leaf);
                        first.get_or_insert((target, leaf));
                        cells.push(match ids[leaf] {
                            Some(id) => id,
                            None => self.biome_id(parameters.value_of(leaf))?,
                        });
                    }
                }
            }
            result.push(cells);
        }
        parameters.set_last_leaf(previous);
        for column in columns.into_iter().rev() {
            context.release(column);
        }
        context.recycle_terrain();
        let (first_target, first_leaf) =
            first.ok_or_else(|| "the chunk has no biome cells".to_owned())?;
        Ok(crate::biome_cache::Computed {
            first_target,
            first_leaf,
            sections: std::sync::Arc::new(result),
        })
    }

    /// 末地的 `ChunkStatus.BIOMES`：`TheEndBiomeSource` 没覆写 `createResolverForChunk`，
    /// 走默认的 `createResolver`，逐格单点问 `erosion`。上下文和官方 `doCreateBiomes`
    /// 一样开缓存，顺序照 `fillBiomesFromNoise`（段从下到上，段内 x、y、z）。
    ///
    /// The end's `ChunkStatus.BIOMES`: `TheEndBiomeSource` keeps the default
    /// `createResolverForChunk`, i.e. `createResolver`, asking `erosion` one point per
    /// cell. The context has caches enabled like vanilla `doCreateBiomes`, and the order
    /// follows `fillBiomesFromNoise` (sections bottom-up, x, y, z inside).
    fn end_biomes(
        &self,
        end: &crate::biome::TheEndBiomeSource,
        chunk_x: i32,
        chunk_z: i32,
        quart_y: i32,
        sections: usize,
    ) -> Result<Vec<Vec<u32>>, String> {
        let mut context = Context::take_terrain(self.cache_count);
        let quart_x = java_floor_div(chunk_x * 16, 4);
        let quart_z = java_floor_div(chunk_z * 16, 4);
        let mut result = RegionBiomes::end_sections(sections);
        for (section_y, cells) in result.iter_mut().enumerate() {
            // 末地按区块中心的 x、z 和当前格的 y 取侵蚀值。每层的 16 个水平格相同。
            // End erosion uses the chunk centre in x/z and the cell's y. All 16 horizontal cells agree.
            for y in 0..4 {
                let quart = (quart_x, quart_y + section_y as i32 * 4 + y, quart_z);
                let id = self.biome_id(end.biome(&self.router.erosion, &mut context, quart))?;
                cells.extend([id; 4]);
            }
            for _ in 1..4 {
                cells.extend_from_within(..16);
            }
        }
        context.recycle_terrain();
        Ok(result)
    }

    /// `NoiseBasedChunkGenerator.doFill`：生成到 NOISE 阶段的方块。
    pub fn noise(&self, chunk_x: i32, chunk_z: i32) -> Result<Vec<Vec<u16>>, String> {
        self.terrain(chunk_x, chunk_z, Stage::Noise)
    }

    /// 生成到 `terrain` 状态里的某一个阶段。
    ///
    /// 返回 `height` 个方块层，每层的 256 个默认状态 ID，下标 `x*16 + z`。
    /// 三个步骤共用一个 [`Context`] 和一个 [`Aquifer`]，和官方一个 `NoiseChunk`
    /// 一样；只跑到 `stage` 指定的那一刻就返回。
    pub fn terrain(
        &self,
        chunk_x: i32,
        chunk_z: i32,
        stage: Stage,
    ) -> Result<Vec<Vec<u16>>, String> {
        self.terrain_with_beardifier(chunk_x, chunk_z, stage, None)
    }

    /// `terrain` 加上一个本区块的 `Beardifier`。`structure_starts` / `structure_references`
    /// 接进游戏后由调用方把真实结构喂进来；`None` 等价于官方 `Beardifier.EMPTY`，和
    /// [`Generator::terrain`] 逐位相同。`first_occupied_height` 等基线路径永远走 `None`。
    ///
    /// `terrain` with a per-chunk `Beardifier`. Once the structure stages are wired into the
    /// game the caller feeds real structures here; `None` equals vanilla `Beardifier.EMPTY` and
    /// is bit-identical to [`Generator::terrain`]. Baseline paths such as
    /// `first_occupied_height` always stay on `None`.
    pub fn terrain_with_beardifier(
        &self,
        chunk_x: i32,
        chunk_z: i32,
        stage: Stage,
        beardifier: Option<&Beardifier>,
    ) -> Result<Vec<Vec<u16>>, String> {
        self.terrain_inner(chunk_x, chunk_z, stage, beardifier, None)
            .map(|out| out.blocks)
    }

    /// 建一个区块用的含水层。有 `aquifers` 配置时是噪声版，没有时（下界）是
    /// `Aquifer.createDisabled` 的简化版。
    ///
    /// Build the aquifer for one volume: the noise-based one when `aquifers` is
    /// configured, and the `Aquifer.createDisabled` simplification otherwise (the
    /// nether).
    fn make_aquifer(
        &self,
        context: &mut Context,
        volume: &Volume,
        lava: u32,
    ) -> Result<Aquifer<'_>, String> {
        Ok(match self.aquifer.as_ref() {
            Some(functions) => Aquifer::new(
                functions,
                context,
                self.aquifer_random,
                volume,
                self.settings.sea_level,
                self.default_fluid,
                lava,
                self.empty,
            ),
            // 没有 `aquifers` 的维度（下界）走 `Aquifer.createDisabled`。
            // A dimension without `aquifers` (the nether) takes `Aquifer.createDisabled`.
            None => Aquifer::new_disabled(
                self.aquifer_random,
                self.settings.sea_level,
                self.default_fluid,
                lava,
                self.empty,
            ),
        })
    }

    /// `terrain` 再带上周围 3×3 区块已填好的 quart 群系格。
    ///
    /// 官方 `buildTerrain` 的地表阶段用 `region.getBiomeManager()`，它的 `BiomeResolver`
    /// 就是 `WorldGenRegion`：先读 `ChunkStatus.BIOMES` 成批填好的格子，读不到才回退
    /// 单点重算。成批 `sampleVolume` 和单点 `sampleValue` 的浮点顺序不同，气候参数落在
    /// R 树最近邻的临界点上时会选到不同群系，所以地表材质必须照真实路径读格子。
    ///
    /// `terrain` plus the quart biome cells already stored in the surrounding 3×3 chunks.
    /// Vanilla's terrain surface pass uses `region.getBiomeManager()`, whose
    /// `BiomeResolver` is the `WorldGenRegion` itself: it reads the cells the
    /// `ChunkStatus.BIOMES` batch fill wrote and only falls back to single-point
    /// sampling when none are there. Batch `sampleVolume` and single-point
    /// `sampleValue` differ in floating-point order, so climate values on an R-tree
    /// nearest-neighbour tie pick different biomes; surface material must therefore
    /// read the cells like the real path.
    pub fn terrain_with_region(
        &self,
        chunk_x: i32,
        chunk_z: i32,
        stage: Stage,
        beardifier: Option<&Beardifier>,
        region: &RegionBiomes,
    ) -> Result<Vec<Vec<u16>>, String> {
        self.terrain_inner(chunk_x, chunk_z, stage, beardifier, Some(region))
            .map(|out| out.blocks)
    }

    /// [`Self::terrain_with_region`] 加上 `PostProcessing` 位置表。
    /// [`Self::terrain_with_region`] plus the `PostProcessing` positions.
    pub fn terrain_with_region_and_post_processing(
        &self,
        chunk_x: i32,
        chunk_z: i32,
        stage: Stage,
        beardifier: Option<&Beardifier>,
        region: &RegionBiomes,
    ) -> Result<TerrainOutput, String> {
        self.terrain_inner(chunk_x, chunk_z, stage, beardifier, Some(region))
    }

    fn terrain_inner(
        &self,
        chunk_x: i32,
        chunk_z: i32,
        stage: Stage,
        beardifier: Option<&Beardifier>,
        region: Option<&RegionBiomes>,
    ) -> Result<TerrainOutput, String> {
        let min_y = self.settings.min_y;
        let height = self.settings.height;
        crate::perf::mark(crate::perf::Phase::TerrainSetup);
        // 测量时可能只算切割线以上的密度（见 `perf::Floors`），默认就是整个高度。
        // Measurement may only fill the density above a cut line (see `perf::Floors`);
        // by default the whole column is generated.
        let floor = crate::perf::floors()
            .noise
            .unwrap_or(min_y)
            .clamp(min_y, min_y + height - 1);
        let density_min_y = if floor > min_y { floor } else { min_y };
        let density_height = min_y + height - density_min_y;
        let volume = Volume::blocks(
            (16, density_height, 16),
            (chunk_x * 16, density_min_y, chunk_z * 16),
        );
        let mut context = Context::take_terrain(self.cache_count);
        if let Some(beardifier) = beardifier {
            context.set_beardifier(std::sync::Arc::new(beardifier.clone()));
        }
        let lava = lava_state()?;
        crate::perf::note_density_floor(density_min_y);
        crate::perf::mark(crate::perf::Phase::AquiferInit);
        // 官方先建 NoiseChunk（含水层的构造器也在这里求值），再算 finalDensity。
        // Rust 借检查不让两件事同时抱着 context，所以先建含水层，再算密度。
        // Build the aquifer before the density, because Rust's borrow checker will not
        // let both hold the context at once.
        let mut aquifer = self.make_aquifer(&mut context, &volume, lava)?;
        crate::perf::note_skip_above(aquifer.skip_sampling_above_y());
        crate::perf::mark(crate::perf::Phase::NoiseDensity);
        // 高处密度必定不为正、又不经过含水层的行全是空气，不求值，也不填。
        // Rows high up where the density cannot be positive and the aquifer has no say are air: they
        // are neither sampled nor filled.
        let substance_rows = aquifer.substance_rows(density_min_y, density_height);
        let density_rows = if self.trim_density {
            self.router
                .final_density
                .positive_rows(&mut context, &volume)
                .max(substance_rows as i32)
        } else {
            density_height
        };
        let volume = Volume {
            size_y: density_rows,
            ..volume
        };
        let mut density = context.acquire(volume.len());
        if density_rows > 0 {
            self.router
                .final_density
                .sample_volume(&mut context, &mut density, &volume);
        }

        crate::perf::mark(crate::perf::Phase::Substance);
        let empty = state_cell(self.empty);
        let default_block = state_cell(self.default_block);
        let mut layers = vec![vec![empty; 256]; height as usize];
        let mut post_processing = Vec::new();
        // 切割线以下不生成：留成空气。下游阶段（地表规则、雕刻器、地物、光照）都按"这里
        // 什么都没有"处理，和"深层还没生成"的语义一致；这也是测量对照实验想要的成本。
        // Below the cut line nothing is generated: the layers stay air, so later stages
        // (surface rules, carvers, features, light) treat that volume as empty, matching
        // "the deep part has not been generated yet". That is the cost the measurement
        // experiment is after.
        for z in 0..16 {
            let block_z = chunk_z * 16 + z;
            for x in 0..16 {
                let block_x = chunk_x * 16 + x;
                let start = volume.index(x, 0, z);
                let column = &density[start..start + density_rows as usize];
                let slot = (x * 16 + z) as usize;
                let rows = &mut layers[(density_min_y - min_y) as usize..];
                // 上部无流体更新，非正密度保留初始化的空气。
                // Dry rows cannot request fluid updates. Leave nonpositive densities as air.
                let (column, dry) = column.split_at(substance_rows);
                let (rows, upper) = rows.split_at_mut(substance_rows);
                for (&value, row) in dry.iter().zip(upper).rev() {
                    if value > 0.0 {
                        row[slot] = default_block;
                    }
                }
                for (local_y, (&value, row)) in column.iter().zip(rows).enumerate().rev() {
                    let block_y = density_min_y + local_y as i32;
                    let value = f64::from(value);
                    let state = aquifer
                        .compute_substance(&mut context, block_x, block_y, block_z, value)
                        .unwrap_or(self.default_block);
                    if state != self.empty {
                        row[slot] = state_cell(state);
                        // `NoiseBasedChunkGenerator.doFill`：含水层要求流体更新、
                        // 且该状态确有流体时记进 PostProcessing。
                        // `NoiseBasedChunkGenerator.doFill`: mark the cell when the
                        // aquifer asks for a fluid update and the state has one.
                        if aquifer.should_schedule_fluid_update()
                            && mc_bamboo_data::state_fluid(state).fluid
                                != mc_bamboo_data::registries::fluid::EMPTY
                        {
                            post_processing.push((block_x, block_y, block_z));
                        }
                    }
                }
            }
        }
        context.release(density);
        let biome_manager = self
            .biome_manager()
            .with_carver_climate(&self.carver_climate);
        let biome_getter = match region {
            Some(region) => BiomeGetter::Region {
                manager: &biome_manager,
                region,
            },
            None => BiomeGetter::Uncached(&biome_manager),
        };
        let possible_biomes = region.map(RegionBiomes::possible_biomes);
        if stage >= Stage::Surface {
            crate::perf::mark(crate::perf::Phase::Surface);
            self.material.build_surface(
                &mut layers,
                chunk_x,
                chunk_z,
                &self.settings,
                &mut context,
                &self.router,
                &biome_getter,
                possible_biomes.as_deref(),
                self.worldgen_noises(),
                self.positional,
                &mut post_processing,
            )?;
        }
        if stage >= Stage::Carvers {
            crate::perf::mark(crate::perf::Phase::CarverMask);
            self.carvers.generate(
                &mut layers,
                chunk_x,
                chunk_z,
                &self.settings,
                &mut context,
                &self.router,
                &biome_manager,
                &mut aquifer,
                &self.material,
                &self.noises,
                self.positional,
                self.seed,
                &mut post_processing,
            )?;
        }
        context.recycle_terrain();
        crate::perf::pause();
        // 噪声设置比区块矮时（下界、末地），噪声那一截之外的段全是空气：官方 `doFill`
        // 只写噪声体积里的格子，地表规则和雕刻器也只在 `WorldGenerationContext` 范围内。
        // When the noise is shorter than the chunk (nether, end), every section outside
        // it stays air: vanilla `doFill` only writes inside the noise volume, and surface
        // rules and carvers stay inside the `WorldGenerationContext`.
        let below = (min_y - self.level_min_y) as usize;
        let above = (self.level_min_y + self.level_height - (min_y + height)) as usize;
        let layers = if below == 0 && above == 0 {
            layers
        } else {
            let mut padded = Vec::with_capacity(self.level_height as usize);
            padded.extend(std::iter::repeat_with(|| vec![empty; 256]).take(below));
            padded.extend(layers);
            padded.extend(std::iter::repeat_with(|| vec![empty; 256]).take(above));
            padded
        };
        Ok(TerrainOutput {
            blocks: layers,
            post_processing,
        })
    }

    /// 从某个 y 到世界顶部成批求值 `finalDensity`，返回耗时（毫秒）。
    ///
    /// 测量用：把 y 逐个高度带边界抬高，相邻两次整列求值的差就是这一带的边际耗时，
    /// 和整块一次求值的口径一致（每一带单采样会重复算插值角点，不能用）。
    ///
    /// Sample `finalDensity` from `from_y` to the top of the world and return the elapsed
    /// milliseconds. Measurement only: raising `from_y` band by band and taking the
    /// difference of consecutive whole-column passes gives a per-band cost on the same
    /// footing as one whole-volume pass (sampling each band alone would recompute the
    /// interpolation corners). The aquifer is not involved.
    #[cfg(feature = "perf")]
    pub fn sample_density_from(
        &self,
        chunk_x: i32,
        chunk_z: i32,
        from_y: i32,
    ) -> Result<f64, String> {
        let min_y = self.settings.min_y;
        let height = self.settings.height;
        let from_y = from_y.clamp(min_y, min_y + height - 1);
        let volume = Volume::blocks(
            (16, min_y + height - from_y, 16),
            (chunk_x * 16, from_y, chunk_z * 16),
        );
        let mut context = Context::new(self.cache_count);
        let mut density = context.acquire(volume.len());
        let start = std::time::Instant::now();
        self.router
            .final_density
            .sample_volume(&mut context, &mut density, &volume);
        let elapsed = start.elapsed().as_secs_f64() * 1000.0;
        context.release(density);
        Ok(elapsed)
    }

    /// 每个 8 格高度带是不是「整格空气」：一次整列求值，逐带看有没有 `density > 0`。
    ///
    /// 含水层在 `skipSamplingAboveY` 之上直接返回全局流体（海平面以上是空气），所以那里
    /// `density <= 0` 就等于空气；更低的地方这个判定也会把含水的空腔算成「非空气」，
    /// 用它的地方要注意。
    ///
    /// Whether each 8-block band is entirely air: one whole-column pass, then check each
    /// band for any point with `density > 0`. Above the aquifer's `skipSamplingAboveY`
    /// `density <= 0` is exactly air (the aquifer returns the global fluid, air above sea
    /// level); lower down this also counts fluid-filled pockets as non-air.
    #[cfg(feature = "perf")]
    pub fn density_air_bands(&self, chunk_x: i32, chunk_z: i32) -> Result<Vec<bool>, String> {
        let min_y = self.settings.min_y;
        let height = self.settings.height;
        let volume = Volume::blocks((16, height, 16), (chunk_x * 16, min_y, chunk_z * 16));
        let mut context = Context::new(self.cache_count);
        let mut density = context.acquire(volume.len());
        self.router
            .final_density
            .sample_volume(&mut context, &mut density, &volume);
        let mut bands = vec![true; (height / 8) as usize];
        for local_y in 0..height {
            let band = (local_y / 8) as usize;
            if !bands[band] {
                continue;
            }
            for z in 0..16 {
                for x in 0..16 {
                    if density[volume.index(x, local_y, z)] > 0.0 {
                        bands[band] = false;
                        break;
                    }
                }
                if !bands[band] {
                    break;
                }
            }
        }
        context.release(density);
        Ok(bands)
    }

    /// 结构布局用的常数列高度，照 `FlatLevelSource.getBaseHeight`：从地层里反扫第一个
    /// MOTION_BLOCKING 不透明的层，`OceanFloorWg` 版本的谓词单独算一次。
    ///
    /// Cache the constant column heights used by `FlatLevelSource.getBaseHeight`:
    /// scan the layers for the last MOTION_BLOCKING-opaque one, and compute the
    /// `OceanFloorWg` variant separately.
    pub fn set_flat_columns(
        &mut self,
        biome: impl Into<std::borrow::Cow<'static, str>>,
        min_y: i32,
        height: i32,
        layers: &[(u32, i32)],
    ) {
        use crate::feature::{
            flat::terrain_layer,
            world::{HeightmapKind, is_heightmap_opaque},
        };
        let (mut surface, mut floor) = (min_y - 1, min_y - 1);
        // 官方从 min(layers.size() - 1, heightAccessor.getMaxY()) 反扫，限制的是层下标。
        // Vanilla caps the layer index (not the resulting world Y) at getMaxY().
        let count = (min_y + height).max(0) as usize;
        for (index, state) in crate::feature::flat::layer_states(layers)
            .take(count)
            .enumerate()
        {
            if terrain_layer(state) {
                surface = min_y + index as i32;
                if is_heightmap_opaque(state, HeightmapKind::OceanFloorWg) {
                    floor = surface;
                }
            }
        }
        self.flat_columns = Some((biome.into(), surface, floor));
    }

    /// `NoiseBasedChunkGenerator.getFirstOccupiedHeight(x, z, WORLD_SURFACE_WG, ...)`。
    ///
    /// 照 `iterateNoiseColumn` 用一块 1×height×1、步长 1 的体积和全新的含水层，自顶向下
    /// 找第一个非空气方块。`getBaseHeight` 返回 blockY+1，`getFirstOccupiedHeight` 再减 1，
    /// 所以这里直接返回该 blockY；整列都是空气时返回 minY-1。
    ///
    /// `NoiseBasedChunkGenerator.getFirstOccupiedHeight(x, z, WORLD_SURFACE_WG, ...)`.
    /// Mirrors `iterateNoiseColumn`: a fresh 1xheightx1 step-1 volume and a fresh aquifer,
    /// scanning top-down for the first non-air block. `getBaseHeight` returns blockY+1 and
    /// `getFirstOccupiedHeight` subtracts 1, so we return that blockY directly; an all-air
    /// column yields minY-1.
    ///
    /// 官方 `iterateNoiseColumn` 用 `Beardifier = null`（EMPTY）：`getBaseHeight` 永远不受
    /// 结构地基影响，所以这里固定走 EMPTY 分支，绝不调用 `terrain_with_beardifier`。接入真实
    /// Beardifier 时这一支必须保持 EMPTY，否则结构生成期的高度判定会算进结构地基，和原版不一致。
    ///
    /// Vanilla `iterateNoiseColumn` passes a `null` (EMPTY) beardifier: `getBaseHeight` never
    /// accounts for structure terrain, so this stays on the EMPTY branch and must never call
    /// `terrain_with_beardifier`. Keep it EMPTY when a real Beardifier is wired in, or structure
    /// height checks would wrongly include structure terrain and diverge from vanilla.
    pub fn first_occupied_height(&self, block_x: i32, block_z: i32) -> Result<i32, String> {
        if let Some((_, surface, _)) = self.flat_columns {
            return Ok(surface);
        }
        self.first_occupied_height_impl(block_x, block_z, false)
    }

    /// `getFirstOccupiedHeight(x, z, OCEAN_FLOOR_WG, ...)`：自顶向下找第一个 `BLOCKS_MOTION_IN_HEIGHTMAP`
    /// 方块（WORLD_SURFACE_WG 用 `NOT_AIR`；OCEAN_FLOOR_WG 用 `MATERIAL_MOTION_BLOCKING`）。
    ///
    /// `getFirstOccupiedHeight(x, z, OCEAN_FLOOR_WG, ...)`: top-down first motion-blocking block
    /// (WORLD_SURFACE_WG uses `NOT_AIR`; OCEAN_FLOOR_WG uses `MATERIAL_MOTION_BLOCKING`).
    pub fn first_occupied_height_ocean_floor(
        &self,
        block_x: i32,
        block_z: i32,
    ) -> Result<i32, String> {
        if let Some((_, _, floor)) = self.flat_columns {
            return Ok(floor);
        }
        self.first_occupied_height_impl(block_x, block_z, true)
    }

    fn first_occupied_height_impl(
        &self,
        block_x: i32,
        block_z: i32,
        motion_blocking: bool,
    ) -> Result<i32, String> {
        let min_y = self.settings.min_y;
        let height = self.settings.height;
        let volume = Volume::blocks((1, height, 1), (block_x, min_y, block_z));
        let mut context = Context::new(self.cache_count);
        let mut density = context.acquire(volume.len());
        let mut aquifer = self.make_aquifer(&mut context, &volume, lava_state()?)?;
        self.router
            .final_density
            .sample_volume(&mut context, &mut density, &volume);
        for local_y in (0..height).rev() {
            let block_y = min_y + local_y;
            let value = f64::from(density[volume.index(0, local_y, 0)]);
            let state = aquifer
                .compute_substance(&mut context, block_x, block_y, block_z, value)
                .unwrap_or(self.default_block);
            let opaque = if motion_blocking {
                mc_bamboo_blocks::BlockState(state)
                    .is_tagged(mc_bamboo_data::tags::block_tags::BLOCKS_MOTION_IN_HEIGHTMAP)
            } else {
                state != self.empty
            };
            if opaque {
                context.release(density);
                return Ok(block_y);
            }
        }
        context.release(density);
        Ok(min_y - 1)
    }

    /// `NoiseBasedChunkGenerator.getBaseColumn(x, z, ...)`：一列的方块状态，下标
    /// `blockY - minY`。
    ///
    /// 照 `iterateNoiseColumn` 的 `columnReference` 分支：同一个 1×height×1、步长 1 的体积、
    /// 全新含水层、`Beardifier = null`，把每一层的 `computeSubstance` 结果按 Y 升序收全。
    /// `NoiseColumn.getBlock(y)` 越界返回空气，所以调用方直接按 `y - minY` 取值即可。
    ///
    /// `NoiseBasedChunkGenerator.getBaseColumn(x, z, ...)`: one column of block states indexed
    /// by `blockY - minY`. This is the `columnReference` branch of `iterateNoiseColumn`: the
    /// same 1xheightx1 step-1 volume, a fresh aquifer and a null (EMPTY) beardifier, collecting
    /// every `computeSubstance` result in ascending Y. `NoiseColumn.getBlock(y)` yields air out
    /// of range, so callers index with `y - minY` directly.
    pub fn base_column(&self, block_x: i32, block_z: i32) -> Result<Vec<u32>, String> {
        let min_y = self.settings.min_y;
        let height = self.settings.height;
        let volume = Volume::blocks((1, height, 1), (block_x, min_y, block_z));
        let mut context = Context::new(self.cache_count);
        let mut density = context.acquire(volume.len());
        let mut aquifer = self.make_aquifer(&mut context, &volume, lava_state()?)?;
        self.router
            .final_density
            .sample_volume(&mut context, &mut density, &volume);
        let mut column = vec![self.empty; height as usize];
        for local_y in 0..height {
            let block_y = min_y + local_y;
            let value = f64::from(density[volume.index(0, local_y, 0)]);
            column[local_y as usize] = aquifer
                .compute_substance(&mut context, block_x, block_y, block_z, value)
                .unwrap_or(self.default_block);
        }
        context.release(density);
        Ok(column)
    }

    /// `MultiNoiseBiomeSource.createResolverForChunk` 的成批气候采样，返回一列 quart Y 的群系名。
    ///
    /// `couldStructureExistInColumn` 用 1×N×1、步长 4 的体积，对六个气候函数各跑一次
    /// `sampleVolume`，再对每格查群系参数表。和 `biomes()` 同一条成批路径。
    ///
    /// Batch climate sampling of `MultiNoiseBiomeSource.createResolverForChunk`: returns the
    /// biome name for each quart Y of one column. `couldStructureExistInColumn` uses a
    /// 1xNx1 step-4 volume, runs `sampleVolume` for each of the six climate functions, then
    /// looks up the parameter list per cell. Same batch path as `biomes()`.
    pub fn column_biome_names(
        &self,
        quart_x: i32,
        quart_z: i32,
        min_quart_y: i32,
        max_quart_y: i32,
    ) -> Result<Vec<String>, String> {
        let count = max_quart_y - min_quart_y + 1;
        if let Some((ref biome, _, _)) = self.flat_columns {
            return Ok(vec![biome.to_string(); count.max(0) as usize]);
        }
        let source = match self.biome_source() {
            BiomeSource::MultiNoise(source) => source,
            // `TheEndBiomeSource` 没有成批路径，`createResolverForChunk` 就是单点。
            // `TheEndBiomeSource` has no batch path; its chunk resolver is single-point.
            BiomeSource::TheEnd(end) => {
                let mut context = Context::new(self.cache_count);
                return Ok((min_quart_y..=max_quart_y)
                    .map(|quart_y| {
                        end.biome(
                            &self.router.erosion,
                            &mut context,
                            (quart_x, quart_y, quart_z),
                        )
                        .to_owned()
                    })
                    .collect());
            }
        };
        let volume = Volume::new(
            (1, count, 1),
            (
                quart_to_block(quart_x),
                quart_to_block(min_quart_y),
                quart_to_block(quart_z),
            ),
            (4, 4, 4),
        );
        let mut context = Context::new(self.cache_count);
        let mut columns: Vec<Vec<f32>> = Vec::with_capacity(6);
        for sampler in [
            &self.router.temperature,
            &self.router.vegetation,
            &self.router.continents,
            &self.router.erosion,
            &self.router.depth,
            &self.router.ridges,
        ] {
            let mut buffer = context.acquire(volume.len());
            sampler.sample_volume(&mut context, &mut buffer, &volume);
            columns.push(buffer);
        }
        let mut names = Vec::with_capacity(count as usize);
        for quart_y in min_quart_y..=max_quart_y {
            let index = volume.index(0, quart_y - min_quart_y, 0);
            let target = TargetPoint::of([
                columns[0][index],
                columns[1][index],
                columns[2][index],
                columns[3][index],
                columns[4][index],
                columns[5][index],
            ]);
            names.push(source.biome(target).to_owned());
        }
        for column in columns {
            context.release(column);
        }
        Ok(names)
    }

    /// `WorldGenRegion` 上的 `BiomeManager.getBiome(x, y, z)`：八角插值选出 quart 角，
    /// 再按 `ChunkAccess.getNoiseBiome` 把 quart y 夹进区块高度去查。生成期刷怪用它。
    ///
    /// `BiomeManager.getBiome(x, y, z)` on a `WorldGenRegion`: pick the quart corner,
    /// then clamp its quart y into the chunk height as `ChunkAccess.getNoiseBiome` does.
    /// Used by world-generation spawning.
    pub fn region_biome(&self, x: i32, y: i32, z: i32) -> u32 {
        let (qx, qy, qz) = self.region_biome_quart(x, y, z);
        self.uncached_noise_biome(qx, qy, qz)
    }

    /// 生成期查群系实际采样的 quart 坐标。
    /// The quart coordinates sampled by a world-generation biome lookup.
    pub fn region_biome_quart(&self, x: i32, y: i32, z: i32) -> (i32, i32, i32) {
        let zoom = self.zoom_seed;
        let (qx, qy, qz) = crate::biome_manager::fiddled_corner(zoom, x, y, z);
        (qx, self.clamp_quart_y(qy), qz)
    }

    /// `ChunkAccess.getNoiseBiome(quartX, quartY, quartZ)`：quart y 夹进区块高度再问群系源。
    ///
    /// `ChunkAccess.getNoiseBiome(quartX, quartY, quartZ)`: clamp the quart y into the
    /// chunk height, then ask the biome source.
    pub fn region_noise_biome(&self, quart_x: i32, quart_y: i32, quart_z: i32) -> u32 {
        self.uncached_noise_biome(quart_x, self.clamp_quart_y(quart_y), quart_z)
    }

    fn clamp_quart_y(&self, y: i32) -> i32 {
        let min = self.level_min_y >> 2;
        let max = min + (self.level_height >> 2) - 1;
        y.clamp(min, max)
    }

    /// `ServerLevel.getUncachedNoiseBiome(quartX, quartY, quartZ)`：区块没加载时
    /// `LevelReader.getNoiseBiome` 的退路，直接问群系源，quart y **不**夹进世界高度。
    ///
    /// `ServerLevel.getUncachedNoiseBiome(quartX, quartY, quartZ)`: the fallback of
    /// `LevelReader.getNoiseBiome` when the chunk is not loaded. Asks the biome source
    /// directly and does **not** clamp the quart y into the world height.
    pub fn uncached_noise_biome(&self, quart_x: i32, quart_y: i32, quart_z: i32) -> u32 {
        let mut context = Context::new(self.cache_count);
        self.biome_manager()
            .noise_biome(&self.router, &mut context, quart_x, quart_y, quart_z)
    }

    /// 同 [`Self::uncached_noise_biome`]，但查调用方给的群系源（通常是
    /// [`MultiNoiseBiomeSource::fork`] 出来、R 树 `lastResult` 自成一份的实例）。气候仍按这个
    /// 生成器的种子和噪声算。
    ///
    /// Like [`Self::uncached_noise_biome`] but looks the climate up in the caller's biome
    /// source (usually a [`MultiNoiseBiomeSource::fork`] with its own R-tree `lastResult`).
    /// The climate still comes from this generator's seed and noise.
    pub fn uncached_noise_biome_in(
        &self,
        source: &crate::biome::MultiNoiseBiomeSource,
        quart_x: i32,
        quart_y: i32,
        quart_z: i32,
    ) -> u32 {
        let mut context = Context::new(self.cache_count);
        BiomeManager::from_zoom_seed(source, self.zoom_seed)
            .with_registry(self.features.biomes.as_deref())
            .noise_biome(&self.router, &mut context, quart_x, quart_y, quart_z)
    }

    /// `BiomeSource.findClosestBiome3d` 的噪声群系搜索，按水平螺旋和交错高度顺序。
    ///
    /// Noise-biome search in `BiomeSource.findClosestBiome3d` order: horizontal
    /// spiral, with alternating heights at each point.
    pub fn find_closest_biome_3d(
        &self,
        origin: (i32, i32, i32),
        matches: impl Fn(u32) -> bool,
    ) -> Option<((i32, i32, i32), u32)> {
        if !self
            .biome_source()
            .possible_biomes()
            .into_iter()
            .any(|name| self.biome_id(name).is_ok_and(&matches))
        {
            return None;
        }
        const HORIZONTAL_STEP: i32 = 32;
        const VERTICAL_STEP: i32 = 64;
        const RADIUS: i32 = 6400 / HORIZONTAL_STEP;
        let min_y = self.level_min_y + 1;
        let max_y = self.level_min_y + self.level_height;
        let y = origin.1.clamp(min_y, max_y);
        let heights: Vec<i32> = std::iter::once(y)
            .chain((1..=(max_y - min_y) / VERTICAL_STEP).flat_map(|n| {
                let delta = n * VERTICAL_STEP;
                [y + delta, y - delta]
            }))
            .filter(|y| (min_y..=max_y).contains(y))
            .collect();
        let offsets = std::iter::once((0, 0)).chain((1..=RADIUS).flat_map(|r| {
            (1 - r..=r)
                .map(move |z| (r, z))
                .chain((-r..r).rev().map(move |x| (x, r)))
                .chain((-r..r).rev().map(move |z| (-r, z)))
                .chain((1 - r..=r).map(move |x| (x, -r)))
        }));
        let mut context = Context::new(self.cache_count);
        let manager = self.biome_manager();
        for (dx, dz) in offsets {
            let x = origin.0.wrapping_add(dx * HORIZONTAL_STEP);
            let z = origin.2.wrapping_add(dz * HORIZONTAL_STEP);
            for &y in &heights {
                let biome = manager.noise_biome(&self.router, &mut context, x >> 2, y >> 2, z >> 2);
                if matches(biome) {
                    return Some(((x, y, z), biome));
                }
            }
        }
        None
    }

    /// `WorldGenRegion.random`：`worldgen_region_random` 在中心区块世界原点（y = 0）取的源。
    ///
    /// `WorldGenRegion.random`: the `worldgen_region_random` source at the center chunk's
    /// world origin (y = 0).
    pub fn region_random_at(&self, chunk_x: i32, chunk_z: i32) -> crate::random::Random {
        self.region_random.at(chunk_x * 16, 0, chunk_z * 16)
    }

    /// 清掉群系参数表 R 树的 `lastResult`。结构起点判定里的单点群系查询会改写它，
    /// 计算池各区块到达顺序不定；地形生成前先清掉才能与调度无关。
    ///
    /// Clear the biome parameter list's R-tree `lastResult`: structure-start
    /// single-point biome queries mutate it, and chunk arrival order varies.
    pub fn reset_biome_state(&self) {
        self.biome_source().reset();
    }

    /// 这个生成器的维度参数里，区块高度的那两项：`(min_y, height)`。
    /// The chunk-height pair of this generator: `(min_y, height)`.
    pub fn level_bounds(&self) -> (i32, i32) {
        (self.level_min_y, self.level_height)
    }

    /// `ChunkStatus.FEATURES`：`ChunkGenerator.applyBiomeDecoration`。
    ///
    /// 输入是中心加 8 个邻居到 CARVERS 阶段的结果；输出 9 个区块改成 FEATURES
    /// 阶段之后的样子，以及给 8 个邻居的写增量。见
    /// [`crate::feature::run::FeatureContext`] 的两个过渡开关。
    pub fn features(
        &self,
        input: &crate::feature::FeatureChunks,
        steps_mask: i32,
        allowed_kinds: Option<&[String]>,
    ) -> Result<crate::feature::FeatureResult, String> {
        self.features_with_structures(input, steps_mask, allowed_kinds, None)
            .map(|(result, _)| result)
    }

    /// [`Self::features`] 加上 `applyBiomeDecoration` 里「每 step 先放结构件」的那一段。
    ///
    /// `features` plus vanilla's per-step structure placement.
    pub fn features_with_structures(
        &self,
        input: &crate::feature::FeatureChunks,
        steps_mask: i32,
        allowed_kinds: Option<&[String]>,
        structures: Option<&crate::structure::place_step::StructurePlacement<'_>>,
    ) -> Result<
        (
            crate::feature::FeatureResult,
            Option<crate::structure::place_step::PlaceStats>,
        ),
        String,
    > {
        self.decorate(
            input,
            input.blocks.each_ref(),
            steps_mask,
            allowed_kinds,
            structures,
            None,
        )
        .map(|(mut result, layers, stats)| {
            result.blocks = layers
                .each_ref()
                .map(crate::feature::ChunkLayers::to_blocks);
            (result, stats)
        })
    }

    pub fn features_flat(
        &self,
        input: &crate::feature::FeatureChunks,
        steps_mask: i32,
        allowed_kinds: Option<&[String]>,
        structures: Option<&crate::structure::place_step::StructurePlacement<'_>>,
        flat: &crate::feature::flat::FlatDecoration<'_>,
    ) -> Result<
        (
            crate::feature::FeatureResult,
            Option<crate::structure::place_step::PlaceStats>,
        ),
        String,
    > {
        self.decorate(
            input,
            input.blocks.each_ref(),
            steps_mask,
            allowed_kinds,
            structures,
            Some(flat),
        )
        .map(|(mut result, layers, stats)| {
            result.blocks = layers
                .each_ref()
                .map(crate::feature::ChunkLayers::to_blocks);
            (result, stats)
        })
    }

    /// 跑一遍 `applyBiomeDecoration`，方块从 `blocks` 读（`input.blocks` 不看）。写过的层
    /// 以 [`ChunkLayers`](crate::feature::ChunkLayers) 交出，结果里的 `blocks` 留空，
    /// 这样共享的地形快照不用整份复制。
    ///
    /// Run `applyBiomeDecoration` reading blocks from `blocks` (`input.blocks` is ignored).
    /// Written layers come back as [`ChunkLayers`](crate::feature::ChunkLayers) and the
    /// result's own `blocks` stay empty, so shared terrain snapshots need no full copy.
    pub fn decorate<'a>(
        &'a self,
        input: &'a crate::feature::FeatureChunks,
        blocks: [&'a crate::feature::ChunkBlocks; 9],
        steps_mask: i32,
        allowed_kinds: Option<&[String]>,
        structures: Option<&crate::structure::place_step::StructurePlacement<'_>>,
        flat: Option<&crate::feature::flat::FlatDecoration<'_>>,
    ) -> Result<
        (
            crate::feature::FeatureResult,
            [crate::feature::ChunkLayers<'a>; 9],
            Option<crate::structure::place_step::PlaceStats>,
        ),
        String,
    > {
        let biomes = self.biome_manager();
        // `WorldGenRegion.random`：`getOrCreateRandomFactory("worldgen_region_random")`
        // 在中心区块的**世界原点**（`center.getWorldPosition()`）上取一个随机源。
        // 整个 `features` 调用共用这一个。
        //
        // 注意它是**裸 `RandomSource`**，不是 `WorldgenRandom`：官方
        // `WorldGenRegion.random` 的静态类型就是 `RandomSource`，
        // `MossyCarpetBlock.placeAt` 调 `nextBoolean()` 走的是
        // `XoroshiroRandomSource.nextBoolean() = (nextLong() & 1) != 0`（long 的低位）。
        // 包成 `WorldgenRandom` 会走 `next(1)`（高位），序列完全不同。
        //
        // `WorldGenRegion.random`: the `worldgen_region_random` factory sampled at
        // `center.getPos().getWorldPosition()`, which is
        // `new BlockPos(minBlockX, 0, minBlockZ)` — **y is always 0**, not the dimension's
        // minimum Y. It is a **bare `RandomSource`**, not a `WorldgenRandom`:
        // `MossyCarpetBlock.placeAt`'s `nextBoolean()` is
        // `XoroshiroRandomSource.nextBoolean() = (nextLong() & 1) != 0` (the low bit).
        // Wrapping it in `WorldgenRandom` would use `next(1)` (the high bit).
        let factory = flat.map_or(self.region_random, |_| {
            Compiler::new(self.seed, false).random_factory("minecraft:worldgen_region_random")
        });
        let region_random = factory.at(input.center_x * 16, 0, input.center_z * 16);
        let context = crate::feature::run::FeatureContext {
            registry: &self.features,
            flat,
            samplers: &self.router,
            biomes: &biomes,
            settings: &self.settings,
            seed: self.seed,
            dimension: self.feature_dimension,
            steps_mask,
            allowed_kinds,
            region_random: &region_random,
            structures,
        };
        let (result, layers) = crate::feature::run::features_with_blocks(input, blocks, &context)?;
        let stats = structures.map(|placement| placement.total_stats());
        Ok((result, layers, stats))
    }

    /// 地物注册表，对拍报告统计用。
    pub fn feature_registry(&self) -> &crate::feature::registry::Registry {
        &self.features
    }

    fn worldgen_noises(&self) -> &NoiseRegistry {
        &self.noises
    }
}

/// `Blocks.LAVA.defaultBlockState()`。
fn lava_state() -> Result<u32, String> {
    Ok(block_by_name("minecraft:lava")
        .ok_or("missing minecraft:lava")?
        .default_state)
}

/// `NoiseGeneratorSettings` 的原始 JSON 里，含水层配置、默认方块和默认流体都还没进
/// [`Settings`]，这里再读一次。
fn parse_settings(
    worldgen: &Worldgen,
    settings_id: &str,
) -> Result<serde_json::Map<String, Value>, String> {
    // `noise_settings` 已经在 `Worldgen::raw` 里，直接取这一条。原先这里把整份
    // `worldgen.json`（4.4 MB）重新解析一遍只为一个几 KB 的对象，每条生成线程建
    // `Generator` 时都要付一次，起服时线程数一多就是几十次全量解析。
    // `noise_settings` already lives in `Worldgen::raw`; take just that entry. This used
    // to re-parse the whole `worldgen.json` (4.4 MB) for a few KB object on every
    // `Generator` built per generation thread, i.e. dozens of full parses at startup.
    worldgen
        .raw()
        .get("noise_settings")
        .and_then(|value| value.get(settings_id))
        .and_then(Value::as_object)
        .cloned()
        .ok_or_else(|| format!("unknown noise settings {settings_id}"))
}

fn block_state(value: Option<&Value>) -> Result<u32, String> {
    let name = value
        .and_then(Value::as_str)
        .ok_or("missing block in noise settings")?;
    Ok(block_by_name(name)
        .ok_or_else(|| format!("unknown block {name}"))?
        .default_state)
}

/// 按官方 `Aquifer.Config.CODEC` 的字段名解析，用同一个编译器编译六条函数。
fn parse_aquifer(
    value: &Value,
    noises: &NoiseRegistry,
    registry: &FunctionRegistry,
    compiler: &mut Compiler,
) -> Result<AquiferFunctions, String> {
    let object = value
        .as_object()
        .ok_or("aquifers must be an object")?
        .clone();
    let raw_functions: serde_json::Map<String, Value> = object.clone().into_iter().collect();
    let mut entries: HashMap<String, Ref> = registry
        .ids()
        .map(|id| (id.to_owned(), Ref::clone(registry.get(id).expect("刚问过"))))
        .collect();
    let mut resolving = std::collections::HashSet::new();
    let mut field = |name: &str| -> Result<Sampler, String> {
        let value = object
            .get(name)
            .ok_or_else(|| format!("missing aquifer field {name}"))?;
        let function = density::parse(value, &raw_functions, noises, &mut entries, &mut resolving)
            .map_err(|error| format!("aquifer field {name}: {error}"))?;
        Ok(compiler.compile(&function))
    };
    Ok(AquiferFunctions {
        barrier: field("barrier")?,
        fluid_level_floodedness: field("fluid_level_floodedness")?,
        fluid_level_spread: field("fluid_level_spread")?,
        lava: field("lava")?,
        exclusion: field("exclusion")?,
        surface_level: field("surface_level")?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 直接从 `Worldgen::raw` 取 `noise_settings` 必须和「整份文档重新解析一遍」
    /// 得到的那一条逐项相同；这是去掉那次全量解析后的回归保护。
    ///
    /// Taking `noise_settings` from `Worldgen::raw` must equal the entry obtained by
    /// re-parsing the whole document; this guards the removed full parse.
    #[test]
    fn settings_match_a_fresh_full_parse() {
        let worldgen = Worldgen::load().expect("能读数据");
        let root: Value =
            serde_json::from_str(mc_bamboo_data::worldgen::WORLDGEN).expect("worldgen json parses");
        for id in worldgen.settings_ids() {
            let fast = parse_settings(&worldgen, id).expect("settings in raw");
            let fresh = root
                .get("noise_settings")
                .and_then(|value| value.get(id))
                .and_then(Value::as_object)
                .expect("settings in the document");
            assert_eq!(&fast, fresh, "{id} 的 noise_settings 不一致");
        }
    }

    /// 只求可能为正的行、矿脉只求用得到的部分，和官方那样整块求值逐格相同，流体更新位置也相同。
    /// 三个维度的函数都要真的走到省略的那条路。
    ///
    /// Sampling only the rows that may be positive and only the used parts of the veins gives the
    /// same blocks and fluid updates as evaluating everything like vanilla. The functions of all
    /// three dimensions must actually qualify for the shortcut.
    #[test]
    fn trimmed_sampling_matches_the_full_volume() {
        let data = Worldgen::shared().unwrap();
        for (dimension, chunks) in [
            (Dimension::Overworld, 12),
            (Dimension::Nether, 3),
            (Dimension::End, 6),
        ] {
            for seed in [20_261_116, -7] {
                let trimmed = Generator::for_dimension(data, dimension, seed).unwrap();
                let mut full = Generator::for_dimension(data, dimension, seed).unwrap();
                assert!(trimmed.trim_density && trimmed.material.veins_are_isolated());
                full.trim_density = false;
                full.material.share_veins();
                for step in 0..chunks {
                    let (x, z) = (step * 37 - 200, step * step * 11 - 90);
                    let sample = |generator: &Generator| {
                        let region = generator.biome_region(x, z).unwrap();
                        generator
                            .terrain_with_region_and_post_processing(
                                x,
                                z,
                                Stage::Carvers,
                                None,
                                &region,
                            )
                            .unwrap()
                    };
                    let (a, b) = (sample(&trimmed), sample(&full));
                    assert!(a.blocks == b.blocks, "{dimension:?} {seed} {x} {z}");
                    assert_eq!(a.post_processing, b.post_processing);
                }
            }
        }
    }

    #[test]
    fn generator_reuses_the_world_zoom_seed_for_region_lookups() {
        let data = Worldgen::shared().unwrap();
        let generator = Generator::new(data, 0).unwrap();
        let zoom = 0x7A_0B_81_A1_F5_70_55_AF_i64;
        assert_eq!(generator.zoom_seed, zoom);
        for (x, y, z) in [(0, 64, 0), (-65, -12, 134), (114, 198, -97)] {
            let (qx, qy, qz) = crate::biome_manager::fiddled_corner(zoom, x, y, z);
            assert_eq!(
                generator.region_biome(x, y, z),
                generator.region_noise_biome(qx, qy, qz)
            );
        }
    }

    #[test]
    fn single_biome_queries_keep_their_ids_after_the_chunk_cache_is_ready() {
        let data = Worldgen::shared().unwrap();
        let generator = Generator::new(data, 1234).unwrap();
        let sample = || {
            (-8..8)
                .map(|x| generator.uncached_noise_biome(x * 127, 16, x * 79))
                .collect::<Vec<_>>()
        };
        let before = sample();
        assert!(before.windows(2).any(|pair| pair[0] != pair[1]));
        generator.biomes(0, 0).unwrap();
        assert!(generator.biome_leaf_ids.get().is_some());
        assert_eq!(sample(), before);
        let other = data.preset("minecraft:nether").unwrap().fork();
        let id = generator.uncached_noise_biome_in(&other, 0, 0, 0);
        assert!(
            mc_bamboo_data::registries::biome::name_of(id as i32)
                .is_some_and(|key| other.parameters().entries().any(|(_, s)| key == s))
        );
    }

    #[test]
    fn inserting_a_biome_reindexes_all_sources_but_preserves_terrain() {
        use crate::{biome_registry::BiomeRegistry, biome_temperature::BiomeClimate};
        use mc_bamboo_data::registries::biome;
        let core = Worldgen::shared().unwrap();
        let mut root: Value = serde_json::from_str(mc_bamboo_data::worldgen::WORLDGEN).unwrap();
        root["biome_features"]["probe:aaa"] =
            serde_json::json!([["minecraft:end_island_decorated"]]);
        root["biome_carvers"]["probe:aaa"] = serde_json::json!([]);
        let mut entries = vec![("probe:aaa".to_string(), BiomeClimate::default())];
        entries.extend(
            biome::NAMES
                .iter()
                .enumerate()
                .map(|(id, &key)| (key.to_owned(), BiomeClimate::of(id as i32))),
        );
        let gameplay = (0..entries.len())
            .map(|id| crate::biome_registry::BiomeGameplay {
                spawns: Default::default(),
                costs: Vec::new(),
                creature_spawn_probability: (id as f32) / 100.0,
                snow_golem_melts: None,
                can_patrol: None,
                increased_fire_burnout: None,
            })
            .collect();
        let table = Arc::new(
            BiomeRegistry::new(entries, HashMap::new())
                .unwrap()
                .with_gameplay(gameplay)
                .unwrap(),
        );
        let weak = Arc::downgrade(&table);
        let changed =
            Worldgen::from_root_with_biomes(root.as_object().unwrap(), Some(table)).unwrap();
        assert_eq!(changed.features().biome_id("probe:aaa"), Some(0));
        assert_eq!(
            changed.features().biome_features(0, 0),
            ["minecraft:end_island_decorated"]
        );
        for dimension in Dimension::ALL {
            let a = Generator::for_dimension(core, dimension, 1234).unwrap();
            let b = Generator::for_dimension(&changed, dimension, 1234).unwrap();
            let cells = a.biomes(0, 0).unwrap();
            let other = b.biomes(0, 0).unwrap();
            let (animals, probability) = crate::gen_spawn::creature_spawns(&b, 0, 0, 0);
            assert!(animals.is_empty());
            assert_eq!(
                probability,
                (a.region_noise_biome(0, 0, 0) + 1) as f32 / 100.0
            );
            assert_eq!(cells.len(), other.len());
            for (original, shifted) in cells.iter().flatten().zip(other.iter().flatten()) {
                assert_eq!(*original + 1, *shifted);
            }
            assert_eq!(
                b.uncached_noise_biome(0, 0, 0),
                a.uncached_noise_biome(0, 0, 0) + 1
            );
            let expected = a.terrain(0, 0, Stage::Carvers).unwrap();
            let actual = b.terrain(0, 0, Stage::Carvers).unwrap();
            assert!(actual == expected, "{dimension:?}");
            assert_eq!(a.biomes(0, 0).unwrap(), cells);
        }
        drop(changed);
        assert!(weak.upgrade().is_none());
    }

    #[test]
    fn end_sections_match_individual_quart_samples() {
        let generator =
            Generator::for_dimension(Worldgen::shared().unwrap(), Dimension::End, 42).unwrap();
        for (cx, cz) in [(0, 0), (-64, 0), (100, -1), (-103, 7)] {
            let sections = generator.biomes(cx, cz).unwrap();
            for (section, cells) in sections.iter().enumerate() {
                assert_eq!(cells.len(), 64);
                for (index, &cell) in cells.iter().enumerate() {
                    let x = cx * 4 + (index / 16) as i32;
                    let y = section as i32 * 4 + (index / 4 % 4) as i32;
                    let z = cz * 4 + (index % 4) as i32;
                    assert_eq!(cell, generator.uncached_noise_biome(x, y, z));
                }
            }
        }
    }

    #[test]
    fn recycled_end_biome_cells_are_rewritten_for_every_column() {
        let generator =
            Generator::for_dimension(Worldgen::shared().unwrap(), Dimension::End, 42).unwrap();
        for (cx, cz) in [(0, 0), (100, -1), (-104, 7), (0, 0)] {
            let region = generator.biome_region(cx, cz).unwrap();
            for dx in -1..=1 {
                for dz in -1..=1 {
                    let x = (cx + dx) * 4;
                    let z = (cz + dz) * 4;
                    for y in 0..64 {
                        assert_eq!(
                            region.get(x, y, z),
                            Some(generator.uncached_noise_biome(x, y, z))
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn biome_views_share_cells_on_a_matching_cache_hit() {
        let generator = Generator::new(Worldgen::shared().unwrap(), 42).unwrap();
        generator.reset_biome_state();
        let first = generator.chunk_biomes(1, -2).unwrap();
        generator.reset_biome_state();
        let second = generator.chunk_biomes(1, -2).unwrap();
        assert!(std::ptr::eq(first.sections(), second.sections()));
    }

    #[test]
    fn overworld_biomes_are_a_whole_chunk() {
        let worldgen = Worldgen::load().expect("能读数据");
        let generator = Generator::new(&worldgen, 1).expect("能建生成器");
        let sections = generator.biomes(0, 0).expect("能生成群系");
        assert_eq!(sections.len(), 24);
        for section in sections {
            assert_eq!(section.len(), 64);
            assert!(section.iter().all(|id| (*id as usize) < 67));
        }
    }

    /// 真实的主世界数据上，按 `biome_region` 的顺序连着查几个相邻中心的 3×3：带缓存的
    /// `biomes` 每一步交回的群系格和留下的「上一次命中」都和从头算相同。相邻中心的 3×3
    /// 互相重叠，后面的中心大多走缓存。
    ///
    /// On the real overworld data, walk the 3×3 of several adjacent centres in
    /// `biome_region` order: at every step the cached `biomes` returns the same
    /// cells and leaves the same last hit as a from-scratch run. Adjacent 3×3s
    /// overlap, so later centres are mostly served from the cache.
    #[test]
    fn cached_biomes_match_a_fresh_computation_along_region_chains() {
        let worldgen = Worldgen::load().expect("能读数据");
        let generator = Generator::new(&worldgen, 20_261_116).expect("能建生成器");
        let source = generator
            .biome_source()
            .multi_noise()
            .expect("主世界是多噪声群系源");
        let parameters = source.parameters();
        for (center_x, center_z) in [(5, -3), (6, -3), (5, -2), (6, -2), (40, 17)] {
            let mut order = vec![(0, 0)];
            for dx in -1..=1 {
                for dz in -1..=1 {
                    if (dx, dz) != (0, 0) {
                        order.push((dx, dz));
                    }
                }
            }
            // 每个中心开头照 `with_generator` 清一次。
            // Each centre starts from a cleared state, like `with_generator`.
            let mut entering = None;
            for (dx, dz) in order {
                let (x, z) = (center_x + dx, center_z + dz);
                parameters.set_last_leaf(entering);
                let expected = generator
                    .multi_noise_biomes(source, x, z)
                    .expect("能从头算群系");
                let expected_last = parameters.last_leaf();
                parameters.set_last_leaf(entering);
                let cached = generator.biomes(x, z).expect("能生成群系");
                assert!(cached == *expected.sections, "区块 {x},{z} 的群系格不同");
                assert_eq!(parameters.last_leaf(), expected_last, "区块 {x},{z}");
                entering = expected_last;
            }
        }
    }

    /// 两条生成线程的 `Generator` 借用同一份只读地物注册表，不再各留一份副本。
    /// Generators on two compute threads borrow the same read-only feature registry
    /// instead of each owning a copy.
    #[test]
    fn generators_share_one_feature_registry() {
        let worldgen = Worldgen::shared().expect("shared worldgen loads");
        let first = Generator::new(worldgen, 1).expect("first generator");
        let second = Generator::new(worldgen, 2).expect("second generator");
        assert!(std::ptr::eq(
            first.feature_registry(),
            second.feature_registry()
        ));
        assert!(std::ptr::eq(first.feature_registry(), worldgen.features()));
    }

    /// 回归：种子 -1、区块 (52,-26) 在岩浆层上边界（y=-54）应给出水，而不是深板岩。
    /// 官方 `Aquifer.NoiseBasedAquifer.computeSubstance` 在最近格子给的是水、且正下方
    /// 全局流体是岩浆时，跳过压力计算直接返回水；缺失这段会误判成实心方块。
    /// Regression: seed -1, chunk (52,-26) at the lava-layer top (y=-54) must be water,
    /// not deepslate. Vanilla `computeSubstance` short-circuits to water when the nearest
    /// cell is water and the global fluid one block below is lava; without it a pressure
    /// check wrongly returns a solid block.
    #[test]
    fn aquifer_water_over_lava_boundary() {
        let worldgen = Worldgen::load().expect("能读数据");
        let generator = Generator::new(&worldgen, -1).expect("能建生成器");
        let layers = generator
            .terrain(52, -26, Stage::Noise)
            .expect("能生成地形");
        let water = block_by_name("minecraft:water")
            .expect("有水方块")
            .default_state;
        let min_y = worldgen
            .settings("minecraft:overworld")
            .expect("有主世界设置")
            .min_y;
        let local_y = (-54 - min_y) as usize;
        for z in 1..=3 {
            assert_eq!(
                layers[local_y][14 * 16 + z],
                state_cell(water),
                "y=-54 x=14 z={z}"
            );
        }
    }
}
