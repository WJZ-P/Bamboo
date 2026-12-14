//! 官方 `BiomeManager`：用世界种子混淆过的 zoom 种子，对 quart 格做八角插值。
//!
//! 地表规则的 `biomeGetter`（`BiomeManager::getBiome`）和雕刻器选群系都走这里。
//! 不启动服务端、不读存档，只用群系源（[`BiomeSource`]）在 quart 格上直接问。
//!
//! 对拍里两边都用「全部群系」做 `possibleBiomes`，正式接进游戏时要换成周围
//! 3×3 区块群系调色板的并集（那是 `BiomeCondition` 的静态优化，不影响逐格判定）。

use std::sync::{Mutex, OnceLock};

use mc_bamboo_data::registries::{biome, fluid};
use sha2::{Digest, Sha256};

use crate::{
    biome::BiomeSource,
    biome_temperature::BiomeClimate,
    climate::{Sampler, TargetPoint},
    math::{java_floor_div, quart_to_block},
    sampler::{Context, Sampler as DensitySampler},
};

/// `BiomeManager.obfuscateSeed(seed)`：SHA-256 摘要的前八字节按小端读成 long。
///
/// Guava 的 `hashLong` 用小端写八个 byte，`asLong` 再按小端读回来，所以结果是
/// `digest[0] | digest[1]<<8 | ...`，和这里一致。
pub fn obfuscate_seed(seed: i64) -> i64 {
    let digest = Sha256::digest(seed.to_le_bytes());
    let mut bytes = [0u8; 8];
    bytes.copy_from_slice(&digest[..8]);
    let mut value = 0_i64;
    for (index, byte) in bytes.iter().enumerate() {
        value |= i64::from(*byte) << (index * 8);
    }
    value
}

/// `BiomeManager` 的纯计算部分。
pub struct BiomeManager<'a> {
    source: BiomeSource<'a>,
    registry: Option<&'a crate::biome_registry::BiomeRegistry>,
    leaf_ids: &'a [Option<u32>],
    seed: i64,
    carver_climate: Option<&'a CarverClimate>,
}

/// 一次地表/雕刻扫描里的气候参数缓存。
///
/// `BiomeManager` 每次问群系都要在空的 `SamplerContext` 上重算六条气候密度函数，
/// 而地表逐列扫描会在同一批 quart 格上反复问。气候采样是纯函数
/// （不记忆的上下文、不取随机数），按 quart 坐标记下来即可。
///
/// **只缓存气候参数，不缓存群系**：查群系要过 `ParameterList` 的 R 树，而 R 树带着
/// `lastResult` 当平局时的初始候选，跳过一次查询就会改变后续查询的平局结果。
/// 所以每次仍照原来的顺序查表，只把前面那六次密度求值省掉。
#[derive(Debug)]
pub struct ClimateCache {
    /// 缓存的 quart 范围：`(min_x, min_y, min_z, 宽, 高, 深)`。
    shape: Option<(i32, i32, i32, i32, i32, i32)>,
    cells: Vec<Option<TargetPoint>>,
}

/// 一张表最多记多少个 quart 格；超过就直接不缓存，免得异常尺寸撑爆内存。
const CLIMATE_CACHE_LIMIT: usize = 1 << 20;

impl ClimateCache {
    /// 按一次扫描里会被问到的 quart 范围建表；范围外的坐标直接走原路径、不缓存。
    pub fn new(min_x: i32, min_y: i32, min_z: i32, size_x: i32, size_y: i32, size_z: i32) -> Self {
        let len = (size_x.max(0) as usize)
            .saturating_mul(size_y.max(0) as usize)
            .saturating_mul(size_z.max(0) as usize);
        let shape = (len > 0 && len <= CLIMATE_CACHE_LIMIT)
            .then_some((min_x, min_y, min_z, size_x, size_y, size_z));
        Self {
            shape,
            cells: Vec::new(),
        }
    }

