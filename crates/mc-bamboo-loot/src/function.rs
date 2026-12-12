//! 战利品函数，对应官方的 `LootItemFunction` 体系。
//!
//! 函数只记录「要往哪个组件写什么」：组件值原样保存成 JSON，真正的组件编码
//! 由协议那边的编解码器负责。需要附魔等级的地方走 [`EnchantmentLevels`]，
//! 测试里可以换成固定表。
//!
//! 需要世界数据才能算的函数（结构定位、命令文本解析）会在求值时返回
//! [`LootError::Unsupported`]，不会悄悄按「什么都不做」处理。

use mc_bamboo_blocks::random::RandomSource;
use mc_bamboo_data::{items, loot};
use serde_json::{Map, Value, json};

use crate::condition::LootCondition;
use crate::context::{EntityTarget, ExplorationMapRequest, LootContext};
use crate::json::{
    array, f32_value, field, i32_value, object, opt_bool, opt_i32, opt_string, required, string,
    type_name,
};
use crate::names::{self, EnchantmentDef, Registry};
use crate::number::{FloatProvider, IntProvider, parse_float_provider, parse_int_provider};
use crate::predicate::ItemPredicate;
use crate::stack::{
    ADDITIONAL_TRADE_COST, BLOCK_STATE, CUSTOM_NAME, INSTRUMENT, ITEM_NAME, LootStack,
    MAP_DECORATIONS, MAP_ID, OMINOUS_BOTTLE_AMPLIFIER, POTION_CONTENTS, SUSPICIOUS_STEW_EFFECTS,
};
use crate::{LootError, Result};

/// 嵌套函数（`sequence`、`filtered`）的最大深度，防止坏数据无限展开。
const MAX_DEPTH: usize = 32;

/// 一个战利品函数：可选条件和函数体。
#[derive(Debug)]
pub struct LootFunction {
    condition: Option<LootCondition>,
    body: FunctionBody,
}

#[derive(Debug)]
enum FunctionBody {
    Sequence(Vec<LootFunction>),
    SetCount {
        count: IntProvider,
        add: bool,
    },
    SetItem(i32),
    /// 组件补丁：`None` 表示移除这个组件。
    SetComponents(Vec<(String, Option<Value>)>),
    ApplyBonus {
        enchantment: i32,
        formula: BonusFormula,
    },
    CopyComponents {
        source: ComponentSource,
        include: Option<Vec<String>>,
        exclude: Vec<String>,
    },
    CopyState {
        properties: Vec<String>,
    },
    Discard,
    EnchantRandomly {
        options: Option<Vec<i32>>,
        only_compatible: bool,
        include_additional_cost: bool,
    },
    EnchantWithLevels {
        levels: IntProvider,
        options: Option<Vec<i32>>,
        include_additional_cost: bool,
    },
    EnchantedCountIncrease {
        enchantment: i32,
        count: FloatProvider,
        limit: i32,
    },
    ExplosionDecay,
    Filtered {
        filter: ItemPredicate,
        on_pass: Option<Box<LootFunction>>,
        on_fail: Option<Box<LootFunction>>,
    },
    Smelt {
        use_input_count: bool,
    },
    LimitCount {
        min: Option<IntProvider>,
        max: Option<IntProvider>,
    },
    SetDamage {
        damage: FloatProvider,
        add: bool,
    },
    SetEnchantments {
        enchantments: Vec<(i32, IntProvider)>,
        add: bool,
    },
    SetInstrument(Vec<i32>),
    SetName {
        name: Option<Value>,
        target: &'static str,
        entity: Option<EntityTarget>,
    },
    SetOminousBottleAmplifier(IntProvider),
    SetPotion(i32),
    SetStewEffect(Vec<(i32, IntProvider)>),
    /// 本实现没有这个函数需要的数据。
    Reference(String),
    /// `exploration_map`：找不到结构时原样退回。
    ExplorationMap(ExplorationMapSpec),
    /// `set_random_dyes`：`number_of_dyes` 提供器。
    SetRandomDyes(IntProvider),
    /// `set_random_potion`：药水注册表 ID 的候选列表，空表示整张注册表。
    SetRandomPotion(Option<Vec<i32>>),
    /// 会改组件的函数，实现在 [`function_ext`]。
    ///
    /// Component-writing functions, implemented in [`function_ext`].
    Extended(crate::function_ext::Extended),
}

/// `ExplorationMapFunction` 的五个字段，缺省值照官方 codec。
///
/// The five fields of `ExplorationMapFunction`, with vanilla codec defaults.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ExplorationMapSpec {
    destination: String,
    decoration: String,
    zoom: i8,
    search_radius: i32,
    skip_existing_chunks: bool,
}

impl ExplorationMapSpec {
    /// `DEFAULT_DECORATION = WOODLAND_MANSION`、`DEFAULT_ZOOM = 2`、
    /// `DEFAULT_SEARCH_RADIUS = 50`、`DEFAULT_SKIP_EXISTING = true`。
    fn parse(map: &Map<String, Value>, kind: &str) -> Result<Self> {
        let destination = string(required(map, "destination", kind)?, "destination")?.to_owned();
        let decoration = opt_string(map, "decoration", "decoration")?
            .unwrap_or("minecraft:mansion")
            .to_owned();
        // `Codec.BYTE` 读 zoom：越界时按官方 codec 报错。
        // `Codec.BYTE` for zoom: out of range is a parse error like vanilla.
        let zoom = match field(map, "zoom") {
            Some(value) => i8::try_from(i32_value(value, "zoom")?)
                .map_err(|_| LootError::Invalid("zoom must be a byte".to_owned()))?,
            None => 2,
        };
        Ok(Self {
            destination,
            decoration,
            zoom,
            search_radius: opt_i32(map, "search_radius", "search_radius", 50)?,
            skip_existing_chunks: opt_bool(
                map,
                "skip_existing_chunks",
                "skip_existing_chunks",
                true,
            )?,
        })
    }
}

