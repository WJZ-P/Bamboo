//! 附魔效果的求值：值效果、条件。
//!
//! 条件里要的事实（实体、伤害来源、工具、位置、天气……）都在被问到时由调用方的 [`Facts`]
//! 现取，不预先打包；没给的事实按“条件不成立”处理。求值不分配，随机数只在官方取数的地方取。
//!
//! Evaluating enchantment effects: value effects and conditions. The facts a condition needs
//! (entities, the damage source, the tool, the position, the weather, ...) come from the caller's
//! [`Facts`] only when asked, never packed up front; a fact that is not given makes the condition
//! fail. Evaluation never allocates and draws random numbers only where vanilla draws them.

use mc_bamboo_data::enchantment::{
    BlockMatch, Chance, Condition, DamageSourcePredicate, EntityPredicate, EntityTarget,
    FluidMatch, HolderSet, ItemPredicate, KeySet, LocationPredicate, StateValue, ValueEffect,
};
use mc_bamboo_protocol::item::ItemStack;

use crate::{entity::mob::DamageKind, random::LegacyRandom, state::BlockState};

/// 官方 `EnchantmentValueEffect.process`。`random` 只有 `remove_binomial` 会用；没给时这一步
/// 原样返回。
///
/// Official `EnchantmentValueEffect.process`. Only `remove_binomial` uses `random`; without one
/// that step leaves the value alone.
pub fn apply_value(
    effect: &ValueEffect,
    level: i32,
    random: Option<&LegacyRandom>,
    input: f32,
) -> f32 {
    match effect {
        ValueEffect::Add(value) => input + value.calculate(level),
        ValueEffect::Multiply(factor) => input * factor.calculate(level),
        ValueEffect::Set(value) => value.calculate(level),
        ValueEffect::RemoveBinomial(chance) => match random {
            Some(random) => {
                crate::durability::remove_binomial(chance.calculate(level), random, input)
            }
            None => input,
        },
        ValueEffect::Exponential { base, exponent } => {
            (f64::from(input)
                * f64::from(base.calculate(level)).powf(f64::from(exponent.calculate(level))))
                as f32
        }
        ValueEffect::AllOf(effects) => effects.iter().fold(input, |input, effect| {
            apply_value(effect, level, random, input)
        }),
    }
}

/// 一个实体身上条件会问到的事实。
///
/// The facts about one entity a condition may ask for.
pub trait EntityFacts {
    /// `entity_type` 注册表 ID。
    fn entity_type(&self) -> i32;
    /// 脚下的位置（`Entity.position()`）。
    fn position(&self) -> [f64; 3];
    fn on_ground(&self) -> bool;
    fn on_fire(&self) -> bool {
        false
    }
    fn sneaking(&self) -> bool {
        false
    }
    fn sprinting(&self) -> bool {
        false
    }
    fn swimming(&self) -> bool {
        false
    }
    /// 玩家的 `abilities.flying`；其他实体恒假。
    /// A player's `abilities.flying`; always false for other entities.
    fn flying(&self) -> bool {
        false
    }
    fn baby(&self) -> bool {
        false
    }
    fn in_water(&self) -> bool {
        false
    }
    fn fall_flying(&self) -> bool {
        false
    }
    /// `MovementPredicate` 读的那一刻的速度（玩家是客户端报来的已知移动）。
    /// The velocity `MovementPredicate` reads (a player's known movement from the client).
    fn movement(&self) -> [f64; 3] {
        [0.0; 3]
    }
    fn fall_distance(&self) -> f64 {
        0.0
    }
    /// `Entity.getOnPos()`（脚下 0.2 格那一格，有支撑方块时用它）。
    /// `Entity.getOnPos()` (the block 0.2 below the feet, or the supporting block).
    fn on_pos(&self) -> [i32; 3] {
        let [x, y, z] = self.position();
        [x.floor() as i32, (y - 0.2).floor() as i32, z.floor() as i32]
    }
    /// `Entity.getBlockPosBelowThatAffectsMyMovement()`（脚下 0.500001 格）。
    /// `Entity.getBlockPosBelowThatAffectsMyMovement()` (0.500001 below the feet).
    fn block_below_affecting_movement(&self) -> [i32; 3] {
        let [x, y, z] = self.position();
        [
            x.floor() as i32,
            (y - 0.500_001).floor() as i32,
            z.floor() as i32,
        ]
    }
    fn tick_count(&self) -> i32 {
        0
    }
    /// 有没有坐骑；`vehicle` 谓词为空时只看这个。
    /// Whether it rides something; an empty `vehicle` predicate only checks this.
    fn has_vehicle(&self) -> bool {
        false
    }
    /// 坐骑的事实；不能提供时含内容的 `vehicle` 谓词不成立。
    /// The vehicle's facts; a non-empty `vehicle` predicate fails when they cannot be given.
    fn vehicle(&self) -> Option<&dyn EntityFacts> {
        None
    }
    /// 玩家的游戏模式（序列化名）和饱食度、饱和度；不是玩家时 `None`。
    /// A player's game mode (serialized name), food level and saturation; `None` for others.
    fn player(&self) -> Option<(&'static str, i32, f32)> {
        None
    }
}