    fn cell(&mut self, x: i32, y: i32, z: i32) -> Option<&mut Option<TargetPoint>> {
        let (min_x, min_y, min_z, size_x, size_y, size_z) = self.shape?;
        let dx = x.wrapping_sub(min_x);
        let dy = y.wrapping_sub(min_y);
        let dz = z.wrapping_sub(min_z);
        if dx < 0 || dy < 0 || dz < 0 || dx >= size_x || dy >= size_y || dz >= size_z {
            return None;
        }
        // 地表通常直接读邻区的群系格，只有回到气候采样时才需要分配。
        // Surface scans normally read region biomes. Allocate only for actual climate lookups.
        if self.cells.is_empty() {
            self.cells
                .resize(size_x as usize * size_y as usize * size_z as usize, None);
        }
        let index = (dx as usize * size_y as usize + dy as usize) * size_z as usize + dz as usize;
        self.cells.get_mut(index)
    }

    /// 命中就用记下的气候参数，没命中就按原顺序算一次。
    fn climate(
        &mut self,
        samplers: &crate::settings::Samplers,
        context: &mut Context,
        x: i32,
        y: i32,
        z: i32,
    ) -> TargetPoint {
        let Some(slot) = self.cell(x, y, z) else {
            return climate_at(samplers, context, x, y, z);
        };
        *slot.get_or_insert_with(|| climate_at(samplers, context, x, y, z))
    }
}

/// 一个生成器的种子和路由固定。相邻雕刻邻域重叠，按区块坐标复用 y=0 气候值。
/// A generator fixes the seed and router. Overlapping carver scans reuse y=0 climate values.
#[derive(Debug, Default)]
pub(crate) struct CarverClimate {
    rows: OnceLock<Box<[Mutex<ClimateRow>]>>,
}

const CARVER_SIDE: usize = 32;
type ClimateRow = [Option<ClimateEntry>; CARVER_SIDE];

#[derive(Debug, Clone, Copy)]
struct ClimateEntry {
    x: i32,
    z: i32,
    target: TargetPoint,
}

impl CarverClimate {
    fn get(&self, x: i32, z: i32, sample: impl FnOnce() -> TargetPoint) -> TargetPoint {
        let rows = self.rows.get_or_init(|| {
            (0..CARVER_SIDE)
                .map(|_| Mutex::new([None; CARVER_SIDE]))
                .collect()
        });
        // 冲突时直接算，避免让生成线程互等。群系树仍逐次查询以保留平局次序。
        // Recompute on contention. Always query the biome tree to preserve tie breaking.
        let Ok(mut row) = rows[z as usize % CARVER_SIDE].try_lock() else {
            return sample();
        };
        let slot = &mut row[x as usize % CARVER_SIDE];
        if let Some(entry) = slot.as_ref()
            && (entry.x, entry.z) == (x, z)
        {
            return entry.target;
        }
        let target = sample();
        *slot = Some(ClimateEntry { x, z, target });
        target
    }
}

impl<'a> BiomeManager<'a> {
    /// `source` 可以是 `&MultiNoiseBiomeSource`、`&TheEndBiomeSource` 或 [`BiomeSource`]。
    ///
    /// `source` may be a `&MultiNoiseBiomeSource`, a `&TheEndBiomeSource` or a
    /// [`BiomeSource`].
    pub fn new(source: impl Into<BiomeSource<'a>>, world_seed: i64) -> Self {
        Self::from_zoom_seed(source, obfuscate_seed(world_seed))
    }

    pub(crate) fn from_zoom_seed(source: impl Into<BiomeSource<'a>>, seed: i64) -> Self {
        Self {
            source: source.into(),
            registry: None,
            leaf_ids: &[],
            seed,
            carver_climate: None,
        }
    }

    pub(crate) fn with_registry(
        mut self,
        registry: Option<&'a crate::biome_registry::BiomeRegistry>,
    ) -> Self {
        self.registry = registry;
        self
    }

    // 只借用当前生成器同一张气候树的缓存，外部传入的群系源可能有其他叶子顺序。
    // Only borrow ids from this generator's tree. External sources can have a different leaf order.
    pub(crate) fn with_leaf_ids(mut self, ids: &'a [Option<u32>]) -> Self {
        self.leaf_ids = ids;
        self
    }