#[derive(Debug, Clone, Copy)]
enum BonusFormula {
    Binomial { extra: i32, probability: f32 },
    OreDrops,
    Uniform { bonus_multiplier: i32 },
}

#[derive(Debug, Clone, Copy)]
enum ComponentSource {
    /// `block_entity`：方块实体收集出来的组件。
    BlockEntity,
    /// `this`、`attacker` 这些实体来源，读实体视图上的组件映射。
    Entity(EntityTarget),
    /// `tool`：工具物品堆上的组件。
    Tool,
}

impl LootFunction {
    /// 解析一个函数。字符串是按名字引用的函数，数组是内联的 `sequence`。
    pub fn parse(value: &Value) -> Result<Self> {
        Self::parse_at(value, 0)
    }

    fn parse_at(value: &Value, depth: usize) -> Result<Self> {
        if depth > MAX_DEPTH {
            return Err(LootError::Invalid("function nests too deeply".to_owned()));
        }
        match value {
            Value::Array(items) => {
                let functions = items
                    .iter()
                    .map(|item| Self::parse_at(item, depth + 1))
                    .collect::<Result<Vec<_>>>()?;
                Ok(Self {
                    condition: None,
                    body: FunctionBody::Sequence(functions),
                })
            }
            // 不是合法的名字就落到内联的那一半（`RegistryFileCodec`），`#标签` 是一列函数。
            // What is not a valid name falls through to the inline half
            // (`RegistryFileCodec`), where a `#tag` is a list of functions.
            Value::String(tag) if tag.starts_with('#') => Ok(Self {
                condition: None,
                body: FunctionBody::Sequence(tagged_functions(tag)?),
            }),
            Value::String(name) => {
                let name = crate::entity_parts::namespaced(name);
                crate::data::record(crate::data::Kind::Modifier, &name);
                Ok(Self {
                    condition: None,
                    body: FunctionBody::Reference(name),
                })
            }
            Value::Object(map) => Self::parse_object(map, depth),
            _ => Err(LootError::Invalid(
                "function must be an object, an array or a name".to_owned(),
            )),
        }
    }

