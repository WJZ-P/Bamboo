//! 物品上下文里的值效果：官方 `EnchantmentHelper.runIterationOnItem` 加
//! `Enchantment.modifyItemFilteredCount`（`itemContext`：`TOOL` 是这件物品，`ENCHANTMENT_LEVEL`
//! 是等级）。经验修补、方块经验这类只看物品本身的效果走这里。
//!
//! Value effects in item context: official `EnchantmentHelper.runIterationOnItem` with
//! `Enchantment.modifyItemFilteredCount` (`itemContext`: `TOOL` is the stack and
//! `ENCHANTMENT_LEVEL` the level). Effects that only look at the item itself, such as mending and
//! block experience, go through here.

use mc_bamboo_data::enchantment::{Conditional, Effects, EntityTarget, ValueEffect};
use mc_bamboo_protocol::item::ItemStack;

use super::eval::{self, EntityFacts, Facts};
use crate::random::LegacyRandom;

/// 物品上下文：只有工具和随机源。
/// Item context: only the tool and a random source.
struct ItemFacts<'a> {
    tool: &'a ItemStack,
    random: &'a LegacyRandom,
}

impl Facts for ItemFacts<'_> {
    fn entity(&self, _target: EntityTarget) -> Option<&dyn EntityFacts> {
        None
    }
    fn tool(&self) -> Option<&ItemStack> {
        Some(self.tool)
    }
    fn random_float(&mut self) -> f32 {
        self.random.next_float()
    }
}

/// 按物品上附魔的顺序（含默认组件）让每个附魔里 `select` 选出的值效果改 `value`，条件按物品
/// 上下文求值。`random` 是官方上下文的随机源（`level.random`）；调用方没有时用一个固定种子的
/// 随机源，只影响包里写了随机条件的效果。
///
/// Let every enchantment on the stack (defaults included, in component order) change `value` with
/// the value effects `select` picks, conditions tested in item context. `random` is the official
/// context's random source (`level.random`); when the caller has none a fixed-seed source is used,
/// which only matters for pack effects with random conditions.
pub fn modify_item_value(
    stack: &ItemStack,
    select: impl Fn(&Effects) -> &[Conditional<ValueEffect>],
    random: Option<&LegacyRandom>,
    value: f32,
) -> f32 {
    let fallback;
    let random = match random {
        Some(random) => random,
        None => {
            fallback = LegacyRandom::new(0);
            &fallback
        }
    };
    let mut value = value;
    super::with_table(|table| {
        crate::entity::mob::damage::for_each_enchantment(stack, |id, level| {
            let Some(definition) = table.get(id) else {
                return;
            };
            let effects = select(&definition.effects);
            if effects.is_empty() {
                return;
            }
            let mut facts = ItemFacts {
                tool: stack,
                random,
            };
            for effect in effects {
                if effect
                    .requirements
                    .as_ref()
                    .is_none_or(|condition| eval::test(condition, level, &mut facts))
                {
                    value = eval::apply_value(&effect.effect, level, Some(random), value);
                }
            }
        });
    });
    value
}

/// 这个附魔有没有 `select` 选出的效果。
///
/// Whether this enchantment has any of the effects `select` picks.
pub fn has_effect<T>(id: i32, select: impl Fn(&Effects) -> &[T]) -> bool {
    super::with_enchantment(id, |definition| !select(&definition.effects).is_empty())
        .unwrap_or(false)
}
