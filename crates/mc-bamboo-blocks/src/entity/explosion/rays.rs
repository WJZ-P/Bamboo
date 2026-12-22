//! `ServerExplosion.calculateExplodedPositions` 的 1352 条射线，和装结果的 `HashSet` 的次序。
//!
//! 一次半径 4 的爆炸在空地里要走两万多步，每 0.3 格一步，落到的格子只有一千多个。所以每格
//! 只问一次方块，花费记在以爆炸中心为中心的一小块立方体里；走步的加法、比较和官方一步不差。
//!
//! The 1352 rays of `ServerExplosion.calculateExplodedPositions` and the
//! iteration order of the `HashSet` they fill. A radius 4 blast in the open
//! takes over twenty thousand 0.3-block steps through little more than a
//! thousand cells, so each cell is asked for its block once and the cost kept
//! in a small cube around the centre; every step's arithmetic stays as it is.

use std::{cell::RefCell, collections::HashSet, sync::LazyLock};

use mc_bamboo_core::{BlockPos, Vec3, mth};

use crate::{state::BlockState, world::World};

/// `calculateExplodedPositions` 的网格边长，只有最外面一层格子发出射线。
const RAY_GRID: i32 = 16;
/// 16³ 减去里面的 14³。
pub(super) const RAYS: usize = 1352;
/// 射线每走一格消耗的爆炸强度，官方写的是 `0.22500001F`。
const POWER_PER_STEP: f32 = 0.225_000_01;
/// 射线每一步走多远，官方的 `0.3F`。
const STEP: f32 = 0.3;

/// 这一格放射线过去，也不进炸掉的方块表。 / The ray passes and the cell is not collected.
pub(super) const SKIP: f32 = -1.0;
/// 世界外：射线到此为止。 / Outside the world: the ray ends here.
const OUTSIDE: f32 = f32::INFINITY;
/// 立方体里还没问过的格子。 / A cell of the cube not asked for yet.
const UNREAD: f32 = f32::NAN;

/// 立方体的边长上限；半径约 17 以内的爆炸都装得下，再大的逐步去问。
///
/// The widest cube kept, enough up to a radius of about 17; larger blasts ask on every step.
const MAX_SIDE: i32 = 64;

/// 每条射线一步走的 `(x, y, z)`，按官方三层循环的次序。
///
/// One step of every ray, in the order of vanilla's three loops.
static STEPS: LazyLock<Vec<Vec3>> = LazyLock::new(|| {
    let mut steps = Vec::with_capacity(RAYS);
    let edge = |at: i32| at == 0 || at == RAY_GRID - 1;
    for xx in 0..RAY_GRID {
        for yy in 0..RAY_GRID {
            for zz in 0..RAY_GRID {
                if !(edge(xx) || edge(yy) || edge(zz)) {
                    continue;
                }
                // 官方的坐标和长度都是 `float` 算完才变成 `double`。
                let xd = f64::from(xx as f32 / 15.0 * 2.0 - 1.0);
                let yd = f64::from(yy as f32 / 15.0 * 2.0 - 1.0);
                let zd = f64::from(zz as f32 / 15.0 * 2.0 - 1.0);
                let length = (xd * xd + yd * yd + zd * zd).sqrt();
                let step = f64::from(STEP);
                steps.push(Vec3::new(
                    xd / length * step,
                    yd / length * step,
                    zd / length * step,
                ));
            }
        }
    }
    steps
});

thread_local! {
    /// 立方体和分桶用的草稿，留着下一次爆炸接着用。
    /// The cube and the bucket scratch, kept for the next blast.
    static SCRATCH: RefCell<Scratch> = const { RefCell::new(Scratch { costs: Vec::new(), taken: Vec::new() }) };
}

struct Scratch {
    /// 每格的花费；炸掉一格之后仍留着，后面的射线照样要付。
    costs: Vec<f32>,
    taken: Vec<bool>,
}

