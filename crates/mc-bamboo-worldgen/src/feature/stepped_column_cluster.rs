//! `SteppedColumnClusterFeature`（`stepped_column_cluster`）：玄武岩三角洲的玄武岩柱群。
//!
//! 官方 `place`：`origin` 先要 `canPlaceAt`（本格可替换，下面不是空气也不在
//! `cannot_place_on` 里）；`height` 采样一次，`reach = min(height, cluster_reach)`，
//! 柱数 `column_count`。用 `BlockPos.randomBetweenClosed` 在 `origin ± reach`（y 不变）里
//! **惰性地**取柱心（每取一个都消费 x、y、z 三次 `nextInt`，y 的范围是 1 也照取），
//! 每根柱高 `height - 曼哈顿距离`，非负才放，柱宽 `column_reach` 在放这根柱时才采样。
//!
//! `placeColumn` 在柱心 `± column_reach` 的方形里逐格：能替换就往下找落脚面
//! （`findSurface`），否则往上找空气（`findAir`），步数都以到柱心的曼哈顿距离为限；
//! 再从那里往上能替换就放、`continue_through` 就穿过，最多 `高度 - 距离/2 + 1` 格。
//!
//! `SteppedColumnClusterFeature` (`stepped_column_cluster`): the basalt column clusters of
//! basalt deltas. The origin must pass `canPlaceAt` (replaceable, with a non-air block
//! not in `cannot_place_on` below); `height` is sampled once, `reach = min(height,
//! cluster_reach)` and `column_count` columns are taken **lazily** from
//! `BlockPos.randomBetweenClosed` over `origin ± reach` at the origin's y (every pick
//! draws x, y, z, including a `nextInt(1)` for y). A column gets `height - Manhattan
//! distance` when non-negative, and its `column_reach` is sampled when it is placed.
//! `placeColumn` walks the `± column_reach` square: replaceable cells search down for
//! a surface, others search up for air, both bounded by the distance to the column
//! centre, then stack blocks upward while replaceable (or pass through
//! `continue_through`), at most `height - distance/2 + 1` times.

use serde_json::Value;

use crate::random::WorldgenRandom;

use super::{
    block_predicate::{BlockPredicate, parse_blocks},
    provider::IntProvider,
    replace_blobs::dist_manhattan,
    state_provider::StateProvider,
    world::FeatureWorld,
};

type Pos = (i32, i32, i32);

/// 已解析的 `SteppedColumnClusterFeature`。
///
/// A parsed `SteppedColumnClusterFeature`.
pub struct SteppedColumnClusterFeature {
    block: StateProvider,
    continue_through: BlockPredicate,
    can_replace: BlockPredicate,
    cannot_place_on: Vec<i32>,
    cluster_reach: IntProvider,
    column_count: IntProvider,
    column_reach: IntProvider,
    height: IntProvider,
}

