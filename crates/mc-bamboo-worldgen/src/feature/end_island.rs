//! `EndIslandFeature`（`end_island`）：外岛区零散的小末地石岛。
//!
//! 官方 `place`：半径 `nextInt(3) + 4`（float），每层把 `x² + z² <= (r+1)²` 的格子写成
//! 末地石（`Feature.setBlock`），然后 `r -= nextInt(2) + 0.5`、往下一层，直到 `r <= 0.5`。
//! 每层 x、z 都从 `floor(-r)` 走到 `ceil(r)`。
//!
//! `EndIslandFeature` (`end_island`): the small end stone islands of the outer end. The
//! radius starts at `nextInt(3) + 4` (a float); each layer writes end stone where
//! `x² + z² <= (r+1)²` (`Feature.setBlock`), then `r -= nextInt(2) + 0.5` and the layer
//! moves down, until `r <= 0.5`. x and z run from `floor(-r)` to `ceil(r)`.

use mc_bamboo_data::blocks;

use crate::random::WorldgenRandom;

use super::world::FeatureWorld;

type Pos = (i32, i32, i32);

/// 官方 `EndIslandFeature.place`，恒返回 true。
///
/// Vanilla `EndIslandFeature.place`; always returns true.
pub fn place(world: &mut FeatureWorld<'_>, random: &WorldgenRandom, origin: Pos) -> bool {
    for_each_block(random, origin, |(x, y, z), state| {
        world.set_block_with_heightmaps(x, y, z, state);
    });
    true
}

/// 按地物放置顺序访问小岛的每一格。
///
/// Visit the cells of the island in feature placement order.
pub fn for_each_block(random: &WorldgenRandom, origin: Pos, mut write: impl FnMut(Pos, u32)) {
    let mut size = random.next_int(3) as f32 + 4.0;
    let mut y = 0;
    while size > 0.5 {
        let low = (-size).floor() as i32;
        let high = size.ceil() as i32;
        for x in low..=high {
            for z in low..=high {
                if (x * x + z * z) as f32 <= (size + 1.0) * (size + 1.0) {
                    write(
                        (origin.0 + x, origin.1 + y, origin.2 + z),
                        blocks::END_STONE,
                    );
                }
            }
        }
        size -= random.next_int(2) as f32 + 0.5;
        y -= 1;
    }
}
