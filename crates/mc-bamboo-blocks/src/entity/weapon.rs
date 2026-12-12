//! 武器附魔的命中加成和命中后效果。 / Weapon enchantment damage and post-hit effects.
use super::{JavaRandom, arrow::enchantment_level, mob::effects::EffectInstance};
use crate::World;
use mc_bamboo_data::registries::mob_effect;
use mc_bamboo_protocol::item::ItemStack;

/// `EntityTypePredicate.of(entityTypes, tag)`: whether the target type is in a tag.
fn entity_in_tag(name: &str, entity_type: i32) -> bool {
    mc_bamboo_data::in_tag("minecraft:entity_type", name, entity_type)
}

/// `EnchantmentHelper.modifyDamage`：锋利无条件，亡灵杀手 / 节肢杀手 / 穿刺看
/// 目标类型。返回加在 `baseDamage` 上的总和，即
/// `getEnchantedDamage − baseDamage`。目标不是 `LivingEntity` 时（例如船）依然
/// 按目标实体类型过一遍条件，官方 `Player.attack` 不会因为目标不是生物而跳过
/// `magicBoost`。
///
/// `EnchantmentHelper.modifyDamage`: Sharpness is unconditional; Smite, Bane of
/// Arthropods and Impaling depend on the target type. Returns the sum added to
/// `baseDamage`. A non-living target such as a boat still goes through the same
/// target-type conditions: vanilla `Player.attack` does not skip `magicBoost`
/// for entities that are not `LivingEntity`.
pub fn damage_bonus(held: &ItemStack, entity_type: i32) -> f32 {
    let mut bonus = 0.0;
    let sharpness = enchantment_level(held, "minecraft:sharpness");
    if sharpness > 0 {
        // `LevelBasedValue.Linear(1.0, 0.5)`。
        bonus += 1.0 + 0.5 * (sharpness - 1) as f32;
    }
    if entity_in_tag("minecraft:sensitive_to_smite", entity_type) {
        let smite = enchantment_level(held, "minecraft:smite");
        if smite > 0 {
            bonus += 2.5 * smite as f32;
        }
    }
    if entity_in_tag("minecraft:sensitive_to_bane_of_arthropods", entity_type) {
        let bane = enchantment_level(held, "minecraft:bane_of_arthropods");
        if bane > 0 {
            bonus += 2.5 * bane as f32;
        }
    }
    // 26.3 `Enchantments.bootstrap` 给穿刺注册了 `DAMAGE` 组件，条件是
    // `THIS_ENTITY` 在 `sensitive_to_impaling` 里，线性每级 2.5。船不在这个标签里。
    //
    // 26.3 `Enchantments.bootstrap` registers Impaling's `DAMAGE` effect with a
    // `THIS_ENTITY` predicate on `sensitive_to_impaling`, 2.5 per level.
    if entity_in_tag("minecraft:sensitive_to_impaling", entity_type) {
        let impaling = enchantment_level(held, "minecraft:impaling");
        if impaling > 0 {
            bonus += 2.5 * impaling as f32;
        }
    }
    bonus
}

/// `EnchantmentHelper.doPostAttackEffectsWithItemSource`：火焰附加点燃目标，
/// 节肢杀手给节肢目标挂缓慢 IV。
///
/// `EnchantmentHelper.doPostAttackEffectsWithItemSource`: Fire Aspect ignites
/// the target and Bane of Arthropods applies Slowness IV to arthropods.
pub fn post_attack_effects(
    world: &mut World<'_>,
    entity_id: i32,
    held: &ItemStack,
    entity_type: i32,
    is_player: bool,
    attacker: Option<super::EntityUid>,
) {
    let fire = enchantment_level(held, "minecraft:fire_aspect");
    if fire > 0 {
        // `Ignite(LevelBasedValue.perLevel(4.0F))` → 4×等级 秒 → ×20 刻。
        world.ignite_after_hit(
            entity_id,
            is_player,
            fire * 80,
            super::hooks::CombustCause::Enchantment,
            attacker,
        );
    }
    let bane = enchantment_level(held, "minecraft:bane_of_arthropods");
    if bane > 0 && entity_in_tag("minecraft:sensitive_to_bane_of_arthropods", entity_type) {
        let drawn = world.with_mob_random(entity_id, |random| bane_slowness(random, bane));
        if let Some((ticks, amplifier)) = drawn {
            world.add_mob_effect(
                entity_id,
                EffectInstance::with_amplifier(mob_effect::SLOWNESS, ticks, amplifier),
            );
        }
    }
}

/// `ApplyMobEffect` 给节肢杀手挂的缓慢 IV：三次取数都用受害者自己的随机源，
/// 顺序是 `getRandomElement`、时长、等级。单元素 `HolderSet` 也消费一次
/// `nextInt(1)`，已由 `HolderSet.Direct.getRandomElement` → `Util.getRandomSafe`
/// → `Util.getRandom`（`list.get(random.nextInt(list.size()))`）确认，不是推断；
/// 时长、等级各取一次 `Mth.randomBetween` 的 `nextFloat`。时长
/// `[1.5, 1.5 + 0.5×(L−1)]` 秒 ×20 取整，等级 `[3, 3]`。
///
/// The Slowness IV `ApplyMobEffect` applies for Bane of Arthropods: three draws
/// from the victim's own random, in vanilla order — `getRandomElement`, duration,
/// amplifier. A single-element `HolderSet` still consumes `nextInt(1)`, confirmed
/// by `HolderSet.Direct.getRandomElement` → `Util.getRandomSafe` →
/// `Util.getRandom` (`list.get(random.nextInt(list.size()))`), not inferred; the
/// duration and amplifier each take one `Mth.randomBetween` `nextFloat`. Duration
/// is `[1.5, 1.5 + 0.5×(L−1)]` seconds ×20, rounded; amplifier is 3.
pub fn bane_slowness(random: &mut JavaRandom, level: i32) -> (i32, i32) {
    let min_seconds = 1.5_f32;
    let max_seconds = 1.5 + 0.5 * (level - 1) as f32;
    let min_amplifier = 3.0_f32;
    let max_amplifier = 3.0_f32;
    let _ = random.next_int_bounded(1);
    let duration = random.next_float() * (max_seconds - min_seconds) + min_seconds;
    let amplifier = random.next_float() * (max_amplifier - min_amplifier) + min_amplifier;
    (
        (duration * 20.0).round() as i32,
        amplifier.round().max(0.0) as i32,
    )
}
