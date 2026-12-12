//! 实体上下文和物品上下文里的值效果：射弹数量、散布、穿透、弹药消耗、忠诚、钓鱼、弩的装填
//! 时间、激流强度，以及按最高等级挑列表元素的 `pickHighestLevel`。
//!
//! 官方 `Enchantment.modifyEntityFilteredValue` 的条件上下文是 `entityContext`（`THIS_ENTITY` 是
//! 持有者，`ORIGIN` 是它的位置）；`modifyItemFilteredCount` 的是 `itemContext`（`TOOL` 是调用方给
//! 的物品，比如穿透和弹药消耗看的是弹药而不是弓）；`modifyUnfilteredValue` 没有条件。
//!
//! Value effects in entity and item context: projectile count, spread, piercing, ammo use, loyalty,
//! fishing, crossbow charge time, riptide strength, and `pickHighestLevel`, which picks a list
//! element by the highest level.
//!
//! Official `Enchantment.modifyEntityFilteredValue` tests conditions in `entityContext`
//! (`THIS_ENTITY` is the holder, `ORIGIN` its position); `modifyItemFilteredCount` in
//! `itemContext` (`TOOL` is the stack the caller gives, e.g. piercing and ammo use look at the
//! ammo, not the bow); `modifyUnfilteredValue` has no conditions.

use mc_bamboo_data::enchantment::{Conditional, Effects, EntityEffect, EntityTarget, ValueEffect};
use mc_bamboo_protocol::item::ItemStack;

use super::attack::Struck;
use super::eval::{self, EntityFacts, Facts};

/// 实体上下文。 / Entity context.
struct EntityContext<'a> {
    holder: &'a Struck,
    random: &'a mut dyn FnMut() -> f32,
}

impl Facts for EntityContext<'_> {
    fn entity(&self, target: EntityTarget) -> Option<&dyn EntityFacts> {
        (target == EntityTarget::This).then_some(self.holder as &dyn EntityFacts)
    }
    fn origin(&self) -> Option<[f64; 3]> {
        Some(self.holder.position)
    }
    fn random_float(&mut self) -> f32 {
        (self.random)()
    }
}

/// 物品上下文，`TOOL` 是调用方给的物品。 / Item context; `TOOL` is the stack the caller gives.
struct ToolContext<'a> {
    tool: &'a ItemStack,
    random: &'a mut dyn FnMut() -> f32,
}

impl Facts for ToolContext<'_> {
    fn entity(&self, _target: EntityTarget) -> Option<&dyn EntityFacts> {
        None
    }
    fn tool(&self) -> Option<&ItemStack> {
        Some(self.tool)
    }
    fn random_float(&mut self) -> f32 {
        (self.random)()
    }
}

/// 按 `held` 上附魔的顺序，让每个附魔里 `select` 选出的值效果改 `value`，条件在 `facts` 里求值。
///
/// Let every enchantment on `held`, in component order, change `value` with the value effects
/// `select` picks, conditions tested against `facts`.
fn modify(
    held: &ItemStack,
    select: &dyn Fn(&Effects) -> &[Conditional<ValueEffect>],
    facts: &mut dyn Facts,
    value: f32,
) -> f32 {
    let mut value = value;
    super::with_table(|table| {
        crate::entity::mob::damage::for_each_enchantment(held, |id, level| {
            let Some(definition) = table.get(id) else {
                return;
            };
            for effect in select(&definition.effects) {
                if effect
                    .requirements
                    .as_ref()
                    .is_none_or(|condition| eval::test(condition, level, facts))
                {
                    value = eval::apply_value(&effect.effect, level, None, value);
                }
            }
        });
    });
    value
}

/// `Enchantment.modifyEntityFilteredValue`：持有者是 `holder`。
///
/// `Enchantment.modifyEntityFilteredValue` with `holder` as the holder.
pub fn modify_entity_value(
    held: &ItemStack,
    select: impl Fn(&Effects) -> &[Conditional<ValueEffect>],
    holder: &Struck,
    value: f32,
    level_random: &mut dyn FnMut() -> f32,
) -> f32 {
    let random = level_random;
    let mut facts = EntityContext { holder, random };
    modify(held, &select, &mut facts, value)
}

