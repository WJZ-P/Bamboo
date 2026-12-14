//! 杀死生物的那一方装备上的附魔：官方 `EnchantmentHelper.processEquipmentDropChance`
//! （`equipment_drops`，原版是抢夺）和 `processMobExperience`（`mob_experience`）。
//!
//! 两者都在生物死亡时求值，但条件看的是攻击者和这次伤害，在打中的那一刻就定了。所以命中时
//! 把条件求好，把通过的值效果按官方顺序记成一段小程序（[`ValueProgram`]），随伤害来源带到
//! 死亡时再作用到掉落几率和经验上。程序定长、可复制，不分配；没有相关附魔时是空的，作用时
//! 原样返回。
//!
//! Enchantments on the killer's equipment: the official
//! `EnchantmentHelper.processEquipmentDropChance` (`equipment_drops`, vanilla Looting) and
//! `processMobExperience` (`mob_experience`). Both run when the mob dies, but their conditions
//! read the attacker and the damage, fixed at the moment of the hit. So the hit evaluates the
//! conditions and records the passing value effects in vanilla order as a small program
//! ([`ValueProgram`]) carried with the damage source and applied to the drop chance and the
//! experience at death. Programs are fixed-size and `Copy`, never allocate, and are empty (the
//! identity) without relevant enchantments.

use mc_bamboo_data::enchantment::{Effects, Target, ValueEffect};
use mc_bamboo_protocol::{item::ItemStack, packet::play::EquipmentSlot};

use super::attack::{Hit, Struck};
use super::eval::{self, EntityFacts, Facts};

/// 一段程序最多记几步。原版抢夺只有一步；超出的步骤丢掉（数据包里很少见）。
///
/// The most steps a program records. Vanilla Looting has one; extra steps are dropped (rare in
/// data packs).
pub const PROGRAM_STEPS: usize = 2;

/// 等级已经代进去的一步值效果。 / One value effect with its level already applied.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Step {
    Add(f32),
    Multiply(f32),
    Set(f32),
    RemoveBinomial(f32),
    Exponential { base: f32, exponent: f32 },
}

/// 命中时求好条件的值效果，死亡时按顺序作用。
///
/// Value effects whose conditions were evaluated at the hit, applied in order at death.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ValueProgram {
    steps: [Option<Step>; PROGRAM_STEPS],
}

impl ValueProgram {
    /// 空程序。 / The empty program.
    pub const EMPTY: Self = Self {
        steps: [None; PROGRAM_STEPS],
    };

    /// 没有一步。 / No step at all.
    pub fn is_empty(&self) -> bool {
        self.steps[0].is_none()
    }

    fn push_step(&mut self, step: Step) {
        if let Some(slot) = self.steps.iter_mut().find(|slot| slot.is_none()) {
            *slot = Some(step);
        }
    }

    /// 记下一条值效果（`all_of` 展开成几步）。
    /// Record one value effect (`all_of` unfolds into steps).
    fn push(&mut self, effect: &ValueEffect, level: i32) {
        match effect {
            ValueEffect::Add(value) => self.push_step(Step::Add(value.calculate(level))),
            ValueEffect::Multiply(value) => self.push_step(Step::Multiply(value.calculate(level))),
            ValueEffect::Set(value) => self.push_step(Step::Set(value.calculate(level))),
            ValueEffect::RemoveBinomial(chance) => {
                self.push_step(Step::RemoveBinomial(chance.calculate(level)));
            }
            ValueEffect::Exponential { base, exponent } => self.push_step(Step::Exponential {
                base: base.calculate(level),
                exponent: exponent.calculate(level),
            }),
            ValueEffect::AllOf(effects) => {
                for effect in effects {
                    self.push(effect, level);
                }
            }
        }
    }