/// 从 `center` 射出全部射线，返回炸到的方块，次序是官方 `HashSet` 的遍历次序。
///
/// `cost` 给出一格要扣的强度：空气是 0，[`SKIP`] 表示当它不存在。每条射线先从世界随机源取
/// 一个数，读方块不取数，所以先把这些数取完，次序不变。
///
/// Cast every ray from `center` and return the cells reached in the iteration
/// order of vanilla's `HashSet`. `cost` is the power a cell takes, 0 for air
/// and [`SKIP`] to ignore it. Each ray draws one number first and reading
/// blocks draws none, so all of them are drawn up front in the same order.
pub(super) fn exploded_positions(
    world: &World<'_>,
    center: Vec3,
    radius: f32,
    cost: &dyn Fn(BlockPos, BlockState) -> f32,
) -> Vec<BlockPos> {
    let random = world.random();
    let powers: [f32; RAYS] = std::array::from_fn(|_| radius * (0.7 + random.next_float() * 0.6));
    let mut blown = Vec::new();
    world.with_block_reader(&mut |read| {
        let look = |pos: BlockPos| {
            if world.is_in_world_bounds(pos) {
                cost(pos, read(pos))
            } else {
                OUTSIDE
            }
        };
        blown = match Cube::around(center, radius) {
            Some(cube) => cast_in_cube(cube, center, &powers, &look),
            None => cast_anywhere(center, &powers, &look),
        };
    });
    into_java_order(&blown)
}

/// 装得下全部射线的立方体：最小角和边长。
#[derive(Clone, Copy)]
struct Cube {
    corner: BlockPos,
    side: i32,
}

impl Cube {
    fn around(center: Vec3, radius: f32) -> Option<Self> {
        // 一条射线最多走 `radius * 1.3 / 0.225` 步，再留一格给舍入。
        // A ray takes at most `radius * 1.3 / 0.225` steps; one more cell covers rounding.
        let reach = (f64::from(radius) * 1.3 / 0.225).ceil() * 0.300_001 + 1.0;
        let near = [center.x, center.y, center.z]
            .iter()
            .all(|at| at.abs() < 1.0e9);
        // 不是有限数时比较都不成立。 / Non-finite values fail these tests.
        if !(reach >= 1.0 && reach * 2.0 + 2.0 <= f64::from(MAX_SIDE) && near) {
            return None;
        }
        let corner = BlockPos::containing(Vec3::new(
            center.x - reach,
            center.y - reach,
            center.z - reach,
        ));
        Some(Self {
            corner,
            side: (reach * 2.0) as i32 + 2,
        })
    }

    #[inline]
    fn index(self, x: i32, y: i32, z: i32) -> usize {
        let (dx, dy, dz) = (x - self.corner.x, y - self.corner.y, z - self.corner.z);
        debug_assert!([dx, dy, dz].iter().all(|at| (0..self.side).contains(at)));
        ((dy * self.side + dz) * self.side + dx) as usize
    }
}

fn cast_in_cube(
    cube: Cube,
    center: Vec3,
    powers: &[f32; RAYS],
    look: &dyn Fn(BlockPos) -> f32,
) -> Vec<BlockPos> {
    SCRATCH.with_borrow_mut(|scratch| {
        let cells = (cube.side * cube.side * cube.side) as usize;
        scratch.costs.clear();
        scratch.costs.resize(cells, UNREAD);
        scratch.taken.clear();
        scratch.taken.resize(cells, false);
        let (costs, taken) = (&mut scratch.costs[..], &mut scratch.taken[..]);
        let mut blown = Vec::with_capacity(2048);
        for (step, &power) in STEPS.iter().zip(powers) {
            let mut remaining = power;
            let (mut xp, mut yp, mut zp) = (center.x, center.y, center.z);
            while remaining > 0.0 {
                let (x, y, z) = (mth::floor(xp), mth::floor(yp), mth::floor(zp));
                let index = cube.index(x, y, z);
                let mut cost = costs[index];
                // 问过的空气格什么都不用做：射线走得到就还有强度，第一条到的线已经把它收下。
                // A known air cell needs nothing: a ray that gets there still has power, so the
                // first one collected it.
                if cost != 0.0 {
                    if cost.is_nan() {
                        cost = look(BlockPos::new(x, y, z));
                        costs[index] = cost;
                    }
                    if cost != SKIP {
                        remaining -= cost;
                        if remaining > 0.0 && !taken[index] {
                            taken[index] = true;
                            blown.push(BlockPos::new(x, y, z));
                        }
                    }
                }
                xp += step.x;
                yp += step.y;
                zp += step.z;
                remaining -= POWER_PER_STEP;
            }
        }
        blown
    })
}

