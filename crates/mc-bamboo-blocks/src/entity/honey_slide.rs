//! `HoneyBlock.entityInside`：贴着蜂蜜块侧面往下掉的实体减速下滑。生物、通用实体和玩家三条路共用
//! 这里的判定（`isSlidingDown`）和滑落速度（`doSlideMovement`）；清摔落距离、`maybeDoSlideEffects`
//! 的随机数、滑落声和实体事件 53 由各条路自己做（见 [`super::ctx::Command::HoneySlideEffects`]）。
//!
//! `HoneyBlock.entityInside`: an entity dropping down the side of a honey block slides slowly.
//! Mobs, plain entities and players share the test (`isSlidingDown`) and the slide velocity
//! (`doSlideMovement`) here; each path resets the fall distance and does
//! `maybeDoSlideEffects`' random rolls, slide sound and entity event 53 itself (see
//! [`super::ctx::Command::HoneySlideEffects`]).

use mc_bamboo_core::{BlockPos, Vec3};

/// `isSlidingDown` 里离方块中心的水平距离的基数（加上半个碰撞盒宽）。
/// The base of the horizontal distance from the block centre in `isSlidingDown` (plus half the
/// box width).
const EDGE: f64 = 0.4375;
const EPSILON: f64 = 1.0e-7;

/// `0.98F` 放宽成 `double`，`getOldDeltaY` / `getNewDeltaY` 都用它。
/// `0.98F` widened to `double`, as `getOldDeltaY` / `getNewDeltaY` use it.
fn drag() -> f64 {
    f64::from(0.98_f32)
}

/// `HoneyBlock.getOldDeltaY`：从这一刻的竖直速度倒推上一刻的。
/// `HoneyBlock.getOldDeltaY`: the previous tick's vertical speed worked back from this one.
fn old_delta_y(dy: f64) -> f64 {
    dy / drag() + 0.08
}

/// `HoneyBlock.getNewDeltaY`。
fn new_delta_y(dy: f64) -> f64 {
    (dy - 0.08) * drag()
}

/// `isSlidingDown` 的位置部分：脚低于方块顶 1/16，水平上贴着某个侧面（`width` 是
/// `getBbWidth()`）。
///
/// The position half of `isSlidingDown`: the feet below 15/16 of the block, flush against a
/// side horizontally (`width` is `getBbWidth()`).
pub fn against_side(pos: BlockPos, at: Vec3, width: f32) -> bool {
    if at.y > f64::from(pos.y) + 0.9375 - EPSILON {
        return false;
    }
    let reach = EDGE + f64::from(width / 2.0);
    (f64::from(pos.x) + 0.5 - at.x).abs() + EPSILON > reach
        || (f64::from(pos.z) + 0.5 - at.z).abs() + EPSILON > reach
}

/// `isSlidingDown` 里和方块无关的部分：不着地，`getOldDeltaY(dy) < -0.08`。不成立时不用看格子。
///
/// The part of `isSlidingDown` that does not depend on the block: off the ground and
/// `getOldDeltaY(dy) < -0.08`. When it fails no cell needs to be read.
pub fn falls_fast_enough(on_ground: bool, dy: f64) -> bool {
    !on_ground && old_delta_y(dy) < -0.08
}

/// `HoneyBlock.isSlidingDown`：不着地、贴着侧面，`getOldDeltaY(dy) < -0.08`。
///
/// `HoneyBlock.isSlidingDown`: off the ground, against a side, `getOldDeltaY(dy) < -0.08`.
pub fn is_sliding_down(pos: BlockPos, on_ground: bool, at: Vec3, dy: f64, width: f32) -> bool {
    falls_fast_enough(on_ground, dy) && against_side(pos, at, width)
}

/// `HoneyBlock.doSlideMovement` 的速度：倒推的上一刻竖直速度快过 -0.13 时水平速度按同一比例压下来，
/// 竖直速度一律换成 `getNewDeltaY(-0.05)`。之后的 `resetFallDistance` 由调用方做。
///
/// The velocity from `HoneyBlock.doSlideMovement`: when the worked-back vertical speed is
/// faster than -0.13 the horizontal speed shrinks by the same ratio; the vertical speed always
/// becomes `getNewDeltaY(-0.05)`. The caller does the following `resetFallDistance`.
pub fn slide_delta(delta: Vec3) -> Vec3 {
    let old = old_delta_y(delta.y);
    let dy = new_delta_y(-0.05);
    if old < -0.13 {
        let factor = -0.05 / old;
        Vec3::new(delta.x * factor, dy, delta.z * factor)
    } else {
        Vec3::new(delta.x, dy, delta.z)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HONEY: BlockPos = BlockPos::new(0, 64, 0);

    #[test]
    fn only_an_airborne_entity_flush_with_a_side_and_falling_fast_enough_slides() {
        // 盔甲架宽 0.5：中心离方块中心 0.6875 时正好贴着侧面。
        // An armor stand is 0.5 wide: 0.6875 from the block centre is flush with a side.
        let flush = Vec3::new(1.1875, 64.5, 0.5);
        assert!(is_sliding_down(HONEY, false, flush, -0.2, 0.5));
        assert!(!is_sliding_down(HONEY, true, flush, -0.2, 0.5));
        // `getOldDeltaY(-0.1274)` 是 -0.05：滑过一次以后同一刻的下一格不再滑。
        // `getOldDeltaY(-0.1274)` is -0.05: after one slide the next cell in the tick does not.
        assert!(!is_sliding_down(
            HONEY,
            false,
            flush,
            new_delta_y(-0.05),
            0.5
        ));
        // 脚高过方块顶 1/16（站在顶上）、或者离侧面还差一点，都不算。
        // Feet above 15/16 of the block (on top of it) or not yet at the side do not count.
        assert!(!is_sliding_down(
            HONEY,
            false,
            Vec3::new(1.1875, 64.95, 0.5),
            -0.2,
            0.5
        ));
        assert!(!is_sliding_down(
            HONEY,
            false,
            Vec3::new(1.1, 64.5, 0.5),
            -0.2,
            0.5
        ));
        assert!(is_sliding_down(
            HONEY,
            false,
            Vec3::new(0.5, 64.5, -0.1875),
            -0.2,
            0.5
        ));
    }

    #[test]
    fn a_fast_fall_shrinks_the_horizontal_speed_with_the_vertical_one() {
        let slow = slide_delta(Vec3::new(0.1, -0.2, 0.02));
        assert_eq!((slow.x, slow.z), (0.1, 0.02));
        assert_eq!(slow.y, (-0.05 - 0.08) * f64::from(0.98_f32));
        let fast = slide_delta(Vec3::new(0.1, -0.5, 0.02));
        let factor = -0.05 / (-0.5 / f64::from(0.98_f32) + 0.08);
        assert_eq!((fast.x, fast.z), (0.1 * factor, 0.02 * factor));
        assert_eq!(fast.y, slow.y);
    }
}
