//! 核心附魔表的解析：覆盖全部原版写法，几处有代表性的效果和官方数据包逐字段相同。
//! Parsing the core enchantment table: every vanilla shape is covered, and a few representative
//! effects equal the official data pack field by field.

use mc_bamboo_data::enchantment::{
    Chance, Condition, DamageSourcePredicate, EntityEffect, HolderSet, ItemPredicate, LevelValue,
    SlotGroup, Target, ValueEffect,
};

use super::core;

fn linear(base: f32, per_level_above_first: f32) -> LevelValue {
    LevelValue::Linear {
        base,
        per_level_above_first,
    }
}

fn enchantment(key: &str) -> &'static mc_bamboo_data::enchantment::Enchantment {
    let table = core();
    table.get(table.id(key).unwrap()).unwrap()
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
    let sharpness = enchantment("minecraft:sharpness");
    assert_eq!(sharpness.max_level, 5);
    assert_eq!(sharpness.min_cost_at(2), 1 + 11);
    assert_eq!(sharpness.anvil_cost, 1);
    assert_eq!(
        sharpness.exclusive_set,
        HolderSet::Tag("minecraft:exclusive_set/damage".to_owned())
    );
    assert_eq!(
        enchantment("minecraft:mending")
            .effects
            .repair_with_xp
            .len(),
        1
    );
    assert!(
        enchantment("minecraft:binding_curse")
            .effects
            .prevent_armor_change
    );
}

/// `data/minecraft/enchantment/blast_protection.json`：盔甲槽，`add linear(2, 2)`，条件是
/// `#is_explosion` 且不是 `#bypasses_invulnerability`。
///
/// `data/minecraft/enchantment/blast_protection.json`: the armor slot, `add linear(2, 2)`, on
/// `#is_explosion` and not `#bypasses_invulnerability`.
#[test]
fn blast_protection_matches_the_official_file() {
    let blast = enchantment("minecraft:blast_protection");
    assert_eq!(blast.slots, [SlotGroup::Armor]);
    let [effect] = blast.effects.damage_protection.as_slice() else {
        panic!("one damage_protection effect");
    };
    assert_eq!(effect.effect, ValueEffect::Add(linear(2.0, 2.0)));
    let Some(Condition::DamageSourceProperties(Some(predicate))) = &effect.requirements else {
        panic!("damage_source_properties");
    };
    assert_eq!(
        **predicate,
        DamageSourcePredicate {
            tags: vec![
                ("minecraft:is_explosion".to_owned(), true),
                ("minecraft:bypasses_invulnerability".to_owned(), false),
            ],
            ..Default::default()
        }
    );
}

/// `unbreaking.json`：两条 `remove_binomial`，盔甲上是 `(2 + 2(l-1)) / (10 + 5(l-1))`，其他物品
/// 是 `(1 + (l-1)) / (2 + (l-1))`，靠 `match_tool` 的 `#enchantable/armor` 和它的反面分开。
///
/// `unbreaking.json`: two `remove_binomial` effects, `(2 + 2(l-1)) / (10 + 5(l-1))` on armour and
/// `(1 + (l-1)) / (2 + (l-1))` otherwise, split by `match_tool` on `#enchantable/armor` and its
/// inverse.
#[test]
fn unbreaking_matches_the_official_file() {
    let unbreaking = enchantment("minecraft:unbreaking");
    let [armor, other] = unbreaking.effects.item_damage.as_slice() else {
        panic!("two item_damage effects");
    };
    let fraction = |numerator, denominator| {
        ValueEffect::RemoveBinomial(LevelValue::Fraction {
            numerator: Box::new(numerator),
            denominator: Box::new(denominator),
        })
    };
    assert_eq!(armor.effect, fraction(linear(2.0, 2.0), linear(10.0, 5.0)));
    assert_eq!(other.effect, fraction(linear(1.0, 1.0), linear(2.0, 1.0)));
    let armor_tag = Some(HolderSet::Tag("minecraft:enchantable/armor".to_owned()));
    let Some(Condition::MatchTool(Some(predicate))) = &armor.requirements else {
        panic!("match_tool");
    };
    assert_eq!(predicate.items, armor_tag);
    let Some(Condition::Inverted(inner)) = &other.requirements else {
        panic!("inverted");
    };
    let Condition::MatchTool(Some(predicate)) = &**inner else {
        panic!("match_tool");
    };
    let ItemPredicate { items, .. } = &**predicate;
    assert_eq!(*items, armor_tag);
}

