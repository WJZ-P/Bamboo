//! `ItemStack.hurtAndBreak` 和 `EnchantmentHelper.processDurabilityChange`。
//!
//! 玩家的两只手由调用方放进线程局部变量：方块逻辑在官方取随机数的那个位置扣耐久，
//! 不把物品堆一路传进每个 `World`。没有手时 [`hurt_hand`] 什么也不做。
//! 发射器没有玩家，走 [`hurt_and_break`]：`player == null`，耐久附魔仍用 `level.random`。
//!
//! `ItemStack.hurtAndBreak` and `EnchantmentHelper.processDurabilityChange`.
//!
//! The caller installs the player's two hands in a thread local, so block logic spends durability
//! at the same point vanilla draws its random numbers, without threading an item stack through
//! every `World`. [`hurt_hand`] does nothing when no hands are installed.
//! A dispenser has no player and uses [`hurt_and_break`]: `player == null`, and durability
//! enchantments still draw from `level.random`.

use std::cell::RefCell;

use mc_bamboo_core::Hand;
use mc_bamboo_data::registries::data_component_type as kinds;
use mc_bamboo_data::tags::block_tags;
use mc_bamboo_data::{
    ItemDamageEffect, ItemKind, LevelBasedValue, ToolMatch, ValueEffect, item_damage,
};
use mc_bamboo_protocol::components::validate::max_stack_size;
use mc_bamboo_protocol::components::{ComponentPatch, ComponentValue, PatchEntry, defaults};
use mc_bamboo_protocol::item::ItemStack;

use crate::behaviour::common::item_of;
use crate::context::UseContext;
use crate::random::LegacyRandom;
use crate::state::{BlockState, item_is_tagged};
use crate::world::World;

std::thread_local! {
    static HANDS: RefCell<Option<ActiveHands>> = const { RefCell::new(None) };
}

/// 一次动作里玩家的两只手。
///
/// The player's two hands for one action.
#[derive(Debug, Clone)]
pub struct ActiveHands {
    pub main: ItemStack,
    pub off: ItemStack,
    /// `Abilities.instabuild`。创造模式是真，冒险模式和生存模式是假。
    ///
    /// `Abilities.instabuild`. True in creative, false in adventure and survival.
    pub infinite_materials: bool,
    /// 这一次动作里损坏的手，按损坏顺序。
    ///
    /// Hands that broke during this action, in the order they broke.
    pub broken: Vec<Hand>,
    /// 拿着这双手的玩家和他的位置，掉耐久和用坏的插件事件用；`None` 时不分发。
    ///
    /// The player holding these hands and their position, for the item damage and break
    /// plugin events; `None` dispatches nothing.
    pub holder: Option<(crate::entity::EntityUid, mc_bamboo_core::Vec3)>,
}

impl ActiveHands {
    fn stack(&self, hand: Hand) -> &ItemStack {
        match hand {
            Hand::Main => &self.main,
            Hand::Off => &self.off,
        }
    }

    fn stack_mut(&mut self, hand: Hand) -> &mut ItemStack {
        match hand {
            Hand::Main => &mut self.main,
            Hand::Off => &mut self.off,
        }
    }
}

/// 跑 `body` 时线程上有这双手。`body` 恐慌也会把原来的手放回去。
///
/// `body` runs with these hands installed. A panic still restores the previous hands.
pub fn with_player_hands<R>(hands: ActiveHands, body: impl FnOnce() -> R) -> (R, ActiveHands) {
    struct Restore(Option<ActiveHands>);
    impl Drop for Restore {
        fn drop(&mut self) {
            let previous = self.0.take();
            HANDS.with(|slot| *slot.borrow_mut() = previous);
        }
    }

    let previous = HANDS.with(|slot| slot.borrow_mut().replace(hands));
    let restore = Restore(previous);
    let result = body();
    let hands = HANDS.with(|slot| {
        slot.borrow()
            .clone()
            .expect("player hands stay installed until the action returns")
    });
    drop(restore);
    (result, hands)
}

/// `Item.mineBlock`。剪刀走 `ShearsItem.mineBlock`，不看方块硬度，只跳过火。
///
/// `Item.mineBlock`. Shears use `ShearsItem.mineBlock`: hardness is ignored and fire is skipped.
pub(crate) fn mine_block(world: &World, state: BlockState) {
    let Some(stack) = HANDS.with(|slot| slot.borrow().as_ref().map(|hands| hands.main.clone()))
    else {
        return;
    };
    let item = stack.item;
    let Some(damage_per_block) = tool_damage_per_block(&stack) else {
        return;
    };
    if damage_per_block <= 0 {
        return;
    }
    let spends = if item_of(item).is_some_and(|item| item.kind == ItemKind::Shears) {
        !state.is_tagged(block_tags::FIRE)
    } else {
        state.block().destroy_time != 0.0
    };
    if spends {
        hurt_hand(world, Hand::Main, damage_per_block);
    }
}

/// `hurtAndBreak(amount, player, hand)`。没有手时什么也不做。
///
/// `hurtAndBreak(amount, player, hand)`. Does nothing when no hands are installed.
pub fn hurt_hand(world: &World, hand: Hand, amount: i32) {
    edit_hand(hand, |stack, hands| {
        let infinite = hands.infinite_materials;
        let holder = hands.holder;
        hurt_stack(
            stack,
            amount,
            world,
            infinite,
            hand,
            &mut hands.broken,
            holder,
        );
    });
}

/// 这次动作里那只手当前的物品堆。
///
/// The stack in the hand for the current action.
pub fn active_hand(hand: Hand) -> Option<ItemStack> {
    HANDS.with(|slot| {
        slot.borrow()
            .as_ref()
            .map(|hands| hands.stack(hand).clone())
    })
}

/// `hurtAndBreak(amount, level, null, onBreak)`。`onBreak` 是空的。
///
/// `player == null` 时不看创造模式，耐久附魔仍走 `EnchantmentHelper.processDurabilityChange`，
/// 随机数是 `level.random`。
///
/// `hurtAndBreak(amount, level, null, onBreak)`. `onBreak` is empty.
///
/// `player == null` skips the creative-mode check. Durability enchantments still run through
/// `EnchantmentHelper.processDurabilityChange`, and the draws come from `level.random`.
pub fn hurt_and_break(mut stack: ItemStack, amount: i32, random: &LegacyRandom) -> ItemStack {
    let Ok(patch) = ComponentPatch::from_opaque(&stack) else {
        return stack;
    };
    let spent = durability_change(stack.item, &patch, amount, random, false);
    if spent == 0 {
        return stack;
    }
    let new_damage = damage_value(stack.item, &patch).wrapping_add(spent);
    if write_damage(&mut stack, new_damage) {
        stack.count -= 1;
    }
    stack
}