    fn parse_object(map: &Map<String, Value>, depth: usize) -> Result<Self> {
        let kind = type_name(map, "function")?;
        let condition = match field(map, "condition") {
            Some(value) => Some(LootCondition::parse(value)?),
            None => None,
        };
        // 会改组件的函数交给 `function_ext`，其余函数仍在这里解析。
        // Component-writing functions go to `function_ext`; the rest are parsed here.
        let body = if let Some(extended) = crate::function_ext::parse(kind, map)? {
            FunctionBody::Extended(extended)
        } else {
            match kind {
                // `LootItemFunctions.LIST_CODEC`（holder set）：一列函数，或者一个 `#标签`。
                // `LootItemFunctions.LIST_CODEC` (a holder set): a list of functions or
                // one `#tag`.
                "minecraft:sequence" => match required(map, "functions", kind)? {
                    Value::String(tag) if tag.starts_with('#') => {
                        FunctionBody::Sequence(tagged_functions(tag)?)
                    }
                    functions => FunctionBody::Sequence(
                        array(functions, "functions")?
                            .iter()
                            .map(|value| Self::parse_at(value, depth + 1))
                            .collect::<Result<Vec<_>>>()?,
                    ),
                },
                "minecraft:set_count" => FunctionBody::SetCount {
                    count: parse_int_provider(required(map, "count", kind)?, "count")?,
                    add: opt_bool(map, "add", kind, false)?,
                },
                "minecraft:set_item" => FunctionBody::SetItem(names::single_registry_id(
                    required(map, "item", kind)?,
                    Registry::Item,
                    "item",
                )?),
                "minecraft:set_components" => FunctionBody::SetComponents(parse_component_patch(
                    required(map, "components", kind)?,
                )?),
                "minecraft:apply_bonus" => FunctionBody::ApplyBonus {
                    enchantment: names::single_registry_id(
                        required(map, "enchantment", kind)?,
                        Registry::Enchantment,
                        "enchantment",
                    )?,
                    formula: parse_bonus_formula(map, kind)?,
                },
                "minecraft:copy_components" => FunctionBody::CopyComponents {
                    source: parse_component_source(required(map, "source", kind)?)?,
                    include: super::json::opt_string_list(map, "include", "include")?,
                    exclude: super::json::opt_string_list(map, "exclude", "exclude")?
                        .unwrap_or_default(),
                },
                "minecraft:copy_state" => {
                    let block = names::single_registry_id(
                        required(map, "block", kind)?,
                        Registry::Block,
                        "block",
                    )?;
                    let declared =
                        super::json::string_list(required(map, "properties", kind)?, "properties")?;
                    let block = &mc_bamboo_data::blocks::BLOCKS[block as usize];
                    let properties = declared
                        .into_iter()
                        .filter(|name| {
                            block
                                .properties
                                .iter()
                                .any(|property| property.name == *name)
                        })
                        .collect();
                    FunctionBody::CopyState { properties }
                }
                "minecraft:discard" => FunctionBody::Discard,
                "minecraft:enchant_randomly" => FunctionBody::EnchantRandomly {
                    options: names::opt_holder_set(
                        map,
                        "options",
                        Registry::Enchantment,
                        "options",
                    )?,
                    only_compatible: opt_bool(map, "only_compatible", kind, true)?,
                    include_additional_cost: opt_bool(
                        map,
                        "include_additional_cost_component",
                        kind,
                        false,
                    )?,
                },
                "minecraft:enchant_with_levels" => FunctionBody::EnchantWithLevels {
                    levels: parse_int_provider(required(map, "levels", kind)?, "levels")?,
                    options: names::opt_holder_set(
                        map,
                        "options",
                        Registry::Enchantment,
                        "options",
                    )?,
                    include_additional_cost: opt_bool(
                        map,
                        "include_additional_cost_component",
                        kind,
                        false,
                    )?,
                },
                "minecraft:enchanted_count_increase" => FunctionBody::EnchantedCountIncrease {
                    enchantment: names::single_registry_id(
                        required(map, "enchantment", kind)?,
                        Registry::Enchantment,
                        "enchantment",
                    )?,
                    count: parse_float_provider(required(map, "count", kind)?, "count")?,
                    limit: super::json::opt_i32(map, "limit", "limit", 0)?,
                },
                "minecraft:explosion_decay" => FunctionBody::ExplosionDecay,
                "minecraft:filtered" => FunctionBody::Filtered {
                    filter: ItemPredicate::parse(
                        required(map, "item_filter", kind)?,
                        "item_filter",
                    )?,
                    on_pass: parse_optional_function(map, "on_pass", depth)?,
                    on_fail: parse_optional_function(map, "on_fail", depth)?,
                },
                "minecraft:furnace_smelt" => FunctionBody::Smelt {
                    use_input_count: opt_bool(map, "use_input_count", kind, true)?,
                },
                "minecraft:limit_count" => {
                    let limit = object(required(map, "limit", kind)?, "limit")?;
                    FunctionBody::LimitCount {
                        min: match field(limit, "min") {
                            Some(value) => Some(parse_int_provider(value, "limit min")?),
                            None => None,
                        },
                        max: match field(limit, "max") {
                            Some(value) => Some(parse_int_provider(value, "limit max")?),
                            None => None,
                        },
                    }
                }
                "minecraft:set_damage" => FunctionBody::SetDamage {
                    damage: parse_float_provider(required(map, "damage", kind)?, "damage")?,
                    add: opt_bool(map, "add", kind, false)?,
                },
                "minecraft:set_enchantments" => {
                    let mut enchantments = Vec::new();
                    if let Some(value) = field(map, "enchantments") {
                        for (name, provider) in object(value, "enchantments")? {
                            let enchantment = names::enchantment_id(name).ok_or_else(|| {
                                LootError::Invalid(format!(
                                    "unknown enchantment `{name}` in enchantments"
                                ))
                            })?;
                            enchantments.push((
                                enchantment,
                                parse_int_provider(provider, "enchantment level")?,
                            ));
                        }
                    }
                    FunctionBody::SetEnchantments {
                        enchantments,
                        add: opt_bool(map, "add", kind, false)?,
                    }
                }
                "minecraft:set_instrument" => FunctionBody::SetInstrument(names::holder_set(
                    required(map, "options", kind)?,
                    Registry::Instrument,
                    "options",
                )?),
                "minecraft:set_name" => {
                    let target = match super::json::opt_string(map, "target", "target")? {
                        Some("custom_name") | None => CUSTOM_NAME,
                        Some("item_name") => ITEM_NAME,
                        Some(other) => {
                            return Err(LootError::Invalid(format!(
                                "unknown set_name target `{other}`"
                            )));
                        }
                    };
                    let entity = match super::json::opt_string(map, "entity", "entity")? {
                        Some(name) => Some(EntityTarget::from_name(name).ok_or_else(|| {
                            LootError::Invalid(format!("unknown set_name entity target `{name}`"))
                        })?),
                        None => None,
                    };
                    FunctionBody::SetName {
                        name: field(map, "name").cloned(),
                        target,
                        entity,
                    }
                }
                "minecraft:set_ominous_bottle_amplifier" => {
                    FunctionBody::SetOminousBottleAmplifier(parse_int_provider(
                        required(map, "amplifier", kind)?,
                        "amplifier",
                    )?)
                }
                "minecraft:set_potion" => FunctionBody::SetPotion(names::single_registry_id(
                    required(map, "id", kind)?,
                    Registry::Potion,
                    "id",
                )?),
                "minecraft:set_stew_effect" => {
                    let mut effects = Vec::new();
                    for value in
                        super::json::opt_array(map, "effects", "effects")?.unwrap_or_default()
                    {
                        let entry = object(value, "stew effect")?;
                        effects.push((
                            names::single_registry_id(
                                required(entry, "type", "stew effect")?,
                                Registry::MobEffect,
                                "type",
                            )?,
                            parse_int_provider(
                                required(entry, "duration", "stew effect")?,
                                "duration",
                            )?,
                        ));
                    }
                    FunctionBody::SetStewEffect(effects)
                }
                // 假世界和还没生成结构的世界里 `findNearestMapStructure` 返回空，
                // 官方原样退回输入堆；结构查询本身由调用方在世界侧做。
                "minecraft:exploration_map" => {
                    FunctionBody::ExplorationMap(ExplorationMapSpec::parse(map, kind)?)
                }
                "minecraft:set_random_dyes" => FunctionBody::SetRandomDyes(parse_int_provider(
                    required(map, "number_of_dyes", kind)?,
                    "number_of_dyes",
                )?),
                "minecraft:set_random_potion" => FunctionBody::SetRandomPotion(
                    field(map, "options")
                        .map(|value| names::holder_set(value, Registry::Potion, "options"))
                        .transpose()?,
                ),
                other => {
                    return Err(LootError::Invalid(format!(
                        "unknown loot function type `{other}`"
                    )));
                }
            }
        };
        Ok(Self { condition, body })
    }

    /// 按官方 `LootItemConditionalFunction.apply` 的顺序：条件不成立就原样返回。
    pub fn apply(&self, stack: LootStack, context: &LootContext<'_, '_, '_>) -> Result<LootStack> {
        if let Some(condition) = &self.condition
            && !condition.test(context)?
        {
            return Ok(stack);
        }
        self.run(stack, context)
    }

