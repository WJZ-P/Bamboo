//! 官方 `Aquifer.NoiseBasedAquifer`：把密度值换成石头、水、岩浆或空气。
//!
//! 26.3 的含水层配置在 `noise_settings` 的 `aquifers` 字段里，六条密度函数都由
//! `RandomState` 的同一个编译器编译。`computeSubstance` 只在点路径上求值这些函数，
//! 唯一的成批求值是构造器里 `maxSurfaceLevel` 对 `surfaceLevel` 的一次扫描；
//! 那次扫描会留在 `cache` 的记忆里，所以顺序不能省。
//!
//! 只实现 `NoiseBasedChunkGenerator.doFill` 会用得到的部分：方块状态用默认状态 ID，
//! `shouldScheduleFluidUpdate` 影响的是后期处理的位置表，对拍不比它。

use std::collections::HashMap;

use crate::{
    math::{floor_f32, java_floor_div},
    sampler::Context,
    volume::Volume,
};

/// 官方 `BlockPos.asLong` 打包的坐标，用来当 `aquiferLocationCache` 的哨兵和值。
const LOCATION_EMPTY: i64 = i64::MAX;
/// `DimensionType.WAY_BELOW_MIN_Y`。
const WAY_BELOW_MIN_Y: i32 = -32512;
/// `FluidStatus` 里 `at()` 的三种流体：默认流体（水）、岩浆、空气。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fluid {
    Water,
    Lava,
}

/// `Aquifer.FluidStatus`：一个液面高度和液面以下的流体。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FluidStatus {
    level: i32,
    fluid: Fluid,
    water: u32,
    lava: u32,
    air: u32,
}

impl FluidStatus {
    fn at(self, y: i32) -> u32 {
        if y < self.level {
            match self.fluid {
                Fluid::Water => self.water,
                Fluid::Lava => self.lava,
            }
        } else {
            self.air
        }
    }
}

/// `SurfaceSamplingOffsets` 的 13 个二维偏移，顺序和官方静态初始化一样。
const SURFACE_OFFSETS: [[i32; 2]; 13] = [
    [0, 0],
    [-2, -1],
    [-1, -1],
    [0, -1],
    [1, -1],
    [-3, 0],
    [-2, 0],
    [-1, 0],
    [1, 0],
    [-2, 1],
    [-1, 1],
    [0, 1],
    [1, 1],
];

/// 一个点周围的 12 个含水层格子，按 x、y、z 顺序。分量分开放，求距离时一次算一排。
/// The 12 aquifer cells around a point in x, y, z order, split by component so the distances are
/// computed a row at a time.
#[derive(Clone, Copy, Default)]
struct Candidates {
    index: [usize; 12],
    height: [i32; 12],
    horizontal_squared: [i32; 12],
}

/// 12 个候选到同一点的距离平方，低 4 位放倒过来的次序：等距时后来的候选排在前面。
/// Squared distances from one point to the 12 candidates, with the reversed position in the low
/// four bits: later candidates win ties.
#[derive(Clone, Copy)]
struct Distances([i32; 12]);

impl Distances {
    /// 比 `key` 远的里面最近的一个。 / The nearest one farther than `key`.
    fn after(&self, key: i32) -> i32 {
        self.0.iter().fold(i32::MAX, |nearest, &other| {
            nearest.min(if other > key { other } else { i32::MAX })
        })
    }
}

/// [`Distances`] 里一个键的距离平方和候选下标。
/// The squared distance and candidate position of a [`Distances`] key.
fn split_key(key: i32) -> (i32, usize) {
    (key >> 4, 11 - (key & 15) as usize)
}