/// `ItemStack.consume`：创造模式不减。
///
/// `ItemStack.consume`: creative mode does not shrink the stack.
pub(crate) fn consume_hand(hand: Hand, amount: i32) {
    edit_hand(hand, |stack, hands| {
        if !hands.infinite_materials {
            stack.count -= amount;
        }
    });
}

/// `ItemStack.shrink`。`FireChargeItem.useOn` 用的是这个，创造模式的数量由外层再改回去。
///
/// `ItemStack.shrink`. `FireChargeItem.useOn` uses this; creative mode restores the count outside.
pub(crate) fn shrink_hand(hand: Hand, amount: i32) {
    edit_hand(hand, |stack, _hands| {
        stack.count -= amount;
    });
}

/// 这只手上的物品堆。没有手时是 `None`。
///
/// The stack in this hand. `None` when no hands are installed.
fn edit_hand(hand: Hand, body: impl FnOnce(&mut ItemStack, &mut ActiveHands)) {
    HANDS.with(|slot| {
        let mut hands = slot.borrow_mut();
        let Some(hands) = hands.as_mut() else {
            return;
        };
        let mut stack = hands.stack(hand).clone();
        body(&mut stack, hands);
        *hands.stack_mut(hand) = stack;
    });
}

/// `ItemStack.hurtAndBreak` 的那一支。
///
/// 插件事件（Paper 的 `PlayerItemDamageEvent` / `PlayerItemBreakEvent`）：附魔取完数之后问
/// 一次扣多少，拒绝时这次不扣；用坏之后再通知一次。没人听时各只测一位。
///
/// The plugin events: after the enchantment draws, ask once how much to spend (a refusal
/// spends nothing), and tell after the item breaks. Unheard each costs one bit test.
#[allow(clippy::too_many_arguments)]
fn hurt_stack(
    stack: &mut ItemStack,
    amount: i32,
    world: &World,
    infinite_materials: bool,
    hand: Hand,
    broken: &mut Vec<Hand>,
    holder: Option<(crate::entity::EntityUid, mc_bamboo_core::Vec3)>,
) {
    let Ok(patch) = ComponentPatch::from_opaque(stack) else {
        return;
    };
    let item = stack.item;
    let mut spent = durability_change(item, &patch, amount, world.random(), infinite_materials);
    if spent > 0
        && let Some((player, at)) = holder
        && world.vetoes_item_damage(player, at, item, hand, amount, &mut spent)
    {
        return;
    }
    if spent == 0 {
        return;
    }
    let new_damage = damage_value(item, &patch).saturating_add(spent);
    if write_damage(stack, new_damage) {
        stack.count -= 1;
        broken.push(hand);
        if let Some((player, at)) = holder {
            world.tell_item_break(player, at, item, hand);
        }
    }
}

/// `processDurabilityChange`。创造模式在附魔取数之前就返回。
///
/// `processDurabilityChange`. Creative mode returns before the enchantment draws.
fn durability_change(
    item: i32,
    patch: &ComponentPatch,
    amount: i32,
    random: &LegacyRandom,
    infinite_materials: bool,
) -> i32 {
    if !is_damageable(item, patch) || infinite_materials {
        return 0;
    }
    if amount <= 0 {
        return amount;
    }
    let mut value = amount as f32;
    if let Some(ComponentValue::Enchantments(levels)) =
        defaults::resolve(item, patch, kinds::ENCHANTMENTS)
    {
        for &(enchantment, level) in levels {
            value = apply_item_damage(enchantment, level, item, random, value);
        }
    }
    value as i32
}

/// `Enchantment.modifyDurabilityChange`：按物品上的顺序套用这个附魔的效果。
///
/// `Enchantment.modifyDurabilityChange`: apply this enchantment's effects in item order.
fn apply_item_damage(
    enchantment: i32,
    level: i32,
    item: i32,
    random: &LegacyRandom,
    value: f32,
) -> f32 {
    let Some(effects) = item_damage::ITEM_DAMAGE
        .iter()
        .find(|entry| entry.enchantment == enchantment)
        .map(|entry| entry.effects)
    else {
        return value;
    };
    effects.iter().fold(value, |value, effect| {
        if effect_matches(effect, item) {
            apply_effect(effect.effect, level, random, value)
        } else {
            value
        }
    })
}

fn effect_matches(effect: &ItemDamageEffect, item: i32) -> bool {
    effect
        .requirement
        .is_none_or(|requirement| tool_matches(requirement, item))
}

fn tool_matches(matcher: ToolMatch, item: i32) -> bool {
    match matcher {
        ToolMatch::Any => true,
        ToolMatch::Tag(tag) => item_is_tagged(item, tag),
        ToolMatch::Items(ids) => ids.contains(&item),
        ToolMatch::Inverted(inner) => !tool_matches(*inner, item),
        ToolMatch::AllOf(terms) => terms.iter().all(|term| tool_matches(*term, item)),
        ToolMatch::AnyOf(terms) => terms.iter().any(|term| tool_matches(*term, item)),
    }
}

fn apply_effect(effect: ValueEffect, level: i32, random: &LegacyRandom, input: f32) -> f32 {
    apply_effect_with(effect, level, Some(random), input)
}

/// `EnchantmentValueEffect.process`，不带随机源：附魔减伤这类效果的生成表保证不含
/// `remove_binomial`，万一出现就原样返回。
///
/// `EnchantmentValueEffect.process` without a random source. The generated tables of effects
/// such as damage protection contain no `remove_binomial`; one would leave the value as is.
pub(crate) fn apply_value_effect(effect: ValueEffect, level: i32, input: f32) -> f32 {
    apply_effect_with(effect, level, None, input)
}