    pub(crate) fn with_carver_climate(mut self, cache: &'a CarverClimate) -> Self {
        self.carver_climate = Some(cache);
        self
    }

    pub(crate) fn carver_biome(&self, samplers: &crate::settings::Samplers, x: i32, z: i32) -> u32 {
        let (qx, qz) = (
            java_floor_div(x.wrapping_mul(16), 4),
            java_floor_div(z.wrapping_mul(16), 4),
        );
        if let (BiomeSource::MultiNoise(source), Some(cache)) = (self.source, self.carver_climate) {
            let target = cache.get(x, z, || {
                climate_at(samplers, &mut Context::uncached(), qx, 0, qz)
            });
            self.multi_id(source, target)
        } else {
            self.noise_biome(samplers, &mut Context::uncached(), qx, 0, qz)
        }
    }

    #[inline]
    fn multi_id(&self, source: &crate::biome::MultiNoiseBiomeSource, target: TargetPoint) -> u32 {
        let parameters = source.parameters();
        let leaf = parameters.find_leaf(target);
        match self.leaf_ids.get(leaf) {
            Some(Some(id)) => *id,
            _ => self.id(parameters.value_of(leaf)),
        }
    }

    /// 按这次生成绑定的群系表把名字换成编号。
    /// Map a biome name to its id in the table this generation is bound to.
    #[inline]
    pub(crate) fn id(&self, name: &str) -> u32 {
        match self.registry {
            Some(table) => table
                .id(name)
                .unwrap_or_else(|| table.id("minecraft:plains").unwrap_or_default()),
            None => biome_id(name),
        }
    }

    /// 群系源本身。
    /// The biome source itself.
    pub fn source(&self) -> BiomeSource<'a> {
        self.source
    }

    /// `getBiome(x, y, z)` 的带缓存版本，气候参数走 `cache`。
    ///
    /// 没传缓存时走的路径和 [`Self::biome`] 完全一样。
    pub fn biome_cached(
        &self,
        samplers: &crate::settings::Samplers,
        context: &mut Context,
        x: i32,
        y: i32,
        z: i32,
        cache: Option<&mut ClimateCache>,
    ) -> u32 {
        let quart = self.fiddled_corner(x, y, z);
        let source = match self.source {
            BiomeSource::MultiNoise(source) => source,
            BiomeSource::TheEnd(_) => {
                return self.noise_biome(samplers, context, quart.0, quart.1, quart.2);
            }
        };
        let target = match cache {
            Some(cache) => cache.climate(samplers, context, quart.0, quart.1, quart.2),
            None => climate_at(samplers, context, quart.0, quart.1, quart.2),
        };
        self.multi_id(source, target)
    }

    /// `getNoiseBiome(quartX, quartY, quartZ)` 的带缓存版本。
    pub fn noise_biome_cached(
        &self,
        samplers: &crate::settings::Samplers,
        context: &mut Context,
        quart_x: i32,
        quart_y: i32,
        quart_z: i32,
        cache: &mut ClimateCache,
    ) -> u32 {
        let source = match self.source {
            BiomeSource::MultiNoise(source) => source,
            BiomeSource::TheEnd(_) => {
                return self.noise_biome(samplers, context, quart_x, quart_y, quart_z);
            }
        };
        let target = cache.climate(samplers, context, quart_x, quart_y, quart_z);
        self.multi_id(source, target)
    }

    /// `getBiome(x, y, z)`：返回群系注册表 ID。
    ///
    /// 官方的 `BiomeResolver` 在这里是 `createUncachedResolver`，对应一个空的、
    /// 不记忆的 `SamplerContext`；世界生成的其它步骤不会改这个上下文。
    pub fn biome(
        &self,
        samplers: &crate::settings::Samplers,
        context: &mut Context,
        x: i32,
        y: i32,
        z: i32,
    ) -> u32 {
        let (cx, cy, cz) = self.fiddled_corner(x, y, z);
        self.noise_biome(samplers, context, cx, cy, cz)
    }

    /// `BiomeManager.getBiome` 的八角插值：按 `biomeZoomSeed` 选出最近的 quart 角。
    fn fiddled_corner(&self, x: i32, y: i32, z: i32) -> (i32, i32, i32) {
        fiddled_corner(self.seed, x, y, z)
    }

    /// `getNoiseBiome(quartX, quartY, quartZ)`：雕刻器选邻域群系用。
    pub fn noise_biome(
        &self,
        samplers: &crate::settings::Samplers,
        context: &mut Context,
        quart_x: i32,
        quart_y: i32,
        quart_z: i32,
    ) -> u32 {
        match self.source {
            BiomeSource::MultiNoise(source) => {
                let target = climate_at(samplers, context, quart_x, quart_y, quart_z);
                self.multi_id(source, target)
            }
            // `TheEndBiomeSource.getNoiseBiome` 只问 `erosion`，而且问的是区块中心附近
            // 的固定点，不是这个 quart 格本身。
            // `TheEndBiomeSource.getNoiseBiome` only asks `erosion`, and at a fixed
            // point near the chunk centre rather than at this quart cell.
            BiomeSource::TheEnd(source) => {
                self.id(source.biome(&samplers.erosion, context, (quart_x, quart_y, quart_z)))
            }
        }
    }
}

