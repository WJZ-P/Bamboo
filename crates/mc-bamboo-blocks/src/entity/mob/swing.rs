//! 生物挥手：官方 `LivingEntity.SwingState`、`LivingEntity.swing` 和 `Mob.swingForAttack`。
//!
//! 服务端只需要记住正在挥的那一下和它挥了几刻：`startIfAble` 判断能不能重新开始，开始了就
//! 给跟踪者发一个 `swing_animation`。客户端自己播放动画。
//!
//! Mob arm swings: vanilla `LivingEntity.SwingState`, `LivingEntity.swing` and
//! `Mob.swingForAttack`. The server only remembers the current swing and its tick count;
//! `startIfAble` decides whether a new one may start, and a started swing sends one
//! `swing_animation` to the trackers. The client plays the animation.

use mc_bamboo_data::registries::{data_component_type, mob_effect};
use mc_bamboo_protocol::{
    components::{ComponentValue, defaults},
    item::ItemStack,
    packet::play::EquipmentSlot,
};

use super::{Mob, MobEvent};

/// `SwingAnimation.DEFAULT`：`whack`、6 刻。
///
/// `SwingAnimation.DEFAULT`: `whack` for 6 ticks.
const DEFAULT_SWING: (i32, i32) = (1, 6);

/// `LivingEntity.SwingDescription`：哪只手、哪种动画、几刻。
///
/// `LivingEntity.SwingDescription`: the hand, the animation and its length in ticks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SwingDescription {
    /// 是不是副手。 / Whether it is the off hand.
    pub off_hand: bool,
    /// `SwingAnimationType` 的网络 ID（0 无、1 挥、2 刺）。
    ///
    /// The `SwingAnimationType` network id (0 none, 1 whack, 2 stab).
    pub kind: i32,
    /// `getModifiedSwingDuration` 之后的时长。 / The duration after `getModifiedSwingDuration`.
    pub duration: i32,
}

/// `LivingEntity.SwingState` 的服务端部分（动画进度只给客户端插值用，这里不存）。
///
/// The server part of `LivingEntity.SwingState`; the animation progress only feeds the
/// client's interpolation and is not kept.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SwingState {
    current: Option<SwingDescription>,
    ticks: i32,
}

impl SwingState {
    /// `startIfAble`：没在挥、已经挥过一半、或者这一下刚开始还没走（`ticks <= 0`）时重新开始。
    ///
    /// `startIfAble`: restart when idle, past half the swing, or not yet advanced
    /// (`ticks <= 0`).
    pub fn start_if_able(&mut self, swing: SwingDescription) -> bool {
        if let Some(current) = self.current
            && self.ticks <= current.duration / 2
            && self.ticks > 0
        {
            return false;
        }
        self.current = Some(swing);
        self.ticks = 0;
        true
    }

    /// `tick`：`LivingEntity.baseTick` 开头调。计数加一，上一刻的计数已经超过时长就收手。
    ///
    /// `tick`, at the head of `LivingEntity.baseTick`: count up and drop the swing once the
    /// previous count exceeded its duration.
    pub fn tick(&mut self) {
        let Some(current) = self.current else {
            return;
        };
        let before = self.ticks;
        self.ticks = self.ticks.saturating_add(1);
        if before > current.duration {
            self.current = None;
        }
    }

    /// `isSwinging()`。
    pub const fn is_swinging(&self) -> bool {
        self.current.is_some()
    }
}

/// `ItemStack.getAttackAnimation()` / `getInteractAnimation()`：`attack_animation` /
/// `interact_animation` 组件，没有时是 `SwingAnimation.DEFAULT`。
///
/// `ItemStack.getAttackAnimation()` / `getInteractAnimation()`: the `attack_animation` /
/// `interact_animation` component, else `SwingAnimation.DEFAULT`.
fn item_animation(stack: &ItemStack, component: i32) -> (i32, i32) {
    if stack.is_empty() {
        return DEFAULT_SWING;
    }
    match defaults::resolve(stack.item, &stack.patch(), component) {
        Some(ComponentValue::AttackAnimation(swing) | ComponentValue::InteractAnimation(swing)) => {
            (swing.kind, swing.duration)
        }
        _ => DEFAULT_SWING,
    }
}

/// `LivingEntity.getModifiedSwingDuration`：急迫 / 潮涌能量减 `1 + 等级`，否则挖掘疲劳加
/// `(1 + 等级) * 2`。
///
/// `LivingEntity.getModifiedSwingDuration`: haste / conduit power subtract `1 + amplifier`,
/// otherwise mining fatigue adds `(1 + amplifier) * 2`.
fn modified_duration(mob: &Mob, duration: i32) -> i32 {
    let haste = mob.effects.get(mob_effect::HASTE).map(|e| e.amplifier);
    let conduit = mob
        .effects
        .get(mob_effect::CONDUIT_POWER)
        .map(|e| e.amplifier);
    if haste.is_some() || conduit.is_some() {
        let amplifier = haste.unwrap_or(0).max(conduit.unwrap_or(0));
        return duration.saturating_sub(amplifier.saturating_add(1));
    }
    match mob.effects.get(mob_effect::MINING_FATIGUE) {
        Some(fatigue) => {
            duration.saturating_add(fatigue.amplifier.saturating_add(1).saturating_mul(2))
        }
        None => duration,
    }
}