    /// 官方 `EnchantmentValueEffect.process` 按记下的顺序作用在 `value` 上。`remove_binomial`
    /// 从 `next_float` 取数（掉落几率是攻击者的随机源，经验是死者的）；它按小样本的逐个抽样
    /// 算，这里的值（几率、经验）都远小于官方改用正态近似的门槛。
    ///
    /// Official `EnchantmentValueEffect.process` applied to `value` in recorded order.
    /// `remove_binomial` draws from `next_float` (the attacker's random for drop chances, the dying
    /// mob's for experience) one trial at a time; the values here (chances, experience) stay far
    /// below the threshold where vanilla switches to a normal approximation.
    pub fn apply(&self, value: f32, next_float: &mut dyn FnMut() -> f32) -> f32 {
        let mut value = value;
        for step in self.steps.iter().map_while(|step| *step) {
            value = match step {
                Step::Add(amount) => value + amount,
                Step::Multiply(factor) => value * factor,
                Step::Set(amount) => amount,
                Step::RemoveBinomial(chance) => {
                    let mut removed = 0;
                    let mut trial = 0i32;
                    while (trial as f32) < value {
                        if next_float() < chance {
                            removed += 1;
                        }
                        trial = trial.wrapping_add(1);
                    }
                    value - removed as f32
                }
                Step::Exponential { base, exponent } => {
                    (f64::from(value) * f64::from(base).powf(f64::from(exponent))) as f32
                }
            };
        }
        value
    }
}

/// 官方 `Enchantment.damageContext`：`THIS_ENTITY` 是 `hit.struck`。
/// Official `Enchantment.damageContext` with `hit.struck` as `THIS_ENTITY`.
struct DamageContext<'a> {
    hit: &'a Hit,
    random: &'a mut dyn FnMut() -> f32,
}

impl Facts for DamageContext<'_> {
    fn entity(
        &self,
        target: mc_bamboo_data::enchantment::EntityTarget,
    ) -> Option<&dyn EntityFacts> {
        self.hit.entity(target)
    }
    fn damage(&self) -> Option<eval::DamageFacts<'_>> {
        Some(self.hit.damage())
    }
    fn origin(&self) -> Option<[f64; 3]> {
        self.hit.struck.map(|struck| struck.position)
    }
    fn random_float(&mut self) -> f32 {
        (self.random)()
    }
}

/// 官方 `Enchantment.entityContext`：`THIS_ENTITY` 是死者，原点是它的位置。
/// Official `Enchantment.entityContext`: `THIS_ENTITY` is the dying mob, its position the origin.
struct EntityContext<'a> {
    entity: &'a Struck,
    random: &'a mut dyn FnMut() -> f32,
}

impl Facts for EntityContext<'_> {
    fn entity(
        &self,
        target: mc_bamboo_data::enchantment::EntityTarget,
    ) -> Option<&dyn EntityFacts> {
        (target == mc_bamboo_data::enchantment::EntityTarget::This)
            .then_some(self.entity as &dyn EntityFacts)
    }
    fn origin(&self) -> Option<[f64; 3]> {
        Some(self.entity.position)
    }
    fn random_float(&mut self) -> f32 {
        (self.random)()
    }
}

/// 官方 `runIterationOnEquipment`：按 `EquipmentSlot.VALUES` 走每件装备上和这个槽对得上的附魔。
///
/// Official `runIterationOnEquipment`: each enchantment matching its slot, slots in
/// `EquipmentSlot.VALUES` order.
fn for_each_equipped<'a>(
    equipment: impl IntoIterator<Item = (EquipmentSlot, &'a ItemStack)>,
    mut visit: impl FnMut(&Effects, i32),
) {
    super::with_table(|table| {
        for (slot, stack) in equipment {
            if stack.is_empty() {
                continue;
            }
            crate::entity::mob::damage::for_each_enchantment(stack, |id, level| {
                if let Some(definition) = table.get(id)
                    && crate::entity::mob::damage::matching_slot(definition, slot)
                {
                    visit(&definition.effects, level);
                }
            });
        }
    });
}