/// `BiomeManager.getBiome` 里那段八角插值：返回被选中的 quart 角。
///
/// 单独拿出来是因为 `WorldGenRegion` 那条路径要先用它定位 quart 角，再去区块里读格子。
///
/// The octant interpolation inside `BiomeManager.getBiome`: returns the chosen quart
/// corner. Split out because the `WorldGenRegion` path locates the quart corner first
/// and then reads that cell out of the chunk.
pub fn fiddled_corner(zoom_seed: i64, x: i32, y: i32, z: i32) -> (i32, i32, i32) {
    let quart_x = java_floor_div(x.wrapping_sub(2), 4);
    let quart_y = java_floor_div(y.wrapping_sub(2), 4);
    let quart_z = java_floor_div(z.wrapping_sub(2), 4);
    let fraction_x = ((x.wrapping_sub(2)) & 3) as f64 / 4.0;
    let fraction_y = ((y.wrapping_sub(2)) & 3) as f64 / 4.0;
    let fraction_z = ((z.wrapping_sub(2)) & 3) as f64 / 4.0;

    let mut best = 0_u32;
    let mut best_distance = f64::INFINITY;
    for corner in 0..8 {
        let low_x = corner & 4 == 0;
        let low_y = corner & 2 == 0;
        let low_z = corner & 1 == 0;
        let cx = if low_x { quart_x } else { quart_x + 1 };
        let cy = if low_y { quart_y } else { quart_y + 1 };
        let cz = if low_z { quart_z } else { quart_z + 1 };
        let fx = if low_x { fraction_x } else { fraction_x - 1.0 };
        let fy = if low_y { fraction_y } else { fraction_y - 1.0 };
        let fz = if low_z { fraction_z } else { fraction_z - 1.0 };
        let distance = fiddled_distance(zoom_seed, cx, cy, cz, fx, fy, fz);
        // 官方是「严格小于」才换：等距时保留第一个角。
        if distance < best_distance {
            best = corner;
            best_distance = distance;
        }
    }

    (
        if best & 4 == 0 { quart_x } else { quart_x + 1 },
        if best & 2 == 0 { quart_y } else { quart_y + 1 },
        if best & 1 == 0 { quart_z } else { quart_z + 1 },
    )
}

fn climate_at(
    samplers: &crate::settings::Samplers,
    context: &mut Context,
    quart_x: i32,
    quart_y: i32,
    quart_z: i32,
) -> TargetPoint {
    let sampler = Sampler {
        temperature: &samplers.temperature,
        humidity: &samplers.vegetation,
        continentalness: &samplers.continents,
        erosion: &samplers.erosion,
        depth: &samplers.depth,
        weirdness: &samplers.ridges,
    };
    let _ = quart_to_block;
    sampler.sample(context, quart_x, quart_y, quart_z)
}