    fn run(&self, mut stack: LootStack, context: &LootContext<'_, '_, '_>) -> Result<LootStack> {
        match &self.body {
            FunctionBody::Sequence(functions) => {
                for function in functions {
                    stack = function.apply(stack, context)?;
                }
                Ok(stack)
            }
            FunctionBody::SetCount { count, add } => {
                let base = if *add { stack.count } else { 0 };
                stack.set_count(base.wrapping_add(count.get(context)?));
                Ok(stack)
            }
            FunctionBody::SetItem(item) => Ok(stack.transmute_copy(*item)),
            FunctionBody::SetComponents(patch) => {
                for (name, value) in patch {
                    match value {
                        Some(value) => stack.set_component(name, value.clone()),
                        None => stack.clear_component(name),
                    }
                }
                Ok(stack)
            }
            FunctionBody::ApplyBonus {
                enchantment,
                formula,
            } => {
                let Some(tool) = context.params.tool.as_ref() else {
                    return Ok(stack);
                };
                let level = tool.item_enchantment_level(*enchantment);
                apply_bonus(&mut stack, *formula, level, context.random());
                Ok(stack)
            }
            FunctionBody::CopyComponents {
                source,
                include,
                exclude,
            } => {
                copy_components(&mut stack, *source, include.as_deref(), exclude, context)?;
                Ok(stack)
            }
            FunctionBody::CopyState { properties } => {
                copy_state(&mut stack, properties, context);
                Ok(stack)
            }
            FunctionBody::Discard => Ok(LootStack::empty()),
            FunctionBody::EnchantRandomly {
                options,
                only_compatible,
                include_additional_cost,
            } => Ok(enchant_randomly(
                stack,
                options.as_deref(),
                *only_compatible,
                *include_additional_cost,
                context,
            )),
            FunctionBody::EnchantWithLevels {
                levels,
                options,
                include_additional_cost,
            } => {
                let cost = levels.get(context)?;
                let mut result = enchant_with_levels(
                    stack,
                    cost,
                    options.as_deref(),
                    context.data(),
                    context.random(),
                );
                if *include_additional_cost
                    && context.params.additional_cost_component_allowed.is_some()
                    && !result.is_empty()
                    && cost > 0
                {
                    result.set_component(ADDITIONAL_TRADE_COST, Value::from(cost));
                }
                Ok(result)
            }
            FunctionBody::EnchantedCountIncrease {
                enchantment,
                count,
                limit,
            } => {
                let Some(killer) = context.params.attacking_entity.as_ref() else {
                    return Ok(stack);
                };
                if !killer.is_living {
                    return Ok(stack);
                }
                let level = crate::context::entity_enchantment_level(killer, *enchantment);
                if level == 0 {
                    return Ok(stack);
                }
                let addition = level as f32 * count.get(context)?;
                stack.grow(addition.round() as i32);
                if *limit > 0 {
                    stack.limit_size(*limit);
                }
                Ok(stack)
            }
            FunctionBody::ExplosionDecay => {
                if let Some(radius) = context.params.explosion_radius {
                    let probability = 1.0_f32 / radius;
                    let mut result = 0;
                    for _ in 0..stack.count {
                        if context.random().next_float() <= probability {
                            result += 1;
                        }
                    }
                    stack.set_count(result);
                }
                Ok(stack)
            }
            FunctionBody::Filtered {
                filter,
                on_pass,
                on_fail,
            } => {
                let function = if filter.matches(&stack)? {
                    on_pass
                } else {
                    on_fail
                };
                match function {
                    Some(function) => function.apply(stack, context),
                    None => Ok(stack),
                }
            }
            FunctionBody::Smelt { use_input_count } => {
                let recipes = match context.params.level {
                    Some(level) => level.recipes(),
                    None => mc_bamboo_recipes::RecipeManager::global(),
                };
                smelt(stack, *use_input_count, recipes)
            }
            FunctionBody::LimitCount { min, max } => {
                let input = stack.count;
                let count = match (min, max) {
                    (None, None) => input,
                    (None, Some(max)) => max.get(context)?.min(input),
                    (Some(min), None) => min.get(context)?.max(input),
                    (Some(min), Some(max)) => {
                        let min = min.get(context)?;
                        let max = max.get(context)?;
                        input.clamp(min, max)
                    }
                };
                stack.set_count(count);
                Ok(stack)
            }
            FunctionBody::SetDamage { damage, add } => {
                if stack.is_damageable() {
                    let max_damage = stack.max_damage();
                    let base = if *add {
                        1.0 - stack.damage_value() as f32 / max_damage as f32
                    } else {
                        0.0
                    };
                    let pct = 1.0 - (damage.get(context)? + base).clamp(0.0, 1.0);
                    stack.set_damage_value((pct * max_damage as f32).floor() as i32);
                }
                Ok(stack)
            }
            FunctionBody::SetEnchantments { enchantments, add } => {
                if stack.item == items::BOOK {
                    stack = stack.transmute_copy(items::ENCHANTED_BOOK);
                }
                let component = stack.enchantment_component();
                let mut levels = stack.enchantment_levels(component);
                for (enchantment, provider) in enchantments {
                    let Some(name) = names::enchantment_name(*enchantment) else {
                        continue;
                    };
                    let current = levels.get(&*name).copied().unwrap_or(0);
                    let value = provider.get(context)?;
                    let level = if *add {
                        current.wrapping_add(value).clamp(0, 255)
                    } else {
                        value.clamp(0, 255)
                    };
                    if level <= 0 {
                        levels.remove(&*name);
                    } else {
                        levels.insert(name.into_owned(), level);
                    }
                }
                stack.set_enchantment_levels(component, levels);
                Ok(stack)
            }
            FunctionBody::SetInstrument(options) => {
                if !options.is_empty() {
                    let index = context.random().next_int(options.len() as i32) as usize;
                    if let Some(name) = names::instrument_name(options[index]) {
                        stack.set_component(INSTRUMENT, Value::from(name.into_owned()));
                    }
                }
                Ok(stack)
            }
            FunctionBody::SetName {
                name,
                target,
                entity,
            } => {
                let Some(name) = name else {
                    return Ok(stack);
                };
                let name = if let Some(target) = entity {
                    context
                        .params
                        .level
                        .and_then(|level| {
                            level.resolve_text(
                                target.get(context.params),
                                std::slice::from_ref(name),
                            )
                        })
                        .and_then(|mut result| result.pop())
                        .ok_or_else(|| {
                            LootError::Unsupported(
                                "set_name needs command text resolution".to_owned(),
                            )
                        })?
                } else {
                    name.clone()
                };
                stack.set_component(target, name);
                Ok(stack)
            }
            FunctionBody::SetOminousBottleAmplifier(amplifier) => {
                let value = amplifier.get(context)?.clamp(0, 4);
                if value == 0 {
                    stack.remove_component(OMINOUS_BOTTLE_AMPLIFIER);
                } else {
                    stack.set_component(OMINOUS_BOTTLE_AMPLIFIER, Value::from(value));
                }
                Ok(stack)
            }
            FunctionBody::SetPotion(potion) => {
                let Some(name) = names::potion_name(*potion) else {
                    return Ok(stack);
                };
                let mut contents = stack
                    .effective(POTION_CONTENTS)
                    .as_deref()
                    .and_then(Value::as_object)
                    .cloned()
                    .unwrap_or_default();
                contents.insert("potion".to_owned(), Value::from(name));
                stack.set_component(POTION_CONTENTS, Value::Object(contents));
                Ok(stack)
            }
            FunctionBody::SetStewEffect(effects) => {
                if stack.item == items::SUSPICIOUS_STEW && !effects.is_empty() {
                    let index = context.random().next_int(effects.len() as i32) as usize;
                    let (effect, duration) = &effects[index];
                    let mut duration = duration.get(context)?;
                    let Some(effect_name) = names::mob_effect_name(*effect) else {
                        return Ok(stack);
                    };
                    if !loot::mob_effect_is_instantaneous(effect_name) {
                        duration *= 20;
                    }
                    let mut list = stack
                        .effective(SUSPICIOUS_STEW_EFFECTS)
                        .as_deref()
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default();
                    list.push(json!({"id": effect_name, "duration": duration}));
                    stack.set_component(SUSPICIOUS_STEW_EFFECTS, Value::Array(list));
                }
                Ok(stack)
            }
            FunctionBody::ExplorationMap(spec) => exploration_map(stack, spec, context),
            FunctionBody::SetRandomDyes(number) => Ok(set_random_dyes(stack, number, context)?),
            FunctionBody::SetRandomPotion(options) => {
                Ok(set_random_potion(stack, options.as_deref(), context))
            }
            FunctionBody::Extended(extended) => crate::function_ext::run(extended, stack, context),
            FunctionBody::Reference(name) => {
                let modifier = context.item_modifier(name).ok_or_else(|| {
                    LootError::Unsupported(format!("unresolved item modifier {name}"))
                })?;
                let id = std::sync::Arc::as_ptr(&modifier).cast();
                if !context.enter_element(id) {
                    return Ok(stack);
                }
                let result = modifier.apply(stack, context);
                context.leave_element(id);
                result
            }
        }
    }
}