/// 官方 `processEquipmentDropChance` 的条件部分：先过攻击者装备上 `enchanted: victim` 的效果，
/// 再过 `enchanted: attacker` 的，`affected` 都必须是 `victim`。条件在伤害上下文里求值，
/// `THIS_ENTITY` 是攻击者（官方把攻击者当成 `entity` 传进来）；`random_chance` 取
/// `level.random`。
///
/// The condition half of official `processEquipmentDropChance`: first the effects on the
/// attacker's equipment with `enchanted: victim`, then those with `enchanted: attacker`, both
/// requiring `affected: victim`. Conditions run in damage context with the attacker as
/// `THIS_ENTITY` (vanilla passes the attacker as `entity`); `random_chance` draws `level.random`.
pub fn equipment_drop_program<'a>(
    equipment: impl IntoIterator<Item = (EquipmentSlot, &'a ItemStack)> + Clone,
    hit: &Hit,
    level_random: &mut dyn FnMut() -> f32,
) -> ValueProgram {
    let mut program = ValueProgram::default();
    for enchanted in [Target::Victim, Target::Attacker] {
        for_each_equipped(equipment.clone(), |effects, level| {
            for effect in &effects.equipment_drops {
                if effect.enchanted != enchanted || effect.affected != Target::Victim {
                    continue;
                }
                let mut facts = DamageContext {
                    hit,
                    random: &mut *level_random,
                };
                if effect
                    .requirements
                    .as_ref()
                    .is_none_or(|condition| eval::test(condition, level, &mut facts))
                {
                    program.push(&effect.effect, level);
                }
            }
        });
    }
    program
}

/// 官方 `processMobExperience` 的条件部分：杀手装备上的 `mob_experience` 效果，条件在死者的
/// 实体上下文里求值，`random_chance` 取 `level.random`。
///
/// The condition half of official `processMobExperience`: `mob_experience` effects on the
/// killer's equipment, conditions in the dying mob's entity context, `random_chance` drawing
/// `level.random`.
pub fn mob_experience_program<'a>(
    equipment: impl IntoIterator<Item = (EquipmentSlot, &'a ItemStack)>,
    victim: &Struck,
    level_random: &mut dyn FnMut() -> f32,
) -> ValueProgram {
    let mut program = ValueProgram::default();
    for_each_equipped(equipment, |effects, level| {
        for effect in &effects.mob_experience {
            let mut facts = EntityContext {
                entity: victim,
                random: &mut *level_random,
            };
            if effect
                .requirements
                .as_ref()
                .is_none_or(|condition| eval::test(condition, level, &mut facts))
            {
                program.push(&effect.effect, level);
            }
        }
    });
    program
}

/// `MutableFloat.intValue`：Java 的 `(int)` 截断，NaN 是 0。
/// `MutableFloat.intValue`: Java's `(int)` truncation, NaN as 0.
pub fn int_value(value: f32) -> i32 {
    value as i32
}

#[cfg(test)]
mod tests {
    use super::*;
    use mc_bamboo_data::enchantment::LevelValue;

    /// 每种值效果照官方 `process`：加、乘、设、`remove_binomial` 逐个试验、指数用 double 算；
    /// `all_of` 按顺序展开，超出容量的步骤丢掉。
    ///
    /// Each value effect follows the official `process`: add, multiply, set, `remove_binomial` one
    /// trial at a time, exponential in doubles; `all_of` unfolds in order and steps past the
    /// capacity are dropped.
    #[test]
    fn value_programs_apply_in_order() {
        let mut program = ValueProgram::default();
        program.push(
            &ValueEffect::AllOf(vec![
                ValueEffect::Multiply(LevelValue::Constant(3.0)),
                ValueEffect::Add(LevelValue::Linear {
                    base: 1.0,
                    per_level_above_first: 2.0,
                }),
                ValueEffect::Set(LevelValue::Constant(100.0)),
            ]),
            2,
        );
        let mut never = || -> f32 { panic!("no draw") };
        assert_eq!(program.apply(5.0, &mut never), 5.0 * 3.0 + 3.0);

        let mut binomial = ValueProgram::default();
        binomial.push(&ValueEffect::RemoveBinomial(LevelValue::Constant(0.5)), 1);
        let mut draws = [0.4_f32, 0.6, 0.1].into_iter();
        let mut next = || draws.next().expect("three trials");
        // 三次试验：0.4、0.1 小于 0.5，去掉两个。 / Three trials; 0.4 and 0.1 fall below 0.5.
        assert_eq!(binomial.apply(3.0, &mut next), 1.0);

        let mut exponential = ValueProgram::default();
        exponential.push(
            &ValueEffect::Exponential {
                base: LevelValue::Constant(2.0),
                exponent: LevelValue::Constant(0.5),
            },
            1,
        );
        assert_eq!(
            exponential.apply(3.0, &mut never),
            (3.0_f64 * 2.0_f64.powf(0.5)) as f32
        );
    }
}
