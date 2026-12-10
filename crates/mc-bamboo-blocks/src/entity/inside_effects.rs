//! `InsideBlockEffectApplier.StepBasedCollector`：`checkInsideBlocks` 一路上方块和流体排进来的
//! 效果，按访问步（`forEachBlockIntersectedBetween` 的迭代号）分组，每组按
//! [`InsideEffect`] 的固定顺序展开成要跑的动作，扫完再一次跑完。生物和玩家共用。
//!
//! `InsideBlockEffectApplier.StepBasedCollector`: the effects blocks and fluids queue along
//! `checkInsideBlocks`, grouped by visit step (the iteration of
//! `forEachBlockIntersectedBetween`); each group expands into actions in the fixed
//! [`InsideEffect`] order, and they all run once the scan is done. Shared by mobs and players.

/// `InsideBlockEffectType`，按应用顺序。
///
/// `InsideBlockEffectType`, in application order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InsideEffect {
    /// `FREEZE`：`setIsInPowderSnow(true)`，能冻就冻结刻数加一。
    Freeze = 0,
    /// `CLEAR_FREEZE`：`setTicksFrozen(0)`。
    ClearFreeze = 1,
    /// `FIRE_IGNITE`：`BaseFireBlock.fireIgnite`。
    FireIgnite = 2,
    /// `LAVA_IGNITE`：`Entity.lavaIgnite`。
    LavaIgnite = 3,
    /// `EXTINGUISH`：`Entity.clearFire`。
    Extinguish = 4,
}

/// `InsideBlockEffectType.values()` 的顺序。 / The order of `InsideBlockEffectType.values()`.
pub const INSIDE_EFFECT_ORDER: [InsideEffect; 5] = [
    InsideEffect::Freeze,
    InsideEffect::ClearFreeze,
    InsideEffect::FireIgnite,
    InsideEffect::LavaIgnite,
    InsideEffect::Extinguish,
];

/// `StepBasedCollector`。`A` 是调用方的动作，效果本身经 `From<InsideEffect>` 变成动作。
/// 没排东西时不分配。
///
/// `StepBasedCollector`. `A` is the caller's action; the effects themselves become actions
/// through `From<InsideEffect>`. Nothing is allocated while nothing is queued.
#[derive(Debug)]
pub struct StepCollector<A> {
    last_step: i32,
    applied: [bool; 5],
    before: Vec<(InsideEffect, A)>,
    after: Vec<(InsideEffect, A)>,
    finals: Vec<A>,
}

impl<A> Default for StepCollector<A> {
    fn default() -> Self {
        Self::new()
    }
}

impl<A> StepCollector<A> {
    /// 新的收集器，还没进过任何一步。 / A fresh collector, before any step.
    pub const fn new() -> Self {
        Self {
            last_step: -1,
            applied: [false; 5],
            before: Vec::new(),
            after: Vec::new(),
            finals: Vec::new(),
        }
    }

    /// 是否访问过有方块效果的移动步。
    /// Whether a movement step queued any contact effects.
    pub(crate) const fn has_steps(&self) -> bool {
        self.last_step >= 0
    }

    /// `advanceStep`：换步时先把上一步展开。 / `advanceStep`: a new step flushes the previous one.
    pub fn advance_step(&mut self, step: i32)
    where
        A: Copy + From<InsideEffect>,
    {
        if self.last_step != step {
            self.last_step = step;
            self.flush_step();
        }
    }

    /// `flushStep`：每种效果依次是排在它前面的动作、它自己（这一步 `apply` 过才有）、排在它
    /// 后面的动作。
    ///
    /// `flushStep`: per effect, the actions queued before it, the effect itself (when applied
    /// this step), then the actions queued after it.
    pub fn flush_step(&mut self)
    where
        A: Copy + From<InsideEffect>,
    {
        for effect in INSIDE_EFFECT_ORDER {
            for (owner, action) in &self.before {
                if *owner == effect {
                    self.finals.push(*action);
                }
            }
            if self.applied[effect as usize] {
                self.finals.push(A::from(effect));
            }
            for (owner, action) in &self.after {
                if *owner == effect {
                    self.finals.push(*action);
                }
            }
        }
        self.applied = [false; 5];
        self.before.clear();
        self.after.clear();
    }

    /// `apply`：这一步要这个效果（同一步里多次只算一次）。
    ///
    /// `apply`: this step wants the effect (once per step however often it is asked).
    pub fn apply(&mut self, effect: InsideEffect) {
        self.applied[effect as usize] = true;
    }

    /// `runBefore`。
    pub fn run_before(&mut self, effect: InsideEffect, action: A) {
        self.before.push((effect, action));
    }

    /// `runAfter`。
    pub fn run_after(&mut self, effect: InsideEffect, action: A) {
        self.after.push((effect, action));
    }

    /// `applyAndClear` 要跑的动作，按顺序；调用方先 [`flush_step`](Self::flush_step)，
    /// 跑的时候每个动作前看实体还活着没有。
    ///
    /// The actions `applyAndClear` runs, in order; the caller flushes first and checks the
    /// entity is still alive before each one.
    pub fn take_actions(&mut self) -> Vec<A> {
        std::mem::take(&mut self.finals)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Act {
        Effect(InsideEffect),
        Mark(u8),
    }

    impl From<InsideEffect> for Act {
        fn from(effect: InsideEffect) -> Self {
            Self::Effect(effect)
        }
    }

    #[test]
    fn each_step_expands_in_effect_order_with_its_before_and_after_actions() {
        let mut collector = StepCollector::<Act>::new();
        collector.advance_step(0);
        collector.apply(InsideEffect::Extinguish);
        collector.run_before(InsideEffect::Extinguish, Act::Mark(1));
        collector.apply(InsideEffect::FireIgnite);
        collector.run_after(InsideEffect::FireIgnite, Act::Mark(2));
        collector.apply(InsideEffect::FireIgnite);
        collector.advance_step(0);
        collector.advance_step(3);
        collector.apply(InsideEffect::ClearFreeze);
        collector.flush_step();
        assert_eq!(
            collector.take_actions(),
            vec![
                Act::Effect(InsideEffect::FireIgnite),
                Act::Mark(2),
                Act::Mark(1),
                Act::Effect(InsideEffect::Extinguish),
                Act::Effect(InsideEffect::ClearFreeze),
            ]
        );
        assert!(collector.take_actions().is_empty());
    }
}
