//! `OreFeature` / `AbstractOreFeature`：`UNDERGROUND_ORES` 步骤的主力。
//!
//! 逐段照 26.3 字节码（`OreFeature.place` / `doPlace`，
//! `AbstractOreFeature.canPlaceOre` / `isAdjacentToAir`）：
//! `place` 先取 `nextFloat()*π` 和两个 `nextInt(3)`，算椭球的中心与 `-8..8`
//! 的边界；`doPlace` 用 `BitSet` 形状 + 逐点 `nextDouble()`，最后按
//! `targets` 顺序找第一个 `RuleTest` 命中的状态写进区块。

use std::cell::Cell;

use mc_bamboo_core::mth::sin as mth_sin;

use crate::random::WorldgenRandom;

use super::{
    placement::OreFeature,
    rule_test::RuleTest,
    world::{FeatureWorld, HeightmapKind},
};

/// `OreFeature.place`。
pub fn place(
    ore: &OreFeature,
    world: &mut FeatureWorld<'_>,
    random: &WorldgenRandom,
    origin: (i32, i32, i32),
) -> bool {
    let (ox, oy, oz) = origin;
    // 字节码 0-38：f = nextFloat()*π，f1 = size/8，i = ceil((2*(size/16)+1)/2)。
    let f = random.next_float() * std::f32::consts::PI;
    let f1 = ore.size as f32 / 8.0;
    let i = ((2.0 * (ore.size as f32 / 16.0) + 1.0) / 2.0).ceil() as i32;

    // 40-114：Math.sin/cos（double），中心 x/z 各加减 f1。
    let sin = (f as f64).sin();
    let cos = (f as f64).cos();
    let d0 = ox as f64 + sin * f1 as f64;
    let d1 = ox as f64 - sin * f1 as f64;
    let d2 = oz as f64 + cos * f1 as f64;
    let d3 = oz as f64 - cos * f1 as f64;

    // 116-153：两个 nextInt(3) 决定 y 的上下端。
    let d4 = (oy + random.next_int(3) - 2) as f64;
    let d5 = (oy + random.next_int(3) - 2) as f64;

    // 155-211：包围盒。
    let ceil_f1 = f1.ceil() as i32;
    let j = ox - ceil_f1 - i;
    let k = oy - 2 - i;
    let l = oz - ceil_f1 - i;
    let i1 = 2 * (ceil_f1 + i);
    let j1 = 2 * (2 + i);

    // 219-306：逐列用 OCEAN_FLOOR_WG 高度图剪枝，第一个满足的就 doPlace 并返回。
    for x in j..=j + i1 {
        for z in l..=l + i1 {
            let height = world.get_height(HeightmapKind::OceanFloorWg, x, z);
            if k <= height {
                return do_place(ore, world, random, d0, d1, d2, d3, d4, d5, j, k, l, i1, j1);
            }
        }
    }
    false
}

#[derive(Default)]
struct OreScratch {
    mask: Vec<bool>,
    spheres: Vec<[f64; 4]>,
    /// 当前椭球在 y、z 两个轴上每一格的归一化距离平方（见 [`for_sphere_cells`]）。
    /// The current sphere's squared normalized distance per cell along y and z
    /// (see [`for_sphere_cells`]).
    squares: [Vec<f64>; 2],
}

thread_local! {
    static SCRATCH: Cell<OreScratch> = const { Cell::new(OreScratch {
        mask: Vec::new(), spheres: Vec::new(), squares: [Vec::new(), Vec::new()],
    }) };
}

/// 基准在任务全部结束后按工作区计量释放的字节。
/// The benchmark measures bytes released per workspace after all jobs finish.
#[cfg(feature = "pipeline-bench")]
#[doc(hidden)]
pub fn release_ore_workspace() {
    SCRATCH.take();
}

impl OreScratch {
    fn take(bit_len: usize, size: usize) -> Self {
        let mut scratch = SCRATCH.take();
        // 掩码每次清零，椭球会在第一次读取前逐个重写。
        // Reset all visited bits. Each sphere is overwritten before its first read.
        scratch.mask.clear();
        scratch.mask.resize(bit_len, false);
        scratch.spheres.resize(size, [0.0; 4]);
        scratch
    }
}