/// `Aquifer.NoiseBasedAquifer` 的区块级状态。
pub struct Aquifer<'a> {
    /// `None` 对应 `Aquifer.createDisabled`：维度没有 `aquifers` 配置（下界）。
    ///
    /// `None` mirrors `Aquifer.createDisabled`: the dimension has no `aquifers` config
    /// (the nether).
    functions: Option<&'a super::chunk::AquiferFunctions>,
    /// `RandomState.getOrCreateRandomFactory("minecraft:aquifer")`。
    positional: crate::random::PositionalFactory,
    sea_level: i32,
    default_water: u32,
    default_lava: u32,
    air: u32,
    /// 网格范围，从区块体积扩出来 5 个方块和 12 个 y。
    min_grid_x: i32,
    min_grid_y: i32,
    min_grid_z: i32,
    grid_size_x: i32,
    grid_size_z: i32,
    /// 计算过的格子：`aquiferCache` 和 `aquiferLocationCache`。
    status: Vec<Option<FluidStatus>>,
    locations: Vec<i64>,
    candidate_key: Option<(i32, i32, i32)>,
    candidates: Candidates,
    /// `surfaceLevel` 的 (x, z) → 高度，按 quart 格缓存。
    surface_levels: HashMap<i64, i32>,
    /// 高于这个 y 就不采样含水层，直接用全局流体规则。
    skip_sampling_above_y: i32,
    should_schedule_fluid_update: bool,
    /// `Aquifer.createDisabled`：维度没有 `aquifers` 配置（下界）时，只用全局流体规则。
    /// 这时所有网格字段都不参与判定。
    ///
    /// `Aquifer.createDisabled`: the dimension has no `aquifers` config (the nether), so
    /// only the global fluid rule applies and none of the grid fields are consulted.
    disabled: bool,
}

