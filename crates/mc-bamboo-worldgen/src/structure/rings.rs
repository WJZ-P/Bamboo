//! `BiomeSource.findBiomeHorizontal` 和 `ChunkGeneratorStructureState.generateRingPositions`
//! 的移植（要塞 `concentric_rings` 的群系吸附）。
//!
//! 群系判定走 `MultiNoiseBiomeSource.createResolver` 那条单点路径：`Climate.Sampler.sample`
//! 出 `TargetPoint`，再用参数表的 R 树查出群系名。`findBiomeHorizontal` 的搜索顺序、
//! `random.nextInt(found + 1)` 的取数、环几何里 `fork()` 消费的 `nextLong()` 都照官方。
//!
//! Port of `BiomeSource.findBiomeHorizontal` and
//! `ChunkGeneratorStructureState.generateRingPositions` (stronghold biome snapping).
//! Biome lookup uses the single-point `MultiNoiseBiomeSource.createResolver` path:
//! `Climate.Sampler.sample` -> `TargetPoint` -> parameter-list R-tree. The search order,
//! `random.nextInt(found + 1)` draws and the `fork()` `nextLong()` consumption follow vanilla.

use std::{
    collections::HashSet,
    fmt,
    sync::{Arc, OnceLock},
};

use crate::biome_registry::{self, BiomeRegistry};
use mc_bamboo_blocks::LegacyRandom;

use crate::{
    biome::MultiNoiseBiomeSource, settings::SeededRouter, structure::registry::resolve_holders,
};

/// `BiomeSource.getNoiseBiome(quartX, quartY, quartZ, sampler)` 的单点查询：多噪声预设
/// （主世界、下界）走 `Climate.Sampler.sample` 加 R 树，末地问 `erosion`。
///
/// The single-point `BiomeSource.getNoiseBiome(quartX, quartY, quartZ, sampler)`:
/// multi-noise presets (overworld, nether) sample the climate and walk the R-tree, the
/// end asks `erosion`.
pub trait NoiseBiomeLookup {
    /// 一个 quart 格的群系名。 The biome name of one quart cell.
    fn noise_biome(&self, router: &mut SeededRouter, quart: (i32, i32, i32)) -> &str;

    /// 另建一份可以留着用的：表共用，查询状态从头开始。
    /// A second one to keep: the tables are shared, the lookup state starts afresh.
    fn fork(&self) -> Arc<dyn NoiseBiomeLookup + Send + Sync>;
}

impl NoiseBiomeLookup for MultiNoiseBiomeSource {
    fn noise_biome(&self, router: &mut SeededRouter, quart: (i32, i32, i32)) -> &str {
        let target = router.climate(quart.0, quart.1, quart.2);
        self.biome(target)
    }

    fn fork(&self) -> Arc<dyn NoiseBiomeLookup + Send + Sync> {
        Arc::new(self.fork())
    }
}

impl NoiseBiomeLookup for crate::biome::TheEndBiomeSource {
    fn noise_biome(&self, router: &mut SeededRouter, quart: (i32, i32, i32)) -> &str {
        self.biome_at(router, quart)
    }

    fn fork(&self) -> Arc<dyn NoiseBiomeLookup + Send + Sync> {
        Arc::new(self.clone())
    }
}

impl NoiseBiomeLookup for crate::biome::BiomeSource<'_> {
    fn noise_biome(&self, router: &mut SeededRouter, quart: (i32, i32, i32)) -> &str {
        match self {
            Self::MultiNoise(source) => source.noise_biome(router, quart),
            Self::TheEnd(source) => source.noise_biome(router, quart),
        }
    }

    fn fork(&self) -> Arc<dyn NoiseBiomeLookup + Send + Sync> {
        match self {
            Self::MultiNoise(source) => NoiseBiomeLookup::fork(*source),
            Self::TheEnd(source) => NoiseBiomeLookup::fork(*source),
        }
    }
}

