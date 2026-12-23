//! 官方 `MaterialSystem` / `MaterialRuleContext` / `MaterialRules`：地表规则（含矿脉）。
//!
//! 规则树和条件树是数据包 codec 的 JSON，由 `mc-bamboo-vanilla` 从官方注册表导出，
//! 存在 `mc-bamboo-data` 的 `worldgen.json` 里。这里按官方 `compile` 的顺序把树编译成
//! 求值节点，再照 `MaterialSystem.buildSurface` 的逐列扫描应用到 `doFill` 的方块上。
//!
//! 只做纯函数：不接进游戏，不碰 `ProtoChunk` 的高度图/后期处理表以外的字段。
//! 官方 `getMinSurfaceLevel`、矿脉密度、条件噪声都走 `NoiseChunk` 的同一个
//! `cachingSamplers`，所以这里也用外部传进来的同一个 [`Context`]。

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use mc_bamboo_data::{block_by_name, blocks, state_cell};
use serde_json::Value;

use crate::{
    biome_manager::{self, ClimateCache},
    biome_region::BiomeGetter,
    density::{self, FunctionRegistry, NoiseRegistry, Ref},
    math::{floor_f32, java_floor_div, java_round},
    noise::Noise as NoiseInstance,
    random::{PositionalFactory, Random},
    sampler::{Compiler, Context, Sampler},
    settings::{Samplers as RouterSamplers, Settings},
    volume::Volume,
};

/// 官方 `null` 的 `BlockState`：规则没有给出方块。
const NO_STATE: u32 = u32::MAX;
/// `HOW_FAR_BELOW_PRELIMINARY_SURFACE_LEVEL_TO_BUILD_SURFACE`。
const BELOW_PRELIMINARY_SURFACE: i32 = 8;
/// `DimensionType.WAY_BELOW_MIN_Y`。
const WAY_BELOW_MIN_Y: i32 = -32512;
const I32_MIN: i32 = i32::MIN;
const I32_MAX: i32 = i32::MAX;
const BAND_COUNT: usize = 192;

/// 规则树的编译产物，按种子建一次。
#[derive(Debug)]
pub struct MaterialRules {
    steps: Vec<RuleStep>,
    biome_conditions: Vec<Vec<u32>>,
    biomes: Option<Arc<crate::biome_registry::BiomeRegistry>>,
    badlands: u32,
    frozen_oceans: [u32; 2],
    /// `MaterialSystem` 的九条内置噪声只跟种子有关，按 `Generator` 缓存一次。
    system: Option<System>,
    /// 条件噪声实例，按 `noise_ids` 的顺序。
    condition_noises: Vec<Arc<NoiseInstance>>,
    /// 192 格陶土色带，按种子算一次。
    clay_bands: Vec<u32>,
    veins: Vec<Vein>,
    /// 条件噪声的 ID，按首次出现顺序编号。
    noise_ids: Vec<String>,
    /// `minecraft:ore` 的 positional random factory。
    ore_random: PositionalFactory,
}

#[derive(Debug)]
struct Vein {
    ore: u32,
    raw_ore: u32,
    filler: u32,
    raw_ore_chance: f32,
    density: Sampler,
    richness: Sampler,
    filler_gap: Sampler,
    /// `density` 和 `richness` 的 `cache` 格子没有别的采样器会读，可以只求用得到的部分。
    /// No other sampler reads the `cache` cells of `density` and `richness`, so only the parts
    /// that are used need evaluating.
    isolated: bool,
}

/// 一条矿脉在规则体积里的密度和富集度。只有 `first..first + rows` 这些行有缓冲，其余行的
/// 密度不大于 0；密度没有一处为正时不求富集度，`rows` 是 0。
///
/// A vein's density and richness over the rule volume. Only rows `first..first + rows` are
/// buffered, the density elsewhere is not positive. With no positive density anywhere the richness
/// is not evaluated and `rows` is 0.
struct VeinBuffers {
    first: usize,
    rows: usize,
    density: Vec<f32>,
    richness: Vec<f32>,
}

impl VeinBuffers {
    /// 按官方 `MaterialRule.compile` 的顺序求一条矿脉。
    fn sample(vein: &Vein, context: &mut Context, expected: &Volume) -> Self {
        let window = if vein.isolated {
            vein.density.positive_window(context, expected)
        } else {
            0..expected.size_y
        };
        let volume = Volume {
            size_y: window.end - window.start,
            min_y: expected.block_y(window.start),
            ..*expected
        };
        let mut density = context.acquire(volume.len());
        let mut richness = context.acquire(volume.len());
        let mut rows = volume.size_y as usize;
        if rows > 0 {
            context.skip_unused_branches(vein.isolated, |context| {
                vein.density.sample_volume(context, &mut density, &volume);
                if vein.isolated && !density.iter().any(|&value| value > 0.0) {
                    rows = 0;
                } else {
                    vein.richness.sample_volume(context, &mut richness, &volume);
                }
            });
        }
        Self {
            first: window.start as usize,
            rows,
            density,
            richness,
        }
    }

    /// 第 `column` 列从底往上第 `dy` 行在缓冲里的下标，没有缓冲的行是 `None`。
    /// Buffer index of row `dy` in the given column, `None` for rows without a buffer.
    fn index(&self, column: usize, dy: usize) -> Option<usize> {
        let row = dy.wrapping_sub(self.first);
        (row < self.rows).then(|| column * self.rows + row)
    }
}

/// 条件节点。官方的 `LazyYCondition` / `LazyXZCondition` 每个编译实例只在同一格上被问一次，
/// 求值直接用 `RuleContext` 当前状态即可，缓存只影响速度。
#[derive(Debug)]
enum CondNode {
    Biome(usize),
    Hole,
    Steep,
    StoneDepth {
        ceiling: bool,
        add_surface_depth: bool,
        offset: i32,
        secondary_depth_range: i32,
    },
    YAbove {
        anchor: Anchor,
        add_stone_depth: bool,
        surface_depth_multiplier: i32,
    },
    Water {
        offset: i32,
        surface_depth_multiplier: i32,
        add_stone_depth: bool,
    },
    NoiseThreshold {
        noise: usize,
        is_3d: bool,
        min: f64,
        max: f64,
    },
    VerticalGradient {
        true_at_and_below: Anchor,
        false_at_and_above: Anchor,
        random: PositionalFactory,
    },
    AbovePreliminarySurface,
    Temperature,
}

#[derive(Debug)]
enum RuleStep {
    Block(u32),
    Bandlands,
    // 条件不满足时跳到整个 then_run 之后。成功写方块即结束余下全部序列。
    // A false condition skips its entire then_run. The first block ends all enclosing sequences.
    Condition {
        node: CondNode,
        inverted: bool,
        skip_to: usize,
    },
    Vein(usize),
}

/// 官方 `VerticalAnchor`。
#[derive(Debug, Clone, Copy)]
enum Anchor {
    Absolute(i32),
    AboveBottom(i32),
    BelowTop(i32),
}

impl Anchor {
    fn from_json(value: &Value) -> Result<Self, String> {
        let object = value.as_object().ok_or("anchor must be an object")?;
        for (name, kind) in [("absolute", 0), ("above_bottom", 1), ("below_top", 2)] {
            if let Some(offset) = object.get(name).and_then(Value::as_i64) {
                let offset = i32::try_from(offset).map_err(|_| "anchor out of range")?;
                return Ok(match kind {
                    0 => Self::Absolute(offset),
                    1 => Self::AboveBottom(offset),
                    _ => Self::BelowTop(offset),
                });
            }
        }
        Err("unknown vertical anchor".to_owned())
    }

    fn resolve(self, min_y: i32, height: i32) -> i32 {
        match self {
            Self::Absolute(y) => y,
            Self::AboveBottom(offset) => min_y.wrapping_add(offset),
            Self::BelowTop(offset) => height
                .wrapping_sub(1)
                .wrapping_add(min_y)
                .wrapping_sub(offset),
        }
    }
}

/// `MaterialSystem` 构造器和 `MaterialRuleContext` 合在一起：一次地表扫描的全部状态。
struct Scan<'a> {
    surface_noise: &'a NoiseInstance,
    surface_secondary_noise: &'a NoiseInstance,
    clay_bands_offset_noise: &'a NoiseInstance,
    /// `MaterialSystem.noiseRandom`，`getSurfaceDepth` 和冰山扩展用它。
    positional: PositionalFactory,
    noises: &'a [Arc<NoiseInstance>],
    clay_bands: &'a [u32],
    sea_level: i32,
    min_y: i32,
    height: i32,
    /// 矿脉成批求值的体积。
    expected: Volume,
    vein_column: Option<usize>,
    preliminary: Volume,
    preliminary_buffer: Vec<f32>,
    preliminary_ready: bool,
    router: &'a RouterSamplers,
    biome_manager: &'a BiomeGetter<'a>,
    next_step: &'a [usize],
    /// 一次扫描里反复问的气候参数；`topMaterial` 单独建一张 1×1×1 的。
    climate: &'a mut ClimateCache,
    block_x: i32,
    block_z: i32,
    surface_gradient_x: i32,
    surface_gradient_z: i32,
    surface_depth: i32,
    surface_secondary: Option<f64>,
    min_surface_level: Option<i32>,
    block_y: i32,
    water_height: i32,
    stone_depth_below: i32,
    stone_depth_above: i32,
    biome: Option<u32>,
    octant: Option<(i32, Option<u32>)>,
    /// `MaterialRuleContext.createNoiseSampler2d/3d` 的 `DoubleSupplier`：按代数惰性求值，
    /// 每列（2d）或每格（3d）第一次被问到才算一次。
    noise_2d: Vec<Option<(usize, f64)>>,
    noise_3d: Vec<Option<(usize, f64)>>,
    /// `MaterialRuleContext.lastUpdateXZ` / `lastUpdateY`。
    update_xz: usize,
    update_y: usize,
    veins: Vec<VeinBuffers>,
}

