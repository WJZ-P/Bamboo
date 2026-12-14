//! `FeaturePlacer` 的栈 DFS 和 26.3 的 `PlacementModifier`。
//!
//! 26.3 把旧的 `Stream<BlockPos>` 链改成了显式栈 DFS（`FeaturePlacer.place` 字节码
//! 598–780）：`positions` 和 `modifierIndices` 两个平行栈，每轮 pop 一个位置和它
//! 要走的 modifier 下标；最后一个 modifier 产生的候选位置按正序交给 `Feature.place`。
//! 中间层的候选位置倒序压栈，所以最终消费随机数的顺序和顺序展开不同，必须照抄。

use mc_bamboo_data::{block_of_state, facts, state_facts};
use serde_json::Value;

use crate::random::WorldgenRandom;

use super::{
    block_predicate::BlockPredicate,
    provider::{IntProvider, WorldGenerationContext},
    registry::Registry,
    state::parse_state,
    world::{FeatureWorld, HeightmapKind},
};

/// 一个 `PlacementModifier`。
#[derive(Debug, Clone)]
pub enum Modifier {
    Count(IntProvider),
    RarityFilter(i32),
    InSquare,
    HeightRange(super::provider::HeightProvider),
    Heightmap(HeightmapKind),
    Biome,
    Offset {
        x: IntProvider,
        y: IntProvider,
        z: IntProvider,
    },
    /// `BlockPredicateFilter`：不过滤时把候选位置原样放行，不消费随机数。
    ///
    /// `BlockPredicateFilter`: passes a candidate through unchanged, no random.
    BlockPredicateFilter(BlockPredicate),
    /// `RandomChancePlacement`：`nextFloat() < chance` 才放行。
    ///
    /// `RandomChancePlacement`: forward only when `nextFloat() < chance`.
    RandomChance(f32),
    /// `NoiseBasedCountPlacement`：用静态 `SimplexNoise` 算重复次数，不消费随机数。
    ///
    /// `NoiseBasedCountPlacement`: repeats via a static `SimplexNoise`, no random consumed.
    NoiseBasedCount {
        noise_to_count_ratio: i32,
        noise_factor: f64,
        noise_offset: f64,
    },
    /// `NoiseThresholdCountPlacement`：噪声低于阈值取 `below_noise`，否则取 `above_noise`。
    ///
    /// `NoiseThresholdCountPlacement`: the static noise picks `below_noise` under the
    /// threshold and `above_noise` otherwise.
    NoiseThresholdCount {
        noise_level: f64,
        below_noise: i32,
        above_noise: i32,
    },
    /// `EnvironmentScanPlacement`：沿竖直方向逐格扫描，找到 `target_condition` 就放行。
    ///
    /// `EnvironmentScanPlacement`: step along one vertical direction until the
    /// `target_condition` holds, stopping when the search condition fails.
    EnvironmentScan {
        /// `Direction.VERTICAL_CODEC`：只有 up / down 两种。
        direction: i32,
        target: BlockPredicate,
        allowed_search: BlockPredicate,
        max_steps: i32,
    },
    /// `SurfaceRelativeThresholdFilter`：候选位置的 y 落在（地表面高度 + 上下限）之间。    ///
    /// `SurfaceRelativeThresholdFilter`: keep the candidate only when its y lies within
    /// the surface height plus the configured bounds.
    SurfaceRelativeThreshold {
        heightmap: HeightmapKind,
        min_inclusive: i32,
        max_inclusive: i32,
    },
    /// `SurfaceWaterDepthFilter`：`WORLD_SURFACE - OCEAN_FLOOR <= maxWaterDepth`。
    ///
    /// Official `SurfaceWaterDepthFilter`: `WORLD_SURFACE - OCEAN_FLOOR <= maxWaterDepth`.
    SurfaceWaterDepthFilter(i32),
    /// `CountOnEveryLayerPlacement`：逐层（地下第 n 个「空气→实心」交界面）放一遍。
    ///
    /// `CountOnEveryLayerPlacement`: place once per underground layer, walking the
    /// air-to-solid boundaries bottom-up.
    CountOnEveryLayer(IntProvider),
    /// `CuboidPlacement`：把 origin 展开成一个 `xz_size × y_size × xz_size` 的盒子。
    ///
    /// `CuboidPlacement`: expand the origin into an `xz_size × y_size × xz_size` box.
    Cuboid {
        xz_size: IntProvider,
        y_size: IntProvider,
        include_edges: bool,
        include_interior: bool,
    },
    /// `RandomlySelectedPlacement`：`Util.getRandom(placements, random)` 选一个再递归
    /// `modify`（会消费一次 `nextInt(len)`）。
    ///
    /// `RandomlySelectedPlacement`: pick one with `Util.getRandom(placements, random)` and
    /// recurse into its `modify` (consumes one `nextInt(len)`).
    RandomlySelected(Vec<Modifier>),
    /// `FixedPlacement`：固定的方块坐标，只放行和 origin 同一区块的那些（不取随机数）。
    /// 末地的 `end_platform` 用它。
    ///
    /// `FixedPlacement`: fixed block positions, forwarding only those in the origin's
    /// chunk (no random). The end's `end_platform` uses it.
    Fixed(Vec<Pos>),
    /// 已解析但尚未移植的修饰器；命中时置 `unsupported`，让对拍跳过这个区块。
    ///
    /// A parsed modifier that is still unported; hitting one marks the chunk unsupported.
    Unsupported(String),
}