// 同一矿脉里确定性的目标规则只看方块状态和高度。每个目标保留最近八个
// 高度的结果，碰撞时核对完整键。空气暴露检查和随机规则仍逐格执行。
// Deterministic targets depend only on state and height within a vein. Check
// both on a slot hit. Exposure checks and random predicates still run per cell.
struct VeinMatches<'a> {
    rule: &'a RuleTest,
    rows: [Option<(u32, i32, bool)>; 8],
}

impl<'a> VeinMatches<'a> {
    fn new(rule: &'a RuleTest) -> Option<Self> {
        (!rule.uses_random()).then_some(Self {
            rule,
            rows: [None; 8],
        })
    }

    fn test(&mut self, state: u32, pos: (i32, i32, i32), random: &WorldgenRandom) -> bool {
        let (x, y, z) = pos;
        let slot = &mut self.rows[y as usize & 7];
        if let Some((old, height, result)) = *slot
            && old == state
            && height == y
        {
            return result;
        }
        let result = self.rule.test(state, x, y, z, random);
        *slot = Some((state, y, result));
        result
    }
}

/// `OreFeature.doPlace`，参数顺序照方法签名。
#[allow(clippy::too_many_arguments)]
fn do_place(
    ore: &OreFeature,
    world: &mut FeatureWorld<'_>,
    random: &WorldgenRandom,
    d0: f64,
    d1: f64,
    d2: f64,
    d3: f64,
    d4: f64,
    d5: f64,
    min_x: i32,
    min_y: i32,
    min_z: i32,
    size_xz: i32,
    size_y: i32,
) -> bool {
    let size = ore.size.max(0) as usize;
    // 字节码 3-18：BitSet(sizeXZ * sizeY * sizeXZ)；下标公式见 713-738。
    let bit_len = (size_xz.max(0) as usize)
        .saturating_mul(size_y.max(0) as usize)
        .saturating_mul(size_xz.max(0) as usize);
    let mut scratch = OreScratch::take(bit_len, size);
    let OreScratch {
        mask,
        spheres,
        squares,
    } = &mut scratch;

    // 29-185：每条椭球半径。
    for (i, sphere) in spheres.iter_mut().enumerate() {
        let f = i as f32 / ore.size as f32;
        let cx = lerp(f as f64, d0, d1);
        let cy = lerp(f as f64, d4, d5);
        let cz = lerp(f as f64, d2, d3);
        // nextDouble() * size / 16
        let d = random.next_double() * ore.size as f64 / 16.0;
        // 字节码 115-136：π(f32)*f(f32) 先做 f32 乘法再 f2d；Mth.sin 返回 float，
        // +1f 是 f32 加法再 f2d；之后是 double 的 *d、+1、/2（不是 FMA）。
        let angle = (std::f32::consts::PI * f) as f64;
        let radius = (f64::from(mth_sin(angle) + 1.0_f32) * d + 1.0) / 2.0;
        *sphere = [cx, cy, cz, radius];
    }

    // 188-406：去掉被别的球完全包住的球（半径置 -1）。
    for i in 0..size.saturating_sub(1) {
        if spheres[i][3] <= 0.0 {
            continue;
        }
        for j in (i + 1)..size {
            if spheres[j][3] <= 0.0 {
                continue;
            }
            let dx = spheres[i][0] - spheres[j][0];
            let dy = spheres[i][1] - spheres[j][1];
            let dz = spheres[i][2] - spheres[j][2];
            let dr = spheres[i][3] - spheres[j][3];
            if dr * dr > dx * dx + dy * dy + dz * dz {
                if dr > 0.0 {
                    spheres[j][3] = -1.0;
                } else {
                    spheres[i][3] = -1.0;
                }
            }
        }
    }

    let mut matches: [_; 2] = std::array::from_fn(|i| {
        let (rule, _) = ore.targets.get(i)?;
        if world.is_live() {
            return None;
        }
        VeinMatches::new(rule)
    });
    let mut placed = 0usize;
    let level = (world.min_y, world.min_y + world.height);
    for sphere in spheres.iter().take(size) {
        if sphere[3] < 0.0 {
            continue;
        }
        for_sphere_cells(sphere, (min_x, min_y, min_z), level, squares, |x, y, z| {
            // 713-758：BitSet 下标；用 saturating 计算防止异常尺寸 panic。
            let index = (x - min_x) as i64
                + (y - min_y) as i64 * size_xz as i64
                + (z - min_z) as i64 * size_xz as i64 * size_y as i64;
            if index < 0 || index as usize >= mask.len() {
                return;
            }
            let index = index as usize;
            if mask[index] {
                return;
            }
            mask[index] = true;
            // 773-786：ensureCanWrite（3×3 之外）。
            if !world.can_write(x, y, z) {
                return;
            }
            let state = world.get_block(x, y, z);
            for (i, (rule, replacement)) in ore.targets.iter().enumerate() {
                let accepted = match matches.get_mut(i) {
                    Some(Some(cache)) => cache.test(state, (x, y, z), random),
                    _ => rule.test(state, x, y, z, random),
                };
                if accepted && passes_air_check(ore, world, random, x, y, z) {
                    if world.set_block(x, y, z, *replacement) {
                        placed += 1;
                    }
                    break;
                }
            }
        });
    }
    SCRATCH.set(scratch);
    placed > 0
}