impl<T: NoiseBiomeLookup + ?Sized> NoiseBiomeLookup for Arc<T> {
    fn noise_biome(&self, router: &mut SeededRouter, quart: (i32, i32, i32)) -> &str {
        (**self).noise_biome(router, quart)
    }

    fn fork(&self) -> Arc<dyn NoiseBiomeLookup + Send + Sync> {
        (**self).fork()
    }
}

/// `BiomeSource.createResolver(climateSampler)` 的单点群系查询。
///
/// `BiomeSource.createResolver(climateSampler)`: single-point biome lookup.
pub struct BiomeResolver<'a> {
    pub router: &'a mut SeededRouter,
    pub source: &'a dyn NoiseBiomeLookup,
}

impl BiomeResolver<'_> {
    /// `BiomeResolver.getNoiseBiome(quartX, quartY, quartZ)`。
    pub fn biome_at(&mut self, quart_x: i32, quart_y: i32, quart_z: i32) -> String {
        self.source
            .noise_biome(self.router, (quart_x, quart_y, quart_z))
            .to_owned()
    }
}

/// 把 `#minecraft:stronghold_biased_to` 这类群系标签展开成群系名集合。
///
/// Expand a biome tag such as `#minecraft:stronghold_biased_to` into biome names.
pub fn resolve_allowed_biomes(tag: &str) -> Result<HashSet<String>, String> {
    resolve_allowed(tag, None)
}

pub(super) fn resolve_allowed(
    tag: &str,
    registry: Option<&BiomeRegistry>,
) -> Result<HashSet<String>, String> {
    let ids = resolve_holders(&serde_json::Value::String(tag.to_owned()), registry)?;
    Ok(ids
        .iter()
        .filter_map(|&id| biome_registry::name(registry, id).map(str::to_owned))
        .collect())
}

/// `findBiomeHorizontal` 的坐标 / 范围参数，避免函数参数过多。
///
/// Coordinate / range parameters of `findBiomeHorizontal`, to keep the arity small.
#[derive(Debug, Clone, Copy)]
pub struct FindBiomeParams {
    pub origin_x: i32,
    pub origin_y: i32,
    pub origin_z: i32,
    pub search_radius: i32,
    pub skip_steps: i32,
    pub find_closest: bool,
}

/// `BiomeSource.findBiomeHorizontal`：从 `originX/originZ` 起在 `searchRadius` 范围内找
/// `allowed` 允许的群系，用蓄水池抽样（`nextInt(found+1) == 0`）随机保留一个。
///
/// `findClosest` 为 false 时 `startRadius = noiseRadius`，所以 while 循环只跑一轮
/// `currentRadius == noiseRadius`；这里保留通用形式，和官方字节码一致。
///
/// `BiomeSource.findBiomeHorizontal`: search for an allowed biome within `searchRadius`,
/// keeping one via reservoir sampling (`nextInt(found+1) == 0`). With `findClosest == false`
/// `startRadius = noiseRadius`, so the loop runs once; the general form matches the bytecode.
pub fn find_biome_horizontal(
    resolver: &mut BiomeResolver<'_>,
    params: FindBiomeParams,
    allowed: &HashSet<String>,
    random: &mut LegacyRandom,
) -> Option<(i32, i32, String)> {
    let noise_center_x = params.origin_x >> 2;
    let noise_center_z = params.origin_z >> 2;
    let noise_radius = params.search_radius >> 2;
    let noise_y = params.origin_y >> 2;
    let mut result: Option<(i32, i32, String)> = None;
    let mut found = 0_i32;
    let mut current_radius = if params.find_closest { 0 } else { noise_radius };
    while current_radius <= noise_radius {
        let mut z = -current_radius;
        while z <= current_radius {
            let z_edge = z.abs() == current_radius;
            let mut x = -current_radius;
            while x <= current_radius {
                if params.find_closest {
                    let x_edge = x.abs() == current_radius;
                    if !x_edge && !z_edge {
                        x += params.skip_steps;
                        continue;
                    }
                }
                let noise_x = noise_center_x + x;
                let noise_z = noise_center_z + z;
                let biome = resolver.biome_at(noise_x, noise_y, noise_z);
                if allowed.contains(&biome) {
                    // `result == null` 时官方短路，不取随机数；这里必须一样。
                    // Vanilla short-circuits when result == null (no draw); mirror that.
                    if result.is_none() || random.next_int(found + 1) == 0 {
                        let position = (noise_x << 2, noise_z << 2, biome.clone());
                        if params.find_closest {
                            return Some(position);
                        }
                        result = Some(position);
                    }
                    found += 1;
                }
                x += params.skip_steps;
            }
            z += params.skip_steps;
        }
        current_radius += params.skip_steps;
    }
    result
}