/// `item_modifier` 的一个标签（`#名字`）展开成按名字的引用，顺序照标签；没有这个标签是
/// 解码失败。
///
/// One `item_modifier` tag (`#name`) expanded into references by name in tag order; a
/// missing tag is a decoding failure.
fn tagged_functions(tag: &str) -> Result<Vec<LootFunction>> {
    let name = crate::entity_parts::namespaced(tag.trim_start_matches('#'));
    let members = crate::data::current_tag(crate::data::Kind::Modifier, &name)
        .ok_or_else(|| LootError::Invalid(format!("Unknown item modifier tag #{name}")))?;
    Ok(members
        .into_iter()
        .map(|member| {
            crate::data::record(crate::data::Kind::Modifier, &member);
            LootFunction {
                condition: None,
                body: FunctionBody::Reference(member),
            }
        })
        .collect())
}

/// 官方 `ExplorationMapFunction.run`。世界侧已经做完 `findNearestMapStructure`、
/// `MapItem.applyNewSavedData`、`renderBiomePreviewMap` 和 `addTargetDecoration` 的世界
/// 部分，这里只把该写到物品堆上的两个组件写进去。
///
/// `ExplorationMapFunction.run`. The world side has already located the structure,
/// created the saved data and rendered the preview; here we only write the two
/// item-stack components.
fn exploration_map(
    mut stack: LootStack,
    spec: &ExplorationMapSpec,
    context: &LootContext<'_, '_, '_>,
) -> Result<LootStack> {
    // 空堆、没有 ORIGIN、假世界（没有 level 视图）和找不到结构，官方都原样退回。
    // Empty stack, missing ORIGIN, a fake world (no level view), and "no structure
    // found" all return the input stack unchanged in vanilla.
    if stack.is_empty() {
        return Ok(stack);
    }
    let Some(origin) = context.params.origin else {
        return Ok(stack);
    };
    let Some(level) = context.params.level else {
        return Ok(stack);
    };
    let request = ExplorationMapRequest {
        origin: origin.block_pos(),
        destination: &spec.destination,
        decoration: &spec.decoration,
        zoom: spec.zoom,
        search_radius: spec.search_radius,
        skip_existing_chunks: spec.skip_existing_chunks,
    };
    let Some(result) = level.exploration_map(&request)? else {
        return Ok(stack);
    };

    // `MapItem.applyNewSavedData` → `map.set(DataComponents.MAP_ID, newId)`。
    // `MapItem.applyNewSavedData` → `map.set(DataComponents.MAP_ID, newId)`.
    stack.set_component(MAP_ID, Value::from(result.map_id));

    // `MapItemSavedData.addTargetDecoration`：key 固定 `"+"`、rotation 180，
    // 坐标是结构的绝对方块坐标；`withDecoration` 会覆盖已有的同名条目。
    // `MapItemSavedData.addTargetDecoration`: fixed key `"+"`, rotation 180,
    // absolute block coordinates of the structure; `withDecoration` overwrites
    // an existing entry with the same key.
    let mut decorations = stack
        .effective(MAP_DECORATIONS)
        .as_deref()
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    decorations.insert(
        "+".to_owned(),
        json!({
            "type": spec.decoration,
            "x": f64::from(result.target_x),
            "z": f64::from(result.target_z),
            "rotation": 180.0_f32,
        }),
    );
    stack.set_component(MAP_DECORATIONS, Value::Object(decorations));
    Ok(stack)
}

