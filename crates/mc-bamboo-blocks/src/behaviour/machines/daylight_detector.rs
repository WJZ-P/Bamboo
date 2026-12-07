//! `DaylightDetectorBlock`。
//!
//! `getEffectiveSkyBrightness` 已经按官方 `Level.updateSkyBrightness` 减掉了这一刻的
//! `getSkyDarken()`，所以信号强度随昼夜和天气变化；反转时是 15 减它，不反转时再乘太阳角度
//! （`SUN_ANGLE`）的余弦，早晚变弱、夜里是 0。
//! 只看天空光，火把照不亮它。官方每秒重新算一次，那是方块实体的计时，这里只在右键时算。

use mc_bamboo_core::BlockPos;

use crate::{
    behaviour::Behaviour,
    context::UseContext,
    interact::InteractionResult,
    state::{BlockState, INVERTED, POWER},
    world::{UPDATE_CLIENTS, World},
};

/// 信号强度的上限。
const MAX_SIGNAL: i32 = 15;
/// `Mth.DEG_TO_RAD` 的 `float` 值。
const DEG_TO_RAD: f32 = 0.017_453_292;
/// `Mth.PI`。
const PI: f32 = std::f32::consts::PI;
/// `Mth.TWO_PI`。
const TWO_PI: f32 = std::f32::consts::TAU;
/// 太阳角度往最近的正午（0 或 2π）拉近的比例。
const SUN_PULL: f32 = 0.2;

/// `DaylightDetectorBlock`。
pub(super) struct DaylightDetector;

/// `updateSignalStrength`：反转时是 `15 - 亮度`；不反转且亮度为正时，把太阳角度往最近的
/// 正午拉近两成，亮度乘它的余弦再四舍五入。结果夹在 0..=15。
///
/// `updateSignalStrength`: inverted is `15 - brightness`; otherwise a positive brightness
/// is scaled by the cosine of the sun angle pulled a fifth of the way towards the nearest
/// noon, then rounded. The result is clamped to 0..=15.
fn update_signal_strength(state: BlockState, world: &mut World, pos: BlockPos) {
    let brightness = world.effective_sky_brightness(pos);
    let target = if state.get(INVERTED) {
        MAX_SIGNAL - brightness
    } else if brightness > 0 {
        let clock = world.level().clock_ticks();
        let mut sun = crate::sky::sun_angle_in(world.dimension(), clock) * DEG_TO_RAD;
        let noon = if sun < PI { 0.0 } else { TWO_PI };
        sun += (noon - sun) * SUN_PULL;
        crate::shield::java_round(brightness as f32 * mc_bamboo_core::mth::cos(f64::from(sun)))
    } else {
        brightness
    }
    .clamp(0, MAX_SIGNAL);
    if state.get(POWER) != target {
        world.set_block_and_update(pos, state.with(POWER, target));
    }
}

impl Behaviour for DaylightDetector {
    fn use_without_item(
        &self,
        state: BlockState,
        world: &mut World,
        ctx: &UseContext,
    ) -> InteractionResult {
        let pos = ctx.clicked_pos();
        let toggled = state.cycle(INVERTED);
        world.set_block(pos, toggled, UPDATE_CLIENTS);
        // `setBlock` 和 `updateSignalStrength` 之间：`Context.of(player, newState)`。
        world.game_event_at_block(
            crate::game_event::GameEvent::BlockChange,
            pos,
            Some(ctx.actor.uid),
            Some(toggled),
        );
        update_signal_strength(toggled, world, pos);
        InteractionResult::Success
    }

    fn own_signal(&self, state: BlockState, _world: &World, _pos: BlockPos) -> i32 {
        state.get(POWER)
    }
}

#[cfg(test)]
mod tests {
    use mc_bamboo_core::BlockPos;
    use mc_bamboo_data::{blocks, items};

    use super::*;
    use crate::testing::{TestLevel, actor_holding, top_hit, use_item};

    const DETECTOR: BlockPos = BlockPos::new(0, 64, 0);
    /// 正午太阳角度是 0，余弦是 1，亮度原样输出。
    const NOON: i64 = 6000;

    fn toggle(level: &mut TestLevel) -> BlockState {
        use_item(level, &actor_holding(items::AIR), top_hit(DETECTOR));
        level.get(DETECTOR)
    }

    /// 官方 `getEffectiveSkyBrightness` 要减掉 `getSkyDarken()`：夜里信号变弱。
    #[test]
    fn the_signal_follows_the_darkened_sky() {
        let mut level = TestLevel::new();
        level.set(DETECTOR, BlockState(blocks::DAYLIGHT_DETECTOR));
        level.light = Some((15, 0));
        level.sky_darken = 11;
        level.clock_ticks = NOON;
        let toggled = toggle(&mut level);
        assert!(toggled.get(INVERTED));
        assert_eq!(toggled.get(POWER), 11);
        let normal = toggle(&mut level);
        assert_eq!(normal.get(POWER), 4);
    }

    /// 不反转时乘太阳角度的余弦：午夜的角度拉近正午后余弦是负的，夹成 0；反转的不看太阳。
    /// 傍晚 12000 刻角度 77.6°，拉近后约 62°，15 × cos ≈ 7.0。
    #[test]
    fn the_signal_follows_the_sun_angle() {
        let mut level = TestLevel::new();
        level.set(DETECTOR, BlockState(blocks::DAYLIGHT_DETECTOR));
        level.light = Some((15, 0));
        level.sky_darken = 11;
        level.clock_ticks = 18_000;
        assert_eq!(toggle(&mut level).get(POWER), 11);
        assert_eq!(toggle(&mut level).get(POWER), 0);
        level.sky_darken = 0;
        level.clock_ticks = 12_000;
        assert_eq!(toggle(&mut level).get(POWER), 0);
        assert_eq!(toggle(&mut level).get(POWER), 7);
    }

    #[test]
    fn the_signal_follows_sky_light_and_ignores_torches() {
        let mut level = TestLevel::new();
        level.set(DETECTOR, BlockState(blocks::DAYLIGHT_DETECTOR));
        level.light = Some((6, 14));
        level.clock_ticks = NOON;

        let inverted = toggle(&mut level);
        assert!(inverted.get(INVERTED));
        assert_eq!(inverted.get(POWER), 9);

        let normal = toggle(&mut level);
        assert!(!normal.get(INVERTED));
        assert_eq!(normal.get(POWER), 6);
    }
}