// 检查所有具名条目，包括未被当前维度选中的。用显式栈限制后续递归展开的深度和总量。
// Check even entries unused by this dimension. Bound recursive expansion with an explicit stack.
pub(crate) fn validate_references(root: &serde_json::Map<String, Value>) -> Result<(), String> {
    let rules = object(root, "material_rule")?;
    let conditions = object(root, "material_condition")?;
    let mut pending = Vec::new();
    for (key, first, condition) in rules
        .iter()
        .map(|(k, v)| (k, v, false))
        .chain(conditions.iter().map(|(k, v)| (k, v, true)))
        .chain(
            object(root, "noise_settings")?
                .iter()
                .filter_map(|(k, v)| Some((k, v.get("material_rule")?, false))),
        )
    {
        validate_tree(key, first, condition, rules, conditions, &mut pending)?;
    }
    Ok(())
}

fn validate_tree<'a>(
    key: &str,
    first: &'a Value,
    condition: bool,
    rules: &'a serde_json::Map<String, Value>,
    conditions: &'a serde_json::Map<String, Value>,
    pending: &mut Vec<(&'a Value, bool, usize)>,
) -> Result<(), String> {
    pending.push((first, condition, 0usize));
    let mut count = 0;
    while let Some((value, condition, depth)) = pending.pop() {
        count += 1;
        if depth > 64 || count > 65536 {
            return Err(format!("recursive or oversized material definition {key}"));
        }
        let next = depth + 1;
        if let Some(id) = value.as_str() {
            let table = if condition { conditions } else { rules };
            let target = table
                .get(id)
                .ok_or_else(|| format!("unknown material reference {id} in {key}"))?;
            pending.push((target, condition, next));
            continue;
        }
        let kind = value["type"]
            .as_str()
            .ok_or_else(|| format!("missing material type in {key}"))?;
        match (condition, kind) {
            (false, "minecraft:condition") => {
                pending.push((&value["if_true"], true, next));
                pending.push((&value["then_run"], false, next));
            }
            (false, "minecraft:sequence") => {
                let children = value["sequence"]
                    .as_array()
                    .ok_or("missing material sequence")?;
                pending.extend(children.iter().map(|child| (child, false, next)));
            }
            (true, "minecraft:not") => pending.push((&value["invert"], true, next)),
            (false, "minecraft:block" | "minecraft:bandlands" | "minecraft:ore_vein")
            | (
                true,
                "minecraft:biome"
                | "minecraft:hole"
                | "minecraft:steep"
                | "minecraft:stone_depth"
                | "minecraft:y_above"
                | "minecraft:water"
                | "minecraft:noise_threshold"
                | "minecraft:vertical_gradient"
                | "minecraft:above_preliminary_surface"
                | "minecraft:temperature",
            ) => {}
            _ => return Err(format!("invalid material type {kind} in {key}")),
        }
    }
    Ok(())
}

impl MaterialRules {
    /// 从 `worldgen.json` 的注册表编译主世界的规则树。
    ///
    /// `compiler` 必须是 `Generator` 用来编译路由和含水层的那个，官方一个 `RandomState`
    /// 只有一个 `DensityFunctionCompiler`，`cache` 编号因此共用。
    pub fn compile(
        root: &serde_json::Map<String, Value>,
        raw_functions: &serde_json::Map<String, Value>,
        noises: &NoiseRegistry,
        functions: &FunctionRegistry,
        compiler: &mut Compiler,
        material_rule: &str,
    ) -> Result<Self, String> {
        // 直接编译时传入的表可能未经过整张世界表的校验。
        // Direct callers may supply tables that have not passed whole-world validation.
        let first = Value::String(material_rule.to_owned());
        validate_tree(
            material_rule,
            &first,
            false,
            object(root, "material_rule")?,
            object(root, "material_condition")?,
            &mut Vec::new(),
        )?;
        Self::compile_holder(
            root,
            raw_functions,
            noises,
            functions,
            compiler,
            &first,
            None,
        )
    }

    pub(crate) fn compile_holder(
        root: &serde_json::Map<String, Value>,
        raw_functions: &serde_json::Map<String, Value>,
        noises: &NoiseRegistry,
        functions: &FunctionRegistry,
        compiler: &mut Compiler,
        material_rule: &Value,
        biomes: Option<&Arc<crate::biome_registry::BiomeRegistry>>,
    ) -> Result<Self, String> {
        let rules = object(root, "material_rule")?;
        let conditions = object(root, "material_condition")?;
        let mut entries: HashMap<String, Ref> = functions
            .ids()
            .map(|id| {
                (
                    id.to_owned(),
                    Ref::clone(functions.get(id).expect("刚问过")),
                )
            })
            .collect();
        let mut resolving = HashSet::new();
        let mut veins = Vec::new();
        let mut noise_ids = Vec::new();
        let mut biome_conditions = Vec::new();
        let mut noise_map = HashMap::new();
        let mut visited = HashSet::new();
        let mut steps = Vec::new();
        parse_rule(
            &mut steps,
            material_rule,
            rules,
            conditions,
            raw_functions,
            noises,
            &mut entries,
            &mut resolving,
            compiler,
            &mut veins,
            &mut ConditionIds {
                registry: biomes.map(Arc::as_ref),
                biomes: &mut biome_conditions,
                names: &mut noise_ids,
                map: &mut noise_map,
            },
            &mut visited,
        )?;
        let bound =
            |key| crate::biome_registry::resolve(biomes.map(Arc::as_ref), key).unwrap_or(u32::MAX);
        Ok(Self {
            steps,
            biome_conditions,
            biomes: biomes.cloned(),
            badlands: bound("minecraft:eroded_badlands"),
            frozen_oceans: [
                bound("minecraft:frozen_ocean"),
                bound("minecraft:deep_frozen_ocean"),
            ],
            system: None,
            condition_noises: Vec::new(),
            clay_bands: Vec::new(),
            veins,
            noise_ids,
            ore_random: compiler.random_factory("minecraft:ore"),
        })
    }

    /// 规则里用到的全部密度采样器。 / Every density sampler the rules use.
    pub(crate) fn samplers(&self) -> impl Iterator<Item = &Sampler> {
        self.veins
            .iter()
            .flat_map(|vein| [&vein.density, &vein.richness, &vein.filler_gap])
    }

