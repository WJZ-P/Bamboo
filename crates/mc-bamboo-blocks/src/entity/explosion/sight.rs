//! `ServerExplosion.getSeenPercent`：从目标的碰撞箱里取样，看有几条线没被方块挡住。
//!
//! 每个目标几十条线（一颗 TNT 27 条、一只僵尸 45 条），一次爆炸的线全都收在中心，走的是同一小片
//! 格子。这些格子有没有碰撞在一次爆炸里只问一次；取样点同一层的线走过的范围里一格碰撞都没有时，
//! 整层直接算看得见。剩下的线照官方逐条射。
//!
//! `ServerExplosion.getSeenPercent`: sample the target's box and count the
//! lines no block stops. Each target takes dozens of lines (27 for primed TNT,
//! 45 for a zombie), and every line of a blast ends at its centre, crossing the
//! same few cells. Whether a cell collides is asked once per blast; when nothing
//! collides anywhere the lines of one layer of samples can reach, the whole layer
//! counts as seen. The other lines are cast one by one as vanilla does.

use mc_bamboo_core::{Aabb, BlockPos, Vec3, mth};
use mc_bamboo_data::{BlockAncestor, CollisionShapeKind, blocks};

use crate::{
    level::BlockReader,
    shape::CollisionContext,
    state::BlockState,
    world::{World, traverse_blocks},
};

/// 记着的立方体边长上限：一行的格子放进一个 `u64`。
/// The widest cube kept: one row of cells is one `u64`.
const MAX_SIDE: i32 = 64;

/// 一次爆炸里问过的格子。 / The cells asked for during one blast.
pub(super) struct Sight {
    corner: BlockPos,
    side: i32,
    /// 问的时候的方块版本戳，见 [`crate::entity::ctx::BlockView::block_change_stamp`]。
    /// The block stamp when they were asked for.
    stamp: u64,
    /// 每行 x 方向 64 格：哪些问过，问过的里哪些不是空的。
    /// Per row of 64 cells along x: which were asked for, and which of those are not open.
    known: Vec<u64>,
    solid: Vec<u64>,
    /// 取样点的三个坐标，留着给下一个目标用。
    /// The sample coordinates, reused by the next target.
    samples: [Vec<f64>; 3],
}

impl Sight {
    /// `reach` 是目标到中心最远多远；更远的格子（大块头身上的取样点）和装不下的爆炸照样算，
    /// 只是每次都去读。
    ///
    /// `reach` is how far targets are from the centre. Cells beyond it (samples on very large
    /// bodies) and blasts too wide for the cube still work, reading the block every time.
    pub(super) fn new(center: Vec3, reach: f64) -> Self {
        let half = reach + 3.0;
        let near = [center.x, center.y, center.z]
            .iter()
            .all(|at| at.abs() < 1.0e9);
        let side = if near && half * 2.0 + 1.0 <= f64::from(MAX_SIDE) {
            (half * 2.0) as i32 + 1
        } else {
            0
        };
        let rows = (side * side) as usize;
        Self {
            corner: if side == 0 {
                BlockPos::new(0, 0, 0)
            } else {
                BlockPos::containing(Vec3::new(center.x - half, center.y - half, center.z - half))
            },
            side,
            stamp: 0,
            known: vec![0; rows],
            solid: vec![0; rows],
            samples: [Vec::new(), Vec::new(), Vec::new()],
        }
    }

    /// 方块变过就全部重问：伤到的东西会改方块（末影水晶、TNT 矿车接着炸，挂着的画掉下来）。
    /// 没有版本戳的世界给 0，每个目标都重问。
    ///
    /// Start over once any block changed: what a target does when hurt can edit blocks (an end
    /// crystal or TNT cart blowing up in turn). A world without a stamp gives 0 and starts
    /// over for every target.
    fn refresh(&mut self, stamp: u64) {
        if stamp == 0 || stamp != self.stamp {
            self.known.fill(0);
            self.stamp = stamp;
        }
    }