/// 群系 ID 到名字。越界时按平原算，和 `biome_temperature` 的处理一致。
pub fn biome_name(id: u32) -> &'static str {
    biome::NAMES
        .get(id as usize)
        .copied()
        .unwrap_or("minecraft:plains")
}

/// 名字到注册表 ID。
pub fn biome_id(name: &str) -> u32 {
    biome::NAMES
        .iter()
        .position(|id| *id == name)
        .unwrap_or(biome::PLAINS as usize) as u32
}

/// `Biome.coldEnoughToSnow(pos, seaLevel)`。
pub fn cold_enough_to_snow(id: u32, x: i32, y: i32, z: i32, sea_level: i32) -> bool {
    BiomeClimate::of(id as i32).cold_enough_to_snow(x, y, z, sea_level)
}

/// `Biome.getTemperature(pos, seaLevel)`。
pub fn biome_temperature(id: u32, x: i32, y: i32, z: i32, sea_level: i32) -> f32 {
    BiomeClimate::of(id as i32).temperature_at(x, y, z, sea_level)
}

/// 方块状态的 `FluidState.isEmpty()`，用注册表里的流体 ID 判断。
pub fn fluid_is_empty(state: u32) -> bool {
    mc_bamboo_data::state_fluid(state).fluid == fluid::EMPTY
}

/// 按状态 ID 判断 `BlockState.isAir()`。
pub fn is_air(state: u32) -> bool {
    mc_bamboo_data::state_facts(state) & mc_bamboo_data::facts::AIR != 0
}

/// `BiomeManager.getFiddledDistance`。
fn fiddled_distance(seed: i64, x: i32, y: i32, z: i32, fx: f64, fy: f64, fz: f64) -> f64 {
    let mut value = seed;
    for coordinate in [x, y, z, x, y, z] {
        value = lcg_next(value, i64::from(coordinate));
    }
    let dx = fiddle(value);
    value = lcg_next(value, seed);
    let dy = fiddle(value);
    value = lcg_next(value, seed);
    let dz = fiddle(value);
    (fx + dx) * (fx + dx) + (fy + dy) * (fy + dy) + (fz + dz) * (fz + dz)
}

/// `LinearCongruentialGenerator.next(seed, salt)`。
fn lcg_next(state: i64, salt: i64) -> i64 {
    state
        .wrapping_mul(6_364_136_223_846_793_005)
        .wrapping_add(1_442_695_040_888_963_407)
        .wrapping_mul(state)
        .wrapping_add(salt)
}

fn fiddle(value: i64) -> f64 {
    let shifted = ((value as u64) >> 24) as i64;
    ((shifted.rem_euclid(1024) as f64) / 1024.0 - 0.5) * 0.9
}

/// `Climate.Sampler.sample` 的名字重导出，省得调用方再列六个采样器。
pub fn climate_sampler<'a>(samplers: &'a crate::settings::Samplers) -> Sampler<'a> {
    Sampler {
        temperature: &samplers.temperature,
        humidity: &samplers.vegetation,
        continentalness: &samplers.continents,
        erosion: &samplers.erosion,
        depth: &samplers.depth,
        weirdness: &samplers.ridges,
    }
}

#[cfg(test)]
/// 一个 quart 角的三条扰动（`getFiddledDistance` 里的 `d0`、`d1`、`d2`）。只和种子、角的
/// quart 坐标有关，和要查的那一格在角里的位置无关。
///
/// The three fiddles of one quart corner (`d0`, `d1`, `d2` in `getFiddledDistance`). They
/// depend only on the seed and the corner's quart coordinates, not on the queried cell.
fn corner_fiddles(seed: i64, x: i32, y: i32, z: i32) -> [f64; 3] {
    let mut value = seed;
    for coordinate in [x, y, z, x, y, z] {
        value = lcg_next(value, i64::from(coordinate));
    }
    let dx = fiddle(value);
    value = lcg_next(value, seed);
    let dy = fiddle(value);
    value = lcg_next(value, seed);
    let dz = fiddle(value);
    [dx, dy, dz]
}