    /// 矿脉的 `cache` 格子除了矿脉自己还有没有人读。`others` 是同一个上下文里别的采样器。
    /// Whether anything but the veins reads their `cache` cells; `others` are the remaining
    /// samplers sharing the context.
    pub(crate) fn isolate_veins<'a>(&mut self, others: impl IntoIterator<Item = &'a Sampler>) {
        let mut read: HashSet<usize> = others.into_iter().flat_map(Sampler::cache_ids).collect();
        read.extend(
            self.veins
                .iter()
                .flat_map(|vein| vein.filler_gap.cache_ids()),
        );
        for vein in &mut self.veins {
            vein.isolated = [&vein.density, &vein.richness]
                .into_iter()
                .flat_map(Sampler::cache_ids)
                .all(|id| !read.contains(&id));
        }
    }

    #[cfg(test)]
    pub(crate) fn veins_are_isolated(&self) -> bool {
        self.veins.iter().all(|vein| vein.isolated)
    }

    #[cfg(test)]
    pub(crate) fn share_veins(&mut self) {
        self.veins.iter_mut().for_each(|vein| vein.isolated = false);
    }

    /// 按种子造一次九条内置噪声、条件噪声和陶土色带。
    pub fn prepare(
        &mut self,
        noises: &NoiseRegistry,
        positional: PositionalFactory,
        settings: &Settings,
    ) -> Result<(), String> {
        if self.system.is_some() {
            return Ok(());
        }
        let system = System::new(noises, positional, settings)?;
        self.condition_noises = self
            .noise_ids
            .iter()
            .map(|id| {
                let parameters = noises
                    .get(id)
                    .ok_or_else(|| format!("missing noise {id}"))?;
                Ok(Arc::new(parameters.create(&positional.from_hash_of(id))))
            })
            .collect::<Result<Vec<_>, String>>()?;
        // 陶土色带的随机源只在这一次准备里用；`Random` 带 `Cell`，留在 `System` 里
        // 会让整份规则变成非 `Sync`，没法在全进程共用。
        // The clay-band random is used only during this one preparation; `Random`
        // holds `Cell`s, and keeping it in `System` would make the whole rule set
        // non-`Sync` and impossible to share process-wide.
        let bands_random = positional.from_hash_of("minecraft:clay_bands");
        self.clay_bands = generate_bands(&bands_random);
        self.system = Some(system);
        Ok(())
    }

    /// `MaterialSystem.buildSurface`：把规则应用到 `layers` 上。
    ///
    /// `possible_biomes` 对应官方 `MaterialRuleContext.possibleBiomes()`：真实服务端路径
    /// 传周围 3×3 区块调色板的并集，`BiomeCondition.compile` 据此把「集合里没有任何该
    /// 群系」的条件折叠成常量 `false`、「集合里全是该群系」折叠成常量 `true`；传 `None`
    /// 等价于简化路径和 `topMaterial` 的 `possibleBiomes = null`，每个条件都逐格判定。
    ///
    /// `MaterialSystem.buildSurface`: apply the rules to `layers`. `possible_biomes`
    /// mirrors vanilla's `MaterialRuleContext.possibleBiomes()`: the real-server path
    /// passes the 3×3 palette union, which lets `BiomeCondition.compile` fold "no such
    /// biome can appear" to constant `false` and "every biome is one of these" to
    /// constant `true`; `None` matches both the simplified path and `topMaterial`'s
    /// `possibleBiomes = null`, where every condition is decided per cell.
    #[allow(clippy::too_many_arguments)]
    pub fn build_surface(
        &self,
        layers: &mut [Vec<u16>],
        chunk_x: i32,
        chunk_z: i32,
        settings: &Settings,
        context: &mut Context,
        router: &RouterSamplers,
        biome_manager: &BiomeGetter<'_>,
        possible_biomes: Option<&[u32]>,
        noises: &NoiseRegistry,
        positional: PositionalFactory,
        post_processing: &mut Vec<(i32, i32, i32)>,
    ) -> Result<(), String> {
        let system = self
            .system
            .as_ref()
            .ok_or("material system was not prepared")?;
        let mut heights = SurfaceHeights::new(layers, settings.min_y);
        let highest = heights.highest_section(settings.min_y);
        let top_y = (highest + settings.min_y / 16) * 16 + 15;
        let min_x = chunk_x.wrapping_mul(16);
        let min_z = chunk_z.wrapping_mul(16);
        // `getBiome` 和规则条件用的是 (blockX-2, blockY-2, blockZ-2) 的 quart 格，
        // 加上八角插值可能选到的 +1 角；y 从 minY 到最高非空段。
        let mut climate = ClimateCache::new(
            java_floor_div(min_x.wrapping_sub(2), 4).wrapping_sub(1),
            java_floor_div(settings.min_y.wrapping_sub(2), 4).wrapping_sub(1),
            java_floor_div(min_z.wrapping_sub(2), 4).wrapping_sub(1),
            8,
            java_floor_div(settings.height, 4).wrapping_add(4),
            8,
        );
        // 内置最长的地表序列有 263 步。更长的自定义规则仍按实际长度处理。
        // The longest built-in sequence has 263 steps. Custom sequences can be longer.
        let mut local = [0; 320];
        let mut extra;
        let next_step: &[usize] = if let Some(possible) = possible_biomes
            && !self.biome_conditions.is_empty()
        {
            let len = self.steps.len() + 1;
            let targets = if let Some(buf) = local.get_mut(..len) {
                buf
            } else {
                extra = vec![0; len];
                &mut extra
            };
            link_biomes(&self.steps, &self.biome_conditions, possible, targets);
            targets
        } else {
            &[]
        };
        // 同一高度的各列共用规则入口和深处的结果。超过内置高度的部分从头求值。
        // All columns share an entry and a deep result at each height. Taller custom levels start at
        // step zero above the table.
        let mut entries = [(0, None); 384];
        for (dy, (entry, deep)) in entries
            .iter_mut()
            .take(settings.height as usize)
            .enumerate()
        {
            let y = settings.min_y.wrapping_add(dy as i32);
            *entry = height_entry(&self.steps, settings.min_y, settings.height, y);
            *deep = deep_state(
                &self.steps,
                next_step,
                *entry,
                settings.min_y,
                settings.height,
                y,
            );
        }
        let mut scan = Scan::new(
            self,
            system,
            layers,
            chunk_x,
            chunk_z,
            settings,
            context,
            router,
            biome_manager,
            next_step,
            &mut climate,
            noises,
            positional,
            (16, (top_y - settings.min_y + 1).max(1), 16),
            (min_x, settings.min_y, min_z),
            (16, 1, 16),
            (min_x, 0, min_z),
        )?;

        for x in 0..16 {
            for z in 0..16 {
                let block_x = min_x + x;
                let block_z = min_z + z;
                let start = heights.at(x, z) + 1;
                let biome = scan.biome_manager.biome_cached(
                    router,
                    &mut Context::uncached(),
                    block_x,
                    start,
                    block_z,
                    Some(scan.climate),
                );
                if biome == self.badlands {
                    eroded_badlands_extension(
                        layers, system, settings, x, z, block_x, block_z, start,
                    );
                    heights.refresh(layers, settings.min_y, x, z);
                }
                let start = heights.at(x, z) + 1;
                let (gradient_x, gradient_z) = heights.gradients(x, z);
                scan.update_xz(block_x, block_z, gradient_x, gradient_z);
                let mut refresh = false;
                let mut stone_depth_above: i32 = 0;
                let mut min_y_stone = I32_MAX;
                let mut water_height = I32_MIN;
                // 测量「只生成切割线以上」时，扫描到这一行就停（默认是 `min_y`）。
                // When measuring "only above the cut line", stop the scan at this row
                // (the default is `min_y`).
                let scan_floor = crate::perf::floors().surface.unwrap_or(settings.min_y);
                for y in (settings.min_y..=start).rev() {
                    if y < scan_floor {
                        break;
                    }
                    match surface_layer(layers, settings.min_y, x, y, z, min_y_stone) {
                        SurfaceLayer::Air => {
                            stone_depth_above = 0;
                            water_height = I32_MIN;
                            continue;
                        }
                        SurfaceLayer::Fluid => {
                            if water_height == I32_MIN {
                                water_height = y.wrapping_add(1);
                            }
                            continue;
                        }
                        SurfaceLayer::Stone(bottom) => min_y_stone = bottom,
                    }
                    stone_depth_above = stone_depth_above.wrapping_add(1);
                    if y >= settings.min_y && y < settings.min_y + settings.height {
                        let dy = (y - settings.min_y) as usize;
                        let (entry, deep) = entries.get(dy).copied().unwrap_or((0, None));
                        // 初步地面以下、又不在矿脉里的石头，结果只由高度决定。
                        // Stone below the preliminary surface and outside veins depends on height only.
                        let state = if let Some(state) = deep
                            && scan.min_surface_level.is_some_and(|level| y < level)
                            && !scan.vein_at(dy)
                        {
                            state
                        } else {
                            let stone_depth_below = y.wrapping_sub(min_y_stone).wrapping_add(1);
                            scan.update_y(stone_depth_above, stone_depth_below, water_height, y);
                            self.apply(&mut scan, context, entry)
                        };
                        if state != NO_STATE {
                            layer_set(layers, settings.min_y, x, y, z, state);
                            // 扫描只替换非空方块，仅移除原列顶时可能改变高度。
                            // Rules only replace non-air blocks, so only removing the top changes height.
                            if y == start - 1 && biome_manager::is_air(state) {
                                refresh = true;
                            }
                            // `MaterialSystem$1.BlockColumn.setBlock`：地表规则写出的
                            // 每个有流体的状态都记进 PostProcessing（不看含水层标志）。
                            // `MaterialSystem$1.BlockColumn.setBlock`: every fluid
                            // state written by the surface rules is marked, without
                            // checking the aquifer's schedule flag.
                            if mc_bamboo_data::state_fluid(state).fluid
                                != mc_bamboo_data::registries::fluid::EMPTY
                            {
                                post_processing.push((block_x, y, block_z));
                            }
                        }
                    }
                }
                if self.frozen_oceans.contains(&biome) {
                    let min_surface = scan.min_surface_level(context);
                    frozen_ocean_extension(
                        layers,
                        system,
                        settings,
                        x,
                        z,
                        block_x,
                        block_z,
                        start,
                        min_surface,
                        crate::biome_registry::climate(self.biomes.as_deref(), biome),
                    );
                    refresh = true;
                }
                if refresh {
                    heights.refresh(layers, settings.min_y, x, z);
                }
            }
        }
        for buffer in scan.veins {
            context.release(buffer.density);
            context.release(buffer.richness);
        }
        context.release(scan.preliminary_buffer);
        Ok(())
    }

    /// `MaterialSystem.topMaterial`：在 1×1×1 的体积上重新编译并应用一次规则树。
    ///
    /// 雕刻器把草方块挖掉后，用它决定下面那格泥土该变成什么。
    #[allow(clippy::too_many_arguments)]
    pub fn top_material(
        &self,
        layers: &[Vec<u16>],
        chunk_x: i32,
        chunk_z: i32,
        x: i32,
        y: i32,
        z: i32,
        surface_gradient_x: i32,
        surface_gradient_z: i32,
        water_height: i32,
        settings: &Settings,
        context: &mut Context,
        router: &RouterSamplers,
        biome_manager: &BiomeGetter<'_>,
        noises: &NoiseRegistry,
        positional: PositionalFactory,
    ) -> Result<Option<u32>, String> {
        let system = self
            .system
            .as_ref()
            .ok_or("material system was not prepared")?;
        let mut climate = ClimateCache::new(
            java_floor_div(x.wrapping_sub(2), 4),
            java_floor_div(y.wrapping_sub(2), 4),
            java_floor_div(z.wrapping_sub(2), 4),
            2,
            2,
            2,
        );
        let mut scan = Scan::new(
            self,
            system,
            layers,
            chunk_x,
            chunk_z,
            settings,
            context,
            router,
            biome_manager,
            // 官方 `topMaterial` 传 `possibleBiomes = null`，永不折叠。
            // Vanilla `topMaterial` passes `possibleBiomes = null`, so nothing folds.
            &[],
            &mut climate,
            noises,
            positional,
            (1, 1, 1),
            (x, y, z),
            (1, 1, 1),
            (x, 0, z),
        )?;
        scan.update_xz(x, z, surface_gradient_x, surface_gradient_z);
        scan.update_y(1, 1, water_height, y);
        let state = self.apply(&mut scan, context, 0);
        for buffer in scan.veins {
            context.release(buffer.density);
            context.release(buffer.richness);
        }
        context.release(scan.preliminary_buffer);
        Ok((state != NO_STATE).then_some(state))
    }

    /// `RuleEvaluator.tryApply`。
    fn apply(&self, scan: &mut Scan<'_>, context: &mut Context, mut pc: usize) -> u32 {
        let (x, y, z) = (scan.block_x, scan.block_y, scan.block_z);
        loop {
            if let Some(&next) = scan.next_step.get(pc) {
                pc = next;
            }
            let Some(step) = self.steps.get(pc) else {
                break;
            };
            pc += 1;
            match step {
                RuleStep::Block(state) => return *state,
                RuleStep::Bandlands => return scan.get_band(x, y, z),
                RuleStep::Condition {
                    node,
                    inverted,
                    skip_to,
                } => {
                    if self.test(node, scan, context) == *inverted {
                        pc = *skip_to;
                    }
                }
                RuleStep::Vein(index) => {
                    let vein = &self.veins[*index];
                    let buffers = &scan.veins[*index];
                    // `MaterialRules.DensityGetter`：落在 expectedVolume 的格点就读成批缓冲，
                    // 否则单点求值。
                    let position = match vein_row(&scan.expected, scan.vein_column, y) {
                        Some((column, dy)) => match buffers.index(column, dy) {
                            Some(position) => Some(position),
                            None => continue,
                        },
                        None => None,
                    };
                    let density = match position {
                        Some(position) => buffers.density[position],
                        None => vein.density.sample_value(context, x, y, z),
                    };
                    if density <= 0.0 {
                        continue;
                    }
                    let random = self.ore_random.at(x, y, z);
                    if random.next_float() > density {
                        continue;
                    }
                    let richness = match position {
                        Some(position) => buffers.richness[position],
                        None => vein.richness.sample_value(context, x, y, z),
                    };
                    if random.next_float() < richness
                        && vein.filler_gap.sample_value(context, x, y, z) < 0.0
                    {
                        if random.next_float() < vein.raw_ore_chance {
                            return vein.raw_ore;
                        }
                        return vein.ore;
                    }
                    return vein.filler;
                }
            }
        }
        NO_STATE
    }

    #[inline(always)]
    fn test(&self, condition: &CondNode, scan: &mut Scan<'_>, context: &mut Context) -> bool {
        match condition {
            CondNode::Biome(index) => self.biome_conditions[*index].contains(&scan.get_biome()),
            CondNode::Hole => scan.surface_depth <= 0,
            CondNode::Steep => scan.surface_gradient_x <= -4 || scan.surface_gradient_z >= 4,
            CondNode::StoneDepth {
                ceiling,
                add_surface_depth,
                offset,
                secondary_depth_range,
            } => {
                let depth = if *ceiling {
                    scan.stone_depth_below
                } else {
                    scan.stone_depth_above
                };
                let surface = if *add_surface_depth {
                    scan.surface_depth
                } else {
                    0
                };
                let secondary = if *secondary_depth_range == 0 {
                    0
                } else {
                    map(
                        scan.surface_secondary(),
                        -1.0,
                        1.0,
                        0.0,
                        f64::from(*secondary_depth_range),
                    ) as i32
                };
                depth
                    <= 1_i32
                        .wrapping_add(*offset)
                        .wrapping_add(surface)
                        .wrapping_add(secondary)
            }
            CondNode::YAbove {
                anchor,
                add_stone_depth,
                surface_depth_multiplier,
            } => {
                let extra = if *add_stone_depth {
                    scan.stone_depth_above
                } else {
                    0
                };
                let left = scan.block_y.wrapping_add(extra);
                let right = anchor
                    .resolve(scan.min_y, scan.height)
                    .wrapping_add(scan.surface_depth.wrapping_mul(*surface_depth_multiplier));
                left >= right
            }
            CondNode::Water {
                offset,
                surface_depth_multiplier,
                add_stone_depth,
            } => {
                let extra = if *add_stone_depth {
                    scan.stone_depth_above
                } else {
                    0
                };
                let left = scan.block_y.wrapping_add(extra);
                let right = scan
                    .water_height
                    .wrapping_add(*offset)
                    .wrapping_add(scan.surface_depth.wrapping_mul(*surface_depth_multiplier));
                scan.water_height == I32_MIN || left >= right
            }
            CondNode::NoiseThreshold {
                noise,
                is_3d,
                min,
                max,
            } => {
                let value = scan.noise_get(*noise, *is_3d);
                value >= *min && value <= *max
            }
            CondNode::VerticalGradient {
                true_at_and_below,
                false_at_and_above,
                random,
            } => {
                let y = scan.block_y;
                let low = true_at_and_below.resolve(scan.min_y, scan.height);
                let high = false_at_and_above.resolve(scan.min_y, scan.height);
                if y <= low {
                    return true;
                }
                if y >= high {
                    return false;
                }
                let probability = map(f64::from(y), f64::from(low), f64::from(high), 1.0, 0.0);
                let source = random.at(scan.block_x, y, scan.block_z);
                f64::from(source.next_float()) < probability
            }
            CondNode::AbovePreliminarySurface => scan.block_y >= scan.min_surface_level(context),
            CondNode::Temperature => {
                crate::biome_registry::climate(self.biomes.as_deref(), scan.get_biome())
                    .cold_enough_to_snow(scan.block_x, scan.block_y, scan.block_z, scan.sea_level)
            }
        }
    }
}