impl Modifier {
    pub fn parse(value: &Value) -> Result<Self, String> {
        let object = value
            .as_object()
            .ok_or("placement modifier must be an object")?;
        let kind = object
            .get("type")
            .and_then(Value::as_str)
            .ok_or("placement modifier has no type")?;
        let field = |name: &str| -> Result<&Value, String> {
            object
                .get(name)
                .ok_or_else(|| format!("{kind} has no {name}"))
        };
        Ok(match kind {
            "minecraft:count" => Self::Count(IntProvider::parse(field("count")?)?),
            "minecraft:rarity_filter" => Self::RarityFilter(
                field("chance")?
                    .as_i64()
                    .ok_or("rarity_filter chance is not an int")? as i32,
            ),
            "minecraft:in_square" => Self::InSquare,
            "minecraft:height_range" => {
                Self::HeightRange(super::provider::HeightProvider::parse(field("height")?)?)
            }
            "minecraft:heightmap" => Self::Heightmap(HeightmapKind::parse(
                field("heightmap")?
                    .as_str()
                    .ok_or("heightmap is not a string")?,
            )?),
            "minecraft:biome" => Self::Biome,
            // `RandomChancePlacement`：`chance` 是 float，范围 0..1。
            // `RandomChancePlacement`: `chance` is a float in 0..1.
            "minecraft:random_chance" => Self::RandomChance(
                field("chance")?
                    .as_f64()
                    .ok_or("random_chance chance is not a number")? as f32,
            ),
            // `SurfaceWaterDepthFilter`：`max_water_depth` 是 int。
            // `SurfaceWaterDepthFilter`: `max_water_depth` is an int.
            "minecraft:surface_water_depth_filter" => Self::SurfaceWaterDepthFilter(
                field("max_water_depth")?
                    .as_i64()
                    .ok_or_else(|| "surface_water_depth_filter has no max_water_depth".to_owned())?
                    as i32,
            ),
            "minecraft:offset" => Self::Offset {
                x: IntProvider::parse(field("x")?)?,
                y: IntProvider::parse(field("y")?)?,
                z: IntProvider::parse(field("z")?)?,
            },
            // 未移植的谓词解析成 `BlockPredicate::Unsupported`，整条修饰器置
            // unsupported；不把它当解析错误，避免让整个区块对拍直接报错。
            // An unported predicate becomes `BlockPredicate::Unsupported` and marks
            // the modifier unsupported, instead of failing the whole comparison.
            "minecraft:block_predicate_filter" => {
                let predicate = BlockPredicate::parse(field("predicate")?);
                if predicate.is_supported() {
                    Self::BlockPredicateFilter(predicate)
                } else {
                    Self::Unsupported(kind.to_owned())
                }
            }
            // `NoiseBasedCountPlacement`：配置里三个数，缺省 noise_offset=0。
            // `NoiseBasedCountPlacement`: three config numbers, noise_offset defaults to 0.
            "minecraft:noise_based_count" => Self::NoiseBasedCount {
                noise_to_count_ratio: field("noise_to_count_ratio")?
                    .as_i64()
                    .ok_or("noise_based_count has no ratio")?
                    as i32,
                noise_factor: field("noise_factor")?
                    .as_f64()
                    .ok_or("noise_based_count has no factor")?,
                noise_offset: object
                    .get("noise_offset")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0),
            },
            // `NoiseThresholdCountPlacement`：三个字段都必填，和官方 `MapCodec` 一致；
            // `BIOME_INFO_NOISE` 固定除以 200，和 `noise_based_count` 的 `noise_factor`
            // 不是同一个来源。
            // `NoiseThresholdCountPlacement`: all three fields are required as in the
            // official `MapCodec`; the noise is always sampled at `x/200, z/200`, unrelated
            // to `noise_based_count`'s `noise_factor`.
            "minecraft:noise_threshold_count" => Self::NoiseThresholdCount {
                noise_level: field("noise_level")?
                    .as_f64()
                    .ok_or("noise_threshold_count has no noise_level")?,
                below_noise: field("below_noise")?
                    .as_i64()
                    .ok_or("noise_threshold_count has no below_noise")?
                    as i32,
                above_noise: field("above_noise")?
                    .as_i64()
                    .ok_or("noise_threshold_count has no above_noise")?
                    as i32,
            },
            // `EnvironmentScanPlacement`：`direction_of_search` 只允许 up / down；
            // `allowed_search_condition` 缺省是 `BlockPredicate.alwaysTrue()`。
            // `EnvironmentScanPlacement`: the search direction is up or down only;
            // `allowed_search_condition` defaults to `BlockPredicate.alwaysTrue()`.
            "minecraft:environment_scan" => {
                let direction = field("direction_of_search")?
                    .as_str()
                    .and_then(vertical_direction)
                    .ok_or("environment_scan has no vertical direction")?;
                let target = BlockPredicate::parse(field("target_condition")?);
                let allowed_search = object
                    .get("allowed_search_condition")
                    .map(BlockPredicate::parse)
                    .unwrap_or(BlockPredicate::True);
                if !target.is_supported() || !allowed_search.is_supported() {
                    Self::Unsupported(kind.to_owned())
                } else {
                    Self::EnvironmentScan {
                        direction,
                        target,
                        allowed_search,
                        max_steps: field("max_steps")?
                            .as_i64()
                            .ok_or("environment_scan has no max_steps")?
                            as i32,
                    }
                }
            }
            // `SurfaceRelativeThresholdFilter`：两个边界缺省是 i32 的 MIN/MAX。
            // `SurfaceRelativeThresholdFilter`: both bounds default to i32 MIN/MAX.
            "minecraft:surface_relative_threshold_filter" => Self::SurfaceRelativeThreshold {
                heightmap: HeightmapKind::parse(
                    field("heightmap")?
                        .as_str()
                        .ok_or("surface_relative_threshold_filter has no heightmap")?,
                )?,
                min_inclusive: object
                    .get("min_inclusive")
                    .and_then(Value::as_i64)
                    .unwrap_or(i64::from(i32::MIN)) as i32,
                max_inclusive: object
                    .get("max_inclusive")
                    .and_then(Value::as_i64)
                    .unwrap_or(i64::from(i32::MAX)) as i32,
            },
            // `CountOnEveryLayerPlacement`：count 是 `IntProviders.codec(0, 256)`。
            // `CountOnEveryLayerPlacement`: count is `IntProviders.codec(0, 256)`.
            "minecraft:count_on_every_layer" => {
                Self::CountOnEveryLayer(IntProvider::parse(field("count")?)?)
            }
            // `CuboidPlacement`：`xz_size` / `y_size` 是 `codec(1, 16)`，
            // `include_edges` / `include_interior` 缺省都是 true。
            // `CuboidPlacement`: `xz_size` / `y_size` are `codec(1, 16)`; both include
            // flags default to true.
            "minecraft:cuboid" => Self::Cuboid {
                xz_size: IntProvider::parse(field("xz_size")?)?,
                y_size: IntProvider::parse(field("y_size")?)?,
                include_edges: object
                    .get("include_edges")
                    .and_then(Value::as_bool)
                    .unwrap_or(true),
                include_interior: object
                    .get("include_interior")
                    .and_then(Value::as_bool)
                    .unwrap_or(true),
            },
            "minecraft:randomly_selected" => {
                let placements = field("placements")?
                    .as_array()
                    .ok_or("randomly_selected has no placements array")?
                    .iter()
                    .map(Modifier::parse)
                    .collect::<Result<Vec<_>, _>>()?;
                if placements.is_empty() {
                    return Err("randomly_selected needs at least one placement".to_owned());
                }
                Self::RandomlySelected(placements)
            }
            // 缺 `positions` 的配置不是合法的 `FixedPlacement`，按未移植处理。
            // A config without `positions` is not a valid `FixedPlacement`; unsupported.
            "minecraft:fixed_placement" => {
                match object.get("positions").and_then(Value::as_array) {
                    Some(items) => {
                        let mut positions = Vec::with_capacity(items.len());
                        for item in items {
                            let coords = item
                                .as_array()
                                .filter(|coords| coords.len() == 3)
                                .ok_or("fixed_placement position must be [x, y, z]")?;
                            let at = |index: usize| -> Result<i32, String> {
                                coords[index]
                                    .as_i64()
                                    .map(|value| value as i32)
                                    .ok_or_else(|| "fixed_placement coordinate".to_owned())
                            };
                            positions.push((at(0)?, at(1)?, at(2)?));
                        }
                        Self::Fixed(positions)
                    }
                    None => Self::Unsupported(kind.to_owned()),
                }
            }
            _ => Self::Unsupported(kind.to_owned()),
        })
    }

    pub fn is_supported(&self) -> bool {
        match self {
            Self::Unsupported(_) | Self::BlockPredicateFilter(BlockPredicate::Unsupported) => false,
            Self::BlockPredicateFilter(predicate) => predicate.is_supported(),
            // 扫描的三个字段里两个是谓词，任一未移植就整条修饰器不支持。
            // Two of the scan's fields are predicates; an unported one disables the modifier.
            Self::EnvironmentScan {
                target,
                allowed_search,
                ..
            } => target.is_supported() && allowed_search.is_supported(),
            Self::RandomlySelected(placements) => placements.iter().all(Modifier::is_supported),
            _ => true,
        }
    }
}