/// 一个起点 quart 的八个角的扰动，按 [`fiddled_corner`] 的角顺序（x 外、y 中、z 内，
/// 先低后高）。线性同余的前三步只看 x、x y、x y z，同一个前缀的角共用，结果和逐角调用
/// [`corner_fiddles`] 逐位相同。
///
/// The fiddles of a base quart's eight corners, in [`fiddled_corner`]'s order (x outer,
/// y middle, z inner, low before high). The first three LCG steps only see x, x y and
/// x y z, so corners sharing a prefix share those steps; bit-identical to calling
/// [`corner_fiddles`] per corner.
fn cell_fiddles(seed: i64, quart_x: i32, quart_y: i32, quart_z: i32) -> [[f64; 3]; 8] {
    let mut fiddles = [[0.0; 3]; 8];
    for (step_x, x) in [quart_x, quart_x + 1].into_iter().enumerate() {
        let after_x = lcg_next(seed, i64::from(x));
        for (step_y, y) in [quart_y, quart_y + 1].into_iter().enumerate() {
            let after_y = lcg_next(after_x, i64::from(y));
            for (step_z, z) in [quart_z, quart_z + 1].into_iter().enumerate() {
                let mut value = lcg_next(after_y, i64::from(z));
                for coordinate in [x, y, z] {
                    value = lcg_next(value, i64::from(coordinate));
                }
                let dx = fiddle(value);
                value = lcg_next(value, seed);
                let dy = fiddle(value);
                value = lcg_next(value, seed);
                let dz = fiddle(value);
                fiddles[step_x * 4 + step_y * 2 + step_z] = [dx, dy, dz];
            }
        }
    }
    fiddles
}

/// 缓存多少个起点 quart。2 的幂。
/// How many base quarts are cached. A power of two.
const CORNER_CACHE_SLOTS: usize = 64;

/// 还没算过这个格内位置。 / This in-cell position has not been computed yet.
const UNKNOWN_CORNER: u8 = u8::MAX;

#[derive(Debug, Clone, Copy)]
struct CornerSlot {
    /// `(种子, 起点 quart)`；`None` 表示空槽。 / `(seed, base quart)`; `None` is empty.
    key: Option<(i64, i32, i32, i32)>,
    /// 八个角的扰动，角的顺序和 [`fiddled_corner`] 一样。
    /// The eight corners' fiddles, in [`fiddled_corner`]'s corner order.
    fiddles: [[f64; 3]; 8],
    /// 这一格在起点 quart 里的 64 个位置各自选中的角；[`UNKNOWN_CORNER`] 表示还没算。
    /// The corner chosen for each of the 64 in-cell positions; [`UNKNOWN_CORNER`] if not
    /// computed yet.
    chosen: [u8; 64],
}

/// [`fiddled_corner`] 的带缓存版本，答案逐位相同。
///
/// 八角插值的大头是每个角九次线性同余和三次扰动，而这些只取决于种子和起点 quart
/// （`(x - 2) >> 2` 这一组）；选哪个角只再取决于这一格在起点 quart 里的位置
/// （`(x - 2) & 3` 这一组，共 64 种）。自然刷怪在同一高度、相邻几格反复问群系，起点 quart
/// 大多相同，所以按起点 quart 记下八个角的扰动和每个格内位置选中的角。没算过的格内位置照
/// 原来的算式、比较顺序和「严格小于才换」现算一次。
///
/// A cached [`fiddled_corner`] with bit-identical answers. Most of the octant
/// interpolation is nine LCG steps and three fiddles per corner, which depend only on the
/// seed and the base quart (`(x - 2) >> 2`); the chosen corner additionally depends only
/// on the in-cell position (`(x - 2) & 3`, 64 cases). Natural spawning asks neighbouring
/// cells at one height over and over, mostly sharing the base quart, so the corners'
/// fiddles and each in-cell position's choice are remembered per base quart. A position
/// not seen yet is computed with the original formula, order and strict "less than".
#[derive(Debug, Clone)]
pub struct CornerCache {
    slots: [CornerSlot; CORNER_CACHE_SLOTS],
}

