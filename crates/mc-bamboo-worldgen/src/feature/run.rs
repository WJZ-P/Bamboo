//! `ChunkGenerator.applyBiomeDecoration` 的主循环。
//!
//! 逐段照字节码（`ChunkGenerator.java` 604–833）：
//! 收 3×3 的群系调色板并集 → 每个 step 收集全局 index → 排序 →
//! `setFeatureSeed(decorationSeed, index, step)` → `FeaturePlacer` 栈 DFS → 放置。

use std::collections::HashSet;

use crate::{
    biome_manager::BiomeManager,
    random::{Algorithm, WorldgenRandom},
    sampler::Context,
    settings::{Samplers, Settings},
};

use super::{
    ChunkBlocks, ChunkLayers, DECORATION_STEPS, FeatureChunks, FeatureResult, composition,
    placement::PlacementEnv, provider::WorldGenerationContext, registry::Registry,
    world::FeatureWorld,
};

/// 一次 `features` 调用需要的、按种子建一次的东西。
pub struct FeatureContext<'a> {
    pub registry: &'a Registry,
    pub samplers: &'a Samplers,
    pub biomes: &'a BiomeManager<'a>,
    pub settings: &'a Settings,
    pub seed: i64,
    /// 生成器的维度：决定用哪份 `featuresPerStep`（每个 `LevelStem` 按自己的群系源排）。
    ///
    /// The generator's dimension: picks the `featuresPerStep` (each `LevelStem` sorts
    /// over its own biome source).
    pub dimension: crate::dimension::Dimension,
    pub flat: Option<&'a super::flat::FlatDecoration<'a>>,
    /// 只跑这些 step；`(1<<11)-1` 表示全部。过渡期诊断用。
    pub steps_mask: i32,
    /// 只跑这些条目；`None` 表示全部。每个条目是 Feature 类型 ID 或 placed feature
    /// 注册名，和 Java 侧 `--feature-types` / `--types` 的白名单判定一致（精确匹配其一）。
    /// 过渡期诊断用。
    ///
    /// Only run these entries; `None` means all. Each entry is a Feature type ID or
    /// a placed-feature registry name, matched the same way as Java's
    /// `--feature-types` / `--types` allow list (exact match on either). Diagnostic only.
    pub allowed_kinds: Option<&'a [String]>,
    /// `WorldGenRegion.getRandom()`：`MossyCarpetBlock.placeAt` 一类调用读的是它，
    /// 不是 `(index, step)` 播种的地物 `random`。整个 `features` 调用共用一份。
    ///
    /// `WorldGenRegion.getRandom()`, read by calls such as `MossyCarpetBlock.placeAt`
    /// instead of the per-feature `random`. Shared by the whole `features` call.
    pub region_random: &'a crate::random::Random,
    /// `applyBiomeDecoration` 每个 step 开头要先放结构件；`None` 表示这次调用只跑
    /// 地物（旧对拍 / 诊断路径）。结构按注册名分组，组内顺序由调用方给。
    ///
    /// Vanilla places structures before features at the start of each step. `None`
    /// runs features only (legacy oracles / diagnostics).
    pub structures: Option<&'a crate::structure::place_step::StructurePlacement<'a>>,
}

/// `ChunkGenerator.applyBiomeDecoration`，纯函数。
pub fn features(input: &FeatureChunks, ctx: &FeatureContext<'_>) -> Result<FeatureResult, String> {
    let (mut result, layers) = features_with_blocks(input, input.blocks.each_ref(), ctx)?;
    result.blocks = layers.each_ref().map(ChunkLayers::to_blocks);
    Ok(result)
}

