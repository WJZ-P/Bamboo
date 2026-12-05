// 这个文件由 mc-bamboo-vanilla 生成，不要手动修改。

use crate::{
    EnchantmentTarget, EntityEffect, LevelBasedValue, PostAttackCondition, PostAttackEffect,
    PostAttackEnchantment,
};

/// 带 `minecraft:post_attack` 效果的附魔。顺序是附魔名字的字典序，查找按注册表 ID。
pub static POST_ATTACK: &[PostAttackEnchantment] = &[
    PostAttackEnchantment {
        enchantment: 1,
        slots: &[1],
        effects: &[
            PostAttackEffect {
                enchanted: EnchantmentTarget::Attacker,
                affected: EnchantmentTarget::Victim,
                effect: EntityEffect::Dedicated("minecraft:apply_mob_effect"),
                requirement: Some(PostAttackCondition::Dedicated),
            },
        ],
    },
    PostAttackEnchantment {
        enchantment: 5,
        slots: &[1],
        effects: &[
            PostAttackEffect {
                enchanted: EnchantmentTarget::Attacker,
                affected: EnchantmentTarget::Victim,
                effect: EntityEffect::AllOf(&[EntityEffect::Dedicated("minecraft:summon_entity"), EntityEffect::Dedicated("minecraft:play_sound")]),
                requirement: Some(PostAttackCondition::Dedicated),
            },
        ],
    },
    PostAttackEnchantment {
        enchantment: 10,
        slots: &[1],
        effects: &[
            PostAttackEffect {
                enchanted: EnchantmentTarget::Attacker,
                affected: EnchantmentTarget::Victim,
                effect: EntityEffect::Dedicated("minecraft:ignite"),
                requirement: Some(PostAttackCondition::Dedicated),
            },
        ],
    },
    PostAttackEnchantment {
        enchantment: 39,
        slots: &[0],
        effects: &[
            PostAttackEffect {
                enchanted: EnchantmentTarget::Victim,
                affected: EnchantmentTarget::Attacker,
                effect: EntityEffect::AllOf(&[EntityEffect::DamageEntity { damage_type: "minecraft:thorns", min_damage: LevelBasedValue::Constant(1.0), max_damage: LevelBasedValue::Constant(5.0) }, EntityEffect::ChangeItemDamage { amount: LevelBasedValue::Constant(2.0) }]),
                requirement: Some(PostAttackCondition::RandomChance(LevelBasedValue::Linear { base: 0.15, per_level_above_first: 0.15 })),
            },
        ],
    },
    PostAttackEnchantment {
        enchantment: 42,
        slots: &[1],
        effects: &[
            PostAttackEffect {
                enchanted: EnchantmentTarget::Attacker,
                affected: EnchantmentTarget::Attacker,
                effect: EntityEffect::Dedicated("minecraft:explode"),
                requirement: Some(PostAttackCondition::Dedicated),
            },
        ],
    },
];