    /// 这一格放线过去：什么上下文里都没有碰撞形状。
    #[inline]
    fn is_open(&mut self, read: BlockReader<'_>, x: i32, y: i32, z: i32) -> bool {
        let (dx, dy, dz) = (
            x.wrapping_sub(self.corner.x),
            y.wrapping_sub(self.corner.y),
            z.wrapping_sub(self.corner.z),
        );
        let side = self.side as u32;
        if dx as u32 >= side || dy as u32 >= side || dz as u32 >= side {
            return never_collides(read(BlockPos::new(x, y, z)));
        }
        let row = (dy * self.side + dz) as usize;
        let bit = 1_u64 << dx;
        if self.known[row] & bit == 0 {
            self.known[row] |= bit;
            if never_collides(read(BlockPos::new(x, y, z))) {
                self.solid[row] &= !bit;
            } else {
                self.solid[row] |= bit;
            }
        }
        self.solid[row] & bit == 0
    }

    /// `low` 到 `high`（含两端）全是放线过去的格子。
    ///
    /// Whether every cell from `low` to `high`, both included, is open.
    fn all_open(&mut self, read: BlockReader<'_>, low: BlockPos, high: BlockPos) -> bool {
        (low.y..=high.y).all(|y| {
            (low.z..=high.z).all(|z| (low.x..=high.x).all(|x| self.is_open(read, x, y, z)))
        })
    }

    /// `ServerExplosion.getSeenPercent(center, entity)`。
    pub(super) fn seen_percent(
        &mut self,
        world: &World<'_>,
        center: Vec3,
        bounds: Aabb,
        context: CollisionContext,
    ) -> f32 {
        let span_x = bounds.max_x - bounds.min_x;
        let span_y = bounds.max_y - bounds.min_y;
        let span_z = bounds.max_z - bounds.min_z;
        let xs = 1.0 / (span_x * 2.0 + 1.0);
        let ys = 1.0 / (span_y * 2.0 + 1.0);
        let zs = 1.0 / (span_z * 2.0 + 1.0);
        if xs < 0.0 || ys < 0.0 || zs < 0.0 {
            return 0.0;
        }
        let x_offset = (1.0 - (1.0 / xs).floor() * xs) / 2.0;
        let z_offset = (1.0 - (1.0 / zs).floor() * zs) / 2.0;
        let mut samples = std::mem::take(&mut self.samples);
        fill(&mut samples[0], xs, |at| {
            mth::lerp(at, bounds.min_x, bounds.max_x) + x_offset
        });
        fill(&mut samples[1], ys, |at| {
            mth::lerp(at, bounds.min_y, bounds.max_y)
        });
        fill(&mut samples[2], zs, |at| {
            mth::lerp(at, bounds.min_z, bounds.max_z) + z_offset
        });
        let [at_x, at_y, at_z] = &samples;
        let count = at_x.len() * at_y.len() * at_z.len();
        let mut hits = 0;
        self.refresh(world.level().block_change_stamp());
        world.with_block_reader(&mut |read| {
            let x_range = reached(at_x, center.x);
            let z_range = reached(at_z, center.z);
            for y in at_y {
                let y_range = reached(std::slice::from_ref(y), center.y);
                let low = BlockPos::new(x_range.0, y_range.0, z_range.0);
                let high = BlockPos::new(x_range.1, y_range.1, z_range.1);
                if self.side > 0 && worth_scanning(low, high) && self.all_open(read, low, high) {
                    hits += at_x.len() * at_z.len();
                    continue;
                }
                for &x in at_x {
                    for &z in at_z {
                        let from = Vec3::new(x, *y, z);
                        let stopped = traverse_blocks(from, center, |pos| {
                            if self.is_open(read, pos.x, pos.y, pos.z) {
                                return None;
                            }
                            world.clip_collider_at(pos, read(pos), from, center, context)
                        });
                        hits += usize::from(stopped.is_none());
                    }
                }
            }
        });
        self.samples = samples;
        if count == 0 {
            0.0
        } else {
            hits as f32 / count as f32
        }
    }
}