/// 一次求值里世界那一侧的事实。
///
/// The world-side facts of one evaluation.
pub trait WorldFacts {
    fn block(&self, pos: [i32; 3]) -> BlockState;
    fn can_see_sky(&self, pos: [i32; 3]) -> bool;
    /// 那一格的群系键。
    fn biome_key(&self, _pos: [i32; 3]) -> Option<&str> {
        None
    }
    /// 维度键。
    fn dimension_key(&self) -> Option<&str> {
        None
    }
    fn raining(&self) -> bool {
        false
    }
    fn thundering(&self) -> bool {
        false
    }
}

/// 一次条件求值的上下文（官方附魔用的几种 `LootContext`）。
///
/// The context of one condition evaluation (the `LootContext` kinds enchantments use).
pub trait Facts {
    /// `EntityTarget` 对应的实体。
    fn entity(&self, target: EntityTarget) -> Option<&dyn EntityFacts>;
    /// 伤害来源：类型、是否直接伤害，以及直接 / 源头实体。
    /// The damage source: its kind, whether it is direct, and the direct and source entities.
    fn damage(&self) -> Option<DamageFacts<'_>> {
        None
    }
    /// `TOOL` 参数。
    fn tool(&self) -> Option<&ItemStack> {
        None
    }
    /// `ORIGIN` 参数。
    fn origin(&self) -> Option<[f64; 3]> {
        None
    }
    /// `ENCHANTMENT_ACTIVE` 参数。
    fn enchantment_active(&self) -> Option<bool> {
        None
    }
    fn world(&self) -> Option<&dyn WorldFacts> {
        None
    }
    /// `LootContext.getRandom().nextFloat()`。
    fn random_float(&mut self) -> f32;
}

/// 伤害来源的事实。
///
/// The facts of a damage source.
#[derive(Clone, Copy)]
pub struct DamageFacts<'a> {
    pub kind: DamageKind,
    /// `DamageSource.isDirect()`：直接实体和源头实体是同一个。
    pub is_direct: bool,
    pub direct: Option<&'a dyn EntityFacts>,
    pub source: Option<&'a dyn EntityFacts>,
}

/// 官方 `LootItemCondition.test`，按附魔等级 `level`。
///
/// Official `LootItemCondition.test` at enchantment `level`.
pub fn test(condition: &Condition, level: i32, facts: &mut dyn Facts) -> bool {
    match condition {
        Condition::AllOf(terms) => terms.iter().all(|term| test(term, level, facts)),
        Condition::AnyOf(terms) => terms.iter().any(|term| test(term, level, facts)),
        Condition::Inverted(term) => !test(term, level, facts),
        Condition::RandomChance(chance) => {
            let chance = match chance {
                Chance::Constant(value) => *value,
                Chance::EnchantmentLevel(value) => value.calculate(level),
                Chance::Unsupported(_) => return false,
            };
            facts.random_float() < chance
        }
        Condition::RandomChanceWithEnchantedBonus { .. } => false,
        Condition::EntityProperties { entity, predicate } => {
            let Some(target) = facts.entity(*entity) else {
                return false;
            };
            predicate
                .as_deref()
                .is_none_or(|predicate| entity_matches(predicate, target, facts.world()))
        }
        Condition::DamageSourceProperties(predicate) => {
            let Some(damage) = facts.damage() else {
                return false;
            };
            predicate
                .as_deref()
                .is_none_or(|predicate| damage_matches(predicate, damage, facts.world()))
        }
        Condition::MatchTool(predicate) => match facts.tool() {
            Some(tool) => predicate
                .as_deref()
                .is_none_or(|predicate| item_matches(predicate, tool)),
            None => false,
        },
        Condition::LocationCheck { predicate, offset } => {
            let (Some(origin), Some(world)) = (facts.origin(), facts.world()) else {
                return false;
            };
            let at = [
                origin[0] + f64::from(offset[0]),
                origin[1] + f64::from(offset[1]),
                origin[2] + f64::from(offset[2]),
            ];
            predicate
                .as_deref()
                .is_none_or(|predicate| location_matches(predicate, at, world))
        }
        Condition::WeatherCheck {
            raining,
            thundering,
        } => {
            let Some(world) = facts.world() else {
                return false;
            };
            raining.is_none_or(|raining| world.raining() == raining)
                && thundering.is_none_or(|thundering| world.thundering() == thundering)
        }
        Condition::EnchantmentActiveCheck(active) => facts.enchantment_active() == Some(*active),
        Condition::KilledByPlayer
        | Condition::SurvivesExplosion
        | Condition::TableBonus { .. }
        | Condition::Unsupported(_) => false,
    }
}