fn parse_optional_function(
    map: &Map<String, Value>,
    name: &str,
    depth: usize,
) -> Result<Option<Box<LootFunction>>> {
    match field(map, name) {
        Some(value) => Ok(Some(Box::new(LootFunction::parse_at(value, depth + 1)?))),
        None => Ok(None),
    }
}

fn parse_component_patch(value: &Value) -> Result<Vec<(String, Option<Value>)>> {
    let map = object(value, "components")?;
    let mut patch = Vec::with_capacity(map.len());
    for (name, value) in map {
        if let Some(removed) = name.strip_prefix('!') {
            patch.push((removed.to_owned(), None));
        } else if value.is_null() {
            patch.push((name.clone(), None));
        } else {
            patch.push((name.clone(), Some(value.clone())));
        }
    }
    Ok(patch)
}

fn parse_bonus_formula(map: &Map<String, Value>, what: &str) -> Result<BonusFormula> {
    let formula = string(required(map, "formula", what)?, "formula")?;
    // 公式参数在 `parameters` 里，`ore_drops` 没有参数。
    let parameters = field(map, "parameters");
    let parameter = |name: &str| -> Result<&Value> {
        match parameters {
            Some(parameters) => required(object(parameters, "parameters")?, name, "parameters"),
            None => Err(LootError::Invalid(format!(
                "apply_bonus formula `{formula}` is missing `parameters.{name}`"
            ))),
        }
    };
    match formula {
        "minecraft:binomial_with_bonus_count" => Ok(BonusFormula::Binomial {
            extra: i32_value(parameter("extra")?, "extra")?,
            probability: f32_value(parameter("probability")?, "probability")?,
        }),
        "minecraft:ore_drops" => Ok(BonusFormula::OreDrops),
        "minecraft:uniform_bonus_count" => Ok(BonusFormula::Uniform {
            bonus_multiplier: i32_value(parameter("bonusMultiplier")?, "bonusMultiplier")?,
        }),
        other => Err(LootError::Invalid(format!(
            "unknown apply_bonus formula `{other}`"
        ))),
    }
}

fn parse_component_source(value: &Value) -> Result<ComponentSource> {
    let name = string(value, "source")?;
    match name {
        "block_entity" => Ok(ComponentSource::BlockEntity),
        "tool" => Ok(ComponentSource::Tool),
        other => EntityTarget::from_name(other)
            .map(ComponentSource::Entity)
            .ok_or_else(|| LootError::Invalid(format!("unknown copy_components source `{other}`"))),
    }
}

/// `ApplyBonusCount.run`：工具上附魔等级决定额外数量。
fn apply_bonus(
    stack: &mut LootStack,
    formula: BonusFormula,
    level: i32,
    random: &dyn RandomSource,
) {
    match formula {
        BonusFormula::Binomial { extra, probability } => {
            let mut count = stack.count;
            for _ in 0..level.wrapping_add(extra).max(0) {
                if random.next_float() < probability {
                    count += 1;
                }
            }
            stack.set_count(count);
        }
        BonusFormula::OreDrops => {
            if level > 0 {
                let bonus = random.next_int(level + 2) - 1;
                let bonus = bonus.max(0);
                stack.set_count(stack.count.wrapping_mul(bonus + 1));
            }
        }
        BonusFormula::Uniform { bonus_multiplier } => {
            let bound = bonus_multiplier.wrapping_mul(level).wrapping_add(1);
            if bound > 0 {
                stack.set_count(stack.count.wrapping_add(random.next_int(bound)));
            }
        }
    }
}

/// `CopyComponentsFunction`：从方块实体、实体或工具物品堆的组件映射里复制。
/// 官方 `source.get(context)` 返回 null 时原样退回，这里缺视图时也原样退回。
///
/// `CopyComponentsFunction`: copies from a block entity, an entity or the tool stack.
/// Vanilla returns unchanged when `source.get(context)` is null; a missing view does the same.
fn copy_components(
    stack: &mut LootStack,
    source: ComponentSource,
    include: Option<&[String]>,
    exclude: &[String],
    context: &LootContext<'_, '_, '_>,
) -> Result<()> {
    let components = match source {
        ComponentSource::BlockEntity => match context.params.block_entity.as_ref() {
            Some(block_entity) => std::borrow::Cow::Borrowed(&block_entity.components),
            None => return Ok(()),
        },
        ComponentSource::Entity(target) => match target.get(context.params) {
            Some(entity) => std::borrow::Cow::Borrowed(&entity.components),
            None => return Ok(()),
        },
        // 工具是游戏里的真实物品堆，组件还在网络字节里，这里才编码成 JSON。
        // The tool is a real game stack whose components are still opaque bytes, which
        // this is the place that encodes to JSON.
        ComponentSource::Tool => match context.params.tool.as_ref() {
            Some(tool) => {
                if let Some(include) = include {
                    for name in include {
                        if !exclude.contains(name)
                            && let Some(value) = tool.effective(name)
                        {
                            stack.set_component(name, value.into_owned());
                        }
                    }
                    return Ok(());
                }
                std::borrow::Cow::Owned(tool.effective_components())
            }
            None => return Ok(()),
        },
    };
    for (name, value) in components.iter() {
        if exclude.contains(name) {
            continue;
        }
        if include.is_some_and(|include| !include.contains(name)) {
            continue;
        }
        stack.set_component(name, value.clone());
    }
    Ok(())
}

/// `CopyBlockState.run`：把当前方块状态里同名的属性写进 `block_state` 组件。
fn copy_state(stack: &mut LootStack, properties: &[String], context: &LootContext<'_, '_, '_>) {
    let Some(state) = context.params.block_state else {
        return;
    };
    let mut values = stack
        .effective(BLOCK_STATE)
        .as_deref()
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    for property in properties {
        if let Some(value) = state.property_text(property) {
            values.insert(property.clone(), Value::from(value));
        }
    }
    if values.is_empty() {
        stack.remove_component(BLOCK_STATE);
    } else {
        stack.set_component(BLOCK_STATE, Value::Object(values));
    }
}