/// 官方 `for (double xx = 0; xx <= 1; xx += xs)` 的一根轴。
fn fill(samples: &mut Vec<f64>, step: f64, place: impl Fn(f64) -> f64) {
    samples.clear();
    let mut at = 0.0;
    while at <= 1.0 {
        samples.push(place(at));
        at += step;
    }
}

/// 从这些取样点到 `center` 的线在一根轴上走得到的格子。线的两头各伸长千万分之一，这里多留出的
/// 比那长得多，也盖住逐格走时的舍入。
///
/// The cells along one axis that lines from these samples to `center` can
/// reach. Lines are stretched by a ten-millionth at both ends; the slack here is
/// far larger and covers the rounding of the cell walk too.
fn reached(samples: &[f64], center: f64) -> (i32, i32) {
    const SLACK: f64 = 1.0e-4;
    let low = samples.iter().copied().fold(center, f64::min);
    let high = samples.iter().copied().fold(center, f64::max);
    (mth::floor(low - SLACK), mth::floor(high + SLACK))
}

/// 范围太大时逐条射线更省。 / A large range costs more than the lines themselves.
fn worth_scanning(low: BlockPos, high: BlockPos) -> bool {
    let span = |a: i32, b: i32| f64::from(b) - f64::from(a) + 1.0;
    span(low.x, high.x) * span(low.y, high.y) * span(low.z, high.z) <= 128.0
}