/// 官方 `EntityPredicate.matches`。
///
/// Official `EntityPredicate.matches`.
pub fn entity_matches(
    predicate: &EntityPredicate,
    entity: &dyn EntityFacts,
    world: Option<&dyn WorldFacts>,
) -> bool {
    if !predicate.unsupported.is_empty() {
        return false;
    }
    if let Some(types) = &predicate.entity_type
        && !types.contains("minecraft:entity_type", entity.entity_type())
    {
        return false;
    }
    if let Some(flags) = &predicate.flags {
        let checks = [
            (flags.is_on_ground, entity.on_ground()),
            (flags.is_on_fire, entity.on_fire()),
            (flags.is_sneaking, entity.sneaking()),
            (flags.is_sprinting, entity.sprinting()),
            (flags.is_swimming, entity.swimming()),
            // `isFlying` 是滑翔或者玩家的 `abilities.flying`。
            // `isFlying` is gliding or a player's `abilities.flying`.
            (flags.is_flying, entity.fall_flying() || entity.flying()),
            (flags.is_baby, entity.baby()),
            (flags.is_in_water, entity.in_water()),
            (flags.is_fall_flying, entity.fall_flying()),
        ];
        if checks
            .iter()
            .any(|(want, have)| want.is_some_and(|want| want != *have))
        {
            return false;
        }
    }
    let position = entity.position();
    if let Some(location) = &predicate.location {
        let Some(world) = world else {
            return false;
        };
        if !location_matches(location, position, world) {
            return false;
        }
    }
    // `stepping_on` 要站在地上，看 `getOnPos` 那一格的中心；`movement_affected_by` 看
    // `getBlockPosBelowThatAffectsMyMovement` 那一格的中心。
    // `stepping_on` needs the entity on the ground and reads the centre of `getOnPos`;
    // `movement_affected_by` reads the centre of `getBlockPosBelowThatAffectsMyMovement`.
    let centre = |pos: [i32; 3]| {
        [
            f64::from(pos[0]) + 0.5,
            f64::from(pos[1]) + 0.5,
            f64::from(pos[2]) + 0.5,
        ]
    };
    if let Some(location) = &predicate.stepping_on {
        let Some(world) = world else {
            return false;
        };
        if !entity.on_ground() || !location_matches(location, centre(entity.on_pos()), world) {
            return false;
        }
    }
    if let Some(location) = &predicate.movement_affected_by {
        let Some(world) = world else {
            return false;
        };
        let at = centre(entity.block_below_affecting_movement());
        if !location_matches(location, at, world) {
            return false;
        }
    }
    if let Some(movement) = &predicate.movement {
        let [x, y, z] = entity.movement();
        // 官方按每秒算：速度乘 20。
        // Vanilla works per second: velocity times 20.
        let (x, y, z) = (x * 20.0, y * 20.0, z * 20.0);
        let horizontal = x * x + z * z;
        if !movement.x.matches(x)
            || !movement.y.matches(y)
            || !movement.z.matches(z)
            || !movement.speed.matches_sqr(horizontal + y * y)
            || !movement.horizontal_speed.matches_sqr(horizontal)
            || !movement.vertical_speed.matches(y.abs())
            || !movement.fall_distance.matches(entity.fall_distance())
        {
            return false;
        }
    }
    if let Some(vehicle) = &predicate.vehicle {
        if !entity.has_vehicle() {
            return false;
        }
        if **vehicle != EntityPredicate::default() {
            let Some(facts) = entity.vehicle() else {
                return false;
            };
            if !entity_matches(vehicle, facts, world) {
                return false;
            }
        }
    }
    if predicate.passenger.is_some() || predicate.targeted_entity.is_some() {
        return false;
    }
    if let Some(period) = predicate.periodic_tick
        && (period == 0 || entity.tick_count() % period != 0)
    {
        return false;
    }
    if let Some(player) = &predicate.player {
        let Some((mode, food, saturation)) = entity.player() else {
            return false;
        };
        if !player.unsupported.is_empty() {
            return false;
        }
        if let Some(modes) = &player.gamemode
            && !modes.iter().any(|candidate| candidate == mode)
        {
            return false;
        }
        if player
            .food_level
            .is_some_and(|bounds| !bounds.matches(food))
        {
            return false;
        }
        if player
            .saturation
            .is_some_and(|bounds| !bounds.matches(f64::from(saturation)))
        {
            return false;
        }
    }
    true
}