fn apply_effect_with(
    effect: ValueEffect,
    level: i32,
    random: Option<&LegacyRandom>,
    input: f32,
) -> f32 {
    match effect {
        ValueEffect::Add(value) => input + calculate(value, level),
        ValueEffect::Multiply(factor) => input * calculate(factor, level),
        ValueEffect::Set(value) => calculate(value, level),
        ValueEffect::RemoveBinomial { chance } => match random {
            Some(random) => remove_binomial(calculate(chance, level), random, input),
            None => input,
        },
        ValueEffect::Exponential { base, exponent } => {
            (f64::from(input)
                * f64::from(calculate(base, level)).powf(f64::from(calculate(exponent, level))))
                as f32
        }
        ValueEffect::AllOf(effects) => effects.iter().fold(input, |input, effect| {
            apply_effect_with(*effect, level, random, input)
        }),
    }
}

/// `LevelBasedValue.calculate`，给附魔效果的解释器用。
///
/// `LevelBasedValue.calculate`, for the enchantment effect interpreters.
pub(crate) fn level_value(value: LevelBasedValue, level: i32) -> f32 {
    calculate(value, level)
}

/// `LevelBasedValue.calculate`。
fn calculate(value: LevelBasedValue, level: i32) -> f32 {
    match value {
        LevelBasedValue::Constant(number) => number,
        LevelBasedValue::Linear {
            base,
            per_level_above_first,
        } => base + per_level_above_first * level.wrapping_sub(1) as f32,
        LevelBasedValue::Fraction {
            numerator,
            denominator,
        } => {
            let denominator = calculate(*denominator, level);
            if denominator == 0.0 {
                0.0
            } else {
                calculate(*numerator, level) / denominator
            }
        }
        LevelBasedValue::Clamped { value, min, max } => {
            mth_clamp(calculate(*value, level), min, max)
        }
        LevelBasedValue::LevelsSquared { added } => level.wrapping_mul(level) as f32 + added,
        LevelBasedValue::Exponent { base, power } => {
            f64::from(calculate(*base, level)).powf(f64::from(calculate(*power, level))) as f32
        }
        LevelBasedValue::Lookup { values, fallback } => {
            if level >= 1 && (level as usize) <= values.len() {
                values[level as usize - 1]
            } else {
                calculate(*fallback, level)
            }
        }
    }
}

/// `Mth.clamp`。`max < min` 时结果是 `max`，和 `Math.min(Math.max(...))` 一样。
///
/// `Mth.clamp`. When `max < min` the result is `max`, matching `Math.min(Math.max(...))`.
fn mth_clamp(value: f32, min: f32, max: f32) -> f32 {
    if value.is_nan() || min.is_nan() || max.is_nan() {
        f32::NAN
    } else {
        value.max(min).min(max)
    }
}

/// `RemoveBinomial.process`。`n` 不大时对每个点取一次 `nextFloat`，比较用的是浮点 `n`。
///
/// `RemoveBinomial.process`. Small `n` draws one `nextFloat` per point, compared against float `n`.
fn remove_binomial(chance: f32, random: &LegacyRandom, n: f32) -> f32 {
    let mut dropped = 0;
    if n <= 128.0 || n * chance < 20.0 || n * (1.0 - chance) < 20.0 {
        let mut point = 0i32;
        while (point as f32) < n {
            if random.next_float() < chance {
                dropped += 1;
            }
            point = point.wrapping_add(1);
        }
    } else {
        let mean = f64::from(n * chance).floor();
        let sigma = f64::from(n * chance * (1.0 - chance)).sqrt();
        dropped = java_round_i32(mean + random.next_gaussian() * sigma);
        let limit = n as i32;
        if limit >= 0 {
            dropped = dropped.max(0).min(limit);
        }
    }
    n - dropped as f32
}

/// `Math.round(double)` 再收成 `int`：`floor(x + 0.5)` 的低 32 位。
///
/// `Math.round(double)` narrowed to `int`: the low 32 bits of `floor(x + 0.5)`.
fn java_round_i32(value: f64) -> i32 {
    if !value.is_finite() {
        return 0;
    }
    let shifted = value + 0.5;
    if !shifted.is_finite() {
        return 0;
    }
    (shifted.floor() as i64) as i32
}

/// `applyDamage` 里写耐久的那一步。坏了返回真，数量由调用方减，`onBreak` 也由调用方决定。
///
/// The damage write inside `applyDamage`. Returns true when the stack broke. The caller shrinks
/// it and decides what `onBreak` does.
fn write_damage(stack: &mut ItemStack, new_damage: i32) -> bool {
    let Ok(mut patch) = ComponentPatch::from_opaque(stack) else {
        return false;
    };
    let max = max_damage(stack.item, &patch);
    patch.put(
        kinds::DAMAGE,
        PatchEntry::Set(ComponentValue::Damage(new_damage.max(0).min(max))),
    );
    let (added, removed) = patch.to_opaque();
    stack.added = added;
    stack.removed = removed;
    is_broken(stack)
}

/// `isDamageableItem`。
fn is_damageable(item: i32, patch: &ComponentPatch) -> bool {
    component_int(item, patch, kinds::MAX_DAMAGE).is_some()
        && defaults::resolve(item, patch, kinds::UNBREAKABLE).is_none()
        && component_int(item, patch, kinds::DAMAGE).is_some()
}

fn is_broken(stack: &ItemStack) -> bool {
    let Ok(patch) = ComponentPatch::from_opaque(stack) else {
        return false;
    };
    is_damageable(stack.item, &patch)
        && damage_value(stack.item, &patch) >= max_damage(stack.item, &patch)
}

/// `ItemStack.setDamageValue`：把物品堆的 `DAMAGE` 组件设成给定值。
///
/// `ItemStack.setDamageValue`: write the stack's `DAMAGE` component.
pub fn set_damage_value(stack: &mut ItemStack, damage: i32) {
    let _ = write_damage(stack, damage);
}

/// `ItemStack.nextDamageWillBreak()`：可损耗且再扣一点就到上限。
///
/// `ItemStack.nextDamageWillBreak()`: damageable and one more point reaches the cap.
pub fn next_damage_will_break(stack: &ItemStack) -> bool {
    let Ok(patch) = ComponentPatch::from_opaque(stack) else {
        return false;
    };
    is_damageable(stack.item, &patch)
        && damage_value(stack.item, &patch) >= max_damage(stack.item, &patch).saturating_sub(1)
}

