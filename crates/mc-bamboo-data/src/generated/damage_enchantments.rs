// 这个文件由 mc-bamboo-vanilla 生成，不要手动修改。

use crate::{
    DamageCondition, DamageEnchantment, DamageProtectionEffect, LevelBasedValue, ValueEffect,
};

/// 带 `minecraft:damage_protection` 或 `minecraft:damage_immunity` 效果的附魔。顺序是附魔名字的
/// 字典序，查找按注册表 ID。
pub static DAMAGE_ENCHANTMENTS: &[DamageEnchantment] = &[
    DamageEnchantment {
        enchantment: 3,
        slots: &[8],
        protection: &[
            DamageProtectionEffect {
                effect: ValueEffect::Add(LevelBasedValue::Linear { base: 2.0, per_level_above_first: 2.0 }),
                requirement: Some(DamageCondition::Tags(&[("minecraft:is_explosion", true), ("minecraft:bypasses_invulnerability", false)])),
            },
        ],
        immunity: &[],
    },
    DamageEnchantment {
        enchantment: 9,
        slots: &[8],
        protection: &[
            DamageProtectionEffect {
                effect: ValueEffect::Add(LevelBasedValue::Linear { base: 3.0, per_level_above_first: 3.0 }),
                requirement: Some(DamageCondition::Tags(&[("minecraft:is_fall", true), ("minecraft:bypasses_invulnerability", false)])),
            },
        ],
        immunity: &[],
    },
    DamageEnchantment {
        enchantment: 11,
        slots: &[8],
        protection: &[
            DamageProtectionEffect {
                effect: ValueEffect::Add(LevelBasedValue::Linear { base: 2.0, per_level_above_first: 2.0 }),
                requirement: Some(DamageCondition::Tags(&[("minecraft:is_fire", true), ("minecraft:bypasses_invulnerability", false)])),
            },
        ],
        immunity: &[],
    },
    DamageEnchantment {
        enchantment: 14,
        slots: &[4],
        protection: &[],
        immunity: &[
            Some(DamageCondition::Tags(&[("minecraft:burn_from_stepping", true), ("minecraft:bypasses_invulnerability", false)])),
        ],
    },
    DamageEnchantment {
        enchantment: 27,
        slots: &[8],
        protection: &[
            DamageProtectionEffect {
                effect: ValueEffect::Add(LevelBasedValue::Linear { base: 2.0, per_level_above_first: 2.0 }),
                requirement: Some(DamageCondition::Tags(&[("minecraft:is_projectile", true), ("minecraft:bypasses_invulnerability", false)])),
            },
        ],
        immunity: &[],
    },
    DamageEnchantment {
        enchantment: 28,
        slots: &[8],
        protection: &[
            DamageProtectionEffect {
                effect: ValueEffect::Add(LevelBasedValue::Linear { base: 1.0, per_level_above_first: 1.0 }),
                requirement: Some(DamageCondition::Tags(&[("minecraft:bypasses_invulnerability", false)])),
            },
        ],
        immunity: &[],
    },
];