/// `LivingEntity.swing(hand, animation, false)`：能开始就给跟踪者发 `swing_animation`。
///
/// `LivingEntity.swing(hand, animation, false)`: when it can start, send `swing_animation`
/// to the trackers.
pub(crate) fn swing(mob: &mut Mob, off_hand: bool, (kind, duration): (i32, i32)) -> bool {
    let swing = SwingDescription {
        off_hand,
        kind,
        duration: modified_duration(mob, duration),
    };
    if !mob.swing.start_if_able(swing) {
        return false;
    }
    mob.events.push(MobEvent::Swing(swing));
    true
}

/// `Mob.swingForAttack(MAIN_HAND)`：用主手物品的攻击动画挥一下。
///
/// `Mob.swingForAttack(MAIN_HAND)`: swing with the main-hand item's attack animation.
pub(crate) fn swing_for_attack(mob: &mut Mob) {
    let animation = item_animation(
        mob.equipment.get(EquipmentSlot::MainHand),
        data_component_type::ATTACK_ANIMATION,
    );
    swing(mob, false, animation);
}

/// `LivingEntity.swing(MAIN_HAND, stack.getInteractAnimation())`：悦灵把手里的东西交还玩家时。
///
/// `LivingEntity.swing(MAIN_HAND, stack.getInteractAnimation())`, when an allay hands its
/// item back.
pub(crate) fn swing_interact(mob: &mut Mob, stack: &ItemStack) {
    let animation = item_animation(stack, data_component_type::INTERACT_ANIMATION);
    swing(mob, false, animation);
}

/// `LivingEntity.swing(hand)`：缺省的挥手动画。
///
/// `LivingEntity.swing(hand)`: the default swing animation.
pub(crate) fn swing_default(mob: &mut Mob, off_hand: bool) {
    swing(mob, off_hand, DEFAULT_SWING);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn whack(duration: i32) -> SwingDescription {
        SwingDescription {
            off_hand: false,
            kind: 1,
            duration,
        }
    }

    /// `startIfAble` 在挥到一半之前（且已经走过一刻）拒绝重新开始；`tick` 在上一刻的计数
    /// 超过时长之后收手。
    ///
    /// `startIfAble` refuses a restart before half the swing once it has advanced; `tick`
    /// drops the swing after the previous count exceeded the duration.
    #[test]
    fn swing_state_follows_start_if_able_and_tick() {
        let mut state = SwingState::default();
        assert!(state.start_if_able(whack(6)));
        assert!(state.start_if_able(whack(6)), "ticks == 0 restarts");
        state.tick();
        assert!(!state.start_if_able(whack(6)), "1 <= 3 and 1 > 0");
        state.tick();
        state.tick();
        assert!(!state.start_if_able(whack(6)), "3 <= 3");
        state.tick();
        assert!(state.start_if_able(whack(6)), "4 > 3");
        for _ in 0..7 {
            state.tick();
        }
        assert!(state.is_swinging(), "the count 6 is not past 6 yet");
        state.tick();
        assert!(!state.is_swinging());
    }

    /// 主手没东西时是缺省的 `whack` 6 刻；急迫 II 减 2、挖掘疲劳 I 加 4；
    /// 铁矛的 `attack_animation` 是刺击。
    ///
    /// An empty main hand gives the default `whack` for 6 ticks; Haste II subtracts 2 and
    /// Mining Fatigue I adds 4; an iron spear's `attack_animation` is a stab.
    #[test]
    fn swing_for_attack_uses_the_item_animation_and_effects() {
        use crate::entity::{Entity, mob::MobType};
        let mut entity = Entity::by_mob_type(MobType::Zombie, mc_bamboo_core::Vec3::default());
        entity.with_mob(|_, mob| {
            swing_for_attack(mob);
            assert!(mob.events.contains(&MobEvent::Swing(whack(6))));
            mob.events.clear();
            mob.swing = SwingState::default();
            mob.effects
                .add(super::super::effects::EffectInstance::with_flags(
                    mob_effect::HASTE,
                    100,
                    1,
                    false,
                    true,
                ));
            swing_for_attack(mob);
            assert!(mob.events.contains(&MobEvent::Swing(whack(4))));
            mob.events.clear();
            mob.swing = SwingState::default();
            mob.effects = Default::default();
            mob.effects
                .add(super::super::effects::EffectInstance::with_flags(
                    mob_effect::MINING_FATIGUE,
                    100,
                    0,
                    false,
                    true,
                ));
            swing_for_attack(mob);
            assert!(mob.events.contains(&MobEvent::Swing(whack(8))));
            mob.events.clear();
            mob.swing = SwingState::default();
            mob.effects = Default::default();
            mob.equipment.set(
                EquipmentSlot::MainHand,
                ItemStack::new(mc_bamboo_data::items::IRON_SPEAR, 1),
            );
            swing_for_attack(mob);
            let Some(MobEvent::Swing(swing)) = mob.events.last() else {
                panic!("a swing event");
            };
            assert_eq!(swing.kind, 2, "spears stab");
        });
    }
}
