//! `EndPlatformFeature`（`end_platform`）：末地出生点那块 5×5 黑曜石平台。
//!
//! 官方 `EndPlatformFeature.createEndPlatform(level, origin, false)`：z 外、x 中、
//! y（-1..=2）内三层循环，y = -1 那层是黑曜石，上面三层是空气；格子已经是目标方块时
//! 不动，否则 `setBlockAndUpdate`。地物里 `destroy` 恒为 false，不掉落。
//!
//! `EndPlatformFeature` (`end_platform`): the 5×5 obsidian platform at the end spawn.
//! Vanilla `createEndPlatform(level, origin, false)` loops z outer, x middle, y (-1..=2)
//! inner: obsidian at y = -1 and air above; cells already holding the target block are
//! left alone, others get `setBlockAndUpdate`. The feature never destroys (no drops).

use mc_bamboo_data::{block_by_name, block_id_of_state};

use super::world::FeatureWorld;

type Pos = (i32, i32, i32);

/// 官方 `EndPlatformFeature.place`，恒返回 true。
///
/// Vanilla `EndPlatformFeature.place`; always returns true.
pub fn place(world: &mut FeatureWorld<'_>, origin: Pos) -> bool {
    let obsidian = block_by_name("minecraft:obsidian").map_or(0, |block| block.default_state);
    let air = mc_bamboo_data::blocks::AIR;
    for dz in -2..=2 {
        for dx in -2..=2 {
            for dy in -1..3 {
                let target = if dy == -1 { obsidian } else { air };
                let (x, y, z) = (origin.0 + dx, origin.1 + dy, origin.2 + dz);
                if block_id_of_state(world.get_block(x, y, z)) != block_id_of_state(target) {
                    world.set_block_with_heightmaps(x, y, z, target);
                }
            }
        }
    }
    true
}