/// `Aquifer.Config` 编译出来的六条函数。`chunk` 模块解析官方 JSON 后交给这里。
impl<'a> Aquifer<'a> {
    /// `new NoiseBasedAquifer(...)`：构造器里会成批求一次 `surfaceLevel`。
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        functions: &'a super::chunk::AquiferFunctions,
        context: &mut Context,
        positional: crate::random::PositionalFactory,
        volume: &Volume,
        sea_level: i32,
        default_water: u32,
        default_lava: u32,
        air: u32,
    ) -> Self {
        let min_grid_x = grid_x(volume.min_x - 5);
        let min_grid_z = grid_z(volume.min_z - 5);
        let min_grid_y = grid_y(volume.min_y + 1) - 1;
        let max_grid_x = grid_x(volume.max_x() - 5) + 1;
        let max_grid_z = grid_z(volume.max_z() - 5) + 1;
        let max_grid_y = grid_y(volume.max_y() + 1) + 1;
        let grid_size_x = max_grid_x - min_grid_x + 1;
        let grid_size_z = max_grid_z - min_grid_z + 1;
        let grid_size_y = max_grid_y - min_grid_y + 1;
        let cells = (grid_size_x * grid_size_y * grid_size_z).max(0) as usize;
        let mut aquifer = Self {
            functions: Some(functions),
            positional,
            sea_level,
            default_water,
            default_lava,
            air,
            min_grid_x,
            min_grid_y,
            min_grid_z,
            grid_size_x,
            grid_size_z,
            status: vec![None; cells],
            locations: vec![LOCATION_EMPTY; cells],
            candidate_key: None,
            candidates: Candidates::default(),
            surface_levels: HashMap::new(),
            skip_sampling_above_y: 0,
            should_schedule_fluid_update: false,
            disabled: false,
        };
        // maxSurfaceLevel 覆盖从 minGridX 的第一个方块到 maxGridX 的第十个方块。
        let from_x = from_grid_x(min_grid_x, 0);
        let from_z = from_grid_z(min_grid_z, 0);
        let to_x = from_grid_x(max_grid_x, 9);
        let to_z = from_grid_z(max_grid_z, 9);
        let maximum = aquifer.max_surface_level(context, from_x, to_x, from_z, to_z);
        let skip_grid_y = grid_y(maximum + 8 + 12) + 1;
        aquifer.skip_sampling_above_y = from_grid_y(skip_grid_y, 11) - 1;
        aquifer
    }

    /// `Aquifer.createDisabled(globalFluidPicker)`：维度没有 `aquifers` 时只用全局流体
    /// 规则。官方实现只有两句：`density > 0` 返回 `null`（石头），否则返回
    /// `fluidRule.computeFluid(x, y, z).at(y)`。
    ///
    /// `Aquifer.createDisabled(globalFluidPicker)`: the dimension has no `aquifers`, so
    /// only the global fluid rule applies. The official body is two lines: `null` (stone)
    /// when `density > 0`, otherwise `fluidRule.computeFluid(x, y, z).at(y)`.
    pub fn new_disabled(
        positional: crate::random::PositionalFactory,
        sea_level: i32,
        default_water: u32,
        default_lava: u32,
        air: u32,
    ) -> Self {
        Self {
            functions: None,
            positional,
            sea_level,
            default_water,
            default_lava,
            air,
            min_grid_x: 0,
            min_grid_y: 0,
            min_grid_z: 0,
            grid_size_x: 0,
            grid_size_z: 0,
            status: Vec::new(),
            locations: Vec::new(),
            candidate_key: None,
            candidates: Candidates::default(),
            surface_levels: HashMap::new(),
            skip_sampling_above_y: 0,
            should_schedule_fluid_update: false,
            disabled: true,
        }
    }

    /// `skipSamplingAboveY`：高于这个 y 的 `computeSubstance` 直接返回全局流体。
    /// `skipSamplingAboveY`: above this y, `computeSubstance` returns the global fluid.
    pub fn skip_sampling_above_y(&self) -> i32 {
        self.skip_sampling_above_y
    }

    /// 连续方块列中需要调用含水层的底部行数。再往上只可能是默认方块或空气。
    /// Number of bottom rows needing the aquifer in a unit-step column. Higher rows are solid or air.
    pub(super) fn substance_rows(&self, min_y: i32, height: i32) -> usize {
        let dry_from = if self.disabled {
            self.sea_level
        } else {
            self.sea_level
                .max(self.skip_sampling_above_y.saturating_add(1))
        };
        dry_from.saturating_sub(min_y).clamp(0, height) as usize
    }

    /// `computeSubstance(x, y, z, density)`：`null` 表示用维度的默认方块（石头）。
    #[inline]
    pub fn compute_substance(
        &mut self,
        context: &mut Context,
        x: i32,
        y: i32,
        z: i32,
        density: f64,
    ) -> Option<u32> {
        if density > 0.0 {
            self.should_schedule_fluid_update = false;
            return None;
        }
        let global = self.global_fluid(y);
        // `Aquifer.createDisabled`：`fluidRule.computeFluid(x,y,z).at(y)`，不采样网格。
        // `Aquifer.createDisabled`: `fluidRule.computeFluid(x,y,z).at(y)`, no grid sampling.
        if self.disabled {
            self.should_schedule_fluid_update = false;
            return Some(global.at(y));
        }
        if y > self.skip_sampling_above_y {
            self.should_schedule_fluid_update = false;
            return Some(global.at(y));
        }
        if global.fluid == Fluid::Lava {
            self.should_schedule_fluid_update = false;
            return Some(self.default_lava);
        }

        self.sample_grid(context, x, y, z, density)
    }

    // 同列且处在同一个垂直网格内时，12 个候选只需更新垂直距离。
    // In one column and vertical cell only the vertical distances change.
    fn prepare_candidates(&mut self, x: i32, grid_y: i32, z: i32) {
        self.candidate_key = Some((x, grid_y, z));
        let grid_x = grid_x(x - 5);
        let grid_z = grid_z(z - 5);
        let mut slot = 0;
        for dx in 0..=1 {
            for dy in -1..=1 {
                for dz in 0..=1 {
                    let (cx, cy, cz) = (grid_x + dx, grid_y + dy, grid_z + dz);
                    let index = self.index(cx, cy, cz);
                    let location = self.locations[index];
                    let (px, py, pz) = if location == LOCATION_EMPTY {
                        // 首次使用原始坐标，此后从压缩位置解码，越界坐标可能截断。
                        // The first visit uses raw coordinates. Packed positions can truncate them.
                        self.candidate_key = None;
                        let random = self.positional.at(cx, cy, cz);
                        let px = from_grid_x(cx, random.next_int(10));
                        let py = from_grid_y(cy, random.next_int(9));
                        let pz = from_grid_z(cz, random.next_int(10));
                        let location = crate::sampler::block_pos_as_long(px, py, pz);
                        self.locations[index] = location;
                        (px, py, pz)
                    } else {
                        (
                            block_pos_x(location),
                            block_pos_y(location),
                            block_pos_z(location),
                        )
                    };
                    let (ox, oz) = (px - x, pz - z);
                    self.candidates.index[slot] = index;
                    self.candidates.height[slot] = py;
                    self.candidates.horizontal_squared[slot] = ox * ox + oz * oz;
                    slot += 1;
                }
            }
        }
    }

    fn distances(&mut self, x: i32, y: i32, z: i32) -> Distances {
        let grid_y = grid_y(y + 1);
        if self.candidate_key != Some((x, grid_y, z)) {
            self.prepare_candidates(x, grid_y, z);
        }
        let candidates = &self.candidates;
        Distances(std::array::from_fn(|slot| {
            let oy = candidates.height[slot] - y;
            let distance = candidates.horizontal_squared[slot] + oy * oy;
            (distance << 4) | (11 - slot as i32)
        }))
    }

    fn sample_grid(
        &mut self,
        context: &mut Context,
        x: i32,
        y: i32,
        z: i32,
        density: f64,
    ) -> Option<u32> {
        let distances = self.distances(x, y, z);
        let first_key = distances.after(i32::MIN);
        let second_key = distances.after(first_key);
        let (first_distance, first_slot) = split_key(first_key);
        let (second_distance, second_slot) = split_key(second_key);
        let first = self.status(context, self.candidates.index[first_slot]);
        let nearest = similarity(first_distance, second_distance);
        let fluid = first.at(y);
        self.should_schedule_fluid_update = if nearest <= 0.0 {
            if nearest >= flowing_update_similarity() {
                self.status(context, self.candidates.index[second_slot]) != first
            } else {
                false
            }
        } else {
            // 官方 `computeSubstance` 的岩浆层短路：最近格子在 y 给的是水，且
            // (x, y-1, z) 的全局流体是岩浆时，跳过压力计算直接返回水。
            // 缺了这段，压力判据会把水误判成实心方块（如 (52,-26) y=-54）。
            // Vanilla `computeSubstance` lava-layer short circuit: if the nearest cell
            // gives water at y and the global fluid at (x, y-1, z) is lava, return water
            // without the pressure checks. Without it the pressure test turns the water
            // into a solid block (e.g. chunk (52,-26) at y=-54).
            if fluid == self.default_water
                && self.global_fluid(y - 1).at(y - 1) == self.default_lava
            {
                self.should_schedule_fluid_update = true;
                return Some(fluid);
            }
            let mut barrier = f64::NAN;
            let second = self.status(context, self.candidates.index[second_slot]);
            let raw_pressure =
                self.calculate_pressure(context, x, y, z, &mut barrier, first, second);
            let pressure = nearest * raw_pressure;
            if density + pressure > 0.0 {
                self.should_schedule_fluid_update = false;
                return None;
            }
            let third_key = distances.after(second_key);
            let (third_distance, third_slot) = split_key(third_key);
            let third = self.status(context, self.candidates.index[third_slot]);
            let second_similarity = similarity(first_distance, third_distance);
            if second_similarity > 0.0 {
                let extra = nearest
                    * second_similarity
                    * self.calculate_pressure(context, x, y, z, &mut barrier, first, third);
                if density + extra > 0.0 {
                    self.should_schedule_fluid_update = false;
                    return None;
                }
            }
            let third_similarity = similarity(second_distance, third_distance);
            if third_similarity > 0.0 {
                let extra = nearest
                    * third_similarity
                    * self.calculate_pressure(context, x, y, z, &mut barrier, second, third);
                if density + extra > 0.0 {
                    self.should_schedule_fluid_update = false;
                    return None;
                }
            }
            // mayFlow23 用 similarity23，mayFlow13 用 similarity13（官方 337-339 行）。
            // mayFlow23 uses similarity23, mayFlow13 uses similarity13 (vanilla lines 337-339).
            let may_flow_12 = first != second;
            let may_flow_23 = third_similarity >= flowing_update_similarity() && second != third;
            let may_flow_13 = second_similarity >= flowing_update_similarity() && first != third;
            if may_flow_12 || may_flow_23 || may_flow_13 {
                true
            } else if second_similarity >= flowing_update_similarity() {
                let (fourth_distance, fourth_slot) = split_key(distances.after(third_key));
                similarity(first_distance, fourth_distance) >= flowing_update_similarity()
                    && first != self.status(context, self.candidates.index[fourth_slot])
            } else {
                false
            }
        };
        Some(fluid)
    }

    pub fn should_schedule_fluid_update(&self) -> bool {
        self.should_schedule_fluid_update
    }

    fn global_fluid(&self, y: i32) -> FluidStatus {
        if y < (-54).min(self.sea_level) {
            FluidStatus::lava(-54, self.default_water, self.default_lava, self.air)
        } else {
            FluidStatus::water(
                self.sea_level,
                self.default_water,
                self.default_lava,
                self.air,
            )
        }
    }

    fn index(&self, x: i32, y: i32, z: i32) -> usize {
        ((y - self.min_grid_y) * self.grid_size_z + (z - self.min_grid_z))
            .wrapping_mul(self.grid_size_x)
            .wrapping_add(x - self.min_grid_x) as usize
    }

    /// `getAquiferStatus(index)`：格子算过就直接读。
    fn status(&mut self, context: &mut Context, index: usize) -> FluidStatus {
        if let Some(status) = self.status[index] {
            return status;
        }
        let location = self.locations[index];
        let status = self.compute_fluid(
            context,
            block_pos_x(location),
            block_pos_y(location),
            block_pos_z(location),
        );
        self.status[index] = Some(status);
        status
    }

    /// `maxSurfaceLevel`：在 quart 网格上成批求一次 `surfaceLevel`，顺便填缓存。
    fn max_surface_level(
        &mut self,
        context: &mut Context,
        min_x: i32,
        max_x: i32,
        min_z: i32,
        max_z: i32,
    ) -> i32 {
        let quart_x = java_floor_div(min_x, 4);
        let quart_z = java_floor_div(min_z, 4);
        let end_x = java_floor_div(max_x, 4);
        let end_z = java_floor_div(max_z, 4);
        let volume = Volume::new(
            (end_x - quart_x + 1, 1, end_z - quart_z + 1),
            (quart_to_block(quart_x), 0, quart_to_block(quart_z)),
            (4, 1, 4),
        );
        let mut buffer = context.acquire(volume.len());
        self.functions
            .expect("aquifers enabled")
            .surface_level
            .sample_volume(context, &mut buffer, &volume);
        let mut maximum = i32::MIN;
        for z in 0..volume.size_z {
            for x in 0..volume.size_x {
                let level = floor_f32(buffer[volume.index(x, 0, z)]);
                self.surface_levels
                    .insert(chunk_pos_pack(volume.block_x(x), volume.block_z(z)), level);
                maximum = maximum.max(level);
            }
        }
        context.release(buffer);
        maximum
    }

    /// `surfaceLevel(x, z)`：按 quart 格缓存，用 `sampleValue(x, 0, z)` 算。
    fn surface_level(&mut self, context: &mut Context, x: i32, z: i32) -> i32 {
        let quart_x = quart_to_block(java_floor_div(x, 4));
        let quart_z = quart_to_block(java_floor_div(z, 4));
        let key = chunk_pos_pack(quart_x, quart_z);
        if let Some(level) = self.surface_levels.get(&key) {
            return *level;
        }
        let sampler = &self.functions.expect("aquifers enabled").surface_level;
        let level = floor_f32(sampler.sample_value(context, quart_x, 0, quart_z));
        self.surface_levels.insert(key, level);
        level
    }

    /// `computeFluid(x, y, z)`：扫 13 个邻近区块的地面高度，算出这一个格子的液面。
    fn compute_fluid(&mut self, context: &mut Context, x: i32, y: i32, z: i32) -> FluidStatus {
        let global = self.global_fluid(y);
        let mut minimum = i32::MAX;
        let above = y + 12;
        let below = y - 12;
        let mut flooded = false;
        for [dx, dz] in SURFACE_OFFSETS {
            let sample_x = x + section_to_block(dx);
            let sample_z = z + section_to_block(dz);
            let raw = self.surface_level(context, sample_x, sample_z);
            let adjusted = raw + 8;
            let center = dx == 0 && dz == 0;
            if center && below > adjusted {
                return global;
            }
            let below_level = above > adjusted;
            if below_level || center {
                let neighbour = self.global_fluid(adjusted);
                if !is_air(neighbour.at(adjusted)) {
                    if center {
                        flooded = true;
                    }
                    if below_level {
                        return neighbour;
                    }
                }
            }
            minimum = minimum.min(raw);
        }
        let level = self.compute_surface_level(context, x, y, z, global, minimum, flooded);
        let fluid = self.compute_fluid_type(context, x, y, z, global, level);
        FluidStatus {
            level,
            fluid,
            water: global.water,
            lava: global.lava,
            air: global.air,
        }
    }

    /// `computeSurfaceLevel(x, y, z, fluidStatus, minSurfaceLevel, flooded)`。
    #[allow(clippy::too_many_arguments)]
    fn compute_surface_level(
        &mut self,
        context: &mut Context,
        x: i32,
        y: i32,
        z: i32,
        global: FluidStatus,
        minimum: i32,
        flooded: bool,
    ) -> i32 {
        let exclusion = &self.functions.expect("aquifers enabled").exclusion;
        let (random_level, global_level) =
            if f64::from(exclusion.sample_value(context, x, y, z)) > 0.0 {
                (-1.0, -1.0)
            } else {
                let delta = minimum + 8 - y;
                let spread = if flooded {
                    clamped_map(f64::from(delta), 0.0, 64.0, 1.0, 0.0)
                } else {
                    0.0
                };
                let floodedness = java_clamp(
                    f64::from(
                        self.functions
                            .expect("aquifers enabled")
                            .fluid_level_floodedness
                            .sample_value(context, x, y, z),
                    ),
                    -1.0,
                    1.0,
                );
                let lower = mapped(spread, 1.0, 0.0, -0.8, 0.4);
                let upper = mapped(spread, 1.0, 0.0, -0.3, 0.8);
                (floodedness - lower, floodedness - upper)
            };
        if global_level > 0.0 {
            global.level
        } else if random_level > 0.0 {
            self.compute_randomized_fluid_surface_level(context, x, y, z, minimum)
        } else {
            WAY_BELOW_MIN_Y
        }
    }

    /// `computeRandomizedFluidSurfaceLevel(x, y, z, fluidLevel)`。
    fn compute_randomized_fluid_surface_level(
        &mut self,
        context: &mut Context,
        x: i32,
        y: i32,
        z: i32,
        fluid_level: i32,
    ) -> i32 {
        let grid_x = java_floor_div(x, 16);
        let grid_y = java_floor_div(y, 40);
        let grid_z = java_floor_div(z, 16);
        let base = grid_y * 40 + 20;
        let spread = f64::from(
            self.functions
                .expect("aquifers enabled")
                .fluid_level_spread
                .sample_value(context, grid_x, grid_y, grid_z)
                * 10.0,
        );
        let quantized = java_floor(spread / 3.0) * 3;
        fluid_level.min(base + quantized)
    }

    /// `computeFluidType(x, y, z, fluidStatus, level)`。
    fn compute_fluid_type(
        &mut self,
        context: &mut Context,
        x: i32,
        y: i32,
        z: i32,
        global: FluidStatus,
        level: i32,
    ) -> Fluid {
        if level <= -10 && level != WAY_BELOW_MIN_Y && global.fluid != Fluid::Lava {
            let grid_x = java_floor_div(x, 64);
            let grid_y = java_floor_div(y, 40);
            let grid_z = java_floor_div(z, 64);
            let lava = f64::from(
                self.functions
                    .expect("aquifers enabled")
                    .lava
                    .sample_value(context, grid_x, grid_y, grid_z),
            );
            if lava.abs() > 0.3 {
                return Fluid::Lava;
            }
        }
        global.fluid
    }

    /// `calculatePressure(x, y, z, barrierNoise, first, second)`。
    #[allow(clippy::too_many_arguments)]
    fn calculate_pressure(
        &mut self,
        context: &mut Context,
        x: i32,
        y: i32,
        z: i32,
        barrier: &mut f64,
        first: FluidStatus,
        second: FluidStatus,
    ) -> f64 {
        let first_fluid = first.at(y);
        let second_fluid = second.at(y);
        if (first_fluid == self.default_lava && second_fluid == self.default_water)
            || (first_fluid == self.default_water && second_fluid == self.default_lava)
        {
            return 2.0;
        }
        let difference = (first.level - second.level).abs();
        if difference == 0 {
            return 0.0;
        }
        let midpoint = 0.5 * f64::from(first.level + second.level);
        let relative = f64::from(y) + 0.5 - midpoint;
        let half = f64::from(difference) / 2.0;
        let distance = half - relative.abs();
        let scaled = if relative > 0.0 {
            let value = distance;
            if value > 0.0 {
                value / 1.5
            } else {
                value / 2.5
            }
        } else {
            let value = 3.0 + distance;
            if value > 0.0 {
                value / 3.0
            } else {
                value / 10.0
            }
        };
        // 超出 [-2, 2] 时官方把 barrier 当 0 用，不是把整项压力归零。
        let noise = if !(-2.0..=2.0).contains(&scaled) {
            0.0
        } else if barrier.is_nan() {
            let value = f64::from(
                self.functions
                    .expect("aquifers enabled")
                    .barrier
                    .sample_value(context, x, y, z),
            );
            *barrier = value;
            value
        } else {
            *barrier
        };
        2.0 * (noise + scaled)
    }
}