/// `FeaturePlacer.place(PlacedFeature, random, origin)` 需要的上下文。
pub struct PlacementContext<'a> {
    flat: Option<&'a super::flat::FlatDecoration<'a>>,
    /// 修饰器链只读世界（`getHeight` 等）；放置阶段另借可变引用。
    pub world: &'a FeatureWorld<'a>,
    pub generation: WorldGenerationContext,
    /// `BiomeFilter` 要问 `level.getBiome(pos)`：由主循环给一个逐点群系回调。
    pub biome_at: &'a mut dyn FnMut(i32, i32, i32) -> u32,
    pub registry: &'a Registry,
    /// `PlacementContext.topFeature()`：`placeWithBiomeCheck` 才有。
    pub top_feature: Option<u32>,
}

/// 与 `FeatureWorld` 无关的修饰器链参数，单独放一份，方便在每次 `modify` 时
/// 临时构造一个短生命周期的 [`PlacementContext`]。
pub struct PlacementEnv<'a> {
    pub flat: Option<&'a super::flat::FlatDecoration<'a>>,
    pub generation: WorldGenerationContext,
    pub biome_at: &'a mut dyn FnMut(i32, i32, i32) -> u32,
    pub registry: &'a Registry,
    pub top_feature: Option<u32>,
    /// `WorldGenRegion.getRandom()`，`level.getRandom()` 的等价物。
    ///
    /// 官方 `WorldGenRegion.random` 是**裸 `RandomSource`**（`XoroshiroRandomSource`），
    /// 不是 `WorldgenRandom` 包装：`MossyCarpetBlock.placeAt` 拿到它调 `nextBoolean()`，
    /// 走的是 `XoroshiroRandomSource.nextBoolean() = (nextLong() & 1) != 0`，即 **long 的低位**。
    /// 用 `WorldgenRandom` 会走 `next(1)`（高位），序列完全不同。
    ///
    /// `WorldGenRegion.getRandom()`, the equivalent of `level.getRandom()`. Vanilla's
    /// `WorldGenRegion.random` is a **bare `RandomSource`** (`XoroshiroRandomSource`), not a
    /// `WorldgenRandom` wrapper: `MossyCarpetBlock.placeAt` calls `nextBoolean()` on it,
    /// which is `(nextLong() & 1) != 0` — the **low** bit. Wrapping it in `WorldgenRandom`
    /// would use `next(1)` (the high bit) and produce a different sequence.
    pub region_random: &'a crate::random::Random,
}