/// 按官方三重循环的先后（x、y、z）走一个椭球 `[cx, cy, cz, radius]` 的包围盒，
/// 对落在球内、高度在 `level`（最低层, 最高层之上）里的每一格调 `visit`。
///
/// 字节码 483-571 是六个边界（`Mth.floor` 后和包围盒下界取 max），584-699 是三层
/// 归一化距离判断和 `isOutsideBuildHeight(y)`。某一格在 y、z 轴上的归一化距离只跟
/// 这一格和椭球有关，先各算一遍平方存起来，内层就不用每格再除一次；求和的先后
/// 仍是 `(dx² + dy²) + dz²`，和逐格现算是同一个浮点结果。高度判断原本在最内层、
/// 在它之前没有别的副作用，提到 y 这一层是一样的。
///
/// Walk the bounding box of one sphere `[cx, cy, cz, radius]` in the official
/// loop order (x, y, z) and call `visit` for every cell inside the sphere whose
/// height lies in `level` (lowest layer, one past the highest).
///
/// A cell's normalized distance along y or z depends only on that cell and the
/// sphere, so the squares are computed once per axis and the inner loops stop
/// dividing per cell; the sum is still `(dx² + dy²) + dz²`, the same floating
/// point result as computing each term in place. The build height check used to
/// sit in the innermost loop with no side effect before it, so testing it once
/// per y is equivalent.
fn for_sphere_cells(
    sphere: &[f64; 4],
    min: (i32, i32, i32),
    level: (i32, i32),
    squares: &mut [Vec<f64>; 2],
    mut visit: impl FnMut(i32, i32, i32),
) {
    let [cx, cy, cz, radius] = *sphere;
    let x0 = (cx - radius).floor() as i32;
    let y0 = (cy - radius).floor() as i32;
    let z0 = (cz - radius).floor() as i32;
    let x1 = (cx + radius).floor() as i32;
    let y1 = (cy + radius).floor() as i32;
    let z1 = (cz + radius).floor() as i32;
    let x0 = x0.max(min.0);
    let y0 = y0.max(min.1);
    let z0 = z0.max(min.2);
    let x1 = x1.max(x0);
    let y1 = y1.max(y0);
    let z1 = z1.max(z0);
    let square = |cell: i32, center: f64| {
        let distance = (cell as f64 + 0.5 - center) / radius;
        distance * distance
    };
    let [ys, zs] = squares;
    ys.clear();
    ys.extend((y0..=y1).map(|y| square(y, cy)));
    zs.clear();
    zs.extend((z0..=z1).map(|z| square(z, cz)));
    for x in x0..=x1 {
        // 字节码 584-606：dx = ((x+0.5)-cx)/radius，dx² >= 1 就跳过整列。
        let dx2 = square(x, cx);
        if dx2 >= 1.0 {
            continue;
        }
        for (y, &dy2) in (y0..=y1).zip(ys.iter()) {
            let xy = dx2 + dy2;
            if xy >= 1.0 {
                continue;
            }
            // 699：isOutsideBuildHeight(y)。
            if y < level.0 || y >= level.1 {
                continue;
            }
            for (z, &dz2) in (z0..=z1).zip(zs.iter()) {
                if xy + dz2 >= 1.0 {
                    continue;
                }
                visit(x, y, z);
            }
        }
    }
}

