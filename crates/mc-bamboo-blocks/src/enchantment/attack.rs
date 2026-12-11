//! 攻击一侧的附魔效果：官方 `EnchantmentHelper.modifyDamage` / `modifyKnockback` /
//! `modifyArmorEffectiveness` / `modifyFallBasedDamage` 这几个按伤害上下文改值的入口，以及攻击者
//! 武器上的 `post_attack`（`doPostAttackEffectsWithItemSource` 的攻击者一半）。
//!
//! 伤害上下文（`Enchantment.damageContext`）：`THIS_ENTITY` 是被打的实体，`ORIGIN` 是它的位置，
//! `DAMAGE_SOURCE` 是这次伤害。调用方只给出被打实体的类型和位置；问到它别的状态或攻击者的条件
//! 不成立。
//!
//! Attack-side enchantment effects: the official `EnchantmentHelper.modifyDamage` /
//! `modifyKnockback` / `modifyArmorEffectiveness` / `modifyFallBasedDamage` entry points that
//! change a value in damage context, and `post_attack` on the attacker's weapon (the attacker half
//! of `doPostAttackEffectsWithItemSource`).
//!
//! Damage context (`Enchantment.damageContext`): `THIS_ENTITY` is the entity struck, `ORIGIN` its
//! position, `DAMAGE_SOURCE` this damage. Callers only give the struck entity's type and position;
//! conditions about its other state or about the attacker fail.

use mc_bamboo_data::enchantment::{
    Conditional, Effects, EntityEffect, EntityTarget, Target, ValueEffect,
};
use mc_bamboo_protocol::item::ItemStack;

use super::eval::{self, DamageFacts, EntityFacts, Facts};
use crate::entity::mob::DamageKind;
use crate::random::LegacyRandom;

/// 被打的实体：类型和位置。
///
/// The entity struck: its type and position.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Struck {
    pub entity_type: i32,
    pub position: [f64; 3],
}

impl Struck {
    /// 只知道类型（位置当作原点）。
    /// Only the type is known (the position counts as the origin).
    pub const fn of_type(entity_type: i32) -> Self {
        Self {
            entity_type,
            position: [0.0; 3],
        }
    }

    /// 类型和位置。 / A type at a position.
    pub const fn at(entity_type: i32, position: mc_bamboo_core::Vec3) -> Self {
        Self {
            entity_type,
            position: [position.x, position.y, position.z],
        }
    }
}

impl EntityFacts for Struck {
    fn entity_type(&self) -> i32 {
        self.entity_type
    }
    fn position(&self) -> [f64; 3] {
        self.position
    }
    fn on_ground(&self) -> bool {
        false
    }
}

/// 一次命中的伤害上下文：被打的实体、伤害类型、直接实体（箭、三叉戟）和源头实体（射手）。
/// 直接实体和源头实体都没给时算直接伤害（近战）。
///
/// The damage context of one hit: the entity struck, the damage type, the direct entity (an
/// arrow, a trident) and the causing entity (the shooter). With neither given the damage counts
/// as direct (melee).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hit {
    pub struck: Option<Struck>,
    pub kind: DamageKind,
    pub direct: Option<Struck>,
    pub attacker: Option<Struck>,
}

impl Hit {
    /// 近战：只知道被打的实体。 / Melee: only the entity struck is known.
    pub const fn melee(struck: Option<Struck>, kind: DamageKind) -> Self {
        Self {
            struck,
            kind,
            direct: None,
            attacker: None,
        }
    }
}

/// 伤害上下文。
/// Damage context.
struct DamageContext<'a> {
    hit: &'a Hit,
    random: &'a mut dyn FnMut() -> f32,
}

impl Facts for DamageContext<'_> {
    fn entity(&self, target: EntityTarget) -> Option<&dyn EntityFacts> {
        let entity = match target {
            EntityTarget::This => self.hit.struck.as_ref(),
            EntityTarget::DirectAttacker => self.hit.direct.as_ref().or(self.hit.attacker.as_ref()),
            EntityTarget::Attacker => self.hit.attacker.as_ref(),
            _ => None,
        };
        entity.map(|entity| entity as &dyn EntityFacts)
    }
    fn damage(&self) -> Option<DamageFacts<'_>> {
        let direct = self.hit.direct.as_ref().or(self.hit.attacker.as_ref());
        Some(DamageFacts {
            kind: self.hit.kind,
            is_direct: self.hit.direct.is_none(),
            direct: direct.map(|entity| entity as &dyn EntityFacts),
            source: self
                .hit
                .attacker
                .as_ref()
                .map(|entity| entity as &dyn EntityFacts),
        })
    }
    fn origin(&self) -> Option<[f64; 3]> {
        self.hit.struck.map(|struck| struck.position)
    }
    fn random_float(&mut self) -> f32 {
        (self.random)()
    }
}