/// 一个候选位置。
type Pos = (i32, i32, i32);

/// `PlacementModifier.modify(ctx, random, pos, consumer)`。
fn modify(
    modifier: &Modifier,
    ctx: &mut PlacementContext<'_>,
    random: &WorldgenRandom,
    pos: Pos,
    out: &mut Vec<Pos>,
) {
    let (x, y, z) = pos;
    match modifier {
        Modifier::Count(provider) => {
            let count = provider.sample(random);
            for _ in 0..count.max(0) {
                out.push(pos);
            }
        }
        Modifier::RarityFilter(chance) => {
            if *chance > 0 && random.next_float() < 1.0 / *chance as f32 {
                out.push(pos);
            }
        }
        Modifier::InSquare => {
            out.push((x + random.next_int(16), y, z + random.next_int(16)));
        }
        Modifier::HeightRange(provider) => {
            out.push((x, provider.sample(random, ctx.generation), z));
        }
        Modifier::Heightmap(kind) => {
            let height = ctx.world.get_height(*kind, x, z);
            if height > ctx.generation.min_y {
                out.push((x, height, z));
            }
        }
        Modifier::Offset {
            x: dx,
            y: dy,
            z: dz,
        } => {
            out.push((
                x + dx.sample(random),
                y + dy.sample(random),
                z + dz.sample(random),
            ));
        }
        Modifier::Biome => {
            let Some(placed) = ctx.top_feature else {
                return;
            };
            let biome = (ctx.biome_at)(x, y, z);
            if ctx.flat.map_or_else(
                || ctx.registry.biome_has_feature(biome, placed),
                |flat| flat.has_feature(ctx.registry, placed),
            ) {
                out.push(pos);
            }
        }
        // `PlacementFilter.modify`：shouldPlace 为真才把 origin 原样放行。
        // `PlacementFilter.modify`: forward origin only when shouldPlace is true.
        Modifier::BlockPredicateFilter(predicate) => {
            if predicate.test(ctx.world, pos) {
                out.push(pos);
            }
        }
        // `RandomChancePlacement.shouldPlace`：先取一次 nextFloat 再比。
        // `RandomChancePlacement.shouldPlace`: one nextFloat draw, then compare.
        Modifier::RandomChance(chance) => {
            if random.next_float() < *chance {
                out.push(pos);
            }
        }
        // `NoiseBasedCountPlacement.count`：`ceil((BIOME_INFO_NOISE.get(x/f, z/f) + offset) * ratio)`，
        // 然后把 origin 复制 count 次；不消费随机数。
        // `NoiseBasedCountPlacement.count`: ceil of the scaled static noise, then
        // duplicate the origin that many times; no random consumed.
        Modifier::NoiseBasedCount {
            noise_to_count_ratio,
            noise_factor,
            noise_offset,
        } => {
            let noise = crate::biome_temperature::biome_info_noise(
                f64::from(x) / *noise_factor,
                f64::from(z) / *noise_factor,
            );
            let count = (f64::from(noise) + *noise_offset) * f64::from(*noise_to_count_ratio);
            let count = count.ceil() as i32;
            for _ in 0..count.max(0) {
                out.push(pos);
            }
        }
        // `NoiseThresholdCountPlacement.count`：`BIOME_INFO_NOISE.get(x/200, z/200)`，
        // 小于阈值取 `below_noise`，否则取 `above_noise`；不消费随机数。
        // `NoiseThresholdCountPlacement.count`: the static noise at `(x/200, z/200)`
        // selects `below_noise` or `above_noise`; no random consumed.
        Modifier::NoiseThresholdCount {
            noise_level,
            below_noise,
            above_noise,
        } => {
            let noise = crate::biome_temperature::biome_info_noise(
                f64::from(x) / 200.0,
                f64::from(z) / 200.0,
            );
            // 官方的 `noiseLevel` 是 JSON 的 double，噪声本身是 float；比较时按 f64 提升，
            // 和官方 `double < double` 的语义一致。
            // The config `noise_level` is a JSON double while the noise is a float; the
            // comparison widens to f64, matching the official `double < double`.
            let count = if f64::from(noise) < *noise_level {
                *below_noise
            } else {
                *above_noise
            };
            for _ in 0..count.max(0) {
                out.push(pos);
            }
        }
        // `CountOnEveryLayerPlacement`：逐层扫描，会消费随机数。
        // `CountOnEveryLayerPlacement`: walks layer by layer and consumes random.
        Modifier::CountOnEveryLayer(count) => {
            count_on_every_layer(count, ctx.world, ctx.generation, random, pos, out)
        }
        // `CuboidPlacement.modify`：先采样 `y_size`，再采样两次 `xz_size`（顺序不能换），
        // 然后遍历 `0..=width × 0..=height × 0..=length`，按官方那四个条件筛。
        // `CuboidPlacement.modify`: sample `y_size` first, then `xz_size` twice (order
        // matters), then walk the box and apply the four official conditions.
        Modifier::Cuboid {
            xz_size,
            y_size,
            include_edges,
            include_interior,
        } => {
            let height = y_size.sample(random);
            let width = xz_size.sample(random);
            let length = xz_size.sample(random);
            for x in 0..=width {
                for y in 0..=height {
                    for z in 0..=length {
                        let edges_ok = (*include_edges
                            || x != 0 && x != width
                            || y != 0 && y != height)
                            && (*include_edges || z != 0 && z != length || y != 0 && y != height)
                            && (*include_edges || x != 0 && x != width || z != 0 && z != length);
                        let interior_ok = *include_interior
                            || x == 0
                            || x == width
                            || y == 0
                            || y == height
                            || z == 0
                            || z == length;
                        if edges_ok && interior_ok {
                            out.push((x + pos.0, y + pos.1, z + pos.2));
                        }
                    }
                }
            }
        }
        // `EnvironmentScanPlacement`：不消费随机数，只按谓词逐格扫描。
        // `EnvironmentScanPlacement`: no random, purely a predicate walk.
        Modifier::EnvironmentScan {
            direction,
            target,
            allowed_search,
            max_steps,
        } => environment_scan(
            ctx.world,
            *direction,
            target,
            allowed_search,
            *max_steps,
            pos,
            out,
        ),
        // `SurfaceRelativeThresholdFilter.shouldPlace`：`surfaceY + min <= y <= surfaceY + max`，
        // 官方用 long 算，避免溢出。
        // `SurfaceRelativeThresholdFilter.shouldPlace`: `surfaceY + min <= y <= surfaceY + max`,
        // computed in long to avoid overflow.
        Modifier::SurfaceRelativeThreshold {
            heightmap,
            min_inclusive,
            max_inclusive,
        } => {
            let surface = i64::from(ctx.world.get_height(*heightmap, x, z));
            let y = i64::from(y);
            if surface + i64::from(*min_inclusive) <= y && y <= surface + i64::from(*max_inclusive)
            {
                out.push(pos);
            }
        }
        // `SurfaceWaterDepthFilter.shouldPlace`：两张高度图之差不超过上限才放行。
        // `SurfaceWaterDepthFilter.shouldPlace`: forward only when the two heightmaps
        // differ by at most the configured depth.
        Modifier::SurfaceWaterDepthFilter(max) => {
            let y_ocean = ctx.world.get_height(HeightmapKind::OceanFloor, x, z);
            let y_surface = ctx.world.get_height(HeightmapKind::WorldSurface, x, z);
            if y_surface - y_ocean <= *max {
                out.push(pos);
            }
        }
        // `Util.getRandom(placements, random).modify(...)`：先取一次 `nextInt(len)`，
        // 再把选中的那条修饰器原样跑一遍。
        // `Util.getRandom(placements, random).modify(...)`.
        Modifier::RandomlySelected(placements) => {
            let index = random.next_int(placements.len() as i32) as usize;
            modify(&placements[index], ctx, random, pos, out);
        }
        Modifier::Fixed(positions) => {
            for &fixed in positions {
                if fixed.0 >> 4 == x >> 4 && fixed.2 >> 4 == z >> 4 {
                    out.push(fixed);
                }
            }
        }
        Modifier::Unsupported(_) => {}
    }
}

