//! 一批竖列的群系查找。
//!
//! 一列里从下到上只有 `depth` 在变，另外五个参数不变。表里的条目只有几种 `depth` 区间，
//! 同一种区间的条目在同一格上 `depth` 那一项的距离都一样，谁最近只看其余几维。所以每列先
//! 给每种区间各找出最近的一条，逐格只比这几条，不再每格走一遍 R 树。
//!
//! 结果和逐格查 R 树完全相同：树查找得到的是距离最小的叶子，平局时先是「上一次命中」，
//! 再是遍历先碰到的，这里照这个次序比。
//!
//! Biome lookups for a batch of vertical columns.
//!
//! Up a column only `depth` changes. The entries have just a few distinct `depth` spans, and for
//! entries sharing one the `depth` term is equal at any cell, so which is nearest depends on the
//! other dimensions alone. Each column finds the nearest entry per span once and every cell
//! compares only those instead of descending the R-tree.
//!
//! The result equals the per-cell tree lookup: that returns the leaf with the smallest distance,
//! ties going to the last hit and then to the leaf visited first, the order used here.

use super::{PARAMETER_COUNT, Parameter, ParameterPoint, SearchTree, TargetPoint, node_distance};

/// `depth` 在参数数组里的位置，和其余几维。
/// The position of `depth` in the parameter array, and the other dimensions.
const DEPTH: usize = 4;
const OTHERS: [usize; PARAMETER_COUNT - 1] = [0, 1, 2, 3, 5, 6];
/// 一个包围盒管几条。 / Entries per bounding box.
const BLOCK: usize = 16;
/// 区间种类超过这么多就不值得分组。 / Not worth grouping beyond this many distinct spans.
const MAX_SPANS: usize = 8;

type Space = [Parameter; PARAMETER_COUNT];

/// 同一种 `depth` 区间的全部条目，按 R 树的遍历次序。
/// Every entry with one `depth` span, in tree visiting order.
#[derive(Debug)]
struct Group {
    depth: Parameter,
    /// 每 [`BLOCK`] 条的包围盒。 / Bounds of every [`BLOCK`] entries.
    bounds: Vec<Space>,
    /// 遍历次序和条目下标。 / The visiting order and the entry index.
    entries: Vec<(u32, u32)>,
}

/// 按 `depth` 区间分好组的条目。 / The entries grouped by `depth` span.
#[derive(Debug)]
pub(super) struct Groups(Vec<Group>);

/// 一列里某一组最近的条目。 / A column's nearest entry in one group.
#[derive(Debug, Clone, Copy)]
struct Nearest {
    depth: Parameter,
    distance: i64,
    order: u32,
    leaf: u32,
}

/// 一批竖列各自的候选条目。 / The candidate entries of each column in a batch.
#[derive(Debug)]
pub(crate) struct Columns<'a> {
    points: &'a [ParameterPoint],
    targets: Vec<[i64; PARAMETER_COUNT]>,
    /// 每列一段，每段 `groups` 个。 / One run of `groups` per column.
    nearest: Vec<Nearest>,
    groups: usize,
}

impl Groups {
    pub(super) fn new(tree: &SearchTree, points: &[ParameterPoint]) -> Option<Self> {
        let mut groups: Vec<Group> = Vec::new();
        for (order, leaf) in tree.visiting_order().into_iter().enumerate() {
            let depth = points[leaf as usize].space[DEPTH];
            let index = match groups.iter().position(|group| group.depth == depth) {
                Some(index) => index,
                None if groups.len() == MAX_SPANS => return None,
                None => {
                    groups.push(Group {
                        depth,
                        bounds: Vec::new(),
                        entries: Vec::new(),
                    });
                    groups.len() - 1
                }
            };
            groups[index].entries.push((order as u32, leaf));
        }
        for group in &mut groups {
            group.bounds = group
                .entries
                .chunks(BLOCK)
                .map(|block| {
                    let space = |&(_, leaf): &(u32, u32)| points[leaf as usize].space;
                    let mut bounds = space(&block[0]);
                    for entry in &block[1..] {
                        for (bound, parameter) in bounds.iter_mut().zip(space(entry)) {
                            *bound = parameter.span(Some(*bound));
                        }
                    }
                    bounds
                })
                .collect();
        }
        Some(Self(groups))
    }