/// `ItemStack.hurtWithoutBreaking(amount, player)`：耐久附魔照常取数，但把损耗封顶在
/// `maxDamage - 1`，物品永远不会坏（三叉戟松手时用它）。
///
/// `ItemStack.hurtWithoutBreaking(amount, player)`: durability enchantments still
/// draw, but the damage is clamped to `maxDamage - 1` so the item never breaks.
pub fn hurt_without_breaking(stack: &mut ItemStack, amount: i32, random: &LegacyRandom) {
    hurt_capped(stack, amount, random, |_| false);
}

fn hurt_capped(
    stack: &mut ItemStack,
    amount: i32,
    random: &LegacyRandom,
    refuse: impl FnOnce(&mut i32) -> bool,
) {
    let Ok(patch) = ComponentPatch::from_opaque(stack) else {
        return;
    };
    let mut spent = durability_change(stack.item, &patch, amount, random, false);
    if (spent > 0 && refuse(&mut spent)) || spent == 0 {
        return;
    }
    let new_damage = damage_value(stack.item, &patch)
        .saturating_add(spent)
        .min(max_damage(stack.item, &patch).saturating_sub(1));
    let _ = write_damage(stack, new_damage);
}

/// `ItemStack.hurtWithoutBreaking(amount, player)` 的手上物品版本，给游戏层的
/// [`ActiveHands`] 用。创造模式在取数之前短路，和官方
/// `ServerPlayer.processDurabilityChange` 一致。
///
/// The held-stack version of `hurtWithoutBreaking`, for the game layer's
/// [`ActiveHands`]. Creative mode short-circuits before any draws, like vanilla's
/// `ServerPlayer.processDurabilityChange`.
pub fn hurt_hand_without_breaking(world: &World, hand: Hand, amount: i32) {
    edit_hand(hand, |stack, hands| {
        if !hands.infinite_materials {
            let item = stack.item;
            hurt_capped(stack, amount, world.random(), |spent| {
                hands.holder.is_some_and(|(player, at)| {
                    world.vetoes_item_damage(player, at, item, hand, amount, spent)
                })
            });
        }
    });
}

/// `ItemStack.isBroken`，给装备同步用。
pub(crate) fn is_broken_stack(stack: &ItemStack) -> bool {
    !stack.is_empty() && is_broken(stack)
}

/// `ItemStack.isDamageableItem`。
pub(crate) fn is_damageable_stack(stack: &ItemStack) -> bool {
    if stack.is_empty() {
        return false;
    }
    let Ok(patch) = ComponentPatch::from_opaque(stack) else {
        return false;
    };
    is_damageable(stack.item, &patch)
}

/// `ItemStack.hurtAndBreak(amount, entity, slot)`：耐久附魔按 `random` 取数，
/// 坏了就把数量减一并返回真，装备破损事件由调用方发。玩家和生物共用这一条路径。
///
/// `ItemStack.hurtAndBreak(amount, entity, slot)`: durability enchantments draw
/// from `random`; on break the count drops by one and the caller broadcasts the
/// equipment-break event. Shared by players and mobs.
pub fn hurt_equipment(stack: &mut ItemStack, amount: i32, random: &LegacyRandom) -> bool {
    let Ok(patch) = ComponentPatch::from_opaque(stack) else {
        return false;
    };
    let spent = durability_change(stack.item, &patch, amount, random, false);
    if spent == 0 {
        return false;
    }
    let new_damage = damage_value(stack.item, &patch).wrapping_add(spent);
    if write_damage(stack, new_damage) {
        stack.count -= 1;
        return true;
    }
    false
}

/// 一件装备受击后的耐久变化：`applyDamage` 之前和之后的耐久值，以及有没有坏掉。
///
/// One equipment piece's durability change on hurt: the damage before and after
/// `applyDamage`, and whether it broke.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EquipmentDamage {
    pub before: i32,
    pub after: i32,
    /// 坏了：数量已经减一（`shrink(1)`），调用方发破损事件、记 `broken` 统计。
    ///
    /// Broke: the count already dropped by one (`shrink(1)`); the caller sends the break
    /// event and awards the `broken` stat.
    pub broke: bool,
}

/// `LivingEntity.doHurtEquipment` 开头那一句：`amount <= 0` 时什么也不扣，否则每件扣
/// `(int) Math.max(1.0F, amount / 4.0F)`。
///
/// The head of `LivingEntity.doHurtEquipment`: nothing when `amount <= 0`, otherwise each
/// piece takes `(int) Math.max(1.0F, amount / 4.0F)`.
pub fn equipment_damage(amount: f32) -> Option<i32> {
    // Java 的 `<= 0` 对 NaN 为假，NaN 落到 `Math.max` 里得 NaN，`(int)` 之后是 0。
    // Java's `<= 0` is false for NaN; `Math.max` then gives NaN and `(int)` makes it 0.
    if amount <= 0.0 {
        return None;
    }
    Some(mc_bamboo_core::mth::java_max_f32(1.0, amount / 4.0) as i32)
}

/// `LivingEntity.doHurtEquipment` 里的一件：带 `equippable` 且 `damage_on_hurt`、能损耗、
/// `canBeHurtBy(source)` 时 `hurtAndBreak(damage, owner, slot)`。玩家穿着时创造模式在附魔
/// 取数之前返回（`processDurabilityChange` 的 `hasInfiniteMaterials`），耐久附魔从 `random`
/// （`level.random`）取数。没扣时返回 `None`。
///
/// One piece in `LivingEntity.doHurtEquipment`: with `equippable` and `damage_on_hurt`, a
/// damageable stack and `canBeHurtBy(source)`, `hurtAndBreak(damage, owner, slot)`. On a
/// player, creative returns before the enchantment draws (`hasInfiniteMaterials` in
/// `processDurabilityChange`); durability enchantments draw from `random` (`level.random`).
/// Returns `None` when nothing was spent.
pub fn hurt_equipment_on_damage(
    stack: &mut ItemStack,
    damage: i32,
    kind: crate::entity::mob::DamageKind,
    random: &LegacyRandom,
    infinite_materials: bool,
) -> Option<EquipmentDamage> {
    equipment_wear(stack, damage, Some(kind), random, infinite_materials)?.apply(stack)
}

