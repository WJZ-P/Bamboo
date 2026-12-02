//! 龙战在运行时放的两种地物：出口门 `EndPodiumFeature`（`end_podium_active` / `end_podium_inactive`）
//! 和折跃门 `EndGatewayFeature`（`end_gateway_delayed`：没有出口、不精确）。
//!
//! 官方直接在 `ServerLevel` 上 `Feature.place`，每一格都是 `Feature.setBlock` =
//! `setBlockAndUpdate`（标志 3，邻居更新和形状更新照常）；激活的出口门换方块之前先
//! `dropPreviousAndSetBlock`：原来不是那种方块就 `destroyBlock(pos, true, null)` 掉落。
//! 写的顺序照 `BlockPos.betweenClosed`（x 最快、z 最慢）。
//!
//! The two features the fight places at run time: the exit podium and the
//! delayed end gateway, written straight into the level with
//! `setBlockAndUpdate` in `betweenClosed` order.

use mc_bamboo_blocks::BlockState;
use mc_bamboo_core::{BlockPos, Direction};
use mc_bamboo_data::blocks;

use super::FightLevel;

/// `PODIUM_RADIUS`。
const PODIUM_RADIUS: i32 = 4;
/// `PODIUM_PILLAR_HEIGHT`。
const PODIUM_PILLAR_HEIGHT: i32 = 4;

/// 墙上火把朝 `facing`（`WallTorchBlock.FACING`）。
fn wall_torch(facing: Direction) -> BlockState {
    BlockState(blocks::WALL_TORCH).with(mc_bamboo_blocks::state::HORIZONTAL_FACING, facing)
}

/// `BlockPos.closerThan(origin, radius)`：整数坐标差的平方和小于半径平方。
fn closer_than(pos: BlockPos, origin: BlockPos, radius: f64) -> bool {
    let (dx, dy, dz) = (
        f64::from(pos.x - origin.x),
        f64::from(pos.y - origin.y),
        f64::from(pos.z - origin.z),
    );
    dx * dx + dy * dy + dz * dz < radius * radius
}

/// `dropPreviousAndSetBlock`：原来不是 `target` 那种方块才先掉落再放。
fn drop_previous_and_set(level: &mut dyn FightLevel, pos: BlockPos, target: BlockState) {
    let current = level.block_state(pos);
    if current.is_some_and(|state| state.is_same_block(target)) {
        return;
    }
    level.destroy_block(pos);
    level.set_block_and_update(pos, target);
}

/// `EndPodiumFeature.place(level, generator, random, origin)`，`active` 是配置的 `active`。
///
/// `EndPodiumFeature.place`.
pub fn place(level: &mut dyn FightLevel, origin: BlockPos, active: bool) {
    let bedrock = BlockState(blocks::BEDROCK);
    let end_stone = BlockState(blocks::END_STONE);
    let air = BlockState(blocks::AIR);
    let portal = BlockState(blocks::END_PORTAL);
    for z in origin.z - PODIUM_RADIUS..=origin.z + PODIUM_RADIUS {
        for y in origin.y - 1..=origin.y + 32 {
            for x in origin.x - PODIUM_RADIUS..=origin.x + PODIUM_RADIUS {
                let pos = BlockPos::new(x, y, z);
                let near = closer_than(pos, origin, 2.5);
                if !near && !closer_than(pos, origin, 3.5) {
                    continue;
                }
                if y < origin.y {
                    if near {
                        level.set_block_and_update(pos, bedrock);
                    } else if active {
                        drop_previous_and_set(level, pos, end_stone);
                    } else {
                        level.set_block_and_update(pos, end_stone);
                    }
                } else if y > origin.y {
                    if active {
                        drop_previous_and_set(level, pos, air);
                    } else {
                        level.set_block_and_update(pos, air);
                    }
                } else if !near {
                    level.set_block_and_update(pos, bedrock);
                } else if active {
                    drop_previous_and_set(level, pos, portal);
                } else {
                    level.set_block_and_update(pos, air);
                }
            }
        }
    }
    for dy in 0..PODIUM_PILLAR_HEIGHT {
        level.set_block_and_update(origin.offset(0, dy, 0), bedrock);
    }
    let torch_center = origin.offset(0, 2, 0);
    for facing in Direction::HORIZONTAL {
        level.set_block_and_update(torch_center.relative(facing), wall_torch(facing));
    }
}

/// `EndGatewayFeature.place`（`end_gateway_delayed`：没有出口）：`origin ± (1, 2, 1)` 逐格，中心是
/// 折跃门，同一层其余清空，上下两端正中基岩，四个角柱和上下两端其余清空，十字的侧面基岩。
///
/// `EndGatewayFeature.place` for `end_gateway_delayed` (no exit).
pub fn place_gateway(level: &mut dyn FightLevel, origin: BlockPos) {
    let gateway = BlockState(blocks::END_GATEWAY);
    let bedrock = BlockState(blocks::BEDROCK);
    let air = BlockState(blocks::AIR);
    for dz in -1..=1 {
        for dy in -2..=2 {
            for dx in -1..=1 {
                let pos = origin.offset(dx, dy, dz);
                let (same_x, same_y, same_z) = (dx == 0, dy == 0, dz == 0);
                let edge_y = dy.abs() == 2;
                let state = if same_x && same_y && same_z {
                    gateway
                } else if same_y {
                    air
                } else if edge_y && same_x && same_z {
                    bedrock
                } else if (!same_x && !same_z) || edge_y {
                    air
                } else {
                    bedrock
                };
                level.set_block_and_update(pos, state);
            }
        }
    }
}
