//! `DeltaFeature`（`delta_feature`）：玄武岩三角洲的岩浆池，带一圈岩浆块边。
//!
//! 官方 `place`：`nextDouble() < 0.9` 时才有边，边宽 `rimX` / `rimZ` 各采样一次
//! `rim_size`，两者都非 0 才真放边；池子大小 `sizeX` / `sizeZ` 各采样一次 `size`。
//! 沿 `withinBoxByManhattanDistance(origin, sizeX, 0, sizeZ)` 走，曼哈顿距离超过
//! `max(sizeX, sizeZ)` 就停。每格「清爽」（`isClear`）时放边，再把偏移 `(rimX, 0, rimZ)`
//! 的那格（同样要清爽）填成 `contents`。写都是 `Feature.setBlock`。
//!
//! `isClear`：本格不是 `contents`、不在 `CANNOT_REPLACE` 里，且六个邻居里只有上面是空气。
//!
//! `DeltaFeature` (`delta_feature`): the lava pools of basalt deltas with a magma rim.
//! A rim exists only when `nextDouble() < 0.9`; `rimX` / `rimZ` each sample `rim_size`
//! and the rim is placed only when both are non-zero. `sizeX` / `sizeZ` each sample
//! `size`. The walk follows `withinBoxByManhattanDistance(origin, sizeX, 0, sizeZ)` and
//! stops past `max(sizeX, sizeZ)`. A clear cell gets the rim, then the cell offset by
//! `(rimX, 0, rimZ)` (also clear) becomes `contents`. Writes use `Feature.setBlock`.
//! `isClear`: not `contents`, not in `CANNOT_REPLACE`, and of the six neighbours only
//! the one above is air.

use serde_json::Value;

use crate::random::WorldgenRandom;

use super::{
    provider::IntProvider,
    replace_blobs::{dist_manhattan, manhattan_ordered},
    state::parse_state,
    world::FeatureWorld,
};

type Pos = (i32, i32, i32);

/// `DeltaFeature.CANNOT_REPLACE`。
const CANNOT_REPLACE: [&str; 7] = [
    "minecraft:bedrock",
    "minecraft:nether_bricks",
    "minecraft:nether_brick_fence",
    "minecraft:nether_brick_stairs",
    "minecraft:nether_wart",
    "minecraft:chest",
    "minecraft:spawner",
];

/// 已解析的 `DeltaFeature`。
///
/// A parsed `DeltaFeature`.
pub struct DeltaFeature {
    contents: u32,
    rim: u32,
    size: IntProvider,
    rim_size: IntProvider,
}

impl DeltaFeature {
    pub fn parse(config: &Value) -> Option<Self> {
        let object = config.as_object()?;
        Some(Self {
            contents: parse_state(object.get("contents")?).ok()?,
            rim: parse_state(object.get("rim")?).ok()?,
            size: IntProvider::parse(object.get("size")?).ok()?,
            rim_size: IntProvider::parse(object.get("rim_size")?).ok()?,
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
        let mut placed = false;
        let spawn_rim = random.next_double() < 0.9;
        let rim_x = if spawn_rim {
            self.rim_size.sample(random)
        } else {
            0
        };
        let rim_z = if spawn_rim {
            self.rim_size.sample(random)
        } else {
            0
        };
        let place_rim = spawn_rim && rim_x != 0 && rim_z != 0;
        let size_x = self.size.sample(random);
        let size_z = self.size.sample(random);
        let max = size_x.max(size_z);
        for pos in manhattan_ordered(origin, (size_x, 0, size_z), size_x + size_z) {
            if dist_manhattan(pos, origin) > max {
                break;
            }
            if !self.is_clear(world, pos) {
                continue;
            }
            if place_rim {
                placed = true;
                world.set_block_with_heightmaps(pos.0, pos.1, pos.2, self.rim);
            }
            let inner = (pos.0 + rim_x, pos.1, pos.2 + rim_z);
            if self.is_clear(world, inner) {
                placed = true;
                world.set_block_with_heightmaps(inner.0, inner.1, inner.2, self.contents);
            }
        }
        placed
    }

    /// `DeltaFeature.isClear`。
    fn is_clear(&self, world: &FeatureWorld<'_>, pos: Pos) -> bool {
        let state = world.get_block(pos.0, pos.1, pos.2);
        let block = mc_bamboo_data::block_of_state(state);
        if mc_bamboo_data::block_id_of_state(state)
            == mc_bamboo_data::block_id_of_state(self.contents)
        {
            return false;
        }
        if block.is_some_and(|block| CANNOT_REPLACE.contains(&block.name)) {
            return false;
        }
        // `Direction.values()`：下、上、北、南、西、东；只有朝上那格是空气才算清爽。
        // `Direction.values()`: down, up, north, south, west, east; clear only when the
        // single air neighbour is the one above.
        for (dx, dy, dz) in [
            (0, -1, 0),
            (0, 1, 0),
            (0, 0, -1),
            (0, 0, 1),
            (-1, 0, 0),
            (1, 0, 0),
        ] {
            let air = world.is_air(pos.0 + dx, pos.1 + dy, pos.2 + dz);
            let up = dy == 1;
            if air != up {
                return false;
            }
        }
        true
    }
}