/// `ItemStack.hurtAndBreak(amount, level, player, onBreak)` 本身，不带 `doHurtEquipment` 的
/// 装备条件：附魔效果 `change_item_damage` 用它。玩家拿着时创造模式在附魔取数之前返回，
/// 耐久附魔从 `random`（`level.random`）取数；不能损耗的物品不扣。没扣时返回 `None`。
///
/// `ItemStack.hurtAndBreak(amount, level, player, onBreak)` itself, without
/// `doHurtEquipment`'s equipment checks: the `change_item_damage` enchantment effect uses it.
/// Held by a player, creative returns before the enchantment draws; durability enchantments
/// draw from `random` (`level.random`); undamageable items take nothing. Returns `None` when
/// nothing was spent.
pub fn hurt_and_break_tracked(
    stack: &mut ItemStack,
    amount: i32,
    random: &LegacyRandom,
    infinite_materials: bool,
) -> Option<EquipmentDamage> {
    equipment_wear(stack, amount, None, random, infinite_materials)?.apply(stack)
}

/// 已结算耐久附魔，尚未写回的装备损耗。 / Equipment wear after enchantments, before writing.
pub struct EquipmentWear {
    before: i32,
    /// 本次扣减量，监听器可以改写。 / Loss a listener may adjust.
    pub loss: i32,
}

/// 有伤害来源时先检查护甲受击条件。拆成两步以便在取数后、改物品前询问监听器。
/// A damage source requires armour eligibility. Decide after the draws and before mutation.
pub fn equipment_wear(
    stack: &ItemStack,
    amount: i32,
    hurt: Option<crate::entity::mob::DamageKind>,
    random: &LegacyRandom,
    infinite_materials: bool,
) -> Option<EquipmentWear> {
    if stack.is_empty() || infinite_materials {
        return None;
    }
    let patch = match hurt {
        Some(kind) => damageable_equipment(stack, kind)?,
        None => ComponentPatch::from_opaque(stack).ok()?,
    };
    let loss = durability_change(stack.item, &patch, amount, random, false);
    (loss != 0).then(|| EquipmentWear {
        before: damage_value(stack.item, &patch),
        loss,
    })
}

impl EquipmentWear {
    /// 写回原装备，损坏时先扣数量再交给调用方通知。 / Apply to the original stack and shrink before reporting breakage.
    pub fn apply(self, stack: &mut ItemStack) -> Option<EquipmentDamage> {
        if self.loss == 0 {
            return None;
        }
        let before = self.before;
        let broke = write_damage(stack, before.saturating_add(self.loss));
        let after = damage_of(stack).unwrap_or(before);
        if broke {
            stack.count -= 1;
        }
        Some(EquipmentDamage {
            before,
            after,
            broke,
        })
    }
}

/// 装备能否被这类伤害损耗。 Resolve the component checks of doHurtEquipment.
pub(crate) fn damageable_equipment(
    stack: &ItemStack,
    kind: crate::entity::mob::DamageKind,
) -> Option<ComponentPatch> {
    if stack.is_empty() {
        return None;
    }
    let patch = ComponentPatch::from_opaque(stack).ok()?;
    let damage_on_hurt = matches!(
        defaults::resolve(stack.item, &patch, kinds::EQUIPPABLE),
        Some(ComponentValue::Equippable(equippable)) if equippable.damage_on_hurt
    );
    if !damage_on_hurt
        || !is_damageable(stack.item, &patch)
        || !crate::entity::item::can_be_hurt_by_type(stack, kind.name())
    {
        return None;
    }
    Some(patch)
}

/// `getDamageValue`。
fn damage_value(item: i32, patch: &ComponentPatch) -> i32 {
    let damage = component_int(item, patch, kinds::DAMAGE).unwrap_or(0);
    damage.max(0).min(max_damage(item, patch))
}

fn max_damage(item: i32, patch: &ComponentPatch) -> i32 {
    component_int(item, patch, kinds::MAX_DAMAGE).unwrap_or(0)
}

fn component_int(item: i32, patch: &ComponentPatch, kind: i32) -> Option<i32> {
    match defaults::resolve(item, patch, kind) {
        Some(ComponentValue::MaxDamage(value) | ComponentValue::Damage(value)) => Some(*value),
        _ => None,
    }
}

fn tool_damage_per_block(stack: &ItemStack) -> Option<i32> {
    let patch = ComponentPatch::from_opaque(stack).ok()?;
    match defaults::resolve(stack.item, &patch, kinds::TOOL) {
        Some(ComponentValue::Tool {
            damage_per_block, ..
        }) => Some(*damage_per_block),
        _ => None,
    }
}

/// `ItemStack.isStackable`。
pub(crate) fn is_stackable(stack: &ItemStack) -> bool {
    let Ok(patch) = ComponentPatch::from_opaque(stack) else {
        return false;
    };
    max_stack_size(stack.item, &patch) > 1
        && !(is_damageable(stack.item, &patch) && damage_value(stack.item, &patch) > 0)
}

/// 右键改方块之前，按这一项规则消耗物品。
///
/// Before a block transform is written, spend the item the way this rule says.
pub(crate) fn pay_for_transform(
    world: &World,
    ctx: &UseContext,
    consume_on_use: bool,
    item_damage_per_use: i32,
) {
    let Some(stack) = HANDS.with(|slot| {
        slot.borrow()
            .as_ref()
            .map(|hands| hands.stack(ctx.hand).clone())
    }) else {
        return;
    };
    if is_stackable(&stack) {
        let amount = if consume_on_use { 1 } else { 0 };
        consume_hand(ctx.hand, amount);
    } else {
        hurt_hand(world, ctx.hand, item_damage_per_use);
    }
}

/// 读出夹好的耐久。不能损坏时是 `None`。
///
/// The clamped damage, or `None` when the stack is not damageable.
pub fn damage_of(stack: &ItemStack) -> Option<i32> {
    let patch = ComponentPatch::from_opaque(stack).ok()?;
    is_damageable(stack.item, &patch).then(|| damage_value(stack.item, &patch))
}

#[cfg(test)]
mod tests {
    use mc_bamboo_core::{BlockPos, Direction};
    use mc_bamboo_data::{blocks, items, tags::item_tags};
    use mc_bamboo_protocol::components::{ComponentPatch, ComponentValue, PatchEntry};

    use super::*;
    use crate::interact::InteractionResult;
    use crate::state::{AGE_25, LIT};
    use crate::testing::{TestLevel, actor_holding, break_block, top_hit, use_item};
    use crate::{BlockHit, destroy_block};

