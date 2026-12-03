//! 活塞在同一游戏刻里对一个实体的各轴位移限额。
//! Per-axis piston movement allowance for one entity in one game tick.

use mc_bamboo_core::{Axis, Vec3};

use super::{axis_component, with_axis};

/// 已用位移随实体走，只在活塞推动时按世界时间重置。
/// Accumulated displacement follows the entity and resets lazily on a piston push.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct PistonDeltas {
    game_time: i64,
    used: Vec3,
}

impl PistonDeltas {
    /// 随岛时钟平移，保留同一刻已用的位移。 / Translate the charge to the destination island clock.
    pub fn rebase(&mut self, delta: i64) {
        self.game_time = self.game_time.saturating_add(delta);
    }

    /// `Entity.limitPistonMovement`。碰撞解算前就扣限额，撞墙也照扣。
    /// Charge the requested displacement before resolving collisions, even against a wall.
    pub fn limit(&mut self, game_time: i64, movement: Vec3) -> Vec3 {
        if movement.length_sqr() <= 1.0e-7 {
            return movement;
        }
        if self.game_time != game_time {
            self.game_time = game_time;
            self.used = Vec3::default();
        }
        let axis = if movement.x != 0.0 {
            Axis::X
        } else if movement.y != 0.0 {
            Axis::Y
        } else {
            Axis::Z
        };
        let previous = axis_component(self.used, axis);
        let total = (previous + axis_component(movement, axis)).clamp(-0.51, 0.51);
        self.used = with_axis(self.used, axis, total);
        let remaining = total - previous;
        if remaining.abs() <= f64::from(1.0e-5_f32) {
            Vec3::default()
        } else {
            with_axis(Vec3::default(), axis, remaining)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn piston_allowances_are_signed_and_independent_per_axis_and_tick() {
        let mut deltas = PistonDeltas::default();
        let east = Vec3::new(0.51, 0.0, 0.0);
        let up = Vec3::new(0.0, 0.51, 0.0);
        assert_eq!(deltas.limit(1, east), east);
        assert_eq!(deltas.limit(1, east), Vec3::default());
        assert_eq!(deltas.limit(1, up), up);
        assert_eq!(deltas.limit(1, east.scale(-1.0)), east.scale(-1.0));
        assert_eq!(deltas.limit(1, east), east);
        assert_eq!(deltas.limit(2, east), east);
    }

    #[test]
    fn tiny_requests_bypass_the_limit_but_tiny_remainders_are_spent() {
        let mut deltas = PistonDeltas::default();
        let almost = Vec3::new(0.509995, 0.0, 0.0);
        assert_eq!(deltas.limit(0, almost), almost);
        assert_eq!(deltas.limit(0, almost), Vec3::default());
        let tiny = Vec3::new(0.00001, 0.0, 0.0);
        assert_eq!(deltas.limit(0, tiny), tiny);
        assert_eq!(deltas.limit(0, Vec3::new(-0.51, 0.0, 0.0)).x, -0.51);
    }
}