    /// 备好这些列的查找；`targets` 里的 `depth` 不看。
    /// Prepare lookups for these columns; `depth` in `targets` is ignored.
    pub(super) fn columns<'a>(
        &self,
        points: &'a [ParameterPoint],
        targets: impl Iterator<Item = TargetPoint>,
    ) -> Columns<'a> {
        let targets: Vec<_> = targets.map(TargetPoint::to_array).collect();
        let range: Space = std::array::from_fn(|index| {
            targets
                .iter()
                .map(|target| Parameter::point(target[index]))
                .reduce(|range, point| point.span(Some(range)))
                .unwrap_or(Parameter::point(0))
        });
        let mut nearest = vec![
            Nearest {
                depth: Parameter::point(0),
                distance: i64::MAX,
                order: 0,
                leaf: 0,
            };
            targets.len() * self.0.len()
        ];
        let mut candidates = Vec::new();
        for (index, group) in self.0.iter().enumerate() {
            // 对这批目标里的任何一个都不可能最近的条目先筛掉：它离整批的最小距离，比某一条
            // 离整批的最大距离还大。
            // Drop entries that cannot be nearest to any target of the batch: their smallest
            // distance to it exceeds some entry's largest.
            candidates.clear();
            let mut limit = i64::MAX;
            for (bounds, block) in group.bounds.iter().zip(group.entries.chunks(BLOCK)) {
                if closest(bounds, &range) > limit {
                    continue;
                }
                for &(order, leaf) in block {
                    let space = &points[leaf as usize].space;
                    let distance = closest(space, &range);
                    if distance <= limit {
                        limit = limit.min(farthest(space, &range));
                        candidates.push((distance, space, order, leaf));
                    }
                }
            }
            candidates.retain(|(distance, ..)| *distance <= limit);
            for (column, target) in targets.iter().enumerate() {
                let best = &mut nearest[column * self.0.len() + index];
                for &(_, space, order, leaf) in &candidates {
                    let distance =
                        squares(|dimension| space[dimension].distance(target[dimension]));
                    if distance < best.distance {
                        *best = Nearest {
                            depth: group.depth,
                            distance,
                            order,
                            leaf,
                        };
                    }
                }
            }
        }
        Columns {
            points,
            targets,
            nearest,
            groups: self.0.len(),
        }
    }
}

impl Columns<'_> {
    /// 第 `column` 列、`depth` 处命中的条目；`previous` 是上一次命中的，平局时它赢。
    /// The entry hit at `depth` in a column; `previous`, the last hit, wins ties.
    pub(crate) fn find(&self, column: usize, depth: i64, previous: Option<usize>) -> usize {
        let square = |distance: i64| distance.wrapping_mul(distance);
        let (mut best, mut order, mut leaf) = match previous {
            Some(leaf) => {
                let mut target = self.targets[column];
                target[DEPTH] = depth;
                (node_distance(&self.points[leaf].space, &target), 0, leaf)
            }
            None => (i64::MAX, u32::MAX, 0),
        };
        for nearest in &self.nearest[column * self.groups..][..self.groups] {
            let distance = nearest
                .distance
                .wrapping_add(square(nearest.depth.distance(depth)));
            if (distance, nearest.order + 1) < (best, order) {
                (best, order, leaf) = (distance, nearest.order + 1, nearest.leaf as usize);
            }
        }
        leaf
    }
}

/// 除 `depth` 以外各维的平方和。 / The sum of squares over every dimension but `depth`.
fn squares(distance: impl Fn(usize) -> i64) -> i64 {
    OTHERS.iter().fold(0_i64, |sum, &dimension| {
        let distance = distance(dimension);
        sum.wrapping_add(distance.wrapping_mul(distance))
    })
}

/// 参数区间离目标区间最近时的距离。 / The distance between two spans at their closest.
fn closest(space: &Space, range: &Space) -> i64 {
    squares(|dimension| {
        let (space, range) = (space[dimension], range[dimension]);
        (range.min - space.max).max(space.min - range.max).max(0)
    })
}

/// 目标区间里离参数区间最远的一点的距离。
/// The distance of the point in the target span farthest from the parameter span.
fn farthest(space: &Space, range: &Space) -> i64 {
    squares(|dimension| {
        let (space, range) = (space[dimension], range[dimension]);
        space.distance(range.min).max(space.distance(range.max))
    })
}

#[cfg(test)]
mod tests {
    use crate::{Worldgen, climate::TargetPoint};

    /// 和逐格查 R 树命中同一片叶子：真实的主世界、下界参数表，平滑和粗糙（平局多）的目标，
    /// 各种「上一次命中」。
    ///
    /// Hits the same leaf as the per-cell tree lookup: the real overworld and nether tables, smooth
    /// and coarse (tie-heavy) targets and all kinds of last hits.
    #[test]
    fn columns_match_the_tree_lookup() {
        let data = Worldgen::shared().unwrap();
        for preset in ["minecraft:overworld", "minecraft:nether"] {
            let preset = data.preset(preset).unwrap().fork();
            let list = preset.parameters();
            let leaves = list.entries().count();
            let mut state = 0x9e37_79b9_7f4a_7c15_u64;
            let mut next = |bound: u64| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                (state % bound) as i64
            };
            for round in 0..60 {
                let coarse = round % 3 == 0;
                let center: [i64; 6] = std::array::from_fn(|_| next(24_001) - 12_000);
                let targets: Vec<TargetPoint> = (0..16)
                    .map(|_| {
                        let mut value = |index: usize| {
                            if coarse {
                                next(25) * 1_000 - 12_000
                            } else {
                                center[index] + next(900) - 450
                            }
                        };
                        TargetPoint {
                            temperature: value(0),
                            humidity: value(1),
                            continentalness: value(2),
                            erosion: value(3),
                            depth: 0,
                            weirdness: value(5),
                        }
                    })
                    .collect();
                let columns = list.columns(targets.iter().copied()).unwrap();
                let mut previous = match round % 4 {
                    0 => None,
                    _ => Some(next(leaves as u64) as usize),
                };
                list.set_last_leaf(previous);
                for step in 0..96 {
                    for (column, target) in targets.iter().enumerate() {
                        let depth = if coarse {
                            next(30) * 1_000 - 15_000
                        } else {
                            15_000 - step * 312
                        };
                        let expected = list.find_leaf(TargetPoint { depth, ..*target });
                        let found = columns.find(column, depth, previous);
                        assert_eq!(found, expected, "{round} {step} {column}");
                        previous = Some(found);
                    }
                }
            }
        }
    }
}