    const POS: BlockPos = BlockPos::new(0, 64, 0);

    fn component_stack(item: i32, entries: &[(i32, ComponentValue)]) -> ItemStack {
        let mut patch = ComponentPatch::new();
        for (kind, value) in entries {
            patch.put(*kind, PatchEntry::Set(value.clone()));
        }
        let (added, removed) = patch.to_opaque();
        ItemStack {
            item,
            count: 1,
            bundle_selected: None,
            added,
            removed,
        }
    }

    fn plain(item: i32) -> ItemStack {
        ItemStack::new(item, 1)
    }

    /// 掉耐久和用坏的插件事件：没人听时扣 1；监听方改成 5 时扣 5；拒绝时不扣；剪刀只剩
    /// 一点耐久时用坏，并通知一次。没有拿手的玩家（`holder` 为空）时不问。
    ///
    /// The item damage and break plugin events: unheard it spends 1; rewritten to 5 it spends
    /// 5; refused it spends nothing; shears on their last point break and tell once. Without a
    /// holder nothing is asked.
    #[test]
    fn listeners_rewrite_or_refuse_item_damage_and_hear_breaks() {
        use crate::block_hooks::{ITEM_BREAK, ITEM_DAMAGE, tests::Veto};
        use crate::entity::hooks::EntityHooks;
        use crate::level::LevelEntities;
        use std::sync::Arc;
        let hurt = |bits, value: Option<i32>, start: i32, holder: bool| {
            let mut level = TestLevel::new();
            let sink = Arc::new(Veto::with_amount(value));
            level.entities_table_mut().hooks = EntityHooks::new(0, sink.clone()).with_blocks(bits);
            let mut shears = plain(items::SHEARS);
            write_damage(&mut shears, start);
            let hands = ActiveHands {
                holder: holder.then_some((7, mc_bamboo_core::Vec3::new(0.5, 64.0, 0.5))),
                ..holding(shears, false)
            };
            let mut ticks = crate::BlockTicks::new();
            let world = World::new(&mut level, &mut ticks);
            let ((), hands) = with_player_hands(hands, || hurt_hand(&world, Hand::Main, 1));
            drop(world);
            (
                damage_of(&hands.main).unwrap_or(-1),
                hands.main.count,
                crate::block_hooks::tests::seen(&sink),
            )
        };
        assert_eq!(hurt(0, None, 0, true), (1, 1, vec![]));
        assert_eq!(
            hurt(ITEM_DAMAGE, Some(5), 0, true),
            (5, 1, vec![ITEM_DAMAGE])
        );
        assert_eq!(hurt(ITEM_DAMAGE, None, 0, true), (0, 1, vec![ITEM_DAMAGE]));
        assert_eq!(hurt(ITEM_DAMAGE, None, 0, false), (1, 1, vec![]));
        let last = 237;
        let (_, count, seen) = hurt(ITEM_BREAK, None, last, true);
        assert_eq!((count, seen), (0, vec![ITEM_BREAK]));
    }

    fn holding(main: ItemStack, infinite_materials: bool) -> ActiveHands {
        ActiveHands {
            main,
            off: ItemStack::empty(),
            infinite_materials,
            broken: Vec::new(),
            holder: None,
        }
    }

    fn survival(item: i32) -> crate::context::Actor {
        crate::context::Actor {
            prevents_block_drops: false,
            main_hand: item,
            ..actor_holding(item)
        }
    }

    fn max_of(item: i32) -> i32 {
        damage_limit(item)
    }

    fn damage_limit(item: i32) -> i32 {
        match defaults::of_item(item).get(kinds::MAX_DAMAGE) {
            Some(ComponentValue::MaxDamage(value)) => *value,
            _ => panic!("{item} should have max_damage"),
        }
    }

    fn unbreaking() -> i32 {
        let &[entry] = item_damage::ITEM_DAMAGE else {
            panic!("vanilla 26.3 has one item_damage enchantment");
        };
        entry.enchantment
    }

    fn enchanted(item: i32, level: i32) -> ItemStack {
        component_stack(
            item,
            &[(
                kinds::ENCHANTMENTS,
                ComponentValue::Enchantments(vec![(unbreaking(), level)]),
            )],
        )
    }

    #[test]
    fn mining_spends_one_and_hardness_zero_spends_nothing() {
        let mut level = TestLevel::new();
        level.set(POS, BlockState(blocks::STONE));
        let seed = level.random.source().seed();
        let actor = survival(items::DIAMOND_PICKAXE);
        let (_outcome, hands) =
            with_player_hands(holding(plain(items::DIAMOND_PICKAXE), false), || {
                destroy_block(
                    &mut level,
                    &mut crate::ticks::BlockTicks::new(),
                    &actor,
                    POS,
                )
            });
        assert!(level.get(POS).is_air());
        assert_eq!(damage_of(&hands.main), Some(1));
        assert_eq!(level.random.source().seed(), seed);
        assert!(hands.broken.is_empty());

        let mut soft = TestLevel::new();
        let grass = BlockState(blocks::SHORT_GRASS);
        assert_eq!(grass.block().destroy_time, 0.0);
        soft.set(POS, grass);
        let seed = soft.random.source().seed();
        let (_outcome, hands) =
            with_player_hands(holding(plain(items::DIAMOND_PICKAXE), false), || {
                destroy_block(&mut soft, &mut crate::ticks::BlockTicks::new(), &actor, POS)
            });
        assert_eq!(damage_of(&hands.main), Some(0));
        assert_eq!(soft.random.source().seed(), seed);
    }

    #[test]
    fn shears_ignore_hardness_and_skip_fire() {
        let actor = survival(items::SHEARS);
        let mut vine = TestLevel::new();
        vine.set(POS, BlockState(blocks::SHORT_GRASS));
        let (_outcome, hands) = with_player_hands(holding(plain(items::SHEARS), false), || {
            destroy_block(&mut vine, &mut crate::ticks::BlockTicks::new(), &actor, POS)
        });
        assert_eq!(damage_of(&hands.main), Some(1));

        let mut fire = TestLevel::new();
        fire.set(POS, BlockState(blocks::FIRE));
        let (_outcome, hands) = with_player_hands(holding(plain(items::SHEARS), false), || {
            destroy_block(&mut fire, &mut crate::ticks::BlockTicks::new(), &actor, POS)
        });
        assert_eq!(damage_of(&hands.main), Some(0));
    }