/// 半径太大或中心不在正常范围：每一步都去问。也是 [`cast_in_cube`] 的对照。
///
/// Radii too large or centres out of range ask on every step. Also the
/// reference for [`cast_in_cube`].
fn cast_anywhere(
    center: Vec3,
    powers: &[f32; RAYS],
    look: &dyn Fn(BlockPos) -> f32,
) -> Vec<BlockPos> {
    let mut blown = Vec::new();
    let mut seen = HashSet::new();
    for (step, &power) in STEPS.iter().zip(powers) {
        let mut remaining = power;
        let (mut xp, mut yp, mut zp) = (center.x, center.y, center.z);
        while remaining > 0.0 {
            let pos = BlockPos::new(mth::floor(xp), mth::floor(yp), mth::floor(zp));
            let cost = look(pos);
            if cost != SKIP {
                remaining -= cost;
                if remaining > 0.0 && seen.insert(pos) {
                    blown.push(pos);
                }
            }
            xp += step.x;
            yp += step.y;
            zp += step.z;
            remaining -= POWER_PER_STEP;
        }
    }
    blown
}

/// `new ObjectArrayList(set)`：把按加入次序排的一组位置换成 `HashSet<BlockPos>` 的遍历次序。
///
/// 官方按 `HashMap` 的桶走：桶数从 16 开始翻倍到装得下为止，按桶下标升序，同一个桶里按加入
/// 次序。桶里的元素多到 8 个又会树化，那时次序就不一样了；TNT 的半径只有 4，一组爆炸远到
/// 不了那一步。
///
/// `new ObjectArrayList(set)`: positions in insertion order rearranged into the
/// iteration order of a `HashSet<BlockPos>`: ascending buckets, insertion order
/// within one. A bucket of 8 or more would turn into a tree with another order,
/// far beyond what a radius 4 blast reaches.
fn into_java_order(positions: &[BlockPos]) -> Vec<BlockPos> {
    let capacity = table_capacity(positions.len());
    // `next[b]` 是桶 `b` 的下一个空位。 / `next[b]` is the next free place of bucket `b`.
    let mut next = vec![0_u32; capacity + 1];
    for &pos in positions {
        next[block_pos_bucket(pos, capacity) + 1] += 1;
    }
    for bucket in 0..capacity {
        next[bucket + 1] += next[bucket];
    }
    let mut ordered = vec![BlockPos::new(0, 0, 0); positions.len()];
    for &pos in positions {
        let place = &mut next[block_pos_bucket(pos, capacity)];
        ordered[*place as usize] = pos;
        *place += 1;
    }
    ordered
}

/// `HashMap` 装下这么多个元素后的桶数。
fn table_capacity(len: usize) -> usize {
    let mut capacity = 16;
    while len > capacity / 4 * 3 {
        capacity *= 2;
    }
    capacity
}

/// `BlockPos` 落在哪个桶里：`Vec3i.hashCode()`，再按 `HashMap.hash` 和桶数取下标。
fn block_pos_bucket(pos: BlockPos, capacity: usize) -> usize {
    let hash = pos
        .y
        .wrapping_add(pos.z.wrapping_mul(31))
        .wrapping_mul(31)
        .wrapping_add(pos.x);
    let spread = hash ^ ((hash as u32) >> 16) as i32;
    (spread as u32 & (capacity as u32 - 1)) as usize
}

#[cfg(test)]
mod tests {
    use mc_bamboo_data::blocks;

    use super::*;
    use crate::{BlockTicks, LegacyRandom, testing::TestLevel};

    fn cost(_: BlockPos, state: BlockState) -> f32 {
        if state.is(blocks::NETHER_PORTAL) {
            SKIP
        } else if state.is_air() {
            0.0
        } else {
            let resistance = state.block().explosion_resistance;
            (resistance.max(state.fluid().explosion_resistance()) + 0.3) * 0.3
        }
    }