/// 吸附最多挪几个区块：搜索半径 112 格，`(8 ± 112) >> 4` 落在 -7..=7。
/// How many chunks snapping can move a spot: the radius is 112 blocks and `(8 ± 112) >> 4`
/// lies in -7..=7.
const SNAP_CHUNKS: u32 = 7;
const SEARCH_RADIUS: i32 = 112;

/// 环上的一个候选点。
struct RingSpot {
    /// 只用随机数定下的区块，还没往合适的群系靠。 / The chunk before biome snapping.
    initial: (i32, i32),
    /// `random.fork()` 给群系搜索的种子。 / The biome search's seed from `random.fork()`.
    search_seed: i64,
    settled: OnceLock<(i32, i32)>,
}

/// 往群系靠要用的东西。 / What biome snapping needs.
struct Snapping {
    router: SeededRouter,
    source: Arc<dyn NoiseBiomeLookup + Send + Sync>,
    allowed: HashSet<String>,
}

/// `ChunkGeneratorStructureState.generateRingPositions`：一个 `concentric_rings` 结构集的全部
/// 位置（要塞 128 个）。
///
/// 主随机源是 `RandomSource.create().setSeed(concentricRingsSeed)`（普通世界 =
/// levelSeed，LegacyRandomSource）。每个候选点先算确定性几何，再 `random.fork()`（消费一次
/// `nextLong`）当 `findBiomeHorizontal` 的搜索随机源；命中群系则把结果坐标换回区块坐标，
/// 否则用原来的区块坐标。
///
/// 往群系靠一次要查三千多个群系格，全部算完是世界生成里最贵的一次性计算，官方也放在后台线程。
/// 靠最多挪 [`SNAP_CHUNKS`] 个区块，所以离得远的不用算就能排除：这里用到哪个才算哪个，
/// 出生点附近的地形一个都用不到。每个点从同样的初始状态算起，结果和先后次序无关。
///
/// `ChunkGeneratorStructureState.generateRingPositions`: every position of a
/// `concentric_rings` set (128 strongholds). The main source is
/// `RandomSource.create().setSeed(concentricRingsSeed)` (levelSeed for normal worlds). Each
/// spot gets deterministic geometry, then `random.fork()` (one `nextLong`) seeds the biome
/// search; a hit is converted back to chunk coords, a miss keeps the initial chunk.
///
/// Snapping one spot looks up over three thousand biome cells, and all of them together are the
/// most expensive one-off job in world generation, which vanilla also moves to a background
/// thread. Snapping moves a spot by at most [`SNAP_CHUNKS`] chunks, so far ones are ruled out
/// without it: each is settled on first use, and terrain around spawn uses none. Every spot
/// starts from the same state, so the order does not matter.
pub struct Rings {
    spots: Box<[RingSpot]>,
    snapping: Option<Snapping>,
}

impl fmt::Debug for Rings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let settled = self
            .spots
            .iter()
            .filter(|spot| spot.settled.get().is_some());
        f.debug_struct("Rings")
            .field("spots", &self.spots.len())
            .field("settled", &settled.count())
            .finish()
    }
}