/// `EnvironmentScanPlacement.modify`：从 `origin` 开始逐格沿竖直方向走，最多
/// `max_steps` 步。先查 `allowed_search_condition`，再查 `target_condition`，
/// 命中就放行；走出去（`isOutsideBuildHeight`）直接返回，搜索条件不成立则提前停止，
/// 停止后再试一次 `target_condition`。
///
/// `EnvironmentScanPlacement.modify`: walk from `origin` along the vertical direction for
/// at most `max_steps` blocks. Test `allowed_search_condition` then `target_condition`;
/// emit the position on a target hit. Leaving the build height returns immediately, a
/// failed search condition stops the loop, and the target is tested once more afterwards.
fn environment_scan(
    world: &FeatureWorld<'_>,
    direction: i32,
    target: &BlockPredicate,
    allowed_search: &BlockPredicate,
    max_steps: i32,
    pos: Pos,
    out: &mut Vec<Pos>,
) {
    let (x, _, z) = pos;
    let mut y = pos.1;
    if !allowed_search.test(world, (x, y, z)) {
        return;
    }
    for _ in 0..max_steps {
        if target.test(world, (x, y, z)) {
            out.push((x, y, z));
            return;
        }
        y += direction;
        // `level.isOutsideBuildHeight(pos.getY())` ⇒ `y < minY || y >= minY + height`。
        // `level.isOutsideBuildHeight(pos.getY())` is `y < minY || y >= minY + height`.
        if y < world.min_y || y >= world.min_y + world.height {
            return;
        }
        if !allowed_search.test(world, (x, y, z)) {
            break;
        }
    }
    if target.test(world, (x, y, z)) {
        out.push((x, y, z));
    }
}