/// `Enchantment.modifyItemFilteredCount`：遍历 `enchanted` 上的附魔，`TOOL` 是 `tool`。
///
/// `Enchantment.modifyItemFilteredCount`: iterate the enchantments on `enchanted` with `tool` as
/// `TOOL`.
pub fn modify_tool_value(
    enchanted: &ItemStack,
    tool: &ItemStack,
    select: impl Fn(&Effects) -> &[Conditional<ValueEffect>],
    value: f32,
    level_random: &mut dyn FnMut() -> f32,
) -> f32 {
    let random = level_random;
    let mut facts = ToolContext { tool, random };
    modify(enchanted, &select, &mut facts, value)
}

/// `Enchantment.modifyUnfilteredValue`：没有条件的单个值效果（弩的装填时间、激流强度）。
///
/// `Enchantment.modifyUnfilteredValue`: a single value effect without conditions (crossbow charge
/// time, riptide strength).
pub fn modify_unfiltered(
    held: &ItemStack,
    select: impl Fn(&Effects) -> Option<&ValueEffect>,
    value: f32,
) -> f32 {
    let mut value = value;
    super::with_table(|table| {
        crate::entity::mob::damage::for_each_enchantment(held, |id, level| {
            if let Some(effect) = table
                .get(id)
                .and_then(|definition| select(&definition.effects))
            {
                value = eval::apply_value(effect, level, None, value);
            }
        });
    });
    value
}

/// 官方 `EnchantmentHelper.pickHighestLevel`：在带这个列表组件的附魔里取等级最高的那个（同级取
/// 先出现的），返回 `list[min(level, size) - 1]`，交给 `read`。没有时 `read(None)`。
///
/// Official `EnchantmentHelper.pickHighestLevel`: among the enchantments with this list
/// component take the highest level (the first at equal levels) and hand `list[min(level, size) -
/// 1]` to `read`; `read(None)` when there is none.
pub fn pick_highest_level<T, R>(
    held: &ItemStack,
    select: impl Fn(&Effects) -> &[T],
    read: impl FnOnce(Option<&T>) -> R,
) -> R {
    super::with_table(|table| {
        let mut best: Option<(i32, i32)> = None;
        crate::entity::mob::damage::for_each_enchantment(held, |id, level| {
            let present = table
                .get(id)
                .is_some_and(|definition| !select(&definition.effects).is_empty());
            if present && best.is_none_or(|(_, best_level)| best_level < level) {
                best = Some((id, level));
            }
        });
        let picked = best.and_then(|(id, level)| {
            let list = select(&table.get(id)?.effects);
            let index = usize::try_from(level.min(list.len() as i32) - 1).unwrap_or(0);
            list.get(index)
        });
        read(picked)
    })
}

/// 官方 `EnchantmentHelper.onProjectileSpawned`：武器上附魔的 `projectile_spawned` 效果对刚生成的
/// 射弹求值（`entityContext`，`THIS_ENTITY` 是射弹）。只落地点燃，返回射弹要着火的刻数（没有时 0）。
///
/// Official `EnchantmentHelper.onProjectileSpawned`: the weapon's `projectile_spawned` effects on
/// the new projectile (`entityContext`, `THIS_ENTITY` is the projectile). Only ignition lands; the
/// result is how many ticks the projectile burns (0 for none).
pub fn projectile_spawned_fire_ticks(
    weapon: &ItemStack,
    projectile: &Struck,
    level_random: &mut dyn FnMut() -> f32,
) -> i32 {
    fn ignite_ticks(effect: &EntityEffect, level: i32, ticks: &mut i32) {
        match effect {
            EntityEffect::AllOf(parts) => {
                for part in parts {
                    ignite_ticks(part, level, ticks);
                }
            }
            // `igniteForSeconds` → `igniteForTicks(Mth.floor(seconds * 20))`，只在比现有的久时覆盖。
            EntityEffect::Ignite(duration) => {
                *ticks = (*ticks).max((duration.calculate(level) * 20.0).floor() as i32);
            }
            _ => {}
        }
    }
    let mut ticks = 0;
    let random = level_random;
    super::with_table(|table| {
        crate::entity::mob::damage::for_each_enchantment(weapon, |id, level| {
            let Some(definition) = table.get(id) else {
                return;
            };
            for effect in &definition.effects.projectile_spawned {
                let mut facts = EntityContext {
                    holder: projectile,
                    random,
                };
                if effect
                    .requirements
                    .as_ref()
                    .is_none_or(|condition| eval::test(condition, level, &mut facts))
                {
                    ignite_ticks(&effect.effect, level, &mut ticks);
                }
            }
        });
    });
    ticks
}