/// 按武器上附魔的顺序，让每个附魔里 `select` 选出的值效果在伤害上下文里改 `value`
/// （`Enchantment.modifyDamageFilteredValue`）。`random` 是条件用的 `level.random`。
///
/// Let every enchantment on the weapon, in component order, change `value` with the value effects
/// `select` picks, conditions tested in damage context (`Enchantment.modifyDamageFilteredValue`).
/// `random` is `level.random` for conditions.
pub fn modify_value(
    held: &ItemStack,
    select: impl Fn(&Effects) -> &[Conditional<ValueEffect>],
    hit: &Hit,
    random: &mut dyn FnMut() -> f32,
    value: f32,
) -> f32 {
    let mut value = value;
    super::with_table(|table| {
        crate::entity::mob::damage::for_each_enchantment(held, |id, level| {
            let Some(definition) = table.get(id) else {
                return;
            };
            for effect in select(&definition.effects) {
                let mut facts = DamageContext {
                    hit,
                    random: &mut *random,
                };
                if effect
                    .requirements
                    .as_ref()
                    .is_none_or(|condition| eval::test(condition, level, &mut facts))
                {
                    value = eval::apply_value(&effect.effect, level, None, value);
                }
            }
        });
    });
    value
}

/// 没有世界随机源可用时给条件用的取数：固定种子，只影响包里写了随机条件的效果。
///
/// The draw for conditions when no level random is at hand: a fixed seed, which only matters for
/// pack effects with random conditions.
pub fn fallback_random() -> impl FnMut() -> f32 {
    let mut random: Option<LegacyRandom> = None;
    move || {
        random
            .get_or_insert_with(|| LegacyRandom::new(0))
            .next_float()
    }
}

/// `EnchantmentHelper.modifyDamage(level, weapon, target, source, 0) `：附魔给近战加的伤害
/// （原版的锋利、亡灵杀手、节肢杀手、穿刺）。
///
/// `EnchantmentHelper.modifyDamage(level, weapon, target, source, 0)`: the damage enchantments add
/// to a melee hit (vanilla sharpness, smite, bane of arthropods, impaling).
pub fn damage_bonus(held: &ItemStack, struck: &Struck, kind: DamageKind) -> f32 {
    modify_value(
        held,
        |effects| &effects.damage,
        &Hit::melee(Some(*struck), kind),
        &mut fallback_random(),
        0.0,
    )
}

/// `EnchantmentHelper.modifyKnockback(level, weapon, target, source, base)`：原版是击退附魔。
///
/// `EnchantmentHelper.modifyKnockback(level, weapon, target, source, base)`: vanilla knockback.
pub fn knockback(held: &ItemStack, struck: Option<&Struck>, kind: DamageKind, base: f32) -> f32 {
    modify_value(
        held,
        |effects| &effects.knockback,
        &Hit::melee(struck.copied(), kind),
        &mut fallback_random(),
        base,
    )
}

/// `EnchantmentHelper.modifyArmorEffectiveness` 相对 0 的偏移（原版破甲每级 -0.15）。受击时加在
/// 护甲减伤比例上。
///
/// The offset `EnchantmentHelper.modifyArmorEffectiveness` makes from 0 (vanilla breach, -0.15 per
/// level). It is added to the armor fraction when the hit lands.
pub fn armor_effectiveness_offset(
    held: &ItemStack,
    struck: Option<&Struck>,
    kind: DamageKind,
) -> f32 {
    modify_value(
        held,
        |effects| &effects.armor_effectiveness,
        &Hit::melee(struck.copied(), kind),
        &mut fallback_random(),
        0.0,
    )
}

/// `EnchantmentHelper.modifyFallBasedDamage(level, weapon, target, source, 0)`：每格下落额外加的
/// 伤害（原版致密每级 0.5）。
///
/// `EnchantmentHelper.modifyFallBasedDamage(level, weapon, target, source, 0)`: the extra damage
/// per block fallen (vanilla density, 0.5 per level).
pub fn smash_damage_per_fallen_block(
    held: &ItemStack,
    struck: Option<&Struck>,
    kind: DamageKind,
) -> f32 {
    modify_value(
        held,
        |effects| &effects.smash_damage_per_fallen_block,
        &Hit::melee(struck.copied(), kind),
        &mut fallback_random(),
        0.0,
    )
}