/// `thorns.json`：被打者一侧，`random_chance` 按 `enchantment_level linear(0.15, 0.15)`，命中后对
/// 攻击者 `damage_entity thorns 1..5` 再 `change_item_damage 2`。
///
/// `thorns.json`: the victim side, `random_chance` over `enchantment_level linear(0.15, 0.15)`,
/// then `damage_entity thorns 1..5` on the attacker and `change_item_damage 2`.
#[test]
fn thorns_matches_the_official_file() {
    let thorns = enchantment("minecraft:thorns");
    let [effect] = thorns.effects.post_attack.as_slice() else {
        panic!("one post_attack effect");
    };
    assert_eq!(effect.enchanted, Target::Victim);
    assert_eq!(effect.affected, Target::Attacker);
    assert_eq!(
        effect.requirements,
        Some(Condition::RandomChance(Chance::EnchantmentLevel(linear(
            0.15, 0.15
        ))))
    );
    assert_eq!(
        effect.effect,
        EntityEffect::AllOf(vec![
            EntityEffect::DamageEntity {
                min_damage: LevelValue::Constant(1.0),
                max_damage: LevelValue::Constant(5.0),
                damage_type: "minecraft:thorns".to_owned(),
            },
            EntityEffect::ChangeItemDamage(LevelValue::Constant(2.0)),
        ])
    );
}

fn enchanted(item: i32, levels: &[(&str, i32)]) -> mc_bamboo_protocol::item::ItemStack {
    use mc_bamboo_protocol::components::{ComponentPatch, ComponentValue, PatchEntry};
    let mut stack = mc_bamboo_protocol::item::ItemStack::new(item, 1);
    let mut patch = ComponentPatch::default();
    patch.put(
        mc_bamboo_data::registries::data_component_type::ENCHANTMENTS,
        PatchEntry::Set(ComponentValue::Enchantments(
            levels
                .iter()
                .map(|&(name, level)| (core().id(name).expect("vanilla enchantment"), level))
                .collect(),
        )),
    );
    let (added, removed) = patch.to_opaque();
    stack.added = added;
    stack.removed = removed;
    stack
}

/// 攻击一侧按定义求值：击退 `linear(1, 1)`、破甲 `linear(-0.15, -0.15)`、致密 `linear(0.5, 0.5)`，
/// 亡灵杀手只对 `#sensitive_to_smite` 的目标加 `linear(2.5, 2.5)`（官方数据包）。
///
/// The attack side evaluates definitions: knockback `linear(1, 1)`, breach
/// `linear(-0.15, -0.15)`, density `linear(0.5, 0.5)`, and smite adds `linear(2.5, 2.5)` only
/// against `#sensitive_to_smite` (official data pack).
#[test]
fn attack_effects_follow_the_definitions() {
    use super::attack::{
        Struck, armor_effectiveness_offset, damage_bonus, knockback, smash_damage_per_fallen_block,
    };
    use crate::entity::mob::DamageKind;
    use mc_bamboo_data::{items, registries::entity_type};

    let kind = DamageKind::PlayerAttack;
    let sword = enchanted(
        items::IRON_SWORD,
        &[("minecraft:knockback", 2), ("minecraft:smite", 3)],
    );
    assert_eq!(knockback(&sword, None, kind, 0.5), 2.5);
    let zombie = Struck::of_type(entity_type::ZOMBIE);
    let cow = Struck::of_type(entity_type::COW);
    assert_eq!(damage_bonus(&sword, &zombie, kind), 7.5);
    assert_eq!(damage_bonus(&sword, &cow, kind), 0.0);
    let mace = enchanted(
        items::MACE,
        &[("minecraft:breach", 3), ("minecraft:density", 2)],
    );
    assert!((armor_effectiveness_offset(&mace, None, kind) + 0.45).abs() < 1e-6);
    assert_eq!(
        smash_damage_per_fallen_block(&mace, None, DamageKind::Mace),
        1.0
    );
    let plain = mc_bamboo_protocol::item::ItemStack::new(items::IRON_SWORD, 1);
    assert_eq!(knockback(&plain, None, kind, 0.5), 0.5);
    assert_eq!(damage_bonus(&plain, &zombie, kind), 0.0);
}