impl<'a> Scan<'a> {
    /// 造一次地表扫描的状态；`topMaterial` 也走这里，只是体积是 1×1×1。
    #[allow(clippy::too_many_arguments)]
    fn new(
        rules: &'a MaterialRules,
        system: &'a System,
        _layers: &[Vec<u16>],
        chunk_x: i32,
        chunk_z: i32,
        settings: &Settings,
        context: &mut Context,
        router: &'a RouterSamplers,
        biome_manager: &'a BiomeGetter<'a>,
        next_step: &'a [usize],
        climate: &'a mut ClimateCache,
        _noises: &NoiseRegistry,
        positional: PositionalFactory,
        expected_size: (i32, i32, i32),
        expected_min: (i32, i32, i32),
        preliminary_size: (i32, i32, i32),
        preliminary_min: (i32, i32, i32),
    ) -> Result<Scan<'a>, String> {
        let min_x = chunk_x.wrapping_mul(16);
        let min_z = chunk_z.wrapping_mul(16);
        let expected = Volume::blocks(expected_size, expected_min);
        // 官方 `MaterialRule.compile` 的顺序：两条矿脉各对 density/richness 成批求值，
        // fillerGap 不求值（编译时只是 `getDensitiesInChunk(fn, false)`）。
        let vein_buffers = rules
            .veins
            .iter()
            .map(|vein| VeinBuffers::sample(vein, context, &expected))
            .collect();
        let preliminary = Volume::blocks(preliminary_size, preliminary_min);
        Ok(Scan {
            surface_noise: &system.surface,
            surface_secondary_noise: &system.surface_secondary,
            clay_bands_offset_noise: &system.clay_bands_offset,
            positional,
            noises: &rules.condition_noises,
            clay_bands: &rules.clay_bands,
            sea_level: settings.sea_level,
            min_y: settings.min_y,
            height: settings.height,
            expected,
            vein_column: None,
            preliminary,
            preliminary_buffer: context.acquire(preliminary.len()),
            preliminary_ready: false,
            router,
            biome_manager,
            next_step,
            climate,
            block_x: min_x,
            block_z: min_z,
            surface_gradient_x: 0,
            surface_gradient_z: 0,
            surface_depth: 0,
            surface_secondary: None,
            min_surface_level: None,
            block_y: 0,
            water_height: I32_MIN,
            stone_depth_below: 0,
            stone_depth_above: 0,
            biome: None,
            octant: None,
            noise_2d: vec![None; rules.noise_ids.len()],
            noise_3d: vec![None; rules.noise_ids.len()],
            update_xz: 0,
            update_y: 0,
            veins: vein_buffers,
        })
    }
}

impl Scan<'_> {
    fn update_xz(&mut self, x: i32, z: i32, gradient_x: i32, gradient_z: i32) {
        // 官方 `updateXZ` 同时把 lastUpdateXZ 和 lastUpdateY 各加一。
        self.update_xz = self.update_xz.wrapping_add(1);
        self.update_y = self.update_y.wrapping_add(1);
        self.block_x = x;
        self.block_z = z;
        self.vein_column = self
            .expected
            .index_of_block(x, self.expected.min_y, z)
            .map(|index| index / self.expected.size_y as usize);
        self.surface_gradient_x = gradient_x;
        self.surface_gradient_z = gradient_z;
        self.surface_depth = surface_depth(self.surface_noise, self.positional, x, z);
        self.surface_secondary = None;
        self.min_surface_level = None;
        self.biome = None;
        self.octant = None;
    }

    fn update_y(&mut self, above: i32, below: i32, water: i32, y: i32) {
        self.update_y = self.update_y.wrapping_add(1);
        self.biome = None;
        self.block_y = y;
        self.water_height = water;
        self.stone_depth_below = below;
        self.stone_depth_above = above;
    }

    /// 当前列第 `dy` 行是否可能在某条矿脉里；没有缓冲可查的行算可能。
    /// Whether row `dy` of the current column may be in a vein; rows outside the volume may be.
    fn vein_at(&self, dy: usize) -> bool {
        let Some(column) = self
            .vein_column
            .filter(|_| dy < self.expected.size_y as usize)
        else {
            return true;
        };
        self.veins.iter().any(|vein| {
            vein.index(column, dy)
                .is_some_and(|index| vein.density[index] > 0.0)
        })
    }

    fn get_biome(&mut self) -> u32 {
        if let Some(id) = self.biome {
            return id;
        }
        if let BiomeGetter::Region { region, .. } = self.biome_manager {
            let quart = |v: i32| v.wrapping_sub(2) >> 2;
            let qy = quart(self.block_y);
            if self.octant.is_none_or(|(y, _)| y != qy) {
                self.octant = Some((
                    qy,
                    region.uniform_octant(quart(self.block_x), qy, quart(self.block_z)),
                ));
            }
            if let Some((_, Some(id))) = self.octant {
                self.biome = Some(id);
                return id;
            }
        }
        let id = self.biome_manager.biome_cached(
            self.router,
            &mut Context::uncached(),
            self.block_x,
            self.block_y,
            self.block_z,
            Some(self.climate),
        );
        self.biome = Some(id);
        id
    }

    fn surface_secondary(&mut self) -> f64 {
        if let Some(value) = self.surface_secondary {
            return value;
        }
        let value = f64::from(self.surface_secondary_noise.get(
            f64::from(self.block_x),
            0.0,
            f64::from(self.block_z),
        ));
        self.surface_secondary = Some(value);
        value
    }

    fn min_surface_level(&mut self, context: &mut Context) -> i32 {
        if let Some(value) = self.min_surface_level {
            return value;
        }
        // 官方只在这里成批求一次，缓冲留在 context 的 cache 里给之后的单点求值用。
        if !self.preliminary_ready {
            self.router.chunk_surface_level.sample_volume(
                context,
                &mut self.preliminary_buffer,
                &self.preliminary,
            );
            self.preliminary_ready = true;
        }
        let value = match self
            .preliminary
            .index_of_block(self.block_x, 0, self.block_z)
        {
            Some(index) => self.preliminary_buffer[index],
            None => {
                self.router
                    .chunk_surface_level
                    .sample_value(context, self.block_x, 0, self.block_z)
            }
        };
        let level = floor_f32(value) + self.surface_depth - BELOW_PRELIMINARY_SURFACE;
        self.min_surface_level = Some(level);
        level
    }

    /// `MaterialRuleContext$1/$2.getAsDouble`：代数没变就返回上次的值，变了才调噪声。
    fn noise_get(&mut self, index: usize, is_3d: bool) -> f64 {
        let (slot, generation) = if is_3d {
            (&mut self.noise_3d[index], self.update_y)
        } else {
            (&mut self.noise_2d[index], self.update_xz)
        };
        if let Some((seen, value)) = *slot
            && seen == generation
        {
            return value;
        }
        let value = f64::from(self.noises[index].get(
            f64::from(self.block_x),
            if is_3d { f64::from(self.block_y) } else { 0.0 },
            f64::from(self.block_z),
        ));
        *slot = Some((generation, value));
        value
    }

    fn get_band(&self, x: i32, y: i32, z: i32) -> u32 {
        let offset = java_round(
            self.clay_bands_offset_noise
                .get(f64::from(x), 0.0, f64::from(z))
                * 4.0,
        );
        let index = (y.wrapping_add(offset).wrapping_add(BAND_COUNT as i32))
            .rem_euclid(BAND_COUNT as i32) as usize;
        self.clay_bands[index]
    }
}

