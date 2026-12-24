//! `DaylightDetectorBlock`。
//!
//! `getEffectiveSkyBrightness` 已经按官方 `Level.updateSkyBrightness` 减掉了这一刻的
//! `getSkyDarken()`，所以信号强度随昼夜和天气变化；反转时是 15 减它，不反转时再乘太阳角度
//! （`SUN_ANGLE`）的余弦，早晚变弱、夜里是 0。
//! 只看天空光，火把照不亮它。右键切换时当场算一次；平时由方块实体
//! [`DaylightDetectorEntity`] 在游戏时间整 20 刻时重算（`DaylightDetectorBlock.tickEntity`），
//! 中间的刻睡着不跑。没有天空光的维度官方不登记 ticker，这里睡到外部叫醒。
//!
//! Sky light only; torches do not reach it. A toggle recomputes at once; otherwise the
//! block entity recomputes whenever the game time is a multiple of 20
//! (`DaylightDetectorBlock.tickEntity`) and sleeps in between. Vanilla registers no ticker
//! in a dimension without sky light; here the entity sleeps until woken.

use std::any::Any;

use mc_bamboo_core::BlockPos;
use mc_bamboo_data::blocks;
use mc_bamboo_nbt::Tag;

use crate::{
    BlockEntity,
    behaviour::Behaviour,
    context::UseContext,
    interact::InteractionResult,
    state::{BlockState, INVERTED, POWER},
    world::{UPDATE_CLIENTS, World},
};

/// `tickEntity`：`getGameTime() % 20 == 0` 的刻才重算。
const UPDATE_INTERVAL: i64 = 20;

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
        let mut sun = world
            .level()
            .timelines()
            .sun_angle_in(world.dimension(), clock)
            * DEG_TO_RAD;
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

/// `DaylightDetectorBlockEntity`：没有自己的存档键，ticker 每 20 刻重算一次信号。
///
/// `DaylightDetectorBlockEntity`: no saved keys of its own; its ticker recomputes the
/// signal every 20 ticks.
pub struct DaylightDetectorEntity {
    pos: BlockPos,
    /// 所在维度没有天空光，官方 `getTicker` 返回空：不再定期醒来。
    skyless: bool,
}

impl DaylightDetectorEntity {
    pub fn new(pos: BlockPos) -> Self {
        Self {
            pos,
            skyless: false,
        }
    }
}

impl BlockEntity for DaylightDetectorEntity {
    fn pos(&self) -> BlockPos {
        self.pos
    }

    /// `DaylightDetectorBlock.tickEntity`。官方的包装先确认这一格还是阳光探测器。
    fn tick(&mut self, world: &mut World) {
        if !world.dimension().has_skylight {
            self.skyless = true;
            return;
        }
        if world.game_time() % UPDATE_INTERVAL != 0 {
            return;
        }
        let state = world.block_state(self.pos);
        if state.is(blocks::DAYLIGHT_DETECTOR) {
            update_signal_strength(state, world, self.pos);
        }
    }

    /// 中间的刻官方只是比一下时间：睡到下一个整 20 刻。
    fn sleep_from(&mut self, now: i64) -> Option<i64> {
        Some(if self.skyless {
            i64::MAX
        } else {
            (now.div_euclid(UPDATE_INTERVAL) + 1).saturating_mul(UPDATE_INTERVAL)
        })
    }

    /// 没有要存的内容。 / Nothing of its own is saved.
    fn saved_stamp(&self) -> Option<u64> {
        Some(0)
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }

    fn write_additional(&self) -> Result<Vec<(String, Tag)>, crate::archive::Error> {
        Ok(Vec::new())
    }
}

impl Behaviour for DaylightDetector {
    /// `DaylightDetectorBlock.newBlockEntity`：放下时建方块实体，它的 ticker 从下一刻起跑。
    fn on_place(&self, state: BlockState, world: &mut World, pos: BlockPos, old: BlockState) {
        if !old.is_same_block(state) && !world.has_block_entity(pos) {
            world.set_block_entity(Box::new(DaylightDetectorEntity::new(pos)));
        }
    }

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

    /// 放下以后不右键：方块实体在游戏时间整 20 刻时重算，中间的刻睡着不跑。
    #[test]
    fn the_entity_recomputes_every_twenty_ticks_and_sleeps_in_between() {
        let mut level = TestLevel::new();
        level.light = Some((15, 0));
        level.clock_ticks = NOON;
        let mut ticks = crate::BlockTicks::new();
        {
            let mut world = World::new(&mut level, &mut ticks);
            world.set_block(
                DETECTOR,
                BlockState(blocks::DAYLIGHT_DETECTOR),
                crate::world::UPDATE_ALL,
            );
        }
        assert!(
            level
                .block_entity::<DaylightDetectorEntity>(DETECTOR)
                .is_some()
        );
        for now in 1..UPDATE_INTERVAL {
            crate::interact::run_scheduled_ticks(&mut level, &mut ticks, now);
            assert_eq!(level.get(DETECTOR).get(POWER), 0, "tick {now}");
        }
        crate::interact::run_scheduled_ticks(&mut level, &mut ticks, UPDATE_INTERVAL);
        assert_eq!(level.get(DETECTOR).get(POWER), 15);

        // 傍晚：下一个整 20 刻之前不变，到点降到 7。
        level.clock_ticks = 12_000;
        let mut ran = 0;
        for now in UPDATE_INTERVAL + 1..2 * UPDATE_INTERVAL {
            crate::interact::run_scheduled_ticks(&mut level, &mut ticks, now);
            ran += level.due_count();
            assert_eq!(level.get(DETECTOR).get(POWER), 15, "tick {now}");
        }
        // 自己写了一次方块，被叫醒多跑一次；之后一直睡到第 40 刻。
        assert!(ran <= 1, "ran {ran} times between the updates");
        crate::interact::run_scheduled_ticks(&mut level, &mut ticks, 2 * UPDATE_INTERVAL);
        assert_eq!(level.get(DETECTOR).get(POWER), 7);
    }

    /// 下界没有天空光，官方不登记 ticker：信号不变，方块实体睡到外部叫醒。
    #[test]
    fn a_dimension_without_sky_light_never_updates() {
        let mut level = TestLevel::new();
        level.dimension = &mc_bamboo_data::dimension::NETHER;
        level.light = Some((15, 0));
        level.clock_ticks = NOON;
        let mut ticks = crate::BlockTicks::new();
        {
            let mut world = World::new(&mut level, &mut ticks);
            world.set_block(
                DETECTOR,
                BlockState(blocks::DAYLIGHT_DETECTOR),
                crate::world::UPDATE_ALL,
            );
        }
        let mut ran = 0;
        for now in 1..=3 * UPDATE_INTERVAL {
            crate::interact::run_scheduled_ticks(&mut level, &mut ticks, now);
            ran += level.due_count();
        }
        assert_eq!(level.get(DETECTOR).get(POWER), 0);
        assert_eq!(ran, 1, "only the first tick runs");
    }

    /// 读盘：`minecraft:daylight_detector` 造回活实例，没有自己的键。
    #[test]
    fn the_archive_builds_a_ticking_entity_without_keys() {
        let entity = crate::archive::create_block_entity(
            "minecraft:daylight_detector",
            DETECTOR,
            BlockState(blocks::DAYLIGHT_DETECTOR),
            &mc_bamboo_nbt::Tag::Compound(Vec::new()),
        )
        .expect("decodes")
        .expect("a live entity");
        assert!(entity.as_any().is::<DaylightDetectorEntity>());
        assert_eq!(entity.write_additional().expect("encodes"), Vec::new());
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