/// `CountOnEveryLayerPlacement.modify`：`layer` 从 0 往上递增，每一层对 `count.sample`
/// 次随机 (x, z) 找该层的「空气在实心之上」交界；某一层一个都没找到就停。
///
/// `CountOnEveryLayerPlacement.modify`: `layer` grows from 0; per layer draw `count.sample`
/// random (x, z) columns and look for that layer's air-over-solid boundary. Stop when a
/// layer produces nothing.
fn count_on_every_layer(
    count: &IntProvider,
    world: &FeatureWorld<'_>,
    generation: WorldGenerationContext,
    random: &WorldgenRandom,
    pos: Pos,
    out: &mut Vec<Pos>,
) {
    let mut layer = 0;
    loop {
        let mut found_any = false;
        let samples = count.sample(random);
        for _ in 0..samples.max(0) {
            let x = random.next_int(16) + pos.0;
            let z = random.next_int(16) + pos.2;
            let start_y = world.get_height(HeightmapKind::MotionBlocking, x, z);
            if let Some(y) = find_on_ground_y(world, generation, x, start_y, z, layer) {
                out.push((x, y, z));
                found_any = true;
            }
        }
        layer += 1;
        if !found_any {
            return;
        }
    }
}

/// `findOnGroundYPosition`：从 `start_y` 向下扫，数「下面实心、当前空气」的交界，
/// 第 `layer_to_place_on` 个（从 0 数）返回 `y + 1`。床岩不算支撑。
///
/// `findOnGroundYPosition`: scan down from `start_y` counting air-over-solid boundaries,
/// return `y + 1` for the `layer_to_place_on`-th one (zero based). Bedrock never counts.
fn find_on_ground_y(
    world: &FeatureWorld<'_>,
    generation: WorldGenerationContext,
    x: i32,
    start_y: i32,
    z: i32,
    layer_to_place_on: i32,
) -> Option<i32> {
    let min_y = generation.min_y;
    let mut current_layer = 0;
    let mut current = world.get_block(x, start_y, z);
    for y in (min_y + 1..=start_y).rev() {
        let below = world.get_block(x, y - 1, z);
        if !is_empty_block(below) && is_empty_block(current) && !is_bedrock(below) {
            if current_layer == layer_to_place_on {
                return Some(y);
            }
            current_layer += 1;
        }
        current = below;
    }
    None
}

/// `CountOnEveryLayerPlacement.isEmpty`：空气、水或岩浆。
/// `CountOnEveryLayerPlacement.isEmpty`: air, water or lava.
fn is_empty_block(state: u32) -> bool {
    state_facts(state) & facts::AIR != 0
        || block_of_state(state)
            .is_some_and(|block| block.name == "minecraft:water" || block.name == "minecraft:lava")
}

fn is_bedrock(state: u32) -> bool {
    block_of_state(state).is_some_and(|block| block.name == "minecraft:bedrock")
}

/// `Direction.VERTICAL_CODEC` 的名字到竖直方向：up 是 `+1`，down 是 `-1`。
///
/// `Direction.VERTICAL_CODEC` name to the vertical step: +1 for up, -1 for down.
fn vertical_direction(name: &str) -> Option<i32> {
    match name {
        "up" => Some(1),
        "down" => Some(-1),
        _ => None,
    }
}

/// 一次 `Feature.place` 的结果：`supported` 表示涉及的分支是否都已移植，`placed`
/// 是官方 `FeaturePlacer.place` 的 `placedAny`（Sequence 的短路要用）。
///
/// Outcome of one `Feature.place`: `supported` says whether every branch is ported;
/// `placed` is the official `FeaturePlacer.place` `placedAny` flag.
#[derive(Debug, Clone, Copy)]
pub struct PlaceOutcome {
    pub supported: bool,
    pub placed: bool,
}

impl PlaceOutcome {
    pub fn unsupported() -> Self {
        Self {
            supported: false,
            placed: false,
        }
    }

    fn combine(&mut self, other: Self) {
        self.supported &= other.supported;
        self.placed |= other.placed;
    }
}

#[derive(Default)]
pub(super) struct CandidateBuffers {
    stack: Vec<(Pos, usize)>,
    modified: Vec<Pos>,
}

impl CandidateBuffers {
    fn push_next(&mut self, index: usize) {
        // 倒序入栈，确保下一层按原顺序消费随机数。
        // Push in reverse so the next modifier consumes randomness in the original order.
        self.stack
            .extend(self.modified.iter().rev().map(|&pos| (pos, index)));
    }
}