/// `MaterialSystem` 的九条内置噪声，用 `RandomState.random` 实例化。
#[derive(Debug)]
struct System {
    surface: NoiseInstance,
    surface_secondary: NoiseInstance,
    clay_bands_offset: NoiseInstance,
    badlands_pillar: NoiseInstance,
    badlands_pillar_roof: NoiseInstance,
    badlands_surface: NoiseInstance,
    iceberg_pillar: NoiseInstance,
    iceberg_pillar_roof: NoiseInstance,
    iceberg_surface: NoiseInstance,
    positional: PositionalFactory,
}

impl System {
    fn new(
        noises: &NoiseRegistry,
        positional: PositionalFactory,
        _settings: &Settings,
    ) -> Result<Self, String> {
        let make = |name: &str| -> Result<NoiseInstance, String> {
            let parameters = noises
                .get(name)
                .ok_or_else(|| format!("missing noise {name}"))?;
            Ok(parameters.create(&positional.from_hash_of(name)))
        };
        Ok(Self {
            surface: make("minecraft:surface")?,
            surface_secondary: make("minecraft:surface_secondary")?,
            clay_bands_offset: make("minecraft:clay_bands_offset")?,
            badlands_pillar: make("minecraft:badlands_pillar")?,
            badlands_pillar_roof: make("minecraft:badlands_pillar_roof")?,
            badlands_surface: make("minecraft:badlands_surface")?,
            iceberg_pillar: make("minecraft:iceberg_pillar")?,
            iceberg_pillar_roof: make("minecraft:iceberg_pillar_roof")?,
            iceberg_surface: make("minecraft:iceberg_surface")?,
            positional,
        })
    }
}

/// 只由高度决定的条件在 `y` 的结果，其余是 `None`。
/// The result at `y` of a condition that depends on height alone, `None` for the rest.
fn height_condition(node: &CondNode, min_y: i32, height: i32, y: i32) -> Option<bool> {
    match node {
        CondNode::VerticalGradient {
            true_at_and_below,
            false_at_and_above,
            ..
        } => {
            if y <= true_at_and_below.resolve(min_y, height) {
                Some(true)
            } else if y >= false_at_and_above.resolve(min_y, height) {
                Some(false)
            } else {
                None
            }
        }
        CondNode::YAbove {
            anchor,
            add_stone_depth: false,
            surface_depth_multiplier: 0,
        } => Some(y >= anchor.resolve(min_y, height)),
        _ => None,
    }
}

// 只跳过由高度决定的前缀。随机过渡带和依赖列状态的条件必须留在原位。
// Stop at the first random transition or condition that depends on column state.
fn height_entry(steps: &[RuleStep], min_y: i32, height: i32, y: i32) -> usize {
    let mut pc = 0;
    while let Some(RuleStep::Condition {
        node,
        inverted,
        skip_to,
    }) = steps.get(pc)
    {
        let Some(result) = height_condition(node, min_y, height, y) else {
            break;
        };
        pc = if result == *inverted {
            *skip_to
        } else {
            pc + 1
        };
    }
    pc
}

// 初步地面以下的石头不看列状态就能定下的结果，说不准时是 `None`。经过的矿脉由调用方另外查，
// 走过的条件都不取随机数，也不查群系。
// The result for stone below the preliminary surface when it does not depend on the column, `None`
// when it might. Veins on the way are left to the caller; the conditions passed draw no random
// numbers and look up no biome.
fn deep_state(
    steps: &[RuleStep],
    next_step: &[usize],
    mut pc: usize,
    min_y: i32,
    height: i32,
    y: i32,
) -> Option<u32> {
    loop {
        if let Some(&next) = next_step.get(pc) {
            pc = next;
        }
        let Some(step) = steps.get(pc) else {
            return Some(NO_STATE);
        };
        pc += 1;
        match step {
            RuleStep::Block(state) => return Some(*state),
            RuleStep::Bandlands => return None,
            RuleStep::Vein(_) => {}
            RuleStep::Condition {
                node,
                inverted,
                skip_to,
            } => {
                let result = match node {
                    CondNode::AbovePreliminarySurface => false,
                    _ => height_condition(node, min_y, height, y)?,
                };
                if result == *inverted {
                    pc = *skip_to;
                }
            }
        }
    }
}

// 官方 `BiomeCondition.compile` 先判无交集。常量条件不能查群系，否则会推进 R 树的 lastResult。
// Vanilla checks disjointness first. A folded test must leave the R-tree lastResult untouched.
fn fold_biome(ids: &[u32], possible: &[u32]) -> Option<bool> {
    if !ids.iter().any(|id| possible.contains(id)) {
        Some(false)
    } else if possible.iter().all(|id| ids.contains(id)) {
        Some(true)
    } else {
        None
    }
}

// 所有目标都指向后面的步骤。倒序串起确定的群系分支，保留动态条件的求值顺序。
// Every branch points forward. Resolve known biome branches backwards without moving dynamic tests.
fn link_biomes(steps: &[RuleStep], biomes: &[Vec<u32>], possible: &[u32], next: &mut [usize]) {
    next[steps.len()] = steps.len();
    for (i, step) in steps.iter().enumerate().rev() {
        next[i] = if let RuleStep::Condition {
            node: CondNode::Biome(index),
            inverted,
            skip_to,
        } = step
            && let Some(result) = fold_biome(&biomes[*index], possible)
        {
            next[if result == *inverted { *skip_to } else { i + 1 }]
        } else {
            i
        };
    }
}

/// 编译期给群系条件和条件噪声编号。
struct ConditionIds<'a> {
    registry: Option<&'a crate::biome_registry::BiomeRegistry>,
    biomes: &'a mut Vec<Vec<u32>>,
    names: &'a mut Vec<String>,
    map: &'a mut HashMap<String, usize>,
}

impl ConditionIds<'_> {
    fn id(&mut self, name: &str) -> usize {
        if let Some(id) = self.map.get(name) {
            return *id;
        }
        let id = self.names.len();
        self.names.push(name.to_owned());
        self.map.insert(name.to_owned(), id);
        id
    }
}