/// `Mth.lerp(alpha, p0, p1)` 的 double 版本：`p0 + alpha*(p1-p0)`。
fn lerp(alpha: f64, p0: f64, p1: f64) -> f64 {
    p0 + alpha * (p1 - p0)
}

/// `ScatteredOreFeature.place`：在 `origin` 周围最多 7 格内做 `nextInt(size + 1)` 次
/// 单点尝试，每次用 `round((nextFloat() - nextFloat()) * maxDist)` 偏移三个轴。
///
/// 偏移上限逐次取 `min(i, 7)`，所以前 7 次尝试的半径逐渐变大、之后固定为 7。
/// 每次尝试都走父类的 `canPlaceOre`，命中第一个 `RuleTest` 就写方块并跳出内层循环。
///
/// `ScatteredOreFeature.place`: up to `nextInt(size + 1)` single-block tries around the
/// origin, each offset by `round((nextFloat() - nextFloat()) * maxDist)` per axis. The
/// per-try radius is `min(i, 7)`, so it grows for the first seven tries and then stays
/// at 7. Each try runs the parent `canPlaceOre` and writes the first matching target.
pub fn place_scattered(
    ore: &OreFeature,
    world: &mut FeatureWorld<'_>,
    random: &WorldgenRandom,
    origin: (i32, i32, i32),
) -> bool {
    const MAX_DIST_FROM_ORIGIN: i32 = 7;
    let number_of_tries = random.next_int(ore.size + 1);
    for i in 0..number_of_tries {
        let max_distance = i.min(MAX_DIST_FROM_ORIGIN);
        let dx = scattered_offset(random, max_distance);
        let dy = scattered_offset(random, max_distance);
        let dz = scattered_offset(random, max_distance);
        let (x, y, z) = (origin.0 + dx, origin.1 + dy, origin.2 + dz);
        let state = world.get_block(x, y, z);
        for (rule, target_state) in &ore.targets {
            if rule.test(state, x, y, z, random) && passes_air_check(ore, world, random, x, y, z) {
                world.set_block_with_heightmaps(x, y, z, *target_state);
                break;
            }
        }
    }
    // 官方恒返回 true（哪怕一次都没放成）。
    // The official code always returns true, even when nothing was placed.
    true
}

/// `ScatteredOreFeature.getRandomPlacementInOneAxisRelativeToOrigin`。
///
/// `ScatteredOreFeature.getRandomPlacementInOneAxisRelativeToOrigin`.
fn scattered_offset(random: &WorldgenRandom, max_distance: i32) -> i32 {
    let value = (random.next_float() - random.next_float()) * max_distance as f32;
    // `Math.round(float)` 是 `floor(x + 0.5)`，不是 Rust 的 `round`（后者远离零）。
    // `Math.round(float)` is `floor(x + 0.5)`, not Rust's `round` (which rounds away
    // from zero).
    (value + 0.5).floor() as i32
}

/// `AbstractOreFeature.canPlaceOre`。
fn passes_air_check(
    ore: &OreFeature,
    world: &FeatureWorld<'_>,
    random: &WorldgenRandom,
    x: i32,
    y: i32,
    z: i32,
) -> bool {
    // shouldSkipAirCheck：chance <= 0 直接 true；>= 1 直接 false；
    // 否则 nextFloat() >= chance 时跳过检查（即 true）。
    let chance = ore.discard_chance_on_air_exposure;
    if chance <= 0.0 {
        return true;
    }
    if chance >= 1.0 {
        return !is_adjacent_to_air(world, x, y, z);
    }
    if random.next_float() >= chance {
        return true;
    }
    !is_adjacent_to_air(world, x, y, z)
}