/// 在哪种上下文里、有没有方块实体都没有碰撞形状的方块。
///
/// A block with no collision shape in any context, whatever its block entity.
fn never_collides(state: BlockState) -> bool {
    match mc_bamboo_data::collision_shape_kind(state.0) {
        CollisionShapeKind::Empty => true,
        CollisionShapeKind::FullBlock | CollisionShapeKind::SingleBox => false,
        // 流体也归在这一类，因为炽足兽站得住岩浆；射线不看这一条。
        // Fluids are filed here because striders stand on lava, which lines do not look at.
        CollisionShapeKind::Other => {
            mc_bamboo_data::collision_shape(state.0).is_empty()
                && !state.is(blocks::MOVING_PISTON)
                && !state.is_a(BlockAncestor::ShulkerBoxBlock)
                && !state.is_a(BlockAncestor::PowderSnowBlock)
                && !state.is_a(BlockAncestor::ScaffoldingBlock)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BlockTicks, LegacyRandom, shape::EntityContext, testing::TestLevel};

    /// 照官方逐条射线的那一份。 / Vanilla's form, one ray after another.
    fn ray_by_ray(world: &World<'_>, center: Vec3, bounds: Aabb, context: CollisionContext) -> f32 {
        let xs = 1.0 / ((bounds.max_x - bounds.min_x) * 2.0 + 1.0);
        let ys = 1.0 / ((bounds.max_y - bounds.min_y) * 2.0 + 1.0);
        let zs = 1.0 / ((bounds.max_z - bounds.min_z) * 2.0 + 1.0);
        let x_offset = (1.0 - (1.0 / xs).floor() * xs) / 2.0;
        let z_offset = (1.0 - (1.0 / zs).floor() * zs) / 2.0;
        let (mut hits, mut count) = (0, 0);
        let mut xx = 0.0;
        while xx <= 1.0 {
            let mut yy = 0.0;
            while yy <= 1.0 {
                let mut zz = 0.0;
                while zz <= 1.0 {
                    let from = Vec3::new(
                        mth::lerp(xx, bounds.min_x, bounds.max_x) + x_offset,
                        mth::lerp(yy, bounds.min_y, bounds.max_y),
                        mth::lerp(zz, bounds.min_z, bounds.max_z) + z_offset,
                    );
                    let stopped = traverse_blocks(from, center, |pos| {
                        let boxes = crate::shape::block_collision_boxes(
                            world.block_state(pos),
                            pos,
                            context,
                            world.moving_piston_shape(pos).as_deref(),
                            world.shulker_box_shape(pos),
                        );
                        crate::shape::clip(&boxes, from, center, pos)
                    });
                    hits += usize::from(stopped.is_none());
                    count += 1;
                    zz += zs;
                }
                yy += ys;
            }
            xx += xs;
        }
        hits as f32 / count as f32
    }

    /// 同一片格子给许多目标共用，其间方块不断在变，算出来的都和逐条射线一样：站在地上的、贴着
    /// 墙的、伸到立方体外面的都有。
    ///
    /// Cells shared by many targets, with blocks changing in between, always
    /// give what ray by ray gives: targets standing on the ground, flush with a
    /// wall, and reaching outside the cube.
    #[test]
    fn shared_cells_see_what_ray_by_ray_sees() {
        let palette = [
            blocks::STONE,
            blocks::WATER,
            blocks::OAK_SLAB,
            blocks::OAK_FENCE,
            blocks::POWDER_SNOW,
            blocks::SCAFFOLDING,
            blocks::SHULKER_BOX,
            blocks::MOVING_PISTON,
            blocks::LAVA,
            blocks::HOPPER,
            blocks::GLASS,
        ];
        let dice = LegacyRandom::new(99);
        let (mut whole, mut partial) = (0, 0);
        for round in 0..60 {
            let mut level = TestLevel::new();
            let density = [6, 30, 200][round % 3];
            for x in -12..12 {
                for z in -12..12 {
                    level.set(BlockPos::new(x, 63, z), BlockState(blocks::STONE));
                    for y in 64..74 {
                        if dice.next_int(density) == 0 {
                            let state = palette[dice.next_int(palette.len() as i32) as usize];
                            level.set(BlockPos::new(x, y, z), BlockState(state));
                        }
                    }
                }
            }
            let point = |spread: f64| dice.next_double() * spread - spread / 2.0;
            let center = Vec3::new(point(2.0), 64.0 + dice.next_double() * 4.0, point(2.0));
            let mut ticks = BlockTicks::new();
            let mut world = World::new(&mut level, &mut ticks);
            // 小的那种装不下多数目标的线，照样要对。
            // The small cube does not hold most targets' lines and must agree too.
            let mut sight = Sight::new(center, [8.0, 1.0][round % 2]);
            for target in 0..40 {
                let (width, height) = [
                    (0.25, 0.25),
                    (0.98, 0.98),
                    (0.6, 1.95),
                    (1.0, 1.0),
                    (5.0, 3.0),
                ][target % 5];
                let mut feet = Vec3::new(point(12.0), 64.0, point(12.0));
                match target % 4 {
                    0 => feet.y += dice.next_double() * 5.0,
                    1 => {
                        feet.x = feet.x.floor() + width / 2.0;
                        feet.z = feet.z.floor() - width / 2.0;
                    }
                    _ => {}
                }
                let half = width / 2.0;
                let bounds = Aabb::new(
                    feet.x - half,
                    feet.y,
                    feet.z - half,
                    feet.x + half,
                    feet.y + height,
                    feet.z + half,
                );
                let context = if target % 3 == 0 {
                    CollisionContext::Empty
                } else {
                    CollisionContext::Entity(EntityContext {
                        fall_distance: if target % 3 == 1 { 3.0 } else { 0.0 },
                        bottom: feet.y,
                        falling_block: target % 2 == 0,
                        descending: false,
                        placement: false,
                        powder_snow_walkable: true,
                        stands_on_lava: target % 7 == 0,
                    })
                };
                let expected = ray_by_ray(&world, center, bounds, context);
                let found = sight.seen_percent(&world, center, bounds, context);
                assert_eq!(found, expected, "round {round} target {target} {bounds:?}");
                if found == 1.0 {
                    whole += 1;
                } else {
                    partial += 1;
                }
                let at = BlockPos::new(
                    dice.next_int(8) - 4,
                    64 + dice.next_int(5),
                    dice.next_int(8) - 4,
                );
                let state = if target % 2 == 0 {
                    BlockState(blocks::STONE)
                } else {
                    BlockState::AIR
                };
                world.set_block(at, state, crate::world::UPDATE_CLIENTS);
            }
        }
        assert!(whole > 100 && partial > 1000, "{whole} {partial}");
    }
}