impl FluidStatus {
    fn water(level: i32, water: u32, lava: u32, air: u32) -> Self {
        Self {
            level,
            fluid: Fluid::Water,
            water,
            lava,
            air,
        }
    }

    fn lava(level: i32, water: u32, lava: u32, air: u32) -> Self {
        Self {
            level,
            fluid: Fluid::Lava,
            water,
            lava,
            air,
        }
    }
}

/// 官方的 `similarity(a, b) = 1 - (b - a) / 25`。
fn similarity(a: i32, b: i32) -> f64 {
    1.0 - f64::from(b - a) / 25.0
}

/// `FLOWING_UPDATE_SIMULARITY = similarity(square(10), square(12))`。
fn flowing_update_similarity() -> f64 {
    similarity(10 * 10, 12 * 12)
}

/// `Mth.clampedMap(value, from, to, mappedFrom, mappedTo)`。
fn clamped_map(value: f64, from: f64, to: f64, mapped_from: f64, mapped_to: f64) -> f64 {
    let inverse = (value - from) / (to - from);
    if inverse < 0.0 {
        mapped_from
    } else if inverse > 1.0 {
        mapped_to
    } else {
        mapped_from + (mapped_to - mapped_from) * inverse
    }
}

/// `Mth.map(value, from, to, mappedFrom, mappedTo)`。
fn mapped(value: f64, from: f64, to: f64, mapped_from: f64, mapped_to: f64) -> f64 {
    let inverse = (value - from) / (to - from);
    mapped_from + (mapped_to - mapped_from) * inverse
}

