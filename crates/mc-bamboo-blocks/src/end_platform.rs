//! 末地的出生平台：官方 `EndPlatformFeature.createEndPlatform` 和 `ServerLevel.END_SPAWN_POINT`。
//! 实体穿过主世界 / 下界的末地传送门时（`EndPortalBlock.getPortalDestination`），在末地
//! `END_SPAWN_POINT` 下面一格补一遍平台，原有的方块照 `destroyBlock` 掉落。
//!
//! The end spawn platform: vanilla `EndPlatformFeature.createEndPlatform`
//! and `ServerLevel.END_SPAWN_POINT`. When an entity goes through an end
//! portal outside the end (`EndPortalBlock.getPortalDestination`), the
//! platform is rebuilt one block below `END_SPAWN_POINT`, dropping whatever
//! was in the way as `destroyBlock` does.

use mc_bamboo_core::BlockPos;
use mc_bamboo_data::blocks;

use crate::{World, state::BlockState};

/// `ServerLevel.END_SPAWN_POINT`。
pub const END_SPAWN_POINT: BlockPos = BlockPos::new(100, 50, 0);

/// `Direction.WEST.toYRot()`：进末地时朝西。
///
/// `Direction.WEST.toYRot()`: arrivals in the end face west.
pub const END_SPAWN_YAW: f32 = 90.0;

/// `LevelWriter.destroyBlock(pos, drop, entity)` 的更新上限。
const DESTROY_LIMIT: u32 = 512;

/// `EndPlatformFeature.createEndPlatform(level, origin, dropBlocks)`：以 `origin` 为中心
/// 5 × 5，`origin` 那一层下面一层是黑曜石，`origin` 起往上三层是空气。z 在外、x 在中、
/// y（-1 到 2）在内逐格看：方块不是要的那种（`BlockState.is(Block)`）时，`drop` 为真先
/// `destroyBlock(pos, true, null)`，再 `setBlockAndUpdate` 成要的方块的缺省状态。
///
/// `EndPlatformFeature.createEndPlatform(level, origin, dropBlocks)`: a
/// 5 × 5 square around `origin` with obsidian one layer below `origin` and
/// three layers of air from `origin` up. Cells go z outer, x middle, y
/// (-1 to 2) inner; a cell whose block is not the wanted one
/// (`BlockState.is(Block)`) is first destroyed with drops when `drop` is set,
/// then `setBlockAndUpdate` to the wanted block's default state.
pub fn create_end_platform(world: &mut World, origin: BlockPos, drop: bool) {
    for dz in -2..=2 {
        for dx in -2..=2 {
            for dy in -1..3 {
                let pos = origin.offset(dx, dy, dz);
                let block = if dy == -1 {
                    blocks::OBSIDIAN
                } else {
                    blocks::AIR
                };
                if world.block_state(pos).is(block) {
                    continue;
                }
                if drop {
                    world.destroy_block(pos, true, DESTROY_LIMIT);
                }
                world.set_block_and_update(pos, BlockState(block));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use mc_bamboo_data::blocks;

    use super::*;
    use crate::testing::TestLevel;

    /// 平台下面一层是 5 × 5 的黑曜石、上面三层清空；已经是黑曜石 / 空气的格子不动，
    /// 挡路的方块换掉。改坏确认：把高度范围少算一层时上面第三层的石头还在。
    ///
    /// Obsidian 5 × 5 one layer down and three layers of air above; cells that
    /// already match stay, others are replaced.
    #[test]
    fn the_platform_is_obsidian_under_three_layers_of_air() {
        let mut level = TestLevel::new();
        let origin = BlockPos::new(100, 49, 0);
        level.set(origin.offset(-2, 2, 2), BlockState(blocks::STONE));
        level.set(origin.offset(1, -1, 0), BlockState(blocks::DIRT));
        level.set(origin.offset(0, 0, 0), BlockState(blocks::CAVE_AIR));
        {
            let mut ticks = crate::BlockTicks::new();
            let mut world = World::new(&mut level, &mut ticks);
            create_end_platform(&mut world, origin, true);
        }
        for dz in -2..=2 {
            for dx in -2..=2 {
                assert!(level.get(origin.offset(dx, -1, dz)).is(blocks::OBSIDIAN));
                for dy in 0..3 {
                    assert!(level.get(origin.offset(dx, dy, dz)).is(blocks::AIR));
                }
            }
        }
        assert!(level.get(origin.offset(0, 3, 0)).is_air());
        assert!(level.get(origin.offset(3, -1, 0)).is_air(), "只建 5 × 5");
    }
}