/// 攻击者武器上 `post_attack` 效果落地的地方。
///
/// Where `post_attack` effects on the attacker's weapon land.
pub trait PostAttackSite {
    /// `level.random.nextFloat()`，条件用。 / `level.random.nextFloat()`, for conditions.
    fn level_random_float(&mut self) -> f32;
    /// 受影响实体自己的随机源取一次 `nextInt(bound)`；实体不在时 `None`。
    /// One `nextInt(bound)` from the affected entity's own random; `None` when it is gone.
    fn affected_next_int(&mut self, affected: Target, bound: i32) -> Option<i32>;
    /// 受影响实体自己的随机源取一次 `nextFloat`。
    /// One `nextFloat` from the affected entity's own random.
    fn affected_next_float(&mut self, affected: Target) -> Option<f32>;
    /// `Entity.igniteForTicks`。
    fn ignite(&mut self, affected: Target, ticks: i32);
    /// `LivingEntity.addEffect(new MobEffectInstance(effect, duration, amplifier))`。
    fn add_effect(&mut self, affected: Target, effect: i32, duration: i32, amplifier: i32);
}

/// 官方 `Enchantment.doPostAttack(level, enchLevel, item, ATTACKER, victim, source)` 跑攻击者武器
/// 上的每个附魔（`runIterationOnItem(weapon, MAINHAND, attacker)`）。只落地点燃和药水效果；包里
/// 别的实体效果写在攻击者一侧时还不执行。
///
/// Official `Enchantment.doPostAttack(level, enchLevel, item, ATTACKER, victim, source)` for each
/// enchantment on the attacker's weapon (`runIterationOnItem(weapon, MAINHAND, attacker)`). Only
/// ignition and mob effects land; other entity effects a pack puts on the attacker side do not run
/// yet.
pub fn attacker_post_attack(
    held: &ItemStack,
    struck: &Struck,
    kind: DamageKind,
    site: &mut dyn PostAttackSite,
) {
    super::with_table(|table| {
        crate::entity::mob::damage::for_each_enchantment(held, |id, level| {
            let Some(definition) = table.get(id) else {
                return;
            };
            for effect in &definition.effects.post_attack {
                if effect.enchanted != Target::Attacker {
                    continue;
                }
                if let Some(condition) = &effect.requirements {
                    let mut random = || site.level_random_float();
                    let hit = Hit::melee(Some(*struck), kind);
                    let mut facts = DamageContext {
                        hit: &hit,
                        random: &mut random,
                    };
                    if !eval::test(condition, level, &mut facts) {
                        continue;
                    }
                }
                apply(&effect.effect, level, effect.affected, site);
            }
        });
    });
}

fn apply(effect: &EntityEffect, level: i32, affected: Target, site: &mut dyn PostAttackSite) {
    match effect {
        EntityEffect::AllOf(parts) => {
            for part in parts {
                apply(part, level, affected, site);
            }
        }
        EntityEffect::Ignite(duration) => {
            // `igniteForSeconds(duration)` → `igniteForTicks(Mth.floor(seconds * 20))`。
            let ticks = (duration.calculate(level) * 20.0).floor() as i32;
            site.ignite(affected, ticks);
        }
        EntityEffect::ApplyMobEffect {
            effects,
            min_duration,
            max_duration,
            min_amplifier,
            max_amplifier,
        } => {
            // `ApplyMobEffect.apply`：受影响生物自己的随机源依次取元素、时长、等级。
            // `ApplyMobEffect.apply`: the affected mob's own random picks the element, then the
            // duration, then the amplifier.
            let mut gone = false;
            let picked = effects.random_element("minecraft:mob_effect", |bound| {
                site.affected_next_int(affected, bound).unwrap_or_else(|| {
                    gone = true;
                    0
                })
            });
            if gone {
                return;
            }
            let Some(mob_effect) = picked else {
                return;
            };
            let Some(duration_draw) = site.affected_next_float(affected) else {
                return;
            };
            let Some(amplifier_draw) = site.affected_next_float(affected) else {
                return;
            };
            let seconds = crate::entity::post_attack::random_between(
                duration_draw,
                min_duration.calculate(level),
                max_duration.calculate(level),
            );
            let amplifier = crate::entity::post_attack::random_between(
                amplifier_draw,
                min_amplifier.calculate(level),
                max_amplifier.calculate(level),
            );
            site.add_effect(
                affected,
                mob_effect,
                (seconds * 20.0).round() as i32,
                amplifier.round().max(0.0) as i32,
            );
        }
        _ => {}
    }
}