#[allow(clippy::too_many_arguments)]
fn parse_rule(
    steps: &mut Vec<RuleStep>,
    value: &Value,
    rules: &serde_json::Map<String, Value>,
    conditions: &serde_json::Map<String, Value>,
    raw_functions: &serde_json::Map<String, Value>,
    noises: &NoiseRegistry,
    entries: &mut HashMap<String, Ref>,
    resolving: &mut HashSet<String>,
    compiler: &mut Compiler,
    veins: &mut Vec<Vein>,
    ids: &mut ConditionIds<'_>,
    visited: &mut HashSet<String>,
) -> Result<(), String> {
    if let Value::String(id) = value {
        if !visited.insert(id.clone()) {
            return Err(format!("recursive material rule {id}"));
        }
        let found = rules
            .get(id)
            .ok_or_else(|| format!("unknown material rule {id}"))?;
        parse_rule(
            steps,
            found,
            rules,
            conditions,
            raw_functions,
            noises,
            entries,
            resolving,
            compiler,
            veins,
            ids,
            visited,
        )?;
        visited.remove(id);
        return Ok(());
    }
    let object = value.as_object().ok_or("material rule must be an object")?;
    match string_field(object, "type")? {
        "minecraft:block" => steps.push(RuleStep::Block(crate::feature::state::parse_state(
            object.get("result_state").ok_or("missing result_state")?,
        )?)),
        "minecraft:bandlands" => steps.push(RuleStep::Bandlands),
        "minecraft:sequence" => {
            for child in array_field(object, "sequence")? {
                parse_rule(
                    steps,
                    child,
                    rules,
                    conditions,
                    raw_functions,
                    noises,
                    entries,
                    resolving,
                    compiler,
                    veins,
                    ids,
                    visited,
                )?;
            }
        }
        "minecraft:condition" => {
            let (node, inverted) = parse_condition(
                object.get("if_true").ok_or("missing if_true")?,
                conditions,
                compiler,
                ids,
            )?;
            let index = steps.len();
            steps.push(RuleStep::Condition {
                node,
                inverted,
                skip_to: 0,
            });
            parse_rule(
                steps,
                object.get("then_run").ok_or("missing then_run")?,
                rules,
                conditions,
                raw_functions,
                noises,
                entries,
                resolving,
                compiler,
                veins,
                ids,
                visited,
            )?;
            let end = steps.len();
            if let RuleStep::Condition { skip_to, .. } = &mut steps[index] {
                *skip_to = end;
            }
        }
        "minecraft:ore_vein" => {
            let density = compile_density(
                object.get("density").ok_or("missing density")?,
                raw_functions,
                noises,
                entries,
                resolving,
                compiler,
            )?;
            let richness = compile_density(
                object.get("richness").ok_or("missing richness")?,
                raw_functions,
                noises,
                entries,
                resolving,
                compiler,
            )?;
            let filler_gap = compile_density(
                object.get("filler_gap").ok_or("missing filler_gap")?,
                raw_functions,
                noises,
                entries,
                resolving,
                compiler,
            )?;
            let index = veins.len();
            veins.push(Vein {
                ore: block_state(string_field(object, "ore_block")?)?,
                raw_ore: block_state(string_field(object, "raw_ore_block")?)?,
                filler: block_state(string_field(object, "filler_block")?)?,
                raw_ore_chance: float_field(object, "raw_ore_chance")?,
                density,
                richness,
                filler_gap,
                isolated: false,
            });
            steps.push(RuleStep::Vein(index));
        }
        other => return Err(format!("unknown material rule type {other}")),
    }
    Ok(())
}

fn parse_condition(
    value: &Value,
    conditions: &serde_json::Map<String, Value>,
    compiler: &mut Compiler,
    ids: &mut ConditionIds<'_>,
) -> Result<(CondNode, bool), String> {
    if let Value::String(id) = value {
        let found = conditions
            .get(id)
            .ok_or_else(|| format!("unknown material condition {id}"))?;
        return parse_condition(found, conditions, compiler, ids);
    }
    let object = value.as_object().ok_or("condition must be an object")?;
    if let Some(multiplier) = object.get("surface_depth_multiplier")
        && !multiplier.as_i64().is_some_and(|n| (-20..=20).contains(&n))
    {
        return Err("surface_depth_multiplier outside [-20,20]".into());
    }
    let node = match string_field(object, "type")? {
        "minecraft:biome" => {
            let registry = ids.registry;
            let biome_id = |name: &str| crate::biome_registry::resolve(registry, name);
            let names: Vec<u32> = match object.get("biome_is") {
                Some(Value::String(name)) => vec![biome_id(name)?],
                Some(Value::Array(items)) => items
                    .iter()
                    .map(|item| {
                        item.as_str()
                            .ok_or_else(|| "biome_is must be a string".to_owned())
                            .and_then(biome_id)
                    })
                    .collect::<Result<_, _>>()?,
                _ => return Err("missing biome_is".to_owned()),
            };
            let index = ids.biomes.len();
            ids.biomes.push(names);
            Ok(CondNode::Biome(index))
        }
        // 取反不改变子条件的求值次数和顺序，只翻转跳转方向。
        // Negation changes only the branch direction, never child evaluation.
        "minecraft:not" => {
            let (node, inverted) = parse_condition(
                object.get("invert").ok_or("missing invert")?,
                conditions,
                compiler,
                ids,
            )?;
            return Ok((node, !inverted));
        }
        "minecraft:hole" => Ok(CondNode::Hole),
        "minecraft:steep" => Ok(CondNode::Steep),
        "minecraft:stone_depth" => Ok(CondNode::StoneDepth {
            ceiling: match string_field(object, "surface_type")? {
                "ceiling" => true,
                "floor" => false,
                name => return Err(format!("unknown surface_type {name}")),
            },
            add_surface_depth: bool_field(object, "add_surface_depth")?,
            offset: int_field(object, "offset")?,
            secondary_depth_range: int_field(object, "secondary_depth_range")?,
        }),
        "minecraft:y_above" => Ok(CondNode::YAbove {
            anchor: Anchor::from_json(object.get("anchor").ok_or("missing anchor")?)?,
            add_stone_depth: bool_field(object, "add_stone_depth")?,
            surface_depth_multiplier: int_field(object, "surface_depth_multiplier")?,
        }),
        "minecraft:water" => Ok(CondNode::Water {
            offset: int_field(object, "offset")?,
            surface_depth_multiplier: int_field(object, "surface_depth_multiplier")?,
            add_stone_depth: bool_field(object, "add_stone_depth")?,
        }),
        "minecraft:noise_threshold" => Ok(CondNode::NoiseThreshold {
            noise: ids.id(string_field(object, "noise")?),
            is_3d: bool_field(object, "is_3d").unwrap_or(false),
            min: double_field(object, "min_threshold")?,
            max: double_field(object, "max_threshold")?,
        }),
        "minecraft:vertical_gradient" => {
            let name = string_field(object, "random_name")?.to_owned();
            let random = compiler.random_factory(&name);
            Ok(CondNode::VerticalGradient {
                true_at_and_below: Anchor::from_json(
                    object
                        .get("true_at_and_below")
                        .ok_or("missing true_at_and_below")?,
                )?,
                false_at_and_above: Anchor::from_json(
                    object
                        .get("false_at_and_above")
                        .ok_or("missing false_at_and_above")?,
                )?,
                random,
            })
        }
        "minecraft:above_preliminary_surface" => Ok(CondNode::AbovePreliminarySurface),
        "minecraft:temperature" => Ok(CondNode::Temperature),
        other => Err(format!("unknown material condition type {other}")),
    }?;
    Ok((node, false))
}

fn compile_density(
    value: &Value,
    raw_functions: &serde_json::Map<String, Value>,
    noises: &NoiseRegistry,
    entries: &mut HashMap<String, Ref>,
    resolving: &mut HashSet<String>,
    compiler: &mut Compiler,
) -> Result<Sampler, String> {
    let function = density::parse(value, raw_functions, noises, entries, resolving)?;
    Ok(compiler.compile(&function))
}

/// `Mth.map(value, inMin, inMax, outMin, outMax)`：先 `inverseLerp` 再 `lerp`。
fn map(value: f64, in_min: f64, in_max: f64, out_min: f64, out_max: f64) -> f64 {
    let ratio = (value - in_min) / (in_max - in_min);
    out_min + ratio * (out_max - out_min)
}

/// `MaterialSystem.getSurfaceDepth`。
fn surface_depth(noise: &NoiseInstance, positional: PositionalFactory, x: i32, z: i32) -> i32 {
    let value = f64::from(noise.get(f64::from(x), 0.0, f64::from(z)));
    let with_constant = value * 2.75 + 3.0;
    let jitter = positional.at(x, 0, z).next_double() * 0.25;
    (with_constant + jitter) as i32
}

// 地表和单点规则都用步长为 1 的体积，列内的高度连续。扩展高出体积时仍须单点求值。
// Both surface and point rules have unit strides. Extensions above the volume still sample points.
fn vein_row(volume: &Volume, column: Option<usize>, y: i32) -> Option<(usize, usize)> {
    let dy = y.wrapping_sub(volume.min_y) as usize;
    if dy < volume.size_y as usize {
        Some((column?, dy))
    } else {
        None
    }
}

/// `MaterialSystem.erodedBadlandsExtension`。
#[allow(clippy::too_many_arguments)]
fn eroded_badlands_extension(
    layers: &mut [Vec<u16>],
    system: &System,
    settings: &Settings,
    x: i32,
    z: i32,
    block_x: i32,
    block_z: i32,
    start: i32,
) {
    let surface = f64::from(system.badlands_surface.get(
        f64::from(block_x),
        0.0,
        f64::from(block_z),
    )) * 8.25;
    let pillar =
        system
            .badlands_pillar
            .get(f64::from(block_x) * 0.2, 0.0, f64::from(block_z) * 0.2)
            * 15.0;
    let height = surface.abs().min(f64::from(pillar));
    if height <= 0.0 {
        return;
    }
    let roof = (f64::from(system.badlands_pillar_roof.get(
        f64::from(block_x) * 0.75,
        0.0,
        f64::from(block_z) * 0.75,
    )) * 1.5)
        .abs();
    let top = 64.0 + (height * height * 2.5).min((roof * 50.0).ceil() + 24.0);
    let y = top.floor() as i32;
    if start > y {
        return;
    }
    let default = block_state("minecraft:stone").unwrap_or(blocks::AIR);
    let water = block_state("minecraft:water").unwrap_or(blocks::AIR);
    let mut level = y;
    while level >= settings.min_y {
        let state = layer_get(layers, settings.min_y, x, level, z);
        if state == default {
            break;
        }
        if state == water {
            return;
        }
        level -= 1;
    }
    let mut level = y;
    while level >= settings.min_y {
        let state = layer_get(layers, settings.min_y, x, level, z);
        if !biome_manager::is_air(state) {
            return;
        }
        layer_set(layers, settings.min_y, x, level, z, default);
        level -= 1;
    }
}

