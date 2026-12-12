//! 玩家和生物共用的挥手动画间隔。
//! Swing animation timing shared by players and mobs.

use mc_bamboo_data::registries::mob_effect;

use super::effects::EffectMap;

/// 只在尝试挥手时按活体自己的刻数计算间隔，暂停和跨岛都不需要校时。
/// Measure elapsed living ticks on demand, independent of pauses and island clocks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SwingState {
    started: i32,
    half_duration: i32,
}

impl SwingState {
    /// 同刻可以重新开始。之后到旧动画的一半为止，换手、换动作也不能打断。
    /// A same-tick restart is allowed. Changing hand or animation cannot interrupt
    /// the first half of the previous swing after that.
    pub fn start_if_able(&mut self, tick: i32, duration: i32, effects: &EffectMap) -> bool {
        let elapsed = tick.wrapping_sub(self.started);
        if elapsed > 0 && elapsed <= self.half_duration {
            return false;
        }
        let modified = if let Some(speed) = effects.dig_speed_amplifier() {
            duration.wrapping_sub(1 + speed)
        } else if let Some(fatigue) = effects.amplifier(mob_effect::MINING_FATIGUE) {
            duration.wrapping_add((1 + fatigue) * 2)
        } else {
            duration
        };
        self.started = tick;
        self.half_duration = modified / 2;
        true
    }
}