/// 实体 / 物品上下文的值效果按定义求值，数值来自官方数据包：多重射击 `projectile_count`
/// `linear(2, 2)` 加在 1 上、`projectile_spread` `linear(10, 10)`；快速装填 `crossbow_charge_time`
/// `linear(-0.25, -0.25)`；激流 `trident_spin_attack_strength` `linear(1.5, 0.75)` 和按等级挑的
/// `trident_sound`；忠诚 `linear(1, 1)`；穿透 `linear(1, 1)`；无限只对 `minecraft:arrow` 弹药
/// `set 0`；饵钓 `linear(5, 5)` 秒；海之眷顾 `linear(1, 1)`；火矢 `ignite 100` 秒。
///
/// Value effects in entity and item context follow the definitions, numbers from the official
/// data pack.
#[test]
fn entity_and_item_context_effects_follow_the_definitions() {
    use super::attack::Struck;
    use super::entity::{
        modify_entity_value, modify_tool_value, modify_unfiltered, pick_highest_level,
        projectile_spawned_fire_ticks,
    };
    use mc_bamboo_data::{items, registries::entity_type, variant::SoundRef};
    use mc_bamboo_protocol::item::ItemStack;

    let player = Struck::of_type(entity_type::PLAYER);
    let crossbow = enchanted(
        items::CROSSBOW,
        &[
            ("minecraft:multishot", 1),
            ("minecraft:quick_charge", 2),
            ("minecraft:piercing", 4),
        ],
    );
    assert_eq!(
        modify_entity_value(&crossbow, |e| &e.projectile_count, &player, 1.0),
        3.0
    );
    assert_eq!(
        modify_entity_value(&crossbow, |e| &e.projectile_spread, &player, 0.0),
        10.0
    );
    assert_eq!(
        modify_unfiltered(&crossbow, |e| e.crossbow_charge_time.as_ref(), 1.25),
        0.75
    );
    let arrow = ItemStack::new(items::ARROW, 1);
    assert_eq!(
        modify_tool_value(&crossbow, &arrow, |e| &e.projectile_piercing, 0.0),
        4.0
    );

    let trident = enchanted(
        items::TRIDENT,
        &[("minecraft:riptide", 2), ("minecraft:loyalty", 3)],
    );
    assert_eq!(
        modify_unfiltered(&trident, |e| e.trident_spin_attack_strength.as_ref(), 0.0),
        2.25
    );
    assert_eq!(
        modify_entity_value(
            &trident,
            |e| &e.trident_return_acceleration,
            &Struck::of_type(entity_type::TRIDENT),
            0.0
        ),
        3.0
    );
    let sound = pick_highest_level(&trident, |e| &e.trident_sound, |sound| sound.cloned());
    assert_eq!(
        sound,
        Some(SoundRef::Registered("minecraft:item.trident.riptide_2"))
    );
    let plain = ItemStack::new(items::TRIDENT, 1);
    assert!(pick_highest_level(
        &plain,
        |e| &e.trident_sound,
        |sound| sound.is_none()
    ));

    let bow = enchanted(
        items::BOW,
        &[("minecraft:infinity", 1), ("minecraft:flame", 1)],
    );
    let spectral = ItemStack::new(items::SPECTRAL_ARROW, 1);
    assert_eq!(modify_tool_value(&bow, &arrow, |e| &e.ammo_use, 1.0), 0.0);
    assert_eq!(
        modify_tool_value(&bow, &spectral, |e| &e.ammo_use, 1.0),
        1.0
    );
    assert_eq!(
        projectile_spawned_fire_ticks(&bow, &Struck::of_type(entity_type::ARROW)),
        2000
    );

    let rod = enchanted(
        items::FISHING_ROD,
        &[("minecraft:lure", 3), ("minecraft:luck_of_the_sea", 2)],
    );
    assert_eq!(
        modify_entity_value(&rod, |e| &e.fishing_time_reduction, &player, 0.0),
        15.0
    );
    assert_eq!(
        modify_entity_value(&rod, |e| &e.fishing_luck_bonus, &player, 0.0),
        2.0
    );
}