impl Default for CornerCache {
    fn default() -> Self {
        Self::new()
    }
}

impl CornerCache {
    /// 空表。`const`：线程本地变量可以常量初始化，访问时不用检查懒初始化。
    ///
    /// An empty table. `const`, so a thread-local can be constant-initialised and skip
    /// the lazy-initialisation check on access.
    pub const fn new() -> Self {
        const EMPTY: CornerSlot = CornerSlot {
            key: None,
            fiddles: [[0.0; 3]; 8],
            chosen: [UNKNOWN_CORNER; 64],
        };
        Self {
            slots: [EMPTY; CORNER_CACHE_SLOTS],
        }
    }

    /// 同 [`fiddled_corner`]。 / Same as [`fiddled_corner`].
    pub fn fiddled_corner(&mut self, zoom_seed: i64, x: i32, y: i32, z: i32) -> (i32, i32, i32) {
        let quart_x = java_floor_div(x.wrapping_sub(2), 4);
        let quart_y = java_floor_div(y.wrapping_sub(2), 4);
        let quart_z = java_floor_div(z.wrapping_sub(2), 4);
        let (inner_x, inner_y, inner_z) = (
            x.wrapping_sub(2) & 3,
            y.wrapping_sub(2) & 3,
            z.wrapping_sub(2) & 3,
        );

        let hash = (quart_x as u32).wrapping_mul(0x9E37_79B1)
            ^ (quart_y as u32).wrapping_mul(0x85EB_CA77)
            ^ (quart_z as u32).wrapping_mul(0xC2B2_AE3D);
        let slot = &mut self.slots[(hash >> 26) as usize & (CORNER_CACHE_SLOTS - 1)];
        let key = (zoom_seed, quart_x, quart_y, quart_z);
        if slot.key != Some(key) {
            slot.fiddles = cell_fiddles(zoom_seed, quart_x, quart_y, quart_z);
            slot.chosen = [UNKNOWN_CORNER; 64];
            slot.key = Some(key);
        }

        let inner = (inner_x * 16 + inner_y * 4 + inner_z) as usize;
        if slot.chosen[inner] == UNKNOWN_CORNER {
            let fraction_x = inner_x as f64 / 4.0;
            let fraction_y = inner_y as f64 / 4.0;
            let fraction_z = inner_z as f64 / 4.0;
            let mut best = 0_u8;
            let mut best_distance = f64::INFINITY;
            for (corner, &[dx, dy, dz]) in slot.fiddles.iter().enumerate() {
                let fx = if corner & 4 == 0 {
                    fraction_x
                } else {
                    fraction_x - 1.0
                };
                let fy = if corner & 2 == 0 {
                    fraction_y
                } else {
                    fraction_y - 1.0
                };
                let fz = if corner & 1 == 0 {
                    fraction_z
                } else {
                    fraction_z - 1.0
                };
                // 和 `fiddled_distance` 同一个算式。 / The same formula as `fiddled_distance`.
                let distance =
                    (fx + dx) * (fx + dx) + (fy + dy) * (fy + dy) + (fz + dz) * (fz + dz);
                if distance < best_distance {
                    best = corner as u8;
                    best_distance = distance;
                }
            }
            slot.chosen[inner] = best;
        }
        let best = slot.chosen[inner];
        (
            if best & 4 == 0 { quart_x } else { quart_x + 1 },
            if best & 2 == 0 { quart_y } else { quart_y + 1 },
            if best & 1 == 0 { quart_z } else { quart_z + 1 },
        )
    }
}