/// `Mth.clamp(double, min, max)`：NaN 走 `Math.min`，Rust 的 `clamp` 遇到 NaN 会 panic。
fn java_clamp(value: f64, min: f64, max: f64) -> f64 {
    if value < min { min } else { value.min(max) }
}

fn java_floor(value: f64) -> i32 {
    value.floor() as i32
}

fn grid_x(x: i32) -> i32 {
    x >> 4
}

fn grid_z(z: i32) -> i32 {
    z >> 4
}

fn grid_y(y: i32) -> i32 {
    y.div_euclid(12)
}

fn from_grid_x(grid: i32, offset: i32) -> i32 {
    grid * 16 + offset
}

fn from_grid_y(grid: i32, offset: i32) -> i32 {
    grid * 12 + offset
}

fn from_grid_z(grid: i32, offset: i32) -> i32 {
    grid * 16 + offset
}

fn quart_to_block(quart: i32) -> i32 {
    quart << 2
}

fn section_to_block(section: i32) -> i32 {
    section << 4
}

fn chunk_pos_pack(x: i32, z: i32) -> i64 {
    (i64::from(x) & 0xFFFF_FFFF) | ((i64::from(z) & 0xFFFF_FFFF) << 32)
}

/// `BlockPos` 打包坐标的三个 getter。
fn block_pos_x(value: i64) -> i32 {
    (value >> 38) as i32
}