/// `MaterialSystem.frozenOceanExtension`。
#[allow(clippy::too_many_arguments)]
fn frozen_ocean_extension(
    layers: &mut [Vec<u16>],
    system: &System,
    settings: &Settings,
    x: i32,
    z: i32,
    block_x: i32,
    block_z: i32,
    start: i32,
    min_surface_level: i32,
    climate: crate::biome_temperature::BiomeClimate,
) {
    let surface = f64::from(system.iceberg_surface.get(
        f64::from(block_x),
        0.0,
        f64::from(block_z),
    )) * 8.25;
    let pillar =
        system
            .iceberg_pillar
            .get(f64::from(block_x) * 1.28, 0.0, f64::from(block_z) * 1.28)
            * 15.0;
    let height = surface.abs().min(f64::from(pillar));
    if height <= 1.8 {
        return;
    }
    let roof = (f64::from(system.iceberg_pillar_roof.get(
        f64::from(block_x) * 1.17,
        0.0,
        f64::from(block_z) * 1.17,
    )) * 1.5)
        .abs();
    let mut size = (height * height * 1.2).min((roof * 40.0).ceil() + 14.0);
    if climate.temperature_at(block_x, settings.sea_level, block_z, settings.sea_level) > 0.1 {
        size -= 2.0;
    }
    if size <= 2.0 {
        return;
    }
    let lower = f64::from(settings.sea_level) - size - 7.0;
    let top = f64::from(settings.sea_level) + size;
    let random = system.positional.at(block_x, 0, block_z);
    let snow = 2 + random.next_int(4);
    let snow_line = settings.sea_level + 18 + random.next_int(10);
    let mut snow_count = 0;
    let mut level = start.max(top as i32 + 1);
    let snow_block = block_state("minecraft:snow_block").unwrap_or(blocks::AIR);
    let packed_ice = block_state("minecraft:packed_ice").unwrap_or(blocks::AIR);
    while level >= min_surface_level {
        let state = layer_get(layers, settings.min_y, x, level, z);
        let melt =
            biome_manager::is_air(state) && level < top as i32 && random.next_double() > 0.01;
        let water = state == block_state("minecraft:water").unwrap_or(blocks::AIR)
            && level > lower as i32
            && level < settings.sea_level
            && random.next_double() > 0.15;
        if melt || water {
            if snow_count <= snow && level > snow_line {
                layer_set(layers, settings.min_y, x, level, z, snow_block);
                snow_count += 1;
            } else {
                layer_set(layers, settings.min_y, x, level, z, packed_ice);
            }
        }
        level -= 1;
    }
}

/// `MaterialSystem.generateBands`。
fn generate_bands(random: &Random) -> Vec<u32> {
    let terracotta = block_state("minecraft:terracotta").unwrap_or(blocks::AIR);
    let orange = block_state("minecraft:orange_terracotta").unwrap_or(terracotta);
    let yellow = block_state("minecraft:yellow_terracotta").unwrap_or(terracotta);
    let brown = block_state("minecraft:brown_terracotta").unwrap_or(terracotta);
    let red = block_state("minecraft:red_terracotta").unwrap_or(terracotta);
    let white = block_state("minecraft:white_terracotta").unwrap_or(terracotta);
    let light_gray = block_state("minecraft:light_gray_terracotta").unwrap_or(terracotta);
    let mut bands = vec![terracotta; BAND_COUNT];
    let mut i = 0;
    while i < bands.len() {
        i += random.next_int(5) as usize + 1;
        if i < bands.len() {
            bands[i] = orange;
        }
        i += 1;
    }
    make_bands(random, &mut bands, 1, yellow);
    make_bands(random, &mut bands, 2, brown);
    make_bands(random, &mut bands, 1, red);
    let count = (random.next_int(7) + 9) as usize;
    let mut made = 0;
    let mut at = 0;
    while made < count && at < bands.len() {
        bands[at] = white;
        if at > 0 && random.next_boolean() {
            bands[at - 1] = light_gray;
        }
        if at + 1 < bands.len() && random.next_boolean() {
            bands[at + 1] = light_gray;
        }
        made += 1;
        at += random.next_int(16) as usize + 4;
    }
    bands
}

fn make_bands(random: &Random, bands: &mut [u32], base: i32, state: u32) {
    let count = random.next_int(10) + 6;
    for _ in 0..count {
        let size = base + random.next_int(3);
        let start = random.next_int(bands.len() as i32) as usize;
        for offset in 0..size.max(0) as usize {
            if start + offset >= bands.len() {
                break;
            }
            bands[start + offset] = state;
        }
    }
}

/// `MaterialSystem.getSurfaceGradientX`：给 `topMaterial` 用。
pub fn surface_gradient_x(layers: &[Vec<u16>], min_y: i32, x: i32, z: i32) -> i32 {
    world_surface_height(layers, min_y, (x + 1).min(15), z)
        - world_surface_height(layers, min_y, (x - 1).max(0), z)
}

/// `MaterialSystem.getSurfaceGradientZ`：给 `topMaterial` 用。
pub fn surface_gradient_z(layers: &[Vec<u16>], min_y: i32, x: i32, z: i32) -> i32 {
    world_surface_height(layers, min_y, x, (z + 1).min(15))
        - world_surface_height(layers, min_y, x, (z - 1).max(0))
}

/// `WORLD_SURFACE_WG`：从顶往下第一个非空方块。
fn world_surface_height(layers: &[Vec<u16>], min_y: i32, x: i32, z: i32) -> i32 {
    for (index, layer) in layers.iter().enumerate().rev() {
        if !biome_manager::is_air(u32::from(layer[x as usize * 16 + z as usize])) {
            return min_y + index as i32;
        }
    }
    min_y - 1
}

/// 梯度读的是当前的世界表面，后面的列必须看到前面列的写入。
/// Gradients use the current surface, including changes made to earlier columns.
struct SurfaceHeights([i32; 256]);

impl SurfaceHeights {
    fn new(layers: &[Vec<u16>], min_y: i32) -> Self {
        // 上界只对初始高度生效，后续地表扩展可能写到更高处。
        // Limit only the initial scan. Later extensions can raise the surface.
        let height = layers
            .iter()
            .rposition(|layer| layer.as_slice() != [state_cell(blocks::AIR); 256])
            .map_or(0, |i| i + 1);
        Self(std::array::from_fn(|i| {
            world_surface_height(&layers[..height], min_y, (i / 16) as i32, (i % 16) as i32)
        }))
    }

    fn highest_section(&self, min_y: i32) -> i32 {
        (self.0.iter().copied().max().unwrap_or(min_y - 1) - min_y).div_euclid(16)
    }

    fn at(&self, x: i32, z: i32) -> i32 {
        self.0[x as usize * 16 + z as usize]
    }

    fn refresh(&mut self, layers: &[Vec<u16>], min_y: i32, x: i32, z: i32) {
        self.0[x as usize * 16 + z as usize] = world_surface_height(layers, min_y, x, z);
    }

    fn gradients(&self, x: i32, z: i32) -> (i32, i32) {
        (
            self.at((x + 1).min(15), z) - self.at((x - 1).max(0), z),
            self.at(x, (z + 1).min(15)) - self.at(x, (z - 1).max(0)),
        )
    }
}

#[derive(Debug, PartialEq, Eq)]
enum SurfaceLayer {
    Air,
    Fluid,
    Stone(i32),
}

fn surface_layer(
    layers: &[Vec<u16>],
    min_y: i32,
    x: i32,
    y: i32,
    z: i32,
    stone_bottom: i32,
) -> SurfaceLayer {
    // 规则只写当前格，向下探过的连续石层在扫描到它之前不会改变。
    // Rules write only the current cell, leaving the rest of the probed run intact.
    if y >= stone_bottom {
        return SurfaceLayer::Stone(stone_bottom);
    }
    let state = layer_get(layers, min_y, x, y, z);
    if biome_manager::is_air(state) {
        return SurfaceLayer::Air;
    }
    if !biome_manager::fluid_is_empty(state) {
        return SurfaceLayer::Fluid;
    }
    let mut below = y.wrapping_sub(1);
    while below >= min_y.wrapping_sub(1) {
        if !is_stone(layer_get(layers, min_y, x, below, z)) {
            return SurfaceLayer::Stone(below.wrapping_add(1));
        }
        below = below.wrapping_sub(1);
    }
    SurfaceLayer::Stone(WAY_BELOW_MIN_Y)
}

fn is_stone(state: u32) -> bool {
    !biome_manager::is_air(state) && biome_manager::fluid_is_empty(state)
}

fn layer_get(layers: &[Vec<u16>], min_y: i32, x: i32, y: i32, z: i32) -> u32 {
    let index = y.wrapping_sub(min_y);
    if index < 0 || index as usize >= layers.len() {
        return blocks::AIR;
    }
    u32::from(layers[index as usize][x as usize * 16 + z as usize])
}

fn layer_set(layers: &mut [Vec<u16>], min_y: i32, x: i32, y: i32, z: i32, state: u32) {
    let index = y.wrapping_sub(min_y);
    if index < 0 || index as usize >= layers.len() {
        return;
    }
    layers[index as usize][x as usize * 16 + z as usize] = state_cell(state);
}

fn block_state(name: &str) -> Result<u32, String> {
    Ok(block_by_name(name)
        .ok_or_else(|| format!("unknown block {name}"))?
        .default_state)
}

fn object<'a>(
    root: &'a serde_json::Map<String, Value>,
    name: &str,
) -> Result<&'a serde_json::Map<String, Value>, String> {
    root.get(name)
        .and_then(Value::as_object)
        .ok_or_else(|| format!("missing worldgen field {name}"))
}

fn string_field<'a>(
    object: &'a serde_json::Map<String, Value>,
    name: &str,
) -> Result<&'a str, String> {
    object
        .get(name)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("missing field {name}"))
}

fn int_field(object: &serde_json::Map<String, Value>, name: &str) -> Result<i32, String> {
    object
        .get(name)
        .and_then(Value::as_i64)
        .and_then(|value| i32::try_from(value).ok())
        .ok_or_else(|| format!("missing field {name}"))
}

fn float_field(object: &serde_json::Map<String, Value>, name: &str) -> Result<f32, String> {
    object
        .get(name)
        .and_then(Value::as_f64)
        .map(|value| value as f32)
        .ok_or_else(|| format!("missing field {name}"))
}

fn double_field(object: &serde_json::Map<String, Value>, name: &str) -> Result<f64, String> {
    object
        .get(name)
        .and_then(Value::as_f64)
        .ok_or_else(|| format!("missing field {name}"))
}

