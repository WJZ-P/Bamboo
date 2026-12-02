//! 末地的出生平台：官方 `EndPlatformFeature.createEndPlatform` 和 `ServerLevel.END_SPAWN_POINT`。
//! 实体穿过主世界 / 下界的末地传送门时（`EndPortalBlock.getPortalDestination`），在末地
//! `END_SPAWN_POINT` 下面一格补一遍平台，原有的方块照 `destroyBlock` 掉落。
//!
//! The end spawn platform: vanilla `EndPlatformFeature.createEndPlatform`
//! and `ServerLevel.END_SPAWN_POINT`. When an entity goes through an end
//! portal outside the end (`EndPortalBlock.getPortalDestination`), the
//! platform is rebuilt one block below `END_SPAWN_POINT`, dropping whatever
//! was in the way as `destroyBlock` does.

use mc_bamboo_core::{BlockPos, Vec3, mth};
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

/// 补平台要用的三个世界操作。正式路径是 [`World`]，对拍用一个记下调用的替身。
///
/// The three world operations the platform needs: [`World`] in production,
/// a call recorder in the oracle.
pub trait PlatformLevel {
    /// `getBlockState(pos)`。
    fn platform_state(&self, pos: BlockPos) -> BlockState;
    /// `destroyBlock(pos, true, null)`。
    fn platform_destroy(&mut self, pos: BlockPos);
    /// `setBlockAndUpdate(pos, state)`。
    fn platform_set(&mut self, pos: BlockPos, state: BlockState);
}

impl PlatformLevel for World<'_> {
    fn platform_state(&self, pos: BlockPos) -> BlockState {
        self.block_state(pos)
    }

    fn platform_destroy(&mut self, pos: BlockPos) {
        self.destroy_block(pos, true, DESTROY_LIMIT);
    }

    fn platform_set(&mut self, pos: BlockPos, state: BlockState) {
        self.set_block_and_update(pos, state);
    }
}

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
pub fn create_end_platform(level: &mut impl PlatformLevel, origin: BlockPos, drop: bool) {
    for dz in -2..=2 {
        for dx in -2..=2 {
            for dy in -1..3 {
                let pos = origin.offset(dx, dy, dz);
                let block = if dy == -1 {
                    blocks::OBSIDIAN
                } else {
                    blocks::AIR
                };
                if level.platform_state(pos).is(block) {
                    continue;
                }
                if drop {
                    level.platform_destroy(pos);
                }
                level.platform_set(pos, BlockState(block));
            }
        }
    }
}

/// 进末地的落点（`EndPortalBlock.getPortalDestination`）：`Vec3.atBottomCenterOf(END_SPAWN_POINT)`，
/// 玩家再往下一格（`ServerPlayer` 那一支的 `subtract(0, 1, 0)`）。
///
/// The landing in the end (`EndPortalBlock.getPortalDestination`):
/// `Vec3.atBottomCenterOf(END_SPAWN_POINT)`, one block lower for a player
/// (the `subtract(0, 1, 0)` of the `ServerPlayer` branch).
pub fn end_landing(player: bool) -> Vec3 {
    let drop = if player { 1.0 } else { 0.0 };
    Vec3::new(
        f64::from(END_SPAWN_POINT.x) + 0.5,
        f64::from(END_SPAWN_POINT.y) - drop,
        f64::from(END_SPAWN_POINT.z) + 0.5,
    )
}

/// 进末地到达以后的朝向和速度（`PositionMoveRotation.calculateAbsolute` 加 `setXRot`）：
/// `Relative.DELTA | X_ROT`，yaw 绝对是朝西，俯仰加 0；`DELTA` 里含 `ROTATE_DELTA`，速度按朝向的
/// 变化转过去再加上 0。
///
/// The facing and motion after entering the end
/// (`PositionMoveRotation.calculateAbsolute` plus `setXRot`):
/// `Relative.DELTA | X_ROT` gives an absolute west yaw and the pitch plus 0;
/// `DELTA` includes `ROTATE_DELTA`, so the motion turns with the facing and
/// then has 0 added.
pub fn end_platform_arrival(old_yaw: f32, old_pitch: f32, old_delta: Vec3) -> (f32, f32, Vec3) {
    arrival(old_yaw, old_pitch, old_delta, END_SPAWN_YAW, old_pitch)
}

/// 出末地的非玩家实体到达以后的朝向和速度：`Relative.DELTA | ROTATION`，旧朝向加上世界出生点的
/// 朝向，速度跟着转。
///
/// The facing and motion of a non-player entity after leaving the end:
/// `Relative.DELTA | ROTATION` adds the world spawn's angles to the old
/// facing, and the motion turns with it.
pub fn end_return_arrival(
    old_yaw: f32,
    old_pitch: f32,
    old_delta: Vec3,
    spawn_yaw: f32,
    spawn_pitch: f32,
) -> (f32, f32, Vec3) {
    arrival(
        old_yaw,
        old_pitch,
        old_delta,
        old_yaw + spawn_yaw,
        old_pitch + spawn_pitch,
    )
}

/// `calculateAbsolute` 算好的 yaw 和（还没夹的）俯仰 → 最终的朝向和速度。
fn arrival(
    old_yaw: f32,
    old_pitch: f32,
    old_delta: Vec3,
    yaw: f32,
    pitch: f32,
) -> (f32, f32, Vec3) {
    let pitch = pitch.clamp(-90.0, 90.0);
    // `ROTATE_DELTA`：先绕 x 轴转俯仰的差，再绕 y 轴转 yaw 的差（角度转弧度后取 `float`）。
    // `ROTATE_DELTA`: turn by the pitch difference about x, then the yaw
    // difference about y (degrees to radians, narrowed to `float`).
    let delta = x_rot(old_delta, f64::from(old_pitch - pitch).to_radians() as f32);
    let delta = y_rot(delta, f64::from(old_yaw - yaw).to_radians() as f32);
    // `DELTA_X/Y/Z`：加上 `TeleportTransition` 的速度 0。 / Plus the transition's zero motion.
    let delta = Vec3::new(delta.x + 0.0, delta.y + 0.0, delta.z + 0.0);
    (yaw, (pitch % 360.0).clamp(-90.0, 90.0), delta)
}

/// `Vec3.xRot(radians)`（`Mth` 的查表三角函数）。
fn x_rot(v: Vec3, radians: f32) -> Vec3 {
    let cos = f64::from(mth::cos(f64::from(radians)));
    let sin = f64::from(mth::sin(f64::from(radians)));
    Vec3::new(v.x, v.y * cos + v.z * sin, v.z * cos - v.y * sin)
}

/// `Vec3.yRot(radians)`。
fn y_rot(v: Vec3, radians: f32) -> Vec3 {
    let cos = f64::from(mth::cos(f64::from(radians)));
    let sin = f64::from(mth::sin(f64::from(radians)));
    Vec3::new(v.x * cos + v.z * sin, v.y, v.z * cos - v.x * sin)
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