    /// 照官方逐步写的那一份：每步读一次方块，表里去重，再按桶排。
    /// The step-by-step form of vanilla: a block read per step, a set, then the buckets.
    fn step_by_step(world: &World<'_>, center: Vec3, radius: f32) -> Vec<BlockPos> {
        let mut positions = Vec::new();
        let mut seen = HashSet::new();
        for (xx, yy, zz) in (0..16)
            .flat_map(|x| (0..16).flat_map(move |y| (0..16).map(move |z| (x, y, z))))
            .filter(|&(x, y, z)| [x, y, z].iter().any(|at| [0, 15].contains(at)))
        {
            let xd = f64::from(xx as f32 / 15.0 * 2.0 - 1.0);
            let yd = f64::from(yy as f32 / 15.0 * 2.0 - 1.0);
            let zd = f64::from(zz as f32 / 15.0 * 2.0 - 1.0);
            let length = (xd * xd + yd * yd + zd * zd).sqrt();
            let (xd, yd, zd) = (xd / length, yd / length, zd / length);
            let mut remaining = radius * (0.7 + world.random().next_float() * 0.6);
            let (mut xp, mut yp, mut zp) = (center.x, center.y, center.z);
            while remaining > 0.0 {
                let pos = BlockPos::new(mth::floor(xp), mth::floor(yp), mth::floor(zp));
                let state = world.block_state(pos);
                if !world.is_in_world_bounds(pos) {
                    break;
                }
                let cost = cost(pos, state);
                if cost != SKIP {
                    remaining -= cost;
                    if remaining > 0.0 && seen.insert(pos) {
                        positions.push(pos);
                    }
                }
                xp += xd * f64::from(0.3_f32);
                yp += yd * f64::from(0.3_f32);
                zp += zd * f64::from(0.3_f32);
                remaining -= 0.225_000_01;
            }
        }
        let capacity = table_capacity(positions.len());
        let mut buckets = vec![Vec::new(); capacity];
        for pos in positions {
            buckets[block_pos_bucket(pos, capacity)].push(pos);
        }
        buckets.into_iter().flatten().collect()
    }

    /// 各种地形、半径和高度（含世界底和顶）下，记着花费的走法和逐步走的给出同样的方块、
    /// 同样的先后，也消耗同样多的随机数。
    ///
    /// Over mixed terrain, radii and heights (world bottom and top included)
    /// the cube gives the same cells in the same order and leaves the random
    /// source in the same state as the step-by-step form.
    #[test]
    fn remembering_cell_costs_reaches_the_same_blocks_in_the_same_order() {
        let palette = [
            blocks::AIR,
            blocks::AIR,
            blocks::AIR,
            blocks::STONE,
            blocks::DIRT,
            blocks::OAK_LEAVES,
            blocks::WATER,
            blocks::OBSIDIAN,
            blocks::NETHER_PORTAL,
            blocks::TNT,
        ];
        let dice = LegacyRandom::new(1717);
        let mut reached = 0;
        for round in 0..60 {
            let mut level = TestLevel::new();
            let floor = match round % 4 {
                0 => -64,
                1 => 310,
                _ => 60,
            };
            let kinds = 3 + dice.next_int(palette.len() as i32 - 3);
            for x in -14..14 {
                for y in 0..14 {
                    for z in -14..14 {
                        let state = palette[dice.next_int(kinds) as usize];
                        level.set(BlockPos::new(x, floor + y, z), BlockState(state));
                    }
                }
            }
            let center = Vec3::new(
                dice.next_double() * 4.0 - 2.0,
                f64::from(floor) + dice.next_double() * 6.0,
                // 有时正好落在格线上。 / Sometimes exactly on a block boundary.
                if round % 3 == 0 {
                    0.0
                } else {
                    dice.next_double()
                },
            );
            // 最后一种半径装不进立方体。 / The last radius does not fit the cube.
            let radius = [0.0, 0.4, 1.0, 3.0, 4.0, 6.0, 11.5, 20.0][round as usize % 8];
            let mut ticks = BlockTicks::new();
            let world = World::new(&mut level, &mut ticks);
            world.set_level_random_seed(i64::from(round) * 7919);
            let expected = step_by_step(&world, center, radius);
            let after = world.random().seed();
            world.set_level_random_seed(i64::from(round) * 7919);
            let found = exploded_positions(&world, center, radius, &cost);
            assert_eq!(found, expected, "round {round} radius {radius}");
            assert_eq!(world.random().seed(), after);
            reached += found.len();
        }
        assert!(reached > 10_000);
        assert!(Cube::around(Vec3::default(), 11.5).is_some());
        assert!(Cube::around(Vec3::default(), 20.0).is_none());
        assert!(Cube::around(Vec3::new(f64::NAN, 0.0, 0.0), 4.0).is_none());
        assert!(Cube::around(Vec3::default(), f32::INFINITY).is_none());
    }
}