/// `EnchantRandomlyFunction.run`。
fn enchant_randomly(
    stack: LootStack,
    options: Option<&[i32]>,
    only_compatible: bool,
    include_additional_cost: bool,
    context: &LootContext<'_, '_, '_>,
) -> LootStack {
    let target_is_book = stack.item == items::BOOK;
    let should_check = !target_is_book && only_compatible;
    let data = context.data();
    let candidates: Vec<i32> = match options {
        Some(options) => options
            .iter()
            .copied()
            .filter(|id| {
                !should_check
                    || data
                        .enchantment_def(*id)
                        .is_some_and(|def| def.is_supported(stack.item))
            })
            .collect(),
        None => data
            .enchantment_defs()
            .iter()
            .enumerate()
            .filter(|(_, def)| !should_check || def.is_supported(stack.item))
            .map(|(index, _)| index as i32)
            .collect(),
    };
    if candidates.is_empty() {
        return stack;
    }
    let index = context.random().next_int(candidates.len() as i32) as usize;
    let enchantment = candidates[index];
    let Some(def) = data.enchantment_def(enchantment) else {
        return stack;
    };
    let level = context.random().mth_next_int(def.min_level, def.max_level);
    let mut stack = if stack.item == items::BOOK {
        stack.transmute_copy(items::ENCHANTED_BOOK)
    } else {
        stack
    };
    stack.enchant(enchantment, level);
    if include_additional_cost && context.params.additional_cost_component_allowed.is_some() {
        let cost = 2 + context.random().next_int(5 + level * 10) + 3 * level;
        stack.set_component(ADDITIONAL_TRADE_COST, Value::from(cost));
    }
    stack
}

/// `EnchantmentHelper.enchantItem`，随机数的取数顺序完全照官方。
fn enchant_with_levels(
    mut stack: LootStack,
    cost: i32,
    options: Option<&[i32]>,
    data: &crate::LootData,
    random: &dyn RandomSource,
) -> LootStack {
    let enchantments = select_enchantment(&stack, cost, options, data.enchantment_defs(), random);
    if stack.item == items::BOOK {
        stack = stack.transmute_copy(items::ENCHANTED_BOOK);
    }
    for (enchantment, level) in enchantments {
        stack.enchant(enchantment, level);
    }
    stack
}

/// EnchantmentsByCostWithDifficulty：先取等级，再从刷怪装备标签中选附魔。标签和附魔定义
/// 按 `data` 那一代。
///
/// EnchantmentsByCostWithDifficulty draws a cost, then selects from the mob-spawn tag.
/// The tag and the enchantment definitions are those of the generation of `data`.
pub fn mob_spawn_enchantments(
    data: &crate::LootData,
    stack: &LootStack,
    special: f32,
    random: &dyn RandomSource,
) -> Vec<(i32, i32)> {
    let cost = 5 + random.next_int((special * 17.0) as i32 + 1);
    let options = data
        .tags()
        .find("minecraft:enchantment", "minecraft:on_mob_spawn_equipment");
    select_enchantment(stack, cost, options, data.enchantment_defs(), random)
}

/// 按指定的附魔集合和费用选择附魔，保留集合中的候选顺序。
/// Select enchantments from a provider's ordered options at the given cost.
pub fn enchantments_by_cost(
    data: &crate::LootData,
    stack: &LootStack,
    cost: i32,
    options: &[i32],
    random: &dyn RandomSource,
) -> Vec<(i32, i32)> {
    select_enchantment(stack, cost, Some(options), data.enchantment_defs(), random)
}

/// `EnchantmentHelper.selectEnchantment`。
fn select_enchantment(
    stack: &LootStack,
    mut cost: i32,
    options: Option<&[i32]>,
    defs: &[EnchantmentDef],
    random: &dyn RandomSource,
) -> Vec<(i32, i32)> {
    let def = |id: i32| usize::try_from(id).ok().and_then(|index| defs.get(index));
    let mut results = Vec::new();
    let Some(enchantable) = stack.item().enchantable else {
        return results;
    };
    cost = cost.wrapping_add(
        1 + random.next_int(enchantable / 4 + 1) + random.next_int(enchantable / 4 + 1),
    );
    let span = (random.next_float() + random.next_float() - 1.0) * 0.15;
    cost = (cost as f32 + cost as f32 * span)
        .round()
        .clamp(1.0, i32::MAX as f32) as i32;
    let mut candidates = available_enchantments(cost, stack, options, defs);
    if candidates.is_empty() {
        return results;
    }
    if let Some(index) = weighted_random(&candidates, defs, random) {
        results.push(candidates[index]);
    }
    while random.next_int(50) <= cost {
        if let Some((last, _)) = results.last() {
            // `filterCompatibleEnchantments` 把和最后一个结果不兼容的候选取掉。
            candidates.retain(|(enchantment, _)| {
                *last != *enchantment
                    && def(*last).is_none_or(|def| !def.excludes(*enchantment))
                    && def(*enchantment).is_none_or(|other| !other.excludes(*last))
            });
        }
        if candidates.is_empty() {
            break;
        }
        if let Some(index) = weighted_random(&candidates, defs, random) {
            results.push(candidates[index]);
        }
        cost /= 2;
    }
    results
}

/// `EnchantmentHelper.getAvailableEnchantmentResults`。
fn available_enchantments(
    cost: i32,
    stack: &LootStack,
    options: Option<&[i32]>,
    defs: &[EnchantmentDef],
) -> Vec<(i32, i32)> {
    let is_book = stack.item == items::BOOK;
    let mut results = Vec::new();
    let ids: Vec<i32> = match options {
        Some(options) => options.to_vec(),
        None => (0..defs.len() as i32).collect(),
    };
    for id in ids {
        let Some(def) = usize::try_from(id).ok().and_then(|index| defs.get(index)) else {
            continue;
        };
        if !def.is_primary(stack.item) && !is_book {
            continue;
        }
        for level in (def.min_level..=def.max_level).rev() {
            if cost >= def.min_cost_at(level) && cost <= def.max_cost_at(level) {
                results.push((id, level));
                break;
            }
        }
    }
    results
}