impl Rings {
    pub fn new(
        seed: i64,
        resolver: &BiomeResolver<'_>,
        allowed: HashSet<String>,
        dimensions: (i32, i32, i32),
    ) -> Self {
        Self {
            spots: spots(seed, dimensions),
            snapping: Some(Snapping {
                router: resolver.router.fork(),
                source: resolver.source.fork(),
                allowed,
            }),
        }
    }

    /// 位置已经知道的（平坦世界、对拍）。 / Positions already known (flat worlds, oracles).
    pub fn settled(positions: impl IntoIterator<Item = (i32, i32)>) -> Self {
        let spots = positions.into_iter().map(|initial| RingSpot {
            initial,
            search_seed: 0,
            settled: OnceLock::from(initial),
        });
        Self {
            spots: spots.collect(),
            snapping: None,
        }
    }

    /// 固定群系用零种子，`FixedBiomeSource.findBiomeHorizontal` 直接抽取两个坐标。
    ///
    /// Fixed biomes use ring seed zero and draw two coordinates in
    /// `FixedBiomeSource.findBiomeHorizontal`.
    pub(super) fn flat(
        biome: &str,
        allowed: &HashSet<String>,
        dimensions: (i32, i32, i32),
    ) -> Self {
        let matches = allowed.contains(biome);
        Self::settled(spots(0, dimensions).iter().map(|spot| {
            if !matches {
                return spot.initial;
            }
            let search = LegacyRandom::new(spot.search_seed);
            let near = |chunk: i32| {
                let block = (chunk << 4) + 8 - SEARCH_RADIUS;
                (block + search.next_int(SEARCH_RADIUS * 2 + 1)) >> 4
            };
            (near(spot.initial.0), near(spot.initial.1))
        }))
    }

    /// `ringPositions.contains(chunkPos)`。
    pub fn contains(&self, x: i32, z: i32) -> bool {
        self.spots.iter().any(|spot| {
            spot.initial.0.abs_diff(x) <= SNAP_CHUNKS
                && spot.initial.1.abs_diff(z) <= SNAP_CHUNKS
                && self.settle(spot) == (x, z)
        })
    }

    /// 全部位置，照 `getRingPositionsFor` 的次序；没算过的都算出来。
    /// Every position in `getRingPositionsFor` order, settling those not used yet.
    pub fn all(&self) -> Vec<(i32, i32)> {
        self.spots.iter().map(|spot| self.settle(spot)).collect()
    }

    /// `ChunkGenerator.getNearestGeneratedStructure(…, ConcentricRingsStructurePlacement)`：
    /// 离 `origin` 最近、`start` 又认可的那一个，距离量到 `(x * 16 + 8, 32, z * 16 + 8)`，
    /// 一样近的取次序在前的。官方从头比到尾；这里从可能最近的查起，剩下的不可能更近就停，
    /// 结果一样，通常只要算一两个点。
    ///
    /// The nearest position to `origin` that `start` accepts, measured to
    /// `(x * 16 + 8, 32, z * 16 + 8)`; ties go to the earlier one. Vanilla compares them all in
    /// order; starting from the ones that could be nearest and stopping once the rest cannot be
    /// nearer gives the same answer after settling only one or two.
    pub fn nearest<T, E>(
        &self,
        origin: (i32, i32, i32),
        mut start: impl FnMut((i32, i32)) -> Result<Option<T>, E>,
    ) -> Result<Option<T>, E> {
        let apart = |chunk: i32, block: i32| (f64::from((chunk << 4) + 8) - f64::from(block)).abs();
        let down = 32.0 - f64::from(origin.1);
        let square = |x: f64, z: f64| x * x + down * down + z * z;
        let mut order: Vec<(f64, usize)> = self
            .spots
            .iter()
            .enumerate()
            .map(|(index, spot)| {
                let least =
                    |chunk, block| (apart(chunk, block) - f64::from(SNAP_CHUNKS * 16)).max(0.0);
                let (x, z) = spot.initial;
                (square(least(x, origin.0), least(z, origin.2)), index)
            })
            .collect();
        order.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut best: Option<(f64, usize, T)> = None;
        for (least, index) in order {
            if best
                .as_ref()
                .is_some_and(|&(distance, ..)| least > distance)
            {
                break;
            }
            let position = self.settle(&self.spots[index]);
            let distance = square(apart(position.0, origin.0), apart(position.1, origin.2));
            if best
                .as_ref()
                .is_some_and(|&(least, first, _)| (least, first) < (distance, index))
            {
                continue;
            }
            if let Some(found) = start(position)? {
                best = Some((distance, index, found));
            }
        }
        Ok(best.map(|(.., found)| found))
    }