fn bool_field(object: &serde_json::Map<String, Value>, name: &str) -> Result<bool, String> {
    object
        .get(name)
        .and_then(Value::as_bool)
        .ok_or_else(|| format!("missing field {name}"))
}

fn array_field<'a>(
    object: &'a serde_json::Map<String, Value>,
    name: &str,
) -> Result<&'a Vec<Value>, String> {
    object
        .get(name)
        .and_then(Value::as_array)
        .ok_or_else(|| format!("missing field {name}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_conditions_skip_their_whole_nested_sequence() {
        let worldgen = crate::Worldgen::shared().unwrap();
        let root = serde_json::json!({
            "material_condition": {"empty": {"type":"minecraft:hole"}},
            "material_rule": {
                "root": {"type":"minecraft:sequence", "sequence":[
                    {"type":"minecraft:condition","if_true":"empty","then_run":"nested"},
                    {"type":"minecraft:block","result_state":"minecraft:stone"}
                ]},
                "nested": {"type":"minecraft:sequence", "sequence":[
                    {"type":"minecraft:condition","if_true":"empty","then_run":{"type":"minecraft:bandlands"}},
                    {"type":"minecraft:block","result_state":"minecraft:air"}
                ]}
            }
        });
        let rules = MaterialRules::compile(
            root.as_object().unwrap(),
            &Default::default(),
            worldgen.noises(),
            worldgen.functions(),
            &mut Compiler::new(1, false),
            "root",
        )
        .unwrap();
        assert!(matches!(
            rules.steps.as_slice(),
            [
                RuleStep::Condition {
                    node: CondNode::Hole,
                    inverted: false,
                    skip_to: 4
                },
                RuleStep::Condition {
                    node: CondNode::Hole,
                    inverted: false,
                    skip_to: 3
                },
                RuleStep::Bandlands,
                RuleStep::Block(blocks::AIR),
                RuleStep::Block(blocks::STONE),
            ]
        ));
    }

    #[test]
    fn vein_column_preserves_point_fallback_outside_the_volume() {
        for volume in [
            Volume::blocks((16, 144, 16), (-16, -64, 32)),
            Volume::point(-11, -16, 37),
        ] {
            for x in -17..=0 {
                for z in 31..=48 {
                    let rows = volume.size_y as usize;
                    let column = volume
                        .index_of_block(x, volume.min_y, z)
                        .map(|index| index / rows);
                    for y in -65..=81 {
                        assert_eq!(
                            vein_row(&volume, column, y).map(|(column, dy)| column * rows + dy),
                            volume.index_of_block(x, y, z)
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn nested_negation_flips_only_the_condition_branch() {
        let conditions = serde_json::json!({
            "empty": {"type":"minecraft:hole"},
            "full": {"type":"minecraft:not", "invert":"empty"},
            "again": {"type":"minecraft:not", "invert":"full"}
        });
        let mut ids = ConditionIds {
            registry: None,
            biomes: &mut Vec::new(),
            names: &mut Vec::new(),
            map: &mut HashMap::new(),
        };
        for (name, expected) in [("empty", false), ("full", true), ("again", false)] {
            let (node, inverted) = parse_condition(
                &Value::from(name),
                conditions.as_object().unwrap(),
                &mut Compiler::new(1, false),
                &mut ids,
            )
            .unwrap();
            assert!(matches!(node, CondNode::Hole));
            assert_eq!(inverted, expected);
        }
    }

    #[test]
    fn height_entries_preserve_both_gradient_transitions() {
        let gradient = |low, high, inverted, skip_to| RuleStep::Condition {
            node: CondNode::VerticalGradient {
                true_at_and_below: low,
                false_at_and_above: high,
                random: PositionalFactory::Legacy { seed: 0 },
            },
            inverted,
            skip_to,
        };
        let steps = [
            gradient(Anchor::AboveBottom(0), Anchor::AboveBottom(3), false, 2),
            RuleStep::Block(1),
            gradient(Anchor::BelowTop(3), Anchor::BelowTop(0), true, 4),
            RuleStep::Block(2),
            RuleStep::Condition {
                node: CondNode::YAbove {
                    anchor: Anchor::Absolute(0),
                    add_stone_depth: false,
                    surface_depth_multiplier: 0,
                },
                inverted: false,
                skip_to: 6,
            },
            RuleStep::Block(3),
            RuleStep::Condition {
                node: CondNode::Hole,
                inverted: false,
                skip_to: 7,
            },
        ];
        for (y, expected) in (-5..5).zip([1, 0, 0, 6, 6, 5, 5, 2, 2, 3]) {
            assert_eq!(height_entry(&steps, -5, 10, y), expected, "y={y}");
        }
    }

    #[test]
    fn biome_links_preserve_partial_and_inverted_branches() {
        let check = |i, inverted, skip_to| RuleStep::Condition {
            node: CondNode::Biome(i),
            inverted,
            skip_to,
        };
        let steps = [
            check(0, false, 2),
            RuleStep::Block(1),
            check(1, true, 4),
            check(2, false, 5),
            RuleStep::Block(2),
        ];
        let ids = [vec![1], vec![2, 3], vec![2]];
        let mut next = [0; 6];
        link_biomes(&steps, &ids, &[2, 3], &mut next);
        assert_eq!(next, [4, 1, 4, 3, 4, 5]);
        link_biomes(&steps, &ids, &[1], &mut next);
        assert_eq!(next, [1, 1, 5, 5, 4, 5]);
        link_biomes(&steps, &ids, &[1, 2], &mut next);
        assert_eq!(next, [0, 1, 2, 3, 4, 5]);
    }

    #[test]
    fn biome_folding_preserves_disjoint_first_and_partial_matches() {
        assert_eq!(fold_biome(&[1, 2], &[]), Some(false));
        assert_eq!(fold_biome(&[1, 2], &[3]), Some(false));
        assert_eq!(fold_biome(&[1, 2], &[2]), Some(true));
        assert_eq!(fold_biome(&[1, 2], &[2, 3]), None);
    }

    #[test]
    fn stone_runs_stop_at_fluids_air_and_the_column_floor() {
        use SurfaceLayer::{Air, Fluid, Stone};

        let mut layers = vec![vec![state_cell(blocks::STONE); 256]; 8];
        layer_set(&mut layers, -4, 3, -2, 5, blocks::WATER);
        layer_set(&mut layers, -4, 3, 0, 5, blocks::AIR);
        let mut bottom = I32_MAX;
        for (y, expected) in (-4..=4).rev().zip([
            Air,
            Stone(1),
            Stone(1),
            Stone(1),
            Air,
            Stone(-1),
            Fluid,
            Stone(-4),
            Stone(-4),
        ]) {
            let layer = surface_layer(&layers, -4, 3, y, 5, bottom);
            assert_eq!(layer, expected);
            if let Stone(floor) = layer {
                bottom = floor;
                layer_set(&mut layers, -4, 3, y, 5, blocks::AIR);
            }
        }
    }

    #[test]
    fn surface_heights_follow_column_edits_and_clamp_edges() {
        let min = -64;
        let mut layers = vec![vec![state_cell(blocks::AIR); 256]; 48];
        let mut heights = SurfaceHeights::new(&layers, min);
        assert_eq!(heights.highest_section(min), -1);
        for (x, z, y, state) in [
            (0, 0, 16, blocks::STONE),
            (1, 0, 47, blocks::STONE),
            (0, 1, 12, blocks::STONE),
            (15, 15, 20, blocks::STONE),
            (1, 0, 47, blocks::AIR),
        ] {
            layer_set(&mut layers, min, x, min + y, z, state);
            heights.refresh(&layers, min, x, z);
            assert_eq!(SurfaceHeights::new(&layers, min).0, heights.0);
            for (cx, cz) in [(0, 0), (0, 1), (1, 0), (15, 14), (15, 15)] {
                assert_eq!(
                    heights.at(cx, cz),
                    world_surface_height(&layers, min, cx, cz)
                );
                assert_eq!(
                    heights.gradients(cx, cz),
                    (
                        surface_gradient_x(&layers, min, cx, cz),
                        surface_gradient_z(&layers, min, cx, cz),
                    )
                );
            }
        }
        assert_eq!(heights.highest_section(min), 1);
    }
}

#[cfg(test)]
mod reference_tests {
    use super::*;

    #[test]
    fn direct_compile_checks_condition_cycles_and_depth_before_parsing() {
        let mut root = serde_json::json!({
            "material_rule": {"probe:root":{
                "type":"minecraft:condition","if_true":"probe:a",
                "then_run":{"type":"minecraft:block","result_state":"minecraft:stone"}
            }},
            "material_condition":{
                "probe:a":{"type":"minecraft:not","invert":"probe:b"},
                "probe:b":{"type":"minecraft:hole"}
            }
        });
        let empty = serde_json::Map::new();
        let noises = NoiseRegistry::load(&empty).unwrap();
        let compile = |root: &Value| {
            MaterialRules::compile(
                root.as_object().unwrap(),
                &empty,
                &noises,
                &FunctionRegistry::default(),
                &mut Compiler::new(1234, false),
                "probe:root",
            )
        };
        compile(&root).unwrap();
        for i in 0..65 {
            root["material_condition"][format!("probe:{i}")] = serde_json::json!({
                "type":"minecraft:not","invert":if i==64 {"probe:b".to_owned()} else {format!("probe:{}",i+1)}
            });
        }
        root["material_condition"]["probe:a"]["invert"] = "probe:0".into();
        assert!(compile(&root).unwrap_err().contains("oversized"));
        root["material_condition"]["probe:a"]["invert"] = "probe:b".into();
        root["material_condition"]["probe:b"] =
            serde_json::json!({"type":"minecraft:not","invert":"probe:a"});
        assert!(compile(&root).unwrap_err().contains("recursive"));
    }
}
