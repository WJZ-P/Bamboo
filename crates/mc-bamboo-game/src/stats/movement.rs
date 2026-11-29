//! 官方 `ServerPlayer.checkMovementStatistics` / `checkRidingStatistics`：按这一步的位移
//! 记哪一项「走了多少厘米」。纯函数，调用方按官方的条件取状态。
//!
//! Official `ServerPlayer.checkMovementStatistics` / `checkRidingStatistics`: which
//! "one centimetre" stat a step counts toward and by how much. Pure functions; the caller
//! reads the states the way official does.

use mc_bamboo_blocks::entity::{KindPublic, mob::MobType};
use mc_bamboo_data::registries::custom_stat;

/// `checkMovementStatistics` 分支用到的玩家状态，字段顺序就是官方判断的顺序。
///
/// The player states `checkMovementStatistics` branches on, in official's order.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct MoveState {
    /// `isSwimming()`。
    pub(crate) swimming: bool,
    /// `isEyeInFluid(FluidTags.WATER)`。
    pub(crate) eye_in_water: bool,
    /// `isInWater()`。
    pub(crate) in_water: bool,
    /// `onClimbable()`。
    pub(crate) on_climbable: bool,
    /// `onGround()`。
    pub(crate) on_ground: bool,
    /// `isSprinting()`。
    pub(crate) sprinting: bool,
    /// `isCrouching()`。
    pub(crate) crouching: bool,
    /// `isFallFlying()`。
    pub(crate) fall_flying: bool,
}

/// 官方 `Math.round((float) Math.sqrt(...) * 100.0F)`；Java 的 `round(float)` 是
/// `floor(x + 0.5)`。
///
/// Official `Math.round((float) Math.sqrt(...) * 100.0F)`; Java `round(float)` is
/// `floor(x + 0.5)`.
fn centimeters(dx: f64, dy: f64, dz: f64) -> i32 {
    let distance = (dx * dx + dy * dy + dz * dz).sqrt() as f32 * 100.0;
    (distance + 0.5).floor() as i32
}

/// 官方 `didNotMove`：三个分量都恰好是 0。
///
/// Official `didNotMove`: all three components are exactly 0.
fn did_not_move(dx: f64, dy: f64, dz: f64) -> bool {
    dx == 0.0 && dy == 0.0 && dz == 0.0
}

/// 官方 `ServerPlayer.checkMovementStatistics(dx, dy, dz)` 在玩家没骑东西时记的那一项：
/// `(custom_stat ID, 厘米数)`，这一步不记统计时是 `None`。爬梯子和滑翔两支没有
/// 「大于 0」的门槛，位移很小时会记一个 0，照样进映射。
///
/// The one stat official `ServerPlayer.checkMovementStatistics(dx, dy, dz)` awards for a
/// player who is not riding: `(custom_stat id, centimetres)`, or `None` when the step
/// awards nothing. The climbing and gliding branches have no "greater than 0" gate, so a
/// tiny step awards 0 and still enters the map.
pub(crate) fn on_foot(dx: f64, dy: f64, dz: f64, state: MoveState) -> Option<(i32, i32)> {
    if did_not_move(dx, dy, dz) {
        return None;
    }
    let positive = |stat: i32, distance: i32| (distance > 0).then_some((stat, distance));
    if state.swimming {
        positive(custom_stat::SWIM_ONE_CM, centimeters(dx, dy, dz))
    } else if state.eye_in_water {
        positive(
            custom_stat::WALK_UNDER_WATER_ONE_CM,
            centimeters(dx, dy, dz),
        )
    } else if state.in_water {
        positive(custom_stat::WALK_ON_WATER_ONE_CM, centimeters(dx, 0.0, dz))
    } else if state.on_climbable {
        // `(int) Math.round(dy * 100.0)`：`round(double)` 是 `floor(x + 0.5)` 取 long。
        // `(int) Math.round(dy * 100.0)`: `round(double)` is `floor(x + 0.5)` as a long.
        (dy > 0.0).then(|| {
            (
                custom_stat::CLIMB_ONE_CM,
                (dy * 100.0 + 0.5).floor() as i64 as i32,
            )
        })
    } else if state.on_ground {
        let stat = if state.sprinting {
            custom_stat::SPRINT_ONE_CM
        } else if state.crouching {
            custom_stat::CROUCH_ONE_CM
        } else {
            custom_stat::WALK_ONE_CM
        };
        positive(stat, centimeters(dx, 0.0, dz))
    } else if state.fall_flying {
        Some((custom_stat::AVIATE_ONE_CM, centimeters(dx, dy, dz)))
    } else {
        let horizontal = centimeters(dx, 0.0, dz);
        (horizontal > 25).then_some((custom_stat::FLY_ONE_CM, horizontal))
    }
}