    fn settle(&self, spot: &RingSpot) -> (i32, i32) {
        *spot.settled.get_or_init(|| {
            let Some(snapping) = &self.snapping else {
                return spot.initial;
            };
            let source = snapping.source.fork();
            let mut resolver = BiomeResolver {
                router: &mut snapping.router.fork(),
                source: &*source,
            };
            let params = FindBiomeParams {
                origin_x: (spot.initial.0 << 4) + 8,
                origin_y: 0,
                origin_z: (spot.initial.1 << 4) + 8,
                search_radius: SEARCH_RADIUS,
                skip_steps: 1,
                find_closest: false,
            };
            let mut search = LegacyRandom::new(spot.search_seed);
            find_biome_horizontal(&mut resolver, params, &snapping.allowed, &mut search)
                .map_or(spot.initial, |(x, z, _)| (x >> 4, z >> 4))
        })
    }
}

/// 环的几何，不查群系。 / The rings' geometry, without any biome lookup.
fn spots(seed: i64, (distance, spread, count): (i32, i32, i32)) -> Box<[RingSpot]> {
    let main = LegacyRandom::new(seed);
    let mut angle = main.next_double() * std::f64::consts::PI * 2.0;
    let mut spots = Vec::with_capacity(count.max(0) as usize);
    let mut circle = 0_i32;
    let mut position_in_circle = 0_i32;
    let mut spread = spread.max(1);
    for i in 0..count {
        let dist = 4.0 * f64::from(distance)
            + f64::from(distance * circle) * 6.0
            + (main.next_double() - 0.5) * f64::from(distance) * 2.5;
        // `Math.round(double)` = `floor(a + 0.5)`，不是 Rust 的 round。
        // `Math.round(double)` = `floor(a + 0.5)`, not Rust's round.
        let initial_x = (angle.cos() * dist + 0.5).floor() as i32;
        let initial_z = (angle.sin() * dist + 0.5).floor() as i32;
        spots.push(RingSpot {
            initial: (initial_x, initial_z),
            // `random.fork()` 消费一次 nextLong()。 / `random.fork()` consumes one nextLong().
            search_seed: main.next_long(),
            settled: OnceLock::new(),
        });
        angle += (std::f64::consts::PI * 2.0) / f64::from(spread);
        position_in_circle += 1;
        if position_in_circle == spread {
            circle += 1;
            position_in_circle = 0;
            spread += 2 * spread / (circle + 1);
            spread = spread.min(count - i);
            angle += main.next_double() * std::f64::consts::PI * 2.0;
        }
    }
    spots.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stronghold_tag_resolves_to_many_biomes() {
        let allowed = resolve_allowed_biomes("#minecraft:stronghold_biased_to").unwrap();
        assert!(allowed.len() > 20);
        assert!(allowed.contains("minecraft:plains"));
    }

    fn overworld(seed: i64) -> Rings {
        let worldgen = crate::Worldgen::load().expect("worldgen data loads");
        let settings = worldgen.settings("minecraft:overworld").unwrap();
        let resolver = BiomeResolver {
            router: &mut SeededRouter::new(settings, seed),
            source: worldgen.preset("minecraft:overworld").unwrap(),
        };
        let allowed = resolve_allowed_biomes("#minecraft:stronghold_biased_to").unwrap();
        Rings::new(seed, &resolver, allowed, (32, 3, 12))
    }

    fn used(rings: &Rings) -> usize {
        let settled = rings
            .spots
            .iter()
            .filter(|spot| spot.settled.get().is_some());
        settled.count()
    }

    /// 用到哪个算哪个：出生点附近一个都不算，结果和一口气全算出来的一样。
    /// Only spots in use are settled, none of them around spawn, with the same results as
    /// settling everything in order.
    #[test]
    fn spots_are_settled_on_first_use_and_in_any_order() {
        let in_order = overworld(42).all();
        assert_eq!(in_order.len(), 12);

        let rings = overworld(42);
        for x in -40..=40 {
            for z in -40..=40 {
                assert!(!rings.contains(x, z));
            }
        }
        assert_eq!(used(&rings), 0);

        for (index, &(x, z)) in in_order.iter().enumerate().rev() {
            assert!(rings.contains(x, z), "{index}");
            let (first_x, first_z) = rings.spots[index].initial;
            assert!(first_x.abs_diff(x) <= SNAP_CHUNKS && first_z.abs_diff(z) <= SNAP_CHUNKS);
            for (near_x, near_z) in [(x + 1, z), (x - 1, z), (x, z + 1), (x, z - 1)] {
                let listed = in_order.contains(&(near_x, near_z));
                assert_eq!(rings.contains(near_x, near_z), listed);
            }
        }
        assert_eq!(rings.all(), in_order);
    }

    /// 从近的查起，和官方从头比到尾选中的是同一个，只算其中几个。
    /// Starting from the near ones picks the same position as vanilla's walk of the whole list
    /// and settles only a few.
    #[test]
    fn the_nearest_position_is_the_one_a_full_walk_picks() {
        let all = overworld(7).all();
        for (round, origin) in [
            (0, 64, 0),
            (-1800, 12, 900),
            (2500, -40, -2500),
            (90, 200, 1700),
        ]
        .into_iter()
        .enumerate()
        {
            // 有的位置生成不了要塞，跳到下一近的。 / Some positions hold no stronghold.
            for refused in 0..3 {
                let start = |(x, z): (i32, i32)| (x + z * 3).rem_euclid(5) >= refused;
                let mut walked: Option<(f64, (i32, i32))> = None;
                for &(x, z) in &all {
                    let dx = f64::from((x << 4) + 8 - origin.0);
                    let dy = f64::from(32 - origin.1);
                    let dz = f64::from((z << 4) + 8 - origin.2);
                    let distance = dx * dx + dy * dy + dz * dz;
                    if walked.is_none_or(|(best, _)| distance < best) && start((x, z)) {
                        walked = Some((distance, (x, z)));
                    }
                }
                let rings = overworld(7);
                let found = rings.nearest(origin, |at| Ok::<_, ()>(start(at).then_some(at)));
                assert_eq!(found, Ok(walked.map(|(_, at)| at)), "{round} {refused}");
                if refused == 0 {
                    assert!(used(&rings) <= 3, "{} settled", used(&rings));
                }
            }
        }
    }

    #[test]
    fn find_biome_horizontal_respects_search_radius() {
        let worldgen = crate::Worldgen::load().expect("worldgen data loads");
        let allowed = resolve_allowed_biomes("#minecraft:stronghold_biased_to").unwrap();
        let settings = worldgen.settings("minecraft:overworld").unwrap();
        let source = worldgen.preset("minecraft:overworld").unwrap();
        let mut router = SeededRouter::new(settings, 0);
        let mut resolver = BiomeResolver {
            router: &mut router,
            source,
        };
        let mut random = LegacyRandom::new(123);
        let params = FindBiomeParams {
            origin_x: 0,
            origin_y: 0,
            origin_z: 0,
            search_radius: 112,
            skip_steps: 1,
            find_closest: false,
        };
        let result = find_biome_horizontal(&mut resolver, params, &allowed, &mut random);
        if let Some((x, z, _)) = result {
            assert!(x.abs() <= 112 && z.abs() <= 112, "{x},{z}");
        }
    }
}