/// [`features`]，方块从 `blocks` 读而不是 `input.blocks`；写过的层随结果交出，结果里的
/// `blocks` 留空。
///
/// [`features`] reading blocks from `blocks` instead of `input.blocks`; written layers come
/// back beside the result, whose own `blocks` stay empty.
pub(crate) fn features_with_blocks<'a>(
    input: &'a FeatureChunks,
    blocks: [&'a ChunkBlocks; 9],
    ctx: &FeatureContext<'_>,
) -> Result<(FeatureResult, [ChunkLayers<'a>; 9]), String> {
    let _scope = mc_bamboo_core::scope_profile::scope("features.loop");
    let mut unsupported = false;

    // 字节码 132-177：ChunkPos.rangeClosed(center,1) 九个区块，把每个 section 的
    // quart 群系调色板收进 ObjectArraySet（插入序），再 retainAll(possibleBiomes)。
    // 之后 Arrays.sort(indices) 会排序，所以并集内容正确即可，顺序不影响结果。
    let mut biome_set: Vec<u32> = Vec::new();
    let mut seen = HashSet::new();
    for sections in input.biomes.iter() {
        for cells in sections {
            for &id in cells {
                if seen.insert(id) {
                    biome_set.push(id);
                }
            }
        }
    }

    // 90-130：WorldgenRandom(Xoroshiro) + setDecorationSeed(level.getSeed(),
    // origin.x, origin.z)。origin = (centerX*16, minSectionY*16, centerZ*16)。
    let random = WorldgenRandom::new(Algorithm::Xoroshiro.new_instance(0));
    let decoration_seed =
        random.set_decoration_seed(ctx.seed, input.center_x * 16, input.center_z * 16);

    let generation = ctx.flat.map_or(
        WorldGenerationContext {
            min_y: ctx.settings.min_y,
            height: ctx.settings.height,
            sea_level: ctx.settings.sea_level,
        },
        |flat| flat.generation(input),
    );
    let mut world = {
        let _scope = mc_bamboo_core::scope_profile::scope("features.world_new");
        FeatureWorld::with_blocks(input, blocks, generation.sea_level, ctx.seed)?
    };
    world.set_has_skylight(ctx.dimension.dimension_type().has_skylight);
    world.set_generation(generation);
    let origin = (input.center_x * 16, input.min_y, input.center_z * 16);
    // BiomeManager 的 resolver 是 createUncachedResolver(state)：官方用
    // SamplerContext.EMPTY_UNCACHED，单点求值不记忆缓存。这里不能用带缓存的
    // Context，否则同一坐标在不同调用顺序下会读到上一次成批求值的缓冲。
    let mut density_context = Context::uncached();
    // BiomeFilter 的 zoom 种子只跟世界种子有关，和 step / placed feature 无关；
    // 原来每个 placed feature 都做一次 SHA-256。
    // The BiomeFilter zoom seed depends only on the world seed; it used to
    // recompute a SHA-256 for every placed feature.
    let zoom_seed = crate::biome_manager::obfuscate_seed(ctx.seed);
    let biomes = &input.biomes;
    // 群系格按区块（`DimensionType`）的高度存，不是噪声设置那一截。
    // Biome cells follow the chunk (`DimensionType`) height, not the noise settings.
    let min_y = input.min_y;
    let center_x = input.center_x;
    let center_z = input.center_z;
    let mut biome_at = |x: i32, y: i32, z: i32| -> u32 {
        if let Some(flat) = ctx.flat {
            return flat.biome;
        }
        let corner = crate::biome_manager::fiddled_corner(zoom_seed, x, y, z);
        match super::world::noise_biome_in(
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

    for step in 0..DECORATION_STEPS {
        if ctx.steps_mask & (1 << step) == 0 {
            continue;
        }
        // 官方 238–418 行：`shouldGenerateStructures()` 为真时，先按 step 分组放结构，
        // 每个结构用 per-step 局部 index 播种，再跑本 step 的地物（全局 index）。
        // Vanilla 238–418: when structures are enabled, place this step's structures
        // first with a per-step local index, then run the step's features.
        if let Some(placement) = ctx.structures {
            // `FeaturePoolElement.place` 要跑一个 placed feature，得拿到地物注册表、
            // 群系、设置与 `WorldGenRegion.getRandom()`。这里直接复用本次
            // `applyBiomeDecoration` 的上下文，不新建随机源。
            // `FeaturePoolElement.place` runs a placed feature, so it needs the
            // feature registry, biomes, settings and the region random from this
            // very `applyBiomeDecoration` call (no new random source).
            let feature_ctx = crate::structure::place_step::FeaturePlacementContext {
                registry: ctx.registry,
                samplers: ctx.samplers,
                biomes: ctx.biomes,
                generation,
                flat: ctx.flat,
                region_random: ctx.region_random,
                feature_chunks: input,
            };
            let _scope = mc_bamboo_core::scope_profile::scope("features.structures");
            placement.place(&mut world, input, step, Some(&feature_ctx))?;
        }
        let flat_features;
        let globals = if let Some(flat) = ctx.flat {
            flat_features = flat.features_at(ctx.registry, step)?;
            flat_features.as_slice()
        } else {
            &ctx.registry.steps_for(ctx.dimension)[step]
        };
        // 418-561：IntArraySet indices，遍历并集里的每个群系的 features[step]，
        // 把每个 placed feature 换成 featuresPerStep[step] 的全局 index。
        let mut indices: Vec<u32> = Vec::new();
        if ctx.flat.is_some() {
            for (index, &id) in globals.iter().enumerate() {
                let placed = ctx
                    .registry
                    .placed(id)
                    .ok_or("missing flat placed feature")?;
                if ctx.allowed_kinds.is_none_or(|selectors| {
                    selectors
                        .iter()
                        .any(|s| ctx.registry.placed_id(s) == Some(id))
                        || resolve_feature(ctx.registry, &placed.feature)
                            .is_some_and(|(kind, _)| selectors.contains(&kind))
                }) {
                    indices.push(index as u32);
                }
            }
        } else {
            for &biome in &biome_set {
                for name in ctx.registry.biome_features(biome, step) {
                    let Some(id) = ctx.registry.placed_id(name) else {
                        continue;
                    };
                    // 过渡期 `--feature-types` / `--types` / `--ore-only`：Java 侧把不在
                    // 白名单里的 HolderSet 换空了，这里要用同一套判定收集 indices，否则
                    // 两边跑的 (index, step) 集合不同。白名单条目既可以是 placed feature
                    // 注册名，也可以是 Feature 类型 ID；两处都精确匹配其一，和 Java 对称。
                    // Java empties the non-whitelisted HolderSets; collect indices with
                    // the same rule so both sides run the same (index, step) set. A
                    // selector is a placed-feature name OR a Feature type ID, matched
                    // exactly, symmetric with Java's allow list.
                    if let Some(selectors) = ctx.allowed_kinds {
                        let by_name = selectors.iter().any(|s| s == name);
                        if !by_name {
                            let Some(placed) = ctx.registry.placed(id) else {
                                continue;
                            };
                            let Some((kind, _)) = resolve_feature(ctx.registry, &placed.feature)
                            else {
                                continue;
                            };
                            if !selectors.iter().any(|s| s == &kind) {
                                continue;
                            }
                        }
                    }
                    // featuresPerStep[step] 是按全局 index 排好的列表，下标即 index。
                    // 找不到说明这个 placed feature 不在导出的全局顺序里 —— 目前
                    // `features_per_step` 只按主世界群系的并集排（见 `Extractor.featuresPerStep`），
                    // 所以下界 / 末地群系的 placed feature 都会落到这里。静默跳过会让
                    // 对拍报出「0 不一致」的假绿，必须标 unsupported。
                    //
                    // A missing index means the placed feature is not in the exported global
                    // order: `features_per_step` is sorted over the overworld biome set only
                    // (see `Extractor.featuresPerStep`), so nether and end entries land here.
                    // Skipping silently would report a false "0 mismatches".
                    if let Some(index) = ctx.registry.step_index_for(ctx.dimension, step, id) {
                        indices.push(index);
                    } else {
                        unsupported = true;
                    }
                }
            }
        }
        indices.sort_unstable();
        indices.dedup();

        for &index in &indices {
            // 643-651：setFeatureSeed(decorationSeed, index, step)。
            random.set_feature_seed(decoration_seed, index as i32, step as i32);
            let placed_id = globals[index as usize];
            let Some(placed) = ctx.registry.placed(placed_id) else {
                unsupported = true;
                continue;
            };

            // `BiomeFilter` 的闭包只建一次（循环外），这里只换掉本 placed
            // feature 的 `top_feature`。读 3×3 quart 格、越界回退单点气候的
            // 语义不变，见上面闭包的注释。
            // Reuse the single BiomeFilter closure; only `top_feature` changes
            // per placed feature. The 3x3 quart-cell lookup and out-of-range
            // single-point climate fallback are unchanged.
            let mut env = PlacementEnv {
                flat: ctx.flat,
                generation,
                biome_at: &mut biome_at,
                registry: ctx.registry,
                top_feature: Some(placed_id),
                region_random: ctx.region_random,
            };
            crate::perf::feature_begin(step, placed_id);
            // 组合类会在 Feature.place 里递归再走一轮修饰器链；整棵树是否都移植
            // 由 place_placed 汇总，任一未移植分支都让本区块标 unsupported。
            // Composition features recurse into more placement chains inside Feature.place;
            // place_placed reports whether the whole tree is ported.
            let outcome = composition::place_entry(
                ctx.registry,
                placed,
                &mut world,
                &mut env,
                &random,
                origin,
            );
            crate::perf::feature_end();
            if !outcome.supported {
                unsupported = true;
            }
        }
        if step == 10
            && let Some(flat) = ctx.flat
        {
            flat.fill_layers(&mut world, origin);
        }
    }

    let _scope = mc_bamboo_core::scope_profile::scope("features.finish");
    Ok(world.finish_layers(unsupported))
}

/// 解析 `PlacedFeature.feature`：注册表引用（字符串）或内联配置（对象）。
/// 返回 `(类型 ID, 配置对象)`。
///
/// Resolve `PlacedFeature.feature`: a registry reference (string) or an inline config
/// (object). Returns `(type id, config object)`.
pub fn resolve_feature<'a>(
    registry: &'a Registry,
    value: &'a serde_json::Value,
) -> Option<(String, &'a serde_json::Value)> {
    match value {
        serde_json::Value::String(name) => {
            let id = registry.feature_id(name)?;
            let def = registry.feature(id)?;
            Some((def.kind.clone(), &def.config))
        }
        serde_json::Value::Object(object) => {
            let kind = object.get("type")?.as_str()?.to_owned();
            Some((kind, value))
        }
        _ => None,
    }
}
