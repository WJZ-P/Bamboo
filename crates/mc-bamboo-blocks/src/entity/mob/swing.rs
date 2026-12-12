//! 玩家和生物共用的挥手动画间隔。
//! Swing animation timing shared by players and mobs.

use mc_bamboo_core::Hand;
use mc_bamboo_data::registries::{data_component_type as kinds, mob_effect};
use mc_bamboo_protocol::{
    components::{ComponentValue, defaults},
    item::ItemStack,
    packet::play::{EquipmentSlot, SwingAnimationType},
};

use super::{Mob, MobEvent, effects::EffectMap};

/// 只在尝试挥手时按活体自己的刻数计算间隔，暂停和跨岛都不需要校时。
/// Measure elapsed living ticks on demand, independent of pauses and island clocks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SwingState {
    started: i32,
    duration: i32,
}

// 负时长在下次基础刻即清掉，统一记作 -1。再小一格代表从未开始。
// Negative durations clear at the next base tick. Reserve the value below -1 for no swing.
const IDLE: i32 = -2;

impl Default for SwingState {
    fn default() -> Self {
        Self {
            started: 0,
            duration: IDLE,
        }
    }
}

impl SwingState {
    // `SwingState.tick` 先比较自增前的刻数，超过完整时长才清掉动作。
    // The old tick count must exceed the full duration before the swing is cleared.
    fn is_swinging(&self, tick: i32) -> bool {
        let elapsed = tick.wrapping_sub(self.started);
        self.duration != IDLE && (elapsed == 0 || elapsed > 0 && elapsed - 1 <= self.duration)
    }

    /// 同刻可以重新开始。之后到旧动画的一半为止，换手、换动作也不能打断。
    /// A same-tick restart is allowed. Changing hand or animation cannot interrupt
    /// the first half of the previous swing after that.
    pub fn start_if_able(&mut self, tick: i32, duration: i32, effects: &EffectMap) -> bool {
        let elapsed = tick.wrapping_sub(self.started);
        if elapsed > 0 && elapsed <= self.duration / 2 {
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
        self.duration = modified.max(-1);
        true
    }
}

/// `ItemStack.getAttackAnimation()`：`attack_animation` 组件，没有时是
/// `SwingAnimation.DEFAULT`（`whack`、时长 6）。
///
/// `ItemStack.getAttackAnimation()`: the `attack_animation` component, else
/// `SwingAnimation.DEFAULT` (`whack`, duration 6).
pub fn attack_swing(held: &ItemStack) -> (SwingAnimationType, i32) {
    animation(held, kinds::ATTACK_ANIMATION)
}

fn animation(held: &ItemStack, kind: i32) -> (SwingAnimationType, i32) {
    use mc_bamboo_protocol::components::{cursor::Cursor, value::SwingAnimation};

    let swing = if held.is_empty() {
        None
    } else if let Some((_, bytes)) = held.added.iter().find(|(id, _)| *id == kind) {
        let mut cursor = Cursor::new(bytes);
        SwingAnimation::read(&mut cursor)
            .ok()
            .filter(|_| cursor.finish().is_ok())
    } else if held.removed.contains(&kind) {
        None
    } else if let Some(
        ComponentValue::AttackAnimation(swing) | ComponentValue::InteractAnimation(swing),
    ) = defaults::of_item(held.item).get(kind)
    {
        Some(*swing)
    } else {
        None
    };
    let Some(swing) = swing else {
        return (SwingAnimationType::Whack, 6);
    };
    let animation = match swing.kind {
        0 => SwingAnimationType::None,
        2 => SwingAnimationType::Stab,
        _ => SwingAnimationType::Whack,
    };
    (animation, swing.duration)
}

fn start(tick: i32, mob: &mut Mob, hand: Hand, (animation, duration): (SwingAnimationType, i32)) {
    if mob.swing.start_if_able(tick, duration, &mob.effects) {
        mob.events.push(MobEvent::Swing {
            hand,
            animation,
            duration,
        });
    }
}

pub(super) fn attack(tick: i32, mob: &mut Mob) {
    let animation = attack_swing(mob.equipment.get(EquipmentSlot::MainHand));
    start(tick, mob, Hand::Main, animation);
}

pub(super) fn knock(tick: i32, mob: &mut Mob) {
    if mob.swing.is_swinging(tick) {
        return;
    }
    if mob.using_item_flags & 2 == 0 {
        attack(tick, mob);
    } else {
        let animation = attack_swing(mob.equipment.get(EquipmentSlot::OffHand));
        start(tick, mob, Hand::Off, animation);
    }
}

pub(super) fn interact(tick: i32, mob: &mut Mob, item: &ItemStack) {
    start(
        tick,
        mob,
        Hand::Main,
        animation(item, kinds::INTERACT_ANIMATION),
    );
}

pub(super) fn toss(tick: i32, mob: &mut Mob) {
    start(tick, mob, Hand::Off, (SwingAnimationType::Whack, 6));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entity::{Entity, mob::MobType};
    use mc_bamboo_core::Vec3;
    use mc_bamboo_data::items;

    #[test]
    fn mob_swing_door_waits_for_full_duration_and_uses_the_active_hand() {
        let mut entity = Entity::by_mob_type(MobType::Zombie, Vec3::default());
        let mob = entity.kind.mob_mut().unwrap();
        mob.using_item_flags = 2;
        let mut held = ItemStack::new(items::STICK, 1);
        held.added.push((kinds::ATTACK_ANIMATION, vec![2, 6]));
        held.added.push((kinds::INTERACT_ANIMATION, vec![1, 10]));
        mob.equipment.set(EquipmentSlot::OffHand, held.clone());
        knock(11, mob);
        for tick in 11..=18 {
            knock(tick, mob);
        }
        assert_eq!(mob.events.len(), 1);
        knock(19, mob);
        let stab = MobEvent::Swing {
            hand: Hand::Off,
            animation: SwingAnimationType::Stab,
            duration: 6,
        };
        assert_eq!(mob.events, [stab.clone(), stab]);
        mob.events.clear();
        interact(22, mob, &held);
        assert!(mob.events.is_empty());
        interact(23, mob, &held);
        assert_eq!(
            mob.events,
            [MobEvent::Swing {
                hand: Hand::Main,
                animation: SwingAnimationType::Whack,
                duration: 10
            }]
        );
    }
}
