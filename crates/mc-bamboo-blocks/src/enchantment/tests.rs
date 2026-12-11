//! 核心附魔表的解析：覆盖全部原版写法，并且和生成器以前导出的三张表逐条等价。
//! Parsing the core enchantment table: every vanilla shape is covered and it matches the three
//! tables the generator used to export, entry by entry.

use mc_bamboo_data::{
    DamageCondition, LevelBasedValue, PostAttackCondition, ToolMatch,
    enchantment::{
        Chance, Condition, DamageSourcePredicate, EntityEffect, HolderSet, ItemPredicate,
        LevelValue, SlotGroup, Target, ValueEffect,
    },
};

use super::core;

fn same_level(model: &LevelValue, generated: &LevelBasedValue) -> bool {
    match (model, generated) {
        (LevelValue::Constant(a), LevelBasedValue::Constant(b)) => a == b,
        (
            LevelValue::Linear {
                base,
                per_level_above_first,
            },
            LevelBasedValue::Linear {
                base: b,
                per_level_above_first: p,
            },
        ) => base == b && per_level_above_first == p,
        (
            LevelValue::Fraction {
                numerator,
                denominator,
            },
            LevelBasedValue::Fraction {
                numerator: n,
                denominator: d,
            },
        ) => same_level(numerator, n) && same_level(denominator, d),
        (
            LevelValue::Clamped { value, min, max },
            LevelBasedValue::Clamped {
                value: v,
                min: a,
                max: b,
            },
        ) => same_level(value, v) && min == a && max == b,
        (LevelValue::LevelsSquared { added }, LevelBasedValue::LevelsSquared { added: a }) => {
            added == a
        }
        (LevelValue::Exponent { base, power }, LevelBasedValue::Exponent { base: b, power: p }) => {
            same_level(base, b) && same_level(power, p)
        }
        (
            LevelValue::Lookup { values, fallback },
            LevelBasedValue::Lookup {
                values: v,
                fallback: f,
            },
        ) => values.as_slice() == *v && same_level(fallback, f),
        _ => false,
    }
}

fn same_value(model: &ValueEffect, generated: &mc_bamboo_data::ValueEffect) -> bool {
    use mc_bamboo_data::ValueEffect as G;
    match (model, generated) {
        (ValueEffect::Add(a), G::Add(b))
        | (ValueEffect::Multiply(a), G::Multiply(b))
        | (ValueEffect::Set(a), G::Set(b))
        | (ValueEffect::RemoveBinomial(a), G::RemoveBinomial { chance: b }) => same_level(a, b),
        (
            ValueEffect::Exponential { base, exponent },
            G::Exponential {
                base: b,
                exponent: e,
            },
        ) => same_level(base, b) && same_level(exponent, e),
        (ValueEffect::AllOf(a), G::AllOf(b)) => {
            a.len() == b.len() && a.iter().zip(b.iter()).all(|(a, b)| same_value(a, b))
        }
        _ => false,
    }
}

fn same_damage_condition(model: &Condition, generated: &DamageCondition) -> bool {
    match (model, generated) {
        (Condition::AllOf(a), DamageCondition::AllOf(b))
        | (Condition::AnyOf(a), DamageCondition::AnyOf(b)) => {
            a.len() == b.len()
                && a.iter()
                    .zip(b.iter())
                    .all(|(a, b)| same_damage_condition(a, b))
        }
        (Condition::Inverted(a), DamageCondition::Inverted(b)) => same_damage_condition(a, b),
        (Condition::DamageSourceProperties(Some(predicate)), DamageCondition::Tags(expected))
            if matches!(
                **predicate,
                DamageSourcePredicate {
                    direct_entity: None,
                    source_entity: None,
                    is_direct: None,
                    ..
                }
            ) =>
        {
            let tags = &predicate.tags;
            tags.len() == expected.len()
                && tags
                    .iter()
                    .zip(expected.iter())
                    .all(|((tag, want), (name, wanted))| tag == name && want == wanted)
        }
        _ => false,
    }
}

fn same_tool(model: &Condition, generated: &ToolMatch) -> bool {
    match (model, generated) {
        (Condition::MatchTool(None), ToolMatch::Any) => true,
        (Condition::MatchTool(Some(predicate)), generated) => {
            let ItemPredicate { items, .. } = &**predicate;
            match (items, generated) {
                (None, ToolMatch::Any) => true,
                (Some(HolderSet::Tag(tag)), ToolMatch::Tag(expected)) => tag == expected.name,
                (Some(HolderSet::Ids(ids)), ToolMatch::Items(expected)) => {
                    ids.as_slice() == *expected
                }
                _ => false,
            }
        }
        (Condition::Inverted(a), ToolMatch::Inverted(b)) => same_tool(a, b),
        (Condition::AllOf(a), ToolMatch::AllOf(b)) | (Condition::AnyOf(a), ToolMatch::AnyOf(b)) => {
            a.len() == b.len() && a.iter().zip(b.iter()).all(|(a, b)| same_tool(a, b))
        }
        _ => false,
    }
}