    #[test]
    fn creative_and_unbreakable_do_not_draw() {
        let mut level = TestLevel::new();
        level.set(POS, BlockState(blocks::STONE));
        let seed = level.random.source().seed();
        let creative = actor_holding(items::DIAMOND_PICKAXE);
        let (_outcome, hands) =
            with_player_hands(holding(enchanted(items::DIAMOND_PICKAXE, 3), true), || {
                destroy_block(
                    &mut level,
                    &mut crate::ticks::BlockTicks::new(),
                    &creative,
                    POS,
                )
            });
        assert_eq!(damage_of(&hands.main), Some(0));
        assert_eq!(level.random.source().seed(), seed);

        let mut direct = TestLevel::new();
        let seed = direct.random.source().seed();
        let (_result, hands) =
            with_player_hands(holding(enchanted(items::DIAMOND_PICKAXE, 3), true), || {
                let mut ticks = crate::ticks::BlockTicks::new();
                let world = World::new(&mut direct, &mut ticks);
                hurt_hand(&world, Hand::Main, 1);
            });
        assert_eq!(damage_of(&hands.main), Some(0));
        assert_eq!(direct.random.source().seed(), seed);

        let mut survival_level = TestLevel::new();
        survival_level.set(POS, BlockState(blocks::STONE));
        let seed = survival_level.random.source().seed();
        let unbreakable = component_stack(
            items::DIAMOND_PICKAXE,
            &[(kinds::UNBREAKABLE, ComponentValue::Unbreakable)],
        );
        let actor = survival(items::DIAMOND_PICKAXE);
        let (_outcome, hands) = with_player_hands(holding(unbreakable, false), || {
            destroy_block(
                &mut survival_level,
                &mut crate::ticks::BlockTicks::new(),
                &actor,
                POS,
            )
        });
        assert_eq!(damage_of(&hands.main), None);
        assert_eq!(survival_level.random.source().seed(), seed);
    }

    #[test]
    fn the_last_point_breaks_the_tool_and_zero_draws_nothing() {
        let mut level = TestLevel::new();
        level.set(POS, BlockState(blocks::STONE));
        let almost = component_stack(
            items::DIAMOND_PICKAXE,
            &[(
                kinds::DAMAGE,
                ComponentValue::Damage(max_of(items::DIAMOND_PICKAXE) - 1),
            )],
        );
        let actor = survival(items::DIAMOND_PICKAXE);
        let (_outcome, hands) = with_player_hands(holding(almost, false), || {
            destroy_block(
                &mut level,
                &mut crate::ticks::BlockTicks::new(),
                &actor,
                POS,
            )
        });
        assert!(hands.main.is_empty());
        assert_eq!(hands.broken, [Hand::Main]);

        let mut untouched = TestLevel::new();
        let seed = untouched.random.source().seed();
        let (_result, hands) =
            with_player_hands(holding(enchanted(items::DIAMOND_PICKAXE, 3), false), || {
                let mut ticks = crate::ticks::BlockTicks::new();
                // 直接打 0 点：`amount > 0` 才进附魔。
                // A direct 0: enchantments run only when `amount > 0`.
                let world = World::new(&mut untouched, &mut ticks);
                hurt_hand(&world, Hand::Main, 0);
            });
        assert_eq!(damage_of(&hands.main), Some(0));
        assert_eq!(untouched.random.source().seed(), seed);
    }

    #[test]
    fn unbreaking_uses_one_float_per_point_and_armor_uses_the_other_fraction() {
        let tool_level = 1;
        let expected = crate::random::LegacyRandom::new(0);
        let tool_saved = expected.next_float() < 0.5;
        let armor_saved = {
            let random = crate::random::LegacyRandom::new(0);
            random.next_float() < 0.2
        };

        let mut level = TestLevel::new();
        level.set(POS, BlockState(blocks::STONE));
        let actor = survival(items::DIAMOND_PICKAXE);
        let (_outcome, hands) = with_player_hands(
            holding(enchanted(items::DIAMOND_PICKAXE, tool_level), false),
            || {
                destroy_block(
                    &mut level,
                    &mut crate::ticks::BlockTicks::new(),
                    &actor,
                    POS,
                )
            },
        );
        let spent = i32::from(!tool_saved);
        assert_eq!(damage_of(&hands.main), Some(spent));
        assert_eq!(level.random.source().seed(), expected.seed());
        assert!(item_is_tagged(
            items::DIAMOND_CHESTPLATE,
            item_tags::ENCHANTABLE_ARMOR
        ));
        assert!(!item_is_tagged(
            items::DIAMOND_PICKAXE,
            item_tags::ENCHANTABLE_ARMOR
        ));

        let mut armor_level = TestLevel::new();
        let (_result, hands) = with_player_hands(
            holding(enchanted(items::DIAMOND_CHESTPLATE, 1), false),
            || {
                hurt_hand(
                    &World::new(&mut armor_level, &mut crate::ticks::BlockTicks::new()),
                    Hand::Main,
                    1,
                );
            },
        );
        assert_eq!(damage_of(&hands.main), Some(i32::from(!armor_saved)));
        let armor_random = crate::random::LegacyRandom::new(0);
        armor_random.next_float();
        assert_eq!(armor_level.random.source().seed(), armor_random.seed());
    }

    fn use_with(level: &mut TestLevel, item: i32, stack: ItemStack, hit: BlockHit) -> ActiveHands {
        let actor = survival(item);
        let (_outcome, hands) =
            with_player_hands(holding(stack, false), || use_item(level, &actor, hit));
        hands
    }

    fn seed_without_holding(setup: impl Fn(&mut TestLevel)) -> i64 {
        let mut level = TestLevel::new();
        setup(&mut level);
        level.random.source().seed()
    }