/// `WeightedRandom.getRandomItem`：总权重为 0 时返回 `None`。
fn weighted_random(
    items: &[(i32, i32)],
    defs: &[EnchantmentDef],
    random: &dyn RandomSource,
) -> Option<usize> {
    let weight_of = |enchantment: i32| {
        usize::try_from(enchantment)
            .ok()
            .and_then(|index| defs.get(index))
            .map_or(1, |def| def.weight)
    };
    let total: i32 = items
        .iter()
        .map(|(enchantment, _)| weight_of(*enchantment))
        .fold(0, i32::wrapping_add);
    if total == 0 {
        return None;
    }
    let mut selection = random.next_int(total);
    for (index, (enchantment, _)) in items.iter().enumerate() {
        selection = selection.wrapping_sub(weight_of(*enchantment));
        if selection < 0 {
            return Some(index);
        }
    }
    None
}

/// `DyeColor.getTextureDiffuseColor`：16 种颜色的 ARGB，顺序照 `VALUES`。
const DYE_DIFFUSE: [i32; 16] = [
    16383998, 16351261, 13061821, 3847130, 16701501, 8439583, 15961002, 4673362, 10329495, 1481884,
    8991416, 3949738, 8606770, 6192150, 11546150, 1908001,
];

/// `SetRandomDyesFunction.run` + `DyedItemColor.applyDyes`：先取 N 个随机颜色，
/// 和已有的 `dyed_color` 一起按官方公式加权平均，再写回组件。
fn set_random_dyes(
    mut stack: LootStack,
    number: &IntProvider,
    context: &LootContext<'_, '_, '_>,
) -> Result<LootStack> {
    let count = number.get(context)?;
    if count <= 0 {
        return Ok(stack);
    }
    let diffuse = |id: usize| {
        let rgb = DYE_DIFFUSE[id];
        [
            (rgb >> 16) & 0xff,
            (rgb >> 8) & 0xff,
            rgb & 0xff,
            ((rgb >> 16) & 0xff).max((rgb >> 8) & 0xff).max(rgb & 0xff),
        ]
    };
    let mut totals = [0_i32; 4];
    let mut parts = 0_i32;
    let existing = stack
        .effective("minecraft:dyed_color")
        .as_deref()
        .and_then(Value::as_i64);
    if let Some(existing) = existing {
        let rgb = existing as i32;
        let parts_of = |rgb: i32| [(rgb >> 16) & 0xff, (rgb >> 8) & 0xff, rgb & 0xff];
        let channels = parts_of(rgb);
        for (index, value) in channels.iter().enumerate() {
            totals[index] += *value;
        }
        totals[3] += channels.iter().copied().max().unwrap_or(0);
        parts += 1;
    }
    for _ in 0..count {
        let index = context.random().next_int(DYE_DIFFUSE.len() as i32);
        if index < 0 || index as usize >= DYE_DIFFUSE.len() {
            return Err(LootError::Invalid("dye index out of range".to_owned()));
        }
        let channels = diffuse(index as usize);
        for (total, value) in totals.iter_mut().zip(channels) {
            *total += value;
        }
        parts += 1;
    }
    // 官方先把三个通道的和整除份数，再用「亮度之和 / 份数」的浮点商放大。
    let average: [i32; 3] = std::array::from_fn(|index| totals[index] / parts);
    let brightest = totals[3] as f32 / parts as f32;
    let max = average.iter().copied().max().unwrap_or(0) as f32;
    let mut channels = [0_i32; 3];
    for (index, total) in average.iter().enumerate() {
        channels[index] = if max > 0.0 {
            (*total as f32 * brightest / max) as i32
        } else {
            0
        };
    }
    let rgb = (channels[0] << 16) | (channels[1] << 8) | channels[2];
    if !stack.is_empty() {
        stack.set_count(1);
        stack.set_component("minecraft:dyed_color", Value::from(rgb));
    }
    Ok(stack)
}

/// `SetRandomPotionFunction.run`：从候选药水（或整个注册表）里随机取一个写进
/// `potion_contents`，其余字段保留。
fn set_random_potion(
    mut stack: LootStack,
    options: Option<&[i32]>,
    context: &LootContext<'_, '_, '_>,
) -> LootStack {
    let count = options.map_or_else(
        || mc_bamboo_data::registries::potion::NAMES.len() as i32,
        |ids| ids.len() as i32,
    );
    if count <= 0 {
        return stack;
    }
    let index = context.random().next_int(count);
    if index < 0 || index as usize >= count as usize {
        return stack;
    }
    let id = options.map_or(index, |ids| ids[index as usize]);
    let Some(name) = names::potion_name(id) else {
        return stack;
    };
    let mut contents = stack
        .effective(POTION_CONTENTS)
        .as_deref()
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    contents.insert("potion".to_owned(), Value::from(name));
    stack.set_component(POTION_CONTENTS, Value::Object(contents));
    stack
}

/// `SmeltItemFunction.run`：按输入找熔炉配方，结果的数量按输入数量放大。
pub(crate) fn smelt(
    stack: LootStack,
    use_input_count: bool,
    recipes: &mc_bamboo_recipes::RecipeManager<'_>,
) -> Result<LootStack> {
    if stack.is_empty() {
        return Ok(stack);
    }
    let Some(recipe) = recipes.smelting(stack.item) else {
        return Ok(stack);
    };
    let input = mc_bamboo_protocol::item::ItemStack::new(stack.item, stack.count);
    let Some(output) =
        mc_bamboo_recipes::assemble(recipe, &[input]).filter(|output| !output.is_empty())
    else {
        return Ok(stack);
    };
    let count = (if use_input_count { stack.count } else { 1 }).wrapping_mul(output.count);
    let limit = output.max_stack_size();
    Ok(LootStack::from_item_stack(&output)?.copy_with_count(count.min(limit)))
}

/// 解析条目和池中的修饰器。
/// Decode the modifier of an entry or pool.
pub(crate) fn parse_modifier(value: Option<&Value>) -> Result<Option<LootFunction>> {
    value.map(LootFunction::parse).transpose()
}