/// `FeaturePlacer` 的栈 DFS；每遇到最后一个 modifier 产生的候选位置就立刻调
/// `place` 回调。
///
/// **不能先收集全部候选位置再放置**：官方在栈 DFS 过程中交错执行
/// `PlacementModifier.modify` 和 `Feature.place`，而 `Feature.place` 会消费
/// 随机数；后续候选位置的 `in_square` / `height_range` 求值会读到被它推进过的
/// 随机源。先收集会得到一个完全不同的随机序列。
///
/// Run placement during the depth-first traversal so each feature consumes its random
/// draws before the following candidate is sampled.
pub fn place_candidates(
    modifiers: &[Modifier],
    world: &mut FeatureWorld<'_>,
    env: &mut PlacementEnv<'_>,
    random: &WorldgenRandom,
    origin: Pos,
    place: &mut dyn FnMut(&mut FeatureWorld<'_>, &mut PlacementEnv<'_>, Pos) -> PlaceOutcome,
) -> PlaceOutcome {
    let mut total = PlaceOutcome {
        supported: true,
        placed: false,
    };
    if modifiers.is_empty() {
        total.combine(place(world, env, origin));
        return total;
    }
    // 回调会递归放置地物。外层的栈和候选位置在回调结束前都不能被覆盖。
    // Recursive placement must not overwrite the caller's stack or pending candidates.
    let mut buffers = std::mem::take(&mut world.candidates);
    buffers.stack.push((origin, 0));
    while let Some((pos, index)) = buffers.stack.pop() {
        buffers.modified.clear();
        {
            // `modify` 只读世界，借用在这一个作用域里结束，放置回调才能可变借用。
            // `modify` only reads the world; ending this scope lets the place callback borrow it.
            let frozen: &FeatureWorld<'_> = world;
            let mut ctx = PlacementContext {
                flat: env.flat,
                world: frozen,
                generation: env.generation,
                biome_at: &mut *env.biome_at,
                registry: env.registry,
                top_feature: env.top_feature,
            };
            modify(
                &modifiers[index],
                &mut ctx,
                random,
                pos,
                &mut buffers.modified,
            );
        }
        if index + 1 < modifiers.len() {
            buffers.push_next(index + 1);
        } else {
            // 字节码 300-378：最后一个 modifier，正序放置。
            // 候选位置先记进测量（高度分布要完整），再按「切割线以下不放地物」的
            // 实验下界决定跳不跳；默认 `None`，全都放。
            // Candidates are recorded before the experimental floor decides whether to
            // skip them, so the height distribution stays complete; `None` (default)
            // runs every candidate.
            let floor = crate::perf::floors().feature;
            let top_level = env.top_feature.is_some();
            for &candidate in &buffers.modified {
                if top_level {
                    crate::perf::candidate(candidate.1);
                }
                if floor.is_some_and(|floor| candidate.1 < floor) {
                    continue;
                }
                let started = crate::perf::place_begin();
                let outcome = place(world, env, candidate);
                crate::perf::place_end(started);
                total.combine(outcome);
            }
        }
    }
    world.candidates = buffers;
    total
}

/// `OreFeature` 的配置：`targets[].target` 是 `RuleTest`，`targets[].state` 是方块状态。
#[derive(Debug, Clone)]
pub struct OreFeature {
    pub targets: Vec<(super::rule_test::RuleTest, u32)>,
    pub size: i32,
    pub discard_chance_on_air_exposure: f32,
}