/// 官方 `DamageSourcePredicate.matches`。
///
/// Official `DamageSourcePredicate.matches`.
pub fn damage_matches(
    predicate: &DamageSourcePredicate,
    damage: DamageFacts<'_>,
    world: Option<&dyn WorldFacts>,
) -> bool {
    if !predicate
        .tags
        .iter()
        .all(|(tag, expected)| damage.kind.in_tag(tag) == *expected)
    {
        return false;
    }
    for (wanted, entity) in [
        (&predicate.direct_entity, damage.direct),
        (&predicate.source_entity, damage.source),
    ] {
        if let Some(wanted) = wanted {
            match entity {
                Some(entity) if entity_matches(wanted, entity, world) => {}
                _ => return false,
            }
        }
    }
    predicate
        .is_direct
        .is_none_or(|is_direct| is_direct == damage.is_direct)
}

/// 官方 `ItemPredicate.test` 里建模的部分。
///
/// The modelled part of official `ItemPredicate.test`.
pub fn item_matches(predicate: &ItemPredicate, stack: &ItemStack) -> bool {
    predicate.unsupported.is_empty()
        && predicate
            .items
            .as_ref()
            .is_none_or(|items| items.contains("minecraft:item", stack.item))
        && predicate.count.matches(stack.count)
}

/// 官方 `LocationPredicate.matches`，`at` 是精确坐标。
///
/// Official `LocationPredicate.matches`, `at` being the exact position.
pub fn location_matches(
    predicate: &LocationPredicate,
    at: [f64; 3],
    world: &dyn WorldFacts,
) -> bool {
    if !predicate.unsupported.is_empty() || predicate.structures.is_some() {
        return false;
    }
    if !predicate.x.matches(at[0]) || !predicate.y.matches(at[1]) || !predicate.z.matches(at[2]) {
        return false;
    }
    let pos = [
        at[0].floor() as i32,
        at[1].floor() as i32,
        at[2].floor() as i32,
    ];
    if let Some(dimension) = &predicate.dimension
        && world.dimension_key() != Some(dimension.as_str())
    {
        return false;
    }
    if let Some(biomes) = &predicate.biomes {
        let Some(biome) = world.biome_key(pos) else {
            return false;
        };
        let inside = match biomes {
            KeySet::Keys(keys) => keys.iter().any(|key| key == biome),
            KeySet::Tag(_) => false,
        };
        if !inside {
            return false;
        }
    }
    if predicate.smokey.is_some() || predicate.light.is_some() {
        return false;
    }
    if let Some(block) = &predicate.block
        && !block_matches(block, world.block(pos))
    {
        return false;
    }
    if let Some(fluid) = &predicate.fluid
        && !fluid_matches(fluid, world.block(pos))
    {
        return false;
    }
    predicate
        .can_see_sky
        .is_none_or(|sky| world.can_see_sky(pos) == sky)
}

fn block_matches(predicate: &BlockMatch, state: BlockState) -> bool {
    predicate.unsupported.is_empty()
        && predicate
            .blocks
            .as_ref()
            .is_none_or(|blocks| blocks.contains("minecraft:block", state.block_id() as i32))
        && predicate
            .state
            .iter()
            .all(|(name, value)| state_value_matches(state.property_text(name), value))
}

fn fluid_matches(predicate: &FluidMatch, state: BlockState) -> bool {
    let id = state.fluid().fluid();
    predicate
        .fluids
        .as_ref()
        .is_none_or(|fluids| fluids.contains("minecraft:fluid", id))
        && predicate.state.is_empty()
}

fn state_value_matches(have: Option<&str>, want: &StateValue) -> bool {
    let Some(have) = have else {
        return false;
    };
    match want {
        StateValue::Exact(value) => have == value,
        StateValue::Range { min, max } => {
            let parse = |text: &str| text.parse::<i64>().ok();
            match parse(have) {
                Some(have) => {
                    min.as_deref().and_then(parse).is_none_or(|min| have >= min)
                        && max.as_deref().and_then(parse).is_none_or(|max| have <= max)
                }
                None => {
                    min.as_deref().is_none_or(|min| have == min)
                        && max.as_deref().is_none_or(|max| have == max)
                }
            }
        }
    }
}

/// 一个物品在不在 `HolderSet` 里（按当前标签）。
///
/// Whether an item is in a `HolderSet` (with the current tags).
pub fn item_in(set: &HolderSet, item: i32) -> bool {
    set.contains("minecraft:item", item)
}