    #[test]
    fn tool_use_spends_one_without_an_extra_draw() {
        let log = BlockState(blocks::OAK_LOG);
        let mut level = TestLevel::new();
        level.set(POS, log);
        let hands = use_with(
            &mut level,
            items::WOODEN_AXE,
            plain(items::WOODEN_AXE),
            top_hit(POS),
        );
        assert_eq!(damage_of(&hands.main), Some(1));
        assert_eq!(
            level.random.source().seed(),
            seed_without_holding(|level| {
                level.set(POS, log);
                use_item(level, &actor_holding(items::WOODEN_AXE), top_hit(POS));
            })
        );

        let mut dirt = TestLevel::new();
        dirt.set(POS, BlockState(blocks::DIRT));
        let hands = use_with(
            &mut dirt,
            items::WOODEN_HOE,
            plain(items::WOODEN_HOE),
            top_hit(POS),
        );
        assert_eq!(damage_of(&hands.main), Some(1));
        assert!(dirt.get(POS).is(blocks::FARMLAND));

        let mut path = TestLevel::new();
        path.set(POS, BlockState(blocks::DIRT));
        path.set(POS.above(), BlockState::AIR);
        let hands = use_with(
            &mut path,
            items::WOODEN_SHOVEL,
            plain(items::WOODEN_SHOVEL),
            top_hit(POS),
        );
        assert_eq!(damage_of(&hands.main), Some(1));
        assert!(path.get(POS).is(blocks::DIRT_PATH));
    }

    #[test]
    fn campfire_shovel_flint_shears_pumpkin_beehive_and_tnt_spend() {
        let mut campfire = TestLevel::new();
        campfire.set(POS, BlockState(blocks::CAMPFIRE).with(LIT, true));
        let hands = use_with(
            &mut campfire,
            items::WOODEN_SHOVEL,
            plain(items::WOODEN_SHOVEL),
            top_hit(POS),
        );
        assert!(!campfire.get(POS).get(LIT));
        assert_eq!(damage_of(&hands.main), Some(1));

        let mut flint = TestLevel::new();
        flint.set(POS, BlockState(blocks::CAMPFIRE).with(LIT, false));
        let bare = seed_without_holding(|level| {
            level.set(POS, BlockState(blocks::CAMPFIRE).with(LIT, false));
            use_item(level, &actor_holding(items::FLINT_AND_STEEL), top_hit(POS));
        });
        let hands = use_with(
            &mut flint,
            items::FLINT_AND_STEEL,
            plain(items::FLINT_AND_STEEL),
            top_hit(POS),
        );
        assert!(flint.get(POS).get(LIT));
        assert_eq!(damage_of(&hands.main), Some(1));
        assert_eq!(flint.random.source().seed(), bare);

        let mut vine = TestLevel::new();
        vine.set(POS, BlockState(blocks::TWISTING_VINES).with(AGE_25, 3));
        let hands = use_with(&mut vine, items::SHEARS, plain(items::SHEARS), top_hit(POS));
        assert_eq!(vine.get(POS).get(AGE_25), 25);
        assert_eq!(damage_of(&hands.main), Some(1));

        let mut pumpkin = TestLevel::new();
        pumpkin.set(POS, BlockState(blocks::PUMPKIN));
        let hands = use_with(
            &mut pumpkin,
            items::SHEARS,
            plain(items::SHEARS),
            top_hit(POS),
        );
        assert!(pumpkin.get(POS).is(blocks::CARVED_PUMPKIN));
        assert_eq!(damage_of(&hands.main), Some(1));

        let mut hive = TestLevel::new();
        hive.set(
            POS,
            BlockState(blocks::BEEHIVE).with(crate::state::LEVEL_HONEY, 5),
        );
        let hands = use_with(&mut hive, items::SHEARS, plain(items::SHEARS), top_hit(POS));
        assert_eq!(hive.get(POS).get(crate::state::LEVEL_HONEY), 0);
        assert_eq!(damage_of(&hands.main), Some(1));

        let mut tnt = TestLevel::new();
        tnt.set(POS, BlockState(blocks::TNT));
        let bare = seed_without_holding(|level| {
            level.set(POS, BlockState(blocks::TNT));
            use_item(level, &actor_holding(items::FLINT_AND_STEEL), top_hit(POS));
        });
        let hands = use_with(
            &mut tnt,
            items::FLINT_AND_STEEL,
            plain(items::FLINT_AND_STEEL),
            top_hit(POS),
        );
        assert!(tnt.get(POS).is_air());
        assert_eq!(damage_of(&hands.main), Some(1));
        assert_eq!(tnt.random.source().seed(), bare);

        let mut charge = TestLevel::new();
        charge.set(POS, BlockState(blocks::TNT));
        let stack = ItemStack::new(items::FIRE_CHARGE, 4);
        let hands = use_with(&mut charge, items::FIRE_CHARGE, stack, top_hit(POS));
        assert_eq!(hands.main.count, 3);
    }

    #[test]
    fn an_unaffected_copper_statue_spends_the_axe() {
        let mut level = TestLevel::new();
        level.set(POS, BlockState(blocks::COPPER_GOLEM_STATUE));
        let hands = use_with(
            &mut level,
            items::WOODEN_AXE,
            plain(items::WOODEN_AXE),
            top_hit(POS),
        );
        assert!(level.get(POS).is_air());
        assert_eq!(damage_of(&hands.main), Some(1));
    }

    #[test]
    fn a_failed_ignite_does_not_spend_and_creative_fire_charge_still_shrinks_here() {
        let mut level = TestLevel::new();
        let hit = BlockHit {
            face: Direction::North,
            ..top_hit(POS)
        };
        level.set(POS, BlockState(blocks::STONE));
        let hands = use_with(
            &mut level,
            items::FLINT_AND_STEEL,
            plain(items::FLINT_AND_STEEL),
            hit,
        );
        assert_eq!(damage_of(&hands.main), Some(0));

        let mut creative = TestLevel::new();
        creative.set(POS, BlockState(blocks::STONE));
        let actor = actor_holding(items::FIRE_CHARGE);
        let stack = ItemStack::new(items::FIRE_CHARGE, 4);
        let (outcome, hands) = with_player_hands(holding(stack, true), || {
            use_item(&mut creative, &actor, top_hit(POS))
        });
        assert_eq!(outcome.result, InteractionResult::Success);
        assert_eq!(hands.main.count, 3);
    }

    #[test]
    fn breaking_without_a_player_draws_nothing_new() {
        let mut level = TestLevel::new();
        level.set(POS, BlockState(blocks::STONE));
        let seed = level.random.source().seed();
        break_block(&mut level, POS);
        assert_eq!(level.random.source().seed(), seed);
    }
}