/// 官方 `checkRidingStatistics` 里按载具类型选的统计：矿车、船、猪、`AbstractHorse`
/// 一族（马、驴、骡、羊驼、骆驼和两种亡灵马）、炽足兽、快乐恶魂、鹦鹉螺。别的载具不记。
/// Bamboo 还没有炽足兽，`STRIDER_ONE_CM` 那一支等它建模后再接。
///
/// The stat official `checkRidingStatistics` picks by vehicle type: minecarts, boats,
/// pigs, the `AbstractHorse` family (horses, donkeys, mules, llamas, camels and both
/// undead horses), striders, happy ghasts and nautiluses. Other vehicles award nothing.
/// Bamboo has no strider yet, so the `STRIDER_ONE_CM` branch waits for that mob.
pub(crate) fn vehicle_stat(vehicle: &KindPublic) -> Option<i32> {
    match vehicle {
        KindPublic::Minecart(_) => Some(custom_stat::MINECART_ONE_CM),
        KindPublic::Boat(_) => Some(custom_stat::BOAT_ONE_CM),
        KindPublic::Mob(mob) => match mob.mob_type {
            MobType::Pig => Some(custom_stat::PIG_ONE_CM),
            MobType::HappyGhast => Some(custom_stat::HAPPY_GHAST_ONE_CM),
            kind if kind.is_equine() => Some(custom_stat::HORSE_ONE_CM),
            kind if mc_bamboo_blocks::entity::mob::nautilus::is_nautilus(kind) => {
                Some(custom_stat::NAUTILUS_ONE_CM)
            }
            _ => None,
        },
        _ => None,
    }
}

/// 官方 `checkRidingStatistics` 的厘米数：三个分量的距离，没动时不记。
///
/// The centimetres of official `checkRidingStatistics`: the full three-axis distance,
/// nothing when the player did not move.
pub(crate) fn riding_centimeters(dx: f64, dy: f64, dz: f64) -> Option<i32> {
    (!did_not_move(dx, dy, dz)).then(|| centimeters(dx, dy, dz))
}

#[cfg(test)]
mod tests {
    use super::*;

    const GROUND: MoveState = MoveState {
        swimming: false,
        eye_in_water: false,
        in_water: false,
        on_climbable: false,
        on_ground: true,
        sprinting: false,
        crouching: false,
        fall_flying: false,
    };
    const AIR: MoveState = MoveState {
        on_ground: false,
        ..GROUND
    };

    #[test]
    fn a_step_of_exactly_zero_awards_nothing() {
        assert_eq!(on_foot(0.0, 0.0, 0.0, GROUND), None);
        assert_eq!(riding_centimeters(0.0, 0.0, 0.0), None);
    }

    #[test]
    fn ground_steps_pick_sprint_before_crouch_before_walk() {
        let walk = on_foot(0.3, 0.2, 0.4, GROUND);
        assert_eq!(walk, Some((custom_stat::WALK_ONE_CM, 50)));
        let crouch = MoveState {
            crouching: true,
            ..GROUND
        };
        assert_eq!(
            on_foot(0.3, 0.0, 0.4, crouch),
            Some((custom_stat::CROUCH_ONE_CM, 50))
        );
        let both = MoveState {
            sprinting: true,
            ..crouch
        };
        assert_eq!(
            on_foot(0.3, 0.0, 0.4, both),
            Some((custom_stat::SPRINT_ONE_CM, 50))
        );
        // 水平位移四舍五入到 0 厘米时不记。
        // A horizontal step that rounds to 0 cm awards nothing.
        assert_eq!(on_foot(0.004, 1.0, 0.0, GROUND), None);
    }

    #[test]
    fn water_branches_come_first_in_official_order() {
        let swim = MoveState {
            swimming: true,
            eye_in_water: true,
            in_water: true,
            ..AIR
        };
        assert_eq!(
            on_foot(0.0, 1.0, 0.0, swim),
            Some((custom_stat::SWIM_ONE_CM, 100))
        );
        let under = MoveState {
            swimming: false,
            ..swim
        };
        assert_eq!(
            on_foot(0.0, 1.0, 0.0, under),
            Some((custom_stat::WALK_UNDER_WATER_ONE_CM, 100))
        );
        let surface = MoveState {
            eye_in_water: false,
            on_ground: true,
            ..under
        };
        assert_eq!(
            on_foot(0.6, 1.0, 0.8, surface),
            Some((custom_stat::WALK_ON_WATER_ONE_CM, 100))
        );
        assert_eq!(on_foot(0.0, 1.0, 0.0, surface), None);
    }

    #[test]
    fn climbing_counts_only_upward_steps_and_may_award_zero() {
        let ladder = MoveState {
            on_climbable: true,
            ..GROUND
        };
        assert_eq!(
            on_foot(0.0, 0.118, 0.0, ladder),
            Some((custom_stat::CLIMB_ONE_CM, 12))
        );
        assert_eq!(
            on_foot(0.0, 0.001, 0.0, ladder),
            Some((custom_stat::CLIMB_ONE_CM, 0))
        );
        assert_eq!(on_foot(0.5, -0.1, 0.0, ladder), None);
    }

    #[test]
    fn gliding_has_no_gate_and_plain_air_needs_more_than_25_centimetres() {
        let glide = MoveState {
            fall_flying: true,
            ..AIR
        };
        assert_eq!(
            on_foot(0.001, 0.0, 0.0, glide),
            Some((custom_stat::AVIATE_ONE_CM, 0))
        );
        assert_eq!(
            on_foot(3.0, 0.0, 4.0, glide),
            Some((custom_stat::AVIATE_ONE_CM, 500))
        );
        assert_eq!(on_foot(0.25, 9.0, 0.0, AIR), None);
        assert_eq!(
            on_foot(0.26, 9.0, 0.0, AIR),
            Some((custom_stat::FLY_ONE_CM, 26))
        );
    }

    #[test]
    fn riding_uses_the_three_axis_distance() {
        assert_eq!(riding_centimeters(1.0, 2.0, 2.0), Some(300));
        assert_eq!(riding_centimeters(0.001, 0.0, 0.0), Some(0));
    }
}