impl SteppedColumnClusterFeature {
    pub fn parse<'a>(
        config: &'a Value,
        lookup: &dyn Fn(&str) -> Option<&'a Value>,
    ) -> Option<Self> {
        let object = config.as_object()?;
        let block = StateProvider::parse_with(object.get("block")?, lookup)?;
        let continue_through = BlockPredicate::parse(object.get("continue_through")?);
        let can_replace = BlockPredicate::parse(object.get("can_replace")?);
        if !block.supported() || !continue_through.is_supported() || !can_replace.is_supported() {
            return None;
        }
        Some(Self {
            block,
            continue_through,
            can_replace,
            cannot_place_on: parse_blocks(object.get("cannot_place_on"))?,
            cluster_reach: IntProvider::parse(object.get("cluster_reach")?).ok()?,
            column_count: IntProvider::parse(object.get("column_count")?).ok()?,
            column_reach: IntProvider::parse(object.get("column_reach")?).ok()?,
            height: IntProvider::parse(object.get("height")?).ok()?,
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
        if !self.can_place_at(world, origin) {
            return false;
        }
        let height = self.height.sample(random);
        let reach = height.min(self.cluster_reach.sample(random));
        let count = self.column_count.sample(random);
        let width = 2 * reach + 1;
        let mut placed = false;
        for _ in 0..count.max(0) {
            // `randomBetweenClosed` 的下一个：x、y、z 各一次 `nextInt`。
            // The next `randomBetweenClosed` pick: one `nextInt` each for x, y, z.
            let x = origin.0 - reach + random.next_int(width);
            let y = origin.1 + random.next_int(1);
            let z = origin.2 - reach + random.next_int(width);
            let pos = (x, y, z);
            let column_height = height - dist_manhattan(pos, origin);
            if column_height >= 0 {
                let column_reach = self.column_reach.sample(random);
                placed |= self.place_column(world, random, pos, column_height, column_reach);
            }
        }
        placed
    }

    /// `placeColumn`。
    fn place_column(
        &self,
        world: &mut FeatureWorld<'_>,
        random: &WorldgenRandom,
        origin: Pos,
        height: i32,
        reach: i32,
    ) -> bool {
        let mut placed = false;
        // `betweenClosed`：x 最快，其次 y（只有一层），z 最慢。
        // `betweenClosed`: x fastest, then y (a single layer), z slowest.
        for z in origin.2 - reach..=origin.2 + reach {
            for x in origin.0 - reach..=origin.0 + reach {
                let pos = (x, origin.1, z);
                let distance = dist_manhattan(pos, origin);
                let surface = if self.can_replace.test(world, pos) {
                    self.find_surface(world, pos, distance)
                } else {
                    self.find_air(world, pos, distance)
                };
                let Some(mut cursor) = surface else {
                    continue;
                };
                let mut remaining = height - distance / 2;
                while remaining >= 0 {
                    if self.can_replace.test(world, cursor) {
                        if let Some(state) = self.block.get_optional_state(world, random, cursor) {
                            world.set_block_with_heightmaps(cursor.0, cursor.1, cursor.2, state);
                        }
                        cursor.1 += 1;
                        placed = true;
                    } else if self.continue_through.test(world, cursor) {
                        cursor.1 += 1;
                    } else {
                        break;
                    }
                    remaining -= 1;
                }
            }
        }
        placed
    }

    /// `findSurface`：往下走，第一格 `canPlaceAt` 就是落脚面。
    fn find_surface(&self, world: &FeatureWorld<'_>, mut pos: Pos, mut steps: i32) -> Option<Pos> {
        while pos.1 > world.min_y + 1 && steps > 0 {
            steps -= 1;
            if self.can_place_at(world, pos) {
                return Some(pos);
            }
            pos.1 -= 1;
        }
        None
    }

    /// `canPlaceAt`：本格可替换，下面那格不是空气也不在 `cannot_place_on` 里。
    fn can_place_at(&self, world: &FeatureWorld<'_>, pos: Pos) -> bool {
        if !self.can_replace.test(world, pos) {
            return false;
        }
        let below = world.get_block(pos.0, pos.1 - 1, pos.2);
        !is_air(below) && !self.in_cannot_place_on(below)
    }

    /// `findAir`：往上走，碰到 `cannot_place_on` 放弃，碰到空气就是它。
    fn find_air(&self, world: &FeatureWorld<'_>, mut pos: Pos, mut steps: i32) -> Option<Pos> {
        let max_y = world.min_y + world.height - 1;
        while pos.1 <= max_y && steps > 0 {
            steps -= 1;
            let state = world.get_block(pos.0, pos.1, pos.2);
            if self.in_cannot_place_on(state) {
                return None;
            }
            if is_air(state) {
                return Some(pos);
            }
            pos.1 += 1;
        }
        None
    }

    fn in_cannot_place_on(&self, state: u32) -> bool {
        let id = mc_bamboo_data::block_id_of_state(state).map_or(-1, |id| id as i32);
        self.cannot_place_on.contains(&id)
    }
}

/// `BlockState.isAir()`。
fn is_air(state: u32) -> bool {
    mc_bamboo_data::state_facts(state) & mc_bamboo_data::facts::AIR != 0
}