/// `AbstractOreFeature.isAdjacentToAir`：六个方向，`Direction.values()` 顺序。
/// 26.3 是 DOWN, UP, NORTH, SOUTH, WEST, EAST。
fn is_adjacent_to_air(world: &FeatureWorld<'_>, x: i32, y: i32, z: i32) -> bool {
    const DIRECTIONS: [(i32, i32, i32); 6] = [
        (0, -1, 0),
        (0, 1, 0),
        (0, 0, -1),
        (0, 0, 1),
        (-1, 0, 0),
        (1, 0, 0),
    ];
    for (dx, dy, dz) in DIRECTIONS {
        if world.is_air(x + dx, y + dy, z + dz) {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn vein_predicates_check_height_and_state_after_slot_collisions() {
        use crate::random::Algorithm;
        use mc_bamboo_data::blocks;
        let rng = WorldgenRandom::new(Algorithm::Xoroshiro.new_instance(17));
        let rule = RuleTest::AllOf(vec![
            RuleTest::Tag("minecraft:stone_ore_replaceables".into()),
            RuleTest::Height { min: -1, max: 0 },
        ]);
        let mut cache = VeinMatches::new(&rule).unwrap();
        assert!(
            VeinMatches::new(&RuleTest::Not(Box::new(RuleTest::RandomBlock {
                block: "minecraft:stone".into(),
                probability: 0.4,
            })))
            .is_none()
        );
        for (y, state) in [
            (-1, blocks::STONE),
            (7, blocks::STONE),
            (-1, blocks::STONE),
            (-1, blocks::AIR),
            (0, blocks::STONE),
            (0, blocks::STONE),
        ] {
            assert_eq!(
                cache.test(state, (2, y, 5), &rng),
                rule.test(state, 2, y, 5, &rng)
            );
        }
    }

    /// 官方的三重循环，逐格现算三个归一化距离；用来核对 [`for_sphere_cells`]。
    /// The official triple loop computing all three distances per cell, as the
    /// reference for [`for_sphere_cells`].
    fn reference_cells(
        sphere: &[f64; 4],
        min: (i32, i32, i32),
        level: (i32, i32),
    ) -> Vec<(i32, i32, i32)> {
        let [cx, cy, cz, radius] = *sphere;
        let x0 = ((cx - radius).floor() as i32).max(min.0);
        let y0 = ((cy - radius).floor() as i32).max(min.1);
        let z0 = ((cz - radius).floor() as i32).max(min.2);
        let x1 = ((cx + radius).floor() as i32).max(x0);
        let y1 = ((cy + radius).floor() as i32).max(y0);
        let z1 = ((cz + radius).floor() as i32).max(z0);
        let mut cells = Vec::new();
        for x in x0..=x1 {
            let dx = (x as f64 + 0.5 - cx) / radius;
            if dx * dx >= 1.0 {
                continue;
            }
            for y in y0..=y1 {
                let dy = (y as f64 + 0.5 - cy) / radius;
                if dx * dx + dy * dy >= 1.0 {
                    continue;
                }
                for z in z0..=z1 {
                    let dz = (z as f64 + 0.5 - cz) / radius;
                    if dx * dx + dy * dy + dz * dz >= 1.0 {
                        continue;
                    }
                    if y < level.0 || y >= level.1 {
                        continue;
                    }
                    cells.push((x, y, z));
                }
            }
        }
        cells
    }

    #[test]
    fn sphere_cells_match_the_per_cell_loop() {
        use crate::random::Algorithm;
        let rng = WorldgenRandom::new(Algorithm::Xoroshiro.new_instance(0x000c_e115));
        let mut squares = [Vec::new(), Vec::new()];
        let mut visited = 0;
        let mut cut_by_level = 0;
        for round in 0..20_000 {
            // 半径从贴近 0.5 的下限到大矿团的 4.5；中心带小数，有的贴着世界上下沿，
            // 有的包围盒下界把球切掉一部分。
            // Radii from the 0.5 floor up to 4.5 for the largest blobs; fractional
            // centers, some next to the world's bottom or top, some clipped by the
            // lower bounds of the box.
            let radius = 0.5 + rng.next_double() * 4.0;
            let cx = rng.next_double() * 64.0 - 32.0;
            let cz = rng.next_double() * 64.0 - 32.0;
            let cy = match round % 4 {
                0 => -64.0 + rng.next_double() * 6.0 - 3.0,
                1 => 320.0 + rng.next_double() * 6.0 - 3.0,
                _ => rng.next_double() * 300.0 - 60.0,
            };
            let clip = |center: f64| (center - radius).floor() as i32 + rng.next_int(4) - 1;
            let min = (clip(cx), clip(cy), clip(cz));
            let sphere = [cx, cy, cz, radius];
            let level = (-64, 320);
            let mut cells = Vec::new();
            for_sphere_cells(&sphere, min, level, &mut squares, |x, y, z| {
                cells.push((x, y, z));
            });
            let expected = reference_cells(&sphere, min, level);
            assert_eq!(cells, expected, "round {round}: {sphere:?} from {min:?}");
            visited += cells.len();
            cut_by_level += usize::from(
                reference_cells(&sphere, min, (i32::MIN, i32::MAX)).len() != expected.len(),
            );
        }
        assert!(visited > 1_000_000, "{visited}");
        assert!(cut_by_level > 1_000, "{cut_by_level}");
    }

    #[test]
    fn ore_scratch_resets_visited_cells_across_sizes() {
        for (bits, count) in [(512, 32), (64, 8), (64, 8), (2048, 48)] {
            let mut scratch = OreScratch::take(bits, count);
            assert_eq!(scratch.spheres.len(), count);
            assert_eq!(scratch.mask.len(), bits);
            assert!(!scratch.mask.iter().any(|&bit| bit));
            scratch.mask.fill(true);
            SCRATCH.set(scratch);
        }
    }

    #[test]
    fn scattered_offset_matches_java_round() {
        // `Math.round` 是 `floor(x + 0.5)`：`-0.5` 取 `0`、`-0.51` 取 `-1`。
        // Rust 的 `round` 会给 `-1` / `-1`，两者不同，所以必须显式 floor。
        // `Math.round` is `floor(x + 0.5)`: `-0.5` gives 0 and `-0.51` gives -1.
        // Rust's `round` would give -1 for both, so the floor is explicit.
        assert_eq!((0.0f32 + 0.5).floor() as i32, 0);
        assert_eq!((-0.5f32 + 0.5).floor() as i32, 0);
        assert_eq!((-0.51f32 + 0.5).floor() as i32, -1);
        assert_eq!((-0.5f32).round() as i32, -1);
    }

    #[test]
    fn parses_both_scattered_ore_configs() {
        // `scattered_ore` 和 `ore` 共用 `AbstractOreFeature` 的 codec，两个导出配置
        // 都应该按 `OreFeature` 解析出来。
        // `scattered_ore` shares the `AbstractOreFeature` codec with `ore`, so both
        // exported configs parse through `OreFeature`.
        let root: Value = serde_json::from_str(mc_bamboo_data::worldgen::WORLDGEN).unwrap();
        for name in [
            "minecraft:ore_ancient_debris_large",
            "minecraft:ore_ancient_debris_small",
        ] {
            let config = &root["feature"][name];
            assert_eq!(
                config["type"].as_str(),
                Some("minecraft:scattered_ore"),
                "{name}"
            );
            let parsed = OreFeature::parse(config).expect(name);
            assert!(!parsed.targets.is_empty(), "{name}");
            // 两个配置都是 `discard_chance_on_air_exposure = 1`：碰到空气就放弃。
            // Both configs set `discard_chance_on_air_exposure = 1`: give up on air.
            assert_eq!(parsed.discard_chance_on_air_exposure, 1.0, "{name}");
        }
    }
}