/// 让 `DensitySampler` 在这个模块里可见，方便上面的类型别名。
#[allow(dead_code)]
type _DensitySampler = DensitySampler;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn climate_storage_waits_for_an_in_bounds_lookup() {
        let mut cache = ClimateCache::new(-3, -2, 1, 8, 100, 8);
        assert!(cache.cell(-4, 0, 1).is_none());
        assert_eq!(cache.cells.capacity(), 0);
        let point = TargetPoint::of([1.0; 6]);
        *cache.cell(4, 97, 8).unwrap() = Some(point);
        assert_eq!(*cache.cell(-3, -2, 1).unwrap(), None);
        assert_eq!(*cache.cell(4, 97, 8).unwrap(), Some(point));
        assert!(
            ClimateCache::new(0, 0, 0, i32::MAX, 2, 2)
                .cell(0, 0, 0)
                .is_none()
        );
    }

    #[test]
    fn overlapping_carver_scans_reuse_only_matching_cells() {
        let cache = CarverClimate::default();
        let mut samples = 0;
        for center in [0, 1, 32, 0] {
            for x in center - 8..=center + 8 {
                for z in -8..=8 {
                    let expected = TargetPoint::of([x as f32, z as f32, 0.0, 0.0, 0.0, 0.0]);
                    let result = cache.get(x, z, || {
                        samples += 1;
                        expected
                    });
                    assert_eq!(result, expected);
                }
            }
            if center == 1 {
                assert_eq!(samples, 18 * 17);
            }
        }
    }

    #[test]
    fn obfuscate_seed_matches_guava() {
        // Guava `Hashing.sha256().hashLong(0).asLong()`。
        assert_eq!(obfuscate_seed(0), 0x7A_0B_81_A1_F5_70_55_AF_u64 as i64);
    }

    /// 共用前缀算出的八个角和逐角算的一样。 / Shared-prefix corners match per-corner ones.
    #[test]
    fn cell_fiddles_match_per_corner_fiddles() {
        for seed in [0_i64, -1, 20_261_130, i64::MAX] {
            let seed = obfuscate_seed(seed);
            for (x, y, z) in [
                (0, 0, 0),
                (-1, 15, 7),
                (7_499_999, -17, -7_499_999),
                (3, 80, -4),
            ] {
                let all = cell_fiddles(seed, x, y, z);
                for (corner, fiddles) in all.iter().enumerate() {
                    let cx = x + i32::from(corner & 4 != 0);
                    let cy = y + i32::from(corner & 2 != 0);
                    let cz = z + i32::from(corner & 1 != 0);
                    assert_eq!(*fiddles, corner_fiddles(seed, cx, cy, cz));
                }
            }
        }
    }

    /// 带缓存的八角插值和原版本逐格一致：多个种子轮流用同一张表（槽位冲突、种子切换都要
    /// 走到），坐标含负数、quart 边界两侧和世界边界附近的大坐标。
    ///
    /// The cached interpolation matches the original cell by cell: several seeds share one
    /// table (slot collisions and seed switches), coordinates include negatives, both sides
    /// of quart borders and large values near the world border.
    #[test]
    fn the_corner_cache_matches_the_uncached_interpolation() {
        let mut cache = CornerCache::new();
        let seeds = [0_i64, -1, 20_261_130, i64::MIN, 1_234_567_890_123_456_789];
        let mut state = 0x2545_F491_4F6C_DD1D_u64;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        for round in 0..200_000 {
            let seed = obfuscate_seed(seeds[round % seeds.len()]);
            let raw = next();
            let (x, y, z) = if round % 3 == 0 {
                (
                    29_999_000 + (raw % 2_000) as i32 - 1_000,
                    (raw >> 16) as i32 % 512 - 128,
                    -29_999_000 + ((raw >> 32) % 2_000) as i32,
                )
            } else {
                (
                    (raw % 97) as i32 - 48,
                    ((raw >> 16) % 450) as i32 - 100,
                    ((raw >> 32) % 97) as i32 - 48,
                )
            };
            assert_eq!(
                cache.fiddled_corner(seed, x, y, z),
                fiddled_corner(seed, x, y, z),
                "seed {seed} at ({x}, {y}, {z})"
            );
        }
    }
}