fn block_pos_y(value: i64) -> i32 {
    (value << (64 - 12) >> (64 - 12)) as i32
}

fn block_pos_z(value: i64) -> i32 {
    (value << (64 - 12 - 26) >> (64 - 26)) as i32
}

fn is_air(state: u32) -> bool {
    state == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dry_columns_begin_above_the_grid_and_at_or_above_sea_level() {
        let mut aquifer = Aquifer::new_disabled(
            crate::random::PositionalFactory::Legacy { seed: 73 },
            63,
            1,
            2,
            0,
        );
        aquifer.skip_sampling_above_y = 90;
        assert_eq!(aquifer.substance_rows(-64, 384), 127);
        aquifer.disabled = false;
        assert_eq!(aquifer.substance_rows(-64, 384), 155);
        assert_eq!(aquifer.substance_rows(91, 17), 0);
        assert_eq!(aquifer.substance_rows(-64, 32), 32);
        aquifer.skip_sampling_above_y = 61;
        assert_eq!(aquifer.substance_rows(-64, 384), 127);
        let mut context = Context::uncached();
        for y in [63, 64, 319] {
            for density in [-1.0, -0.0, 0.0, 0.125] {
                assert_eq!(
                    aquifer.compute_substance(&mut context, 0, y, 0, density),
                    if density > 0.0 { None } else { Some(0) }
                );
                assert!(!aquifer.should_schedule_fluid_update());
            }
        }
    }

    #[test]
    fn nearest_matches_full_distance_sort_across_columns_and_grid_boundaries() {
        let mut aquifer = Aquifer::new_disabled(
            crate::random::PositionalFactory::Legacy { seed: 73 },
            63,
            1,
            2,
            0,
        );
        aquifer.min_grid_x = -2;
        aquifer.min_grid_y = -3;
        aquifer.min_grid_z = -2;
        aquifer.grid_size_x = 4;
        aquifer.grid_size_z = 4;
        for initial in [LOCATION_EMPTY, 0] {
            aquifer.locations = vec![initial; 4 * 4 * 7];
            aquifer.candidate_key = None;
            for (x, z) in [(-12, -12), (4, 4), (5, 4), (5, 5), (6, 5), (6, 6)] {
                for y in (-16..=16).rev() {
                    let distances = aquifer.distances(x, y, z);
                    let mut all = Vec::new();
                    for dx in 0..2 {
                        for dy in -1..=1 {
                            for dz in 0..2 {
                                let i = aquifer.index(
                                    grid_x(x - 5) + dx,
                                    grid_y(y + 1) + dy,
                                    grid_z(z - 5) + dz,
                                );
                                let pos = aquifer.locations[i];
                                assert_ne!(pos, LOCATION_EMPTY);
                                let d = (block_pos_x(pos) - x).pow(2)
                                    + (block_pos_y(pos) - y).pow(2)
                                    + (block_pos_z(pos) - z).pow(2);
                                all.push((d, i));
                            }
                        }
                    }
                    all.reverse();
                    all.sort_by_key(|&(distance, _)| distance);
                    let mut key = i32::MIN;
                    for expected in &all[..4] {
                        key = distances.after(key);
                        let (distance, slot) = split_key(key);
                        assert_eq!((distance, aquifer.candidates.index[slot]), *expected);
                    }
                }
            }
        }
    }
}