impl OreFeature {
    pub fn parse(config: &Value) -> Result<Self, String> {
        let object = config.as_object().ok_or("ore feature must be an object")?;
        let size = object
            .get("size")
            .and_then(Value::as_i64)
            .ok_or("ore feature has no size")? as i32;
        let discard = object
            .get("discard_chance_on_air_exposure")
            .and_then(Value::as_f64)
            .unwrap_or(0.0) as f32;
        let targets = object
            .get("targets")
            .and_then(Value::as_array)
            .ok_or("ore feature has no targets")?;
        let mut parsed = Vec::with_capacity(targets.len());
        for target in targets {
            let rule = super::rule_test::RuleTest::parse(
                target.get("target").ok_or("ore target has no target")?,
            )?;
            let state = parse_state(target.get("state").ok_or("ore target has no state")?)?;
            parsed.push((rule, state));
        }
        Ok(Self {
            targets: parsed,
            size,
            discard_chance_on_air_exposure: discard,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candidate_stack_visits_children_before_the_next_sibling() {
        let mut buffers = CandidateBuffers::default();
        buffers.modified.extend([(1, 0, 0), (2, 0, 0)]);
        buffers.push_next(1);
        assert_eq!(buffers.stack.pop(), Some(((1, 0, 0), 1)));
        buffers.modified.clear();
        buffers.modified.extend([(1, 1, 0), (1, 2, 0)]);
        buffers.push_next(2);
        assert_eq!(buffers.stack.pop(), Some(((1, 1, 0), 2)));
        assert_eq!(buffers.stack.pop(), Some(((1, 2, 0), 2)));
        assert_eq!(buffers.stack.pop(), Some(((2, 0, 0), 1)));
        assert!(buffers.stack.is_empty());
    }

    #[test]
    fn parses_every_step_six_ore_modifier() {
        let text = mc_bamboo_data::worldgen::WORLDGEN;
        let root: Value = serde_json::from_str(text).unwrap();
        let registry = Registry::parse(root.as_object().unwrap()).unwrap();
        for &id in &registry.steps()[6] {
            let placed = registry.placed(id).unwrap();
            let (kind, config) = super::super::run::resolve_feature(&registry, &placed.feature)
                .unwrap_or_else(|| panic!("{} has no feature", placed.name));
            if kind != "minecraft:ore" {
                continue;
            }
            OreFeature::parse(config).unwrap_or_else(|e| panic!("{}: {e}", placed.name));
            for m in &placed.placement {
                Modifier::parse(m).unwrap_or_else(|e| panic!("{} modifier: {e}", placed.name));
            }
        }
    }

    #[test]
    fn parses_step_six_modifiers() {
        let cases = [
            (r#"{"type":"minecraft:count","count":30}"#, "count"),
            (r#"{"type":"minecraft:in_square"}"#, "in_square"),
            (r#"{"type":"minecraft:biome"}"#, "biome"),
            (r#"{"type":"minecraft:rarity_filter","chance":2}"#, "rarity"),
            (
                r#"{"type":"minecraft:heightmap","heightmap":"OCEAN_FLOOR_WG"}"#,
                "heightmap",
            ),
        ];
        for (text, label) in cases {
            let value: Value = serde_json::from_str(text).unwrap();
            assert!(Modifier::parse(&value).unwrap().is_supported(), "{label}");
        }
        let unknown: Value =
            serde_json::from_str(r#"{"type":"minecraft:fixed_placement"}"#).unwrap();
        assert!(!Modifier::parse(&unknown).unwrap().is_supported());
    }

    #[test]
    fn noise_based_count_parses_and_static_noise_is_stable() {
        let value: Value = serde_json::from_str(
            r#"{"noise_factor":80,"noise_to_count_ratio":120,"type":"minecraft:noise_based_count"}"#,
        )
        .unwrap();
        let modifier = Modifier::parse(&value).unwrap();
        assert!(modifier.is_supported());
        assert!(matches!(modifier, Modifier::NoiseBasedCount { .. }));
        // 静态噪声和世界种子无关，同一坐标两次求值必须完全一致且有限。
        // The static noise is seed-independent: identical and finite for one input.
        let first = crate::biome_temperature::biome_info_noise(12.5, -7.25);
        let second = crate::biome_temperature::biome_info_noise(12.5, -7.25);
        assert_eq!(first, second);
        assert!(first.is_finite());
    }

    #[test]
    fn parses_the_exported_cuboid_modifier() {
        // `coral/<color>_block` 的 placement 里是 `cuboid`：`xz_size` 与 `y_size` 都是
        // `uniform`，两个 include 缺省 true。
        // `coral/<color>_block` uses `cuboid` in its placement: both sizes are `uniform`
        // and both include flags default to true.
        let value: Value = serde_json::from_str(
            r#"{"type":"minecraft:cuboid","xz_size":{"max_inclusive":3,"min_inclusive":1,"type":"minecraft:uniform"},"y_size":{"max_inclusive":2,"min_inclusive":0,"type":"minecraft:uniform"}}"#,
        )
        .unwrap();
        let modifier = Modifier::parse(&value).unwrap();
        assert!(modifier.is_supported());
        assert!(matches!(
            modifier,
            Modifier::Cuboid {
                include_edges: true,
                include_interior: true,
                ..
            }
        ));
    }

    #[test]
    fn noise_threshold_count_picks_a_branch_from_static_noise() {
        // `noise_threshold_count` 只读静态噪声，不消费随机数。
        // `noise_threshold_count` reads only the static noise and consumes no random.
        let value: Value = serde_json::from_str(
            r#"{"noise_level":-0.5,"below_noise":1,"above_noise":2,"type":"minecraft:noise_threshold_count"}"#,
        )
        .unwrap();
        let modifier = Modifier::parse(&value).unwrap();
        assert!(modifier.is_supported());
        assert!(matches!(
            modifier,
            Modifier::NoiseThresholdCount {
                below_noise: 1,
                above_noise: 2,
                ..
            }
        ));
    }

    #[test]
    fn noise_threshold_count_is_supported() {
        let value: Value = serde_json::from_str(
            r#"{"type":"minecraft:noise_threshold_count","noise_level":-0.8,"below_noise":0,"above_noise":7}"#,
        )
        .unwrap();
        assert!(matches!(
            Modifier::parse(&value).unwrap(),
            Modifier::NoiseThresholdCount {
                noise_level,
                below_noise: 0,
                above_noise: 7,
            } if (noise_level + 0.8).abs() < 1e-9
        ));
        assert!(Modifier::parse(&value).unwrap().is_supported());
        // 每个 step 9 里带它的 placed feature 都必须整条解析通过。
        // Every step-9 placed feature carrying it must parse cleanly.
        let root: Value = serde_json::from_str(mc_bamboo_data::worldgen::WORLDGEN).unwrap();
        let mut seen = 0;
        for placed in root["placed_feature"].as_object().unwrap().values() {
            let Some(entries) = placed["placement"].as_array() else {
                continue;
            };
            for entry in entries {
                if entry["type"] == "minecraft:noise_threshold_count" {
                    assert!(Modifier::parse(entry).unwrap().is_supported());
                    seen += 1;
                }
            }
        }
        assert!(
            seen > 0,
            "no noise_threshold_count in the exported registry"
        );
    }

    #[test]
    fn parses_block_predicate_filter_and_flags_unported_predicates() {
        let air: Value = serde_json::from_str(
            r#"{"type":"minecraft:block_predicate_filter","predicate":{"type":"minecraft:matching_block_tag","tag":"minecraft:air"}}"#,
        )
        .unwrap();
        assert!(Modifier::parse(&air).unwrap().is_supported());
        // would_survive 的 sapling 存活判定已移植，整条修饰器现在支持。
        // A would_survive with a sapling has a ported survival check, so it is supported.
        let sapling: Value = serde_json::from_str(
            r#"{"type":"minecraft:block_predicate_filter","predicate":{"type":"minecraft:would_survive","state":"minecraft:oak_sapling"}}"#,
        )
        .unwrap();
        assert!(Modifier::parse(&sapling).unwrap().is_supported());
        // 存活判定未移植的 state 仍让整条修饰器 unsupported。
        // A state with an unported survival check still makes the modifier unsupported.
        let mushroom: Value = serde_json::from_str(
            r#"{"type":"minecraft:block_predicate_filter","predicate":{"type":"minecraft:would_survive","state":"minecraft:chorus_flower"}}"#,
        )
        .unwrap();
        assert!(!Modifier::parse(&mushroom).unwrap().is_supported());
        // 甘蔗 / 仙人掌的存活判定已移植，整条修饰器现在支持。
        // Sugar cane / cactus survival is ported, so the modifier is now supported.
        for name in ["minecraft:sugar_cane", "minecraft:cactus"] {
            let text = format!(
                r#"{{"type":"minecraft:block_predicate_filter","predicate":{{"type":"minecraft:would_survive","state":"{name}"}}}}"#
            );
            let value: Value = serde_json::from_str(&text).unwrap();
            assert!(Modifier::parse(&value).unwrap().is_supported(), "{name}");
        }
    }
}
