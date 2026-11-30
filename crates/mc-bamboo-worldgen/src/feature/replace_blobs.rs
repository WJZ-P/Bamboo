//! `ReplaceBlobsFeature`（`netherrack_replace_blobs`）：玄武岩三角洲里把下界岩换成
//! 玄武岩 / 黑石的团块；以及它和 `DeltaFeature` 共用的 `BlockPos.manhattanOrdered`。
//!
//! 官方 `place`：`origin` 的 y 夹进 `[minY+1, maxY]` 后往下找第一格 `target` 方块，
//! 找不到返回 false。三个轴各采样一次 `radius`，按 `withinBoxByManhattanDistance`
//! 的顺序走，曼哈顿距离超过三者最大值就停；是 `target` 方块的格子换成 `state`
//! （`Feature.setBlock`，即 `setBlockAndUpdate`）。
//!
//! `ReplaceBlobsFeature` (`netherrack_replace_blobs`): the basalt / blackstone blobs
//! replacing netherrack in basalt deltas, plus `BlockPos.manhattanOrdered`, which it
//! shares with `DeltaFeature`. Vanilla `place` clamps the origin's y into
//! `[minY+1, maxY]`, walks down to the first `target` block (false when none), samples
//! `radius` once per axis and walks `withinBoxByManhattanDistance`, stopping past the
//! largest of the three; every `target` block on the way becomes `state`
//! (`Feature.setBlock`, i.e. `setBlockAndUpdate`).

use serde_json::Value;

use crate::random::WorldgenRandom;

use super::{provider::IntProvider, state::parse_state, world::FeatureWorld};

type Pos = (i32, i32, i32);

/// `BlockPos.manhattanOrdered(origin, reachX, reachY, reachZ, maxDepth)` 的遍历顺序：
/// 按曼哈顿距离一层层往外，层内 x 从负到正、y 从负到正，z 先正后负（z 为 0 只给一次）。
///
/// The iteration order of `BlockPos.manhattanOrdered(origin, reachX, reachY, reachZ,
/// maxDepth)`: depth by depth, x then y ascending inside a depth, z positive before
/// negative (once when z is 0).
pub fn manhattan_ordered(
    origin: Pos,
    reach: (i32, i32, i32),
    max_depth: i32,
) -> impl Iterator<Item = Pos> {
    let (reach_x, reach_y, reach_z) = reach;
    let mut depth = 0;
    let mut max_x = 0;
    let mut max_y = 0;
    let mut x = 0;
    let mut y = 0;
    let mut mirror: Option<Pos> = None;
    std::iter::from_fn(move || {
        if let Some(pos) = mirror.take() {
            return Some(pos);
        }
        loop {
            if y > max_y {
                x += 1;
                if x > max_x {
                    depth += 1;
                    if depth > max_depth {
                        return None;
                    }
                    max_x = reach_x.min(depth);
                    x = -max_x;
                }
                max_y = reach_y.min(depth - x.abs());
                y = -max_y;
            }
            let (cx, cy) = (x, y);
            let z = depth - cx.abs() - cy.abs();
            y += 1;
            if z <= reach_z {
                if z != 0 {
                    mirror = Some((origin.0 + cx, origin.1 + cy, origin.2 - z));
                }
                return Some((origin.0 + cx, origin.1 + cy, origin.2 + z));
            }
        }
    })
}

/// `Vec3i.distManhattan`。
pub fn dist_manhattan(a: Pos, b: Pos) -> i32 {
    (a.0 - b.0).abs() + (a.1 - b.1).abs() + (a.2 - b.2).abs()
}

/// 已解析的 `ReplaceBlobsFeature`。
///
/// A parsed `ReplaceBlobsFeature`.
pub struct ReplaceBlobsFeature {
    target: u32,
    state: u32,
    radius: IntProvider,
}

impl ReplaceBlobsFeature {
    pub fn parse(config: &Value) -> Option<Self> {
        let object = config.as_object()?;
        Some(Self {
            target: parse_state(object.get("target")?).ok()?,
            state: parse_state(object.get("state")?).ok()?,
            radius: IntProvider::parse(object.get("radius")?).ok()?,
        })
    }

    /// 官方 `place`。
    ///
    /// Vanilla `place`.
    pub fn place(
        &self,
        world: &mut FeatureWorld<'_>,
        random: &WorldgenRandom,
        origin: Pos,
    ) -> bool {
        let target = mc_bamboo_data::block_id_of_state(self.target);
        let is_target = |state: u32| mc_bamboo_data::block_id_of_state(state) == target;
        let min_y = world.min_y;
        let max_y = world.min_y + world.height - 1;
        let mut y = origin.1.clamp(min_y + 1, max_y);
        // `findTarget`：往下找到第一格目标方块，`y <= minY + 1` 时放弃。
        // `findTarget`: walk down to the first target block, giving up at `minY + 1`.
        let start = loop {
            if y <= min_y + 1 {
                return false;
            }
            if is_target(world.get_block(origin.0, y, origin.2)) {
                break (origin.0, y, origin.2);
            }
            y -= 1;
        };
        let rx = self.radius.sample(random);
        let ry = self.radius.sample(random);
        let rz = self.radius.sample(random);
        let max = rx.max(ry.max(rz));
        let mut placed = false;
        for pos in manhattan_ordered(start, (rx, ry, rz), rx + ry + rz) {
            if dist_manhattan(pos, start) > max {
                break;
            }
            if is_target(world.get_block(pos.0, pos.1, pos.2)) {
                world.set_block_with_heightmaps(pos.0, pos.1, pos.2, self.state);
                placed = true;
            }
        }
        placed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 深度 0 只给原点；深度 1 是 6 个邻居，顺序 x=-1、(y=-1, y=0 的 z±1, y=1)、x=0…
    /// Depth 0 yields the origin only; depth 1 gives the six neighbours in order.
    #[test]
    fn manhattan_order_matches_the_vanilla_iterator() {
        let order: Vec<Pos> = manhattan_ordered((0, 0, 0), (1, 1, 1), 1).collect();
        assert_eq!(
            order,
            vec![
                (0, 0, 0),
                (-1, 0, 0),
                (0, -1, 0),
                (0, 0, 1),
                (0, 0, -1),
                (0, 1, 0),
                (1, 0, 0),
            ]
        );
        // 每个位置只出现一次，总数是曼哈顿球的体积。
        // Each position appears once; the count is the Manhattan ball's volume.
        let all: Vec<Pos> = manhattan_ordered((5, 5, 5), (3, 3, 3), 3).collect();
        let mut sorted = all.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), all.len());
        assert_eq!(all.len(), 63);
        // y 方向 reach 为 0 时只在 y=0 平面上走。
        // With a zero y reach the walk stays in the y=0 plane.
        assert!(manhattan_ordered((0, 0, 0), (2, 0, 2), 4).all(|(_, y, _)| y == 0));
    }
}