fn slot_ids(slots: &[SlotGroup]) -> Vec<i32> {
    slots
        .iter()
        .map(|slot| SlotGroup::ALL.iter().position(|s| s == slot).unwrap() as i32)
        .collect()
}

fn same_target(model: Target, generated: mc_bamboo_data::EnchantmentTarget) -> bool {
    use mc_bamboo_data::EnchantmentTarget as G;
    matches!(
        (model, generated),
        (Target::Attacker, G::Attacker)
            | (Target::DamagingEntity, G::DamagingEntity)
            | (Target::Victim, G::Victim)
    )
}

/// 原版 43 个附魔都能解析，键和核心表顺序相同，没有一处没建模的写法。
///
/// All 43 vanilla enchantments parse, keys in core order, with no shape left unmodelled.
#[test]
fn every_vanilla_enchantment_parses_without_gaps() {
    let table = core();
    let keys = mc_bamboo_data::keyed::core_keys(mc_bamboo_data::keyed::ENCHANTMENT);
    assert_eq!(table.enchantments.len(), 43);
    assert_eq!(table.enchantments.len(), keys.len());
    for (enchantment, key) in table.enchantments.iter().zip(keys) {
        assert_eq!(enchantment.key, *key);
        assert!(
            enchantment.unsupported.is_empty(),
            "{key}: {:?}",
            enchantment.unsupported
        );
        assert!(enchantment.max_level >= 1, "{key}");
        assert!(!enchantment.slots.is_empty(), "{key}");
    }
    let sharpness = table.get(table.id("minecraft:sharpness").unwrap()).unwrap();
    assert_eq!(sharpness.max_level, 5);
    assert_eq!(sharpness.min_cost_at(2), 1 + 11);
    assert_eq!(sharpness.anvil_cost, 1);
    assert_eq!(
        sharpness.exclusive_set,
        HolderSet::Tag("minecraft:exclusive_set/damage".to_owned())
    );
    let mending = table.get(table.id("minecraft:mending").unwrap()).unwrap();
    assert_eq!(mending.effects.repair_with_xp.len(), 1);
    let binding = table
        .get(table.id("minecraft:binding_curse").unwrap())
        .unwrap();
    assert!(binding.effects.prevent_armor_change);
}

/// 减伤和免疫和以前导出的 `DAMAGE_ENCHANTMENTS` 等价。
///
/// Protection and immunity equal the formerly exported `DAMAGE_ENCHANTMENTS`.
#[test]
fn damage_protection_matches_the_generated_table() {
    let table = core();
    let mut seen = 0;
    for (id, enchantment) in table.enchantments.iter().enumerate() {
        let effects = &enchantment.effects;
        let generated = mc_bamboo_data::damage_enchantments::DAMAGE_ENCHANTMENTS
            .iter()
            .find(|entry| entry.enchantment == id as i32);
        let Some(generated) = generated else {
            assert!(effects.damage_protection.is_empty() && effects.damage_immunity.is_empty());
            continue;
        };
        seen += 1;
        assert_eq!(
            slot_ids(&enchantment.slots),
            generated.slots,
            "{}",
            enchantment.key
        );
        assert_eq!(effects.damage_protection.len(), generated.protection.len());
        for (model, generated) in effects.damage_protection.iter().zip(generated.protection) {
            assert!(
                same_value(&model.effect, &generated.effect),
                "{}",
                enchantment.key
            );
            match (&model.requirements, &generated.requirement) {
                (None, None) => {}
                (Some(a), Some(b)) => assert!(same_damage_condition(a, b), "{}", enchantment.key),
                _ => panic!("{}", enchantment.key),
            }
        }
        assert_eq!(effects.damage_immunity.len(), generated.immunity.len());
        for (model, generated) in effects.damage_immunity.iter().zip(generated.immunity) {
            match (&model.requirements, generated) {
                (None, None) => {}
                (Some(a), Some(b)) => assert!(same_damage_condition(a, b), "{}", enchantment.key),
                _ => panic!("{}", enchantment.key),
            }
        }
    }
    assert_eq!(
        seen,
        mc_bamboo_data::damage_enchantments::DAMAGE_ENCHANTMENTS.len()
    );
}

