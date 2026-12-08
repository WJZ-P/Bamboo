//! `PowderSnowBlock.entityInside` 服务端那一支的雪花粒子。
//!
//! 实体在细雪里（活体还要脚下那一格也是细雪）、`getKnownMovement()` 水平上动了，就取世界随机源
//! `nextBoolean()`；为真再取两次 `Mth.randomBetween(random, -1, 1)`，发一个
//! `sendParticles(SNOWFLAKE, getX(), pos.getY() + 1, getZ(), 1, 0, 0, 0, x速度, 0.05, z速度,
//! ALTERNATIVE)`。生物和玩家各走各的路径，随机数和粒子都由这里算。非活体（掉落物、矿车、船……）
//! 官方也走这一支，Bamboo 的通用实体路径还没接上（见 `physics.rs` 的 `block_inside`）。
//!
//! The snowflakes of the server branch of `PowderSnowBlock.entityInside`. An entity in powder
//! snow (a living one only when its feet cell is powder snow too) whose `getKnownMovement()`
//! moves horizontally draws `nextBoolean()` from the level random; when true it draws two
//! `Mth.randomBetween(random, -1, 1)` and sends one
//! `sendParticles(SNOWFLAKE, getX(), pos.getY() + 1, getZ(), 1, 0, 0, 0, x speed, 0.05, z speed,
//! ALTERNATIVE)`. Mobs and players take their own paths; the draws and the particle are
//! worked out here. Non-living entities (items, minecarts, boats...) take this branch in
//! vanilla too; Bamboo's generic entity path does not yet (see `block_inside` in
//! `physics.rs`).

use mc_bamboo_core::{BlockPos, Vec3};

/// `yMaxSpeed`：`0.05000000074505806`（`0.05F` 转成 `double`），包里再转回 `float`。
///
/// `yMaxSpeed`: `0.05000000074505806` (`0.05F` widened), narrowed back to `float` in the packet.
pub const SNOWFLAKE_Y_SPEED: f32 = 0.05;

/// 一个雪花粒子包：位置和水平两轴的速度。
///
/// One snowflake particle packet: its position and the two horizontal speeds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Snowflake {
    /// `(getX(), pos.getY() + 1, getZ())`。
    pub position: Vec3,
    /// `Mth.randomBetween(random, -1, 1) * 0.083333336F`，先取。
    /// Drawn first.
    pub x_speed: f32,
    /// `Mth.randomBetween(random, -1, 1) * 0.083333336F`，后取。
    /// Drawn second.
    pub z_speed: f32,
}

/// 取数并算出雪花：`known` 是 `getKnownMovement()`，`x` / `z` 是实体此刻的 `getX()` /
/// `getZ()`，`pos` 是细雪那一格。水平没动时一个数都不取；`nextBoolean()` 为假时只取这一个。
///
/// Draw and work out the snowflake: `known` is `getKnownMovement()`, `x` / `z` the entity's
/// `getX()` / `getZ()` right now, `pos` the powder snow cell. Nothing is drawn without
/// horizontal movement; only the boolean is drawn when it comes out false.
pub fn snowflake(
    known: Vec3,
    (x, z): (f64, f64),
    pos: BlockPos,
    next_boolean: impl FnOnce() -> bool,
    mut next_float: impl FnMut() -> f32,
) -> Option<Snowflake> {
    if known.x == 0.0 && known.z == 0.0 {
        return None;
    }
    if !next_boolean() {
        return None;
    }
    // `Mth.randomBetween(random, -1, 1)` = `nextFloat() * (1 - -1) + -1`，全是 `float`。
    // `Mth.randomBetween(random, -1, 1)` = `nextFloat() * (1 - -1) + -1`, all in `float`.
    let mut speed = || (next_float() * 2.0 + -1.0) * 0.083_333_336_f32;
    let x_speed = speed();
    let z_speed = speed();
    Some(Snowflake {
        position: Vec3::new(x, f64::from(pos.y + 1), z),
        x_speed,
        z_speed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 不动时不取数；`nextBoolean()` 为假时只取这一个；为真时 x 先 z 后，按 `float` 算。
    ///
    /// No draw without movement; only the boolean when it is false; when true x before z,
    /// in `float` arithmetic.
    #[test]
    fn snowflakes_draw_only_while_moving_and_in_float() {
        let pos = BlockPos::new(3, 64, -2);
        let mut drawn = 0;
        assert_eq!(
            snowflake(
                Vec3::new(0.0, -0.5, 0.0),
                (3.5, -1.5),
                pos,
                || {
                    drawn += 1;
                    true
                },
                || 0.5,
            ),
            None
        );
        assert_eq!(drawn, 0);
        let mut floats = 0;
        assert_eq!(
            snowflake(
                Vec3::new(0.1, 0.0, 0.0),
                (3.5, -1.5),
                pos,
                || false,
                || {
                    floats += 1;
                    0.5
                },
            ),
            None
        );
        assert_eq!(floats, 0);
        let mut values = [0.25_f32, 1.0].into_iter();
        let flake = snowflake(
            Vec3::new(0.0, 0.0, -0.2),
            (3.5, -1.5),
            pos,
            || true,
            || values.next().unwrap(),
        )
        .unwrap();
        assert_eq!(flake.position, Vec3::new(3.5, 65.0, -1.5));
        assert_eq!(flake.x_speed, (0.25_f32 * 2.0 - 1.0) * 0.083_333_336);
        assert_eq!(flake.z_speed, 0.083_333_336);
    }
}