/// 耐久消耗和以前导出的 `ITEM_DAMAGE` 等价。
///
/// Item damage equals the formerly exported `ITEM_DAMAGE`.
#[test]
fn item_damage_matches_the_generated_table() {
    let table = core();
    let mut seen = 0;
    for (id, enchantment) in table.enchantments.iter().enumerate() {
        let effects = &enchantment.effects.item_damage;
        let generated = mc_bamboo_data::item_damage::ITEM_DAMAGE
            .iter()
            .find(|entry| entry.enchantment == id as i32);
        let Some(generated) = generated else {
            assert!(effects.is_empty(), "{}", enchantment.key);
            continue;
        };
        seen += 1;
        assert_eq!(effects.len(), generated.effects.len());
        for (model, generated) in effects.iter().zip(generated.effects) {
            assert!(same_value(&model.effect, &generated.effect));
            match (&model.requirements, &generated.requirement) {
                (None, None) => {}
                (Some(a), Some(b)) => assert!(same_tool(a, b), "{}", enchantment.key),
                _ => panic!("{}", enchantment.key),
            }
        }
    }
    assert_eq!(seen, mc_bamboo_data::item_damage::ITEM_DAMAGE.len());
}

/// 攻击后效果和以前导出的 `POST_ATTACK` 等价：被打者一侧逐条相同，攻击者一侧至少类型名相同。
///
/// Post-attack effects equal the formerly exported `POST_ATTACK`: the victim side entry by entry,
/// the attacker side at least by type name.
#[test]
fn post_attack_matches_the_generated_table() {
    fn same_effect(model: &EntityEffect, generated: &mc_bamboo_data::EntityEffect) -> bool {
        use mc_bamboo_data::EntityEffect as G;
        match (model, generated) {
            (EntityEffect::AllOf(a), G::AllOf(b)) => {
                a.len() == b.len() && a.iter().zip(b.iter()).all(|(a, b)| same_effect(a, b))
            }
            (
                EntityEffect::DamageEntity {
                    min_damage,
                    max_damage,
                    damage_type,
                },
                G::DamageEntity {
                    damage_type: t,
                    min_damage: a,
                    max_damage: b,
                },
            ) => damage_type == t && same_level(min_damage, a) && same_level(max_damage, b),
            (EntityEffect::ChangeItemDamage(a), G::ChangeItemDamage { amount }) => {
                same_level(a, amount)
            }
            (model, G::Dedicated(name)) => {
                let model = match model {
                    EntityEffect::AllOf(_) => "minecraft:all_of",
                    EntityEffect::ApplyMobEffect { .. } => "minecraft:apply_mob_effect",
                    EntityEffect::Explode(_) => "minecraft:explode",
                    EntityEffect::Ignite(_) => "minecraft:ignite",
                    EntityEffect::SummonEntity { .. } => "minecraft:summon_entity",
                    EntityEffect::PlaySound { .. } => "minecraft:play_sound",
                    _ => "",
                };
                model == *name
            }
            _ => false,
        }
    }
    let table = core();
    let mut seen = 0;
    for (id, enchantment) in table.enchantments.iter().enumerate() {
        let effects = &enchantment.effects.post_attack;
        let generated = mc_bamboo_data::post_attack::POST_ATTACK
            .iter()
            .find(|entry| entry.enchantment == id as i32);
        let Some(generated) = generated else {
            assert!(effects.is_empty(), "{}", enchantment.key);
            continue;
        };
        seen += 1;
        assert_eq!(slot_ids(&enchantment.slots), generated.slots);
        assert_eq!(
            effects.len(),
            generated.effects.len(),
            "{}",
            enchantment.key
        );
        for (model, generated) in effects.iter().zip(generated.effects) {
            assert!(same_target(model.enchanted, generated.enchanted));
            assert!(same_target(model.affected, generated.affected));
            assert!(
                same_effect(&model.effect, &generated.effect),
                "{}: {:?} / {:?}",
                enchantment.key,
                model.effect,
                generated.effect
            );
            match (&model.requirements, &generated.requirement) {
                (None, None) => {}
                (
                    Some(Condition::RandomChance(Chance::EnchantmentLevel(a))),
                    Some(PostAttackCondition::RandomChance(b)),
                ) => {
                    assert!(same_level(a, b), "{}", enchantment.key);
                }
                (Some(_), Some(PostAttackCondition::Dedicated)) => {}
                other => panic!("{}: {other:?}", enchantment.key),
            }
        }
    }
    assert_eq!(seen, mc_bamboo_data::post_attack::POST_ATTACK.len());
}
