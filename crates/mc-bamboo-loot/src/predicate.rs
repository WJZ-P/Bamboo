//! 官方 `net.minecraft.advancements.predicates` 下战利品表会用到的谓词。
//!
//! 字段名、默认值和求值顺序都照官方 codec 和 `matches` 写。世界相关的部分走
//! [`LevelView`]，调用方没提供数据时返回 [`LootError::Unsupported`]，不猜默认值。
//!
//! 效果、NBT、队伍、闪电、玩家和流体谓词在 [`crate::entity_parts`]。本实现还没有的
//! 子谓词在解析时记下名字，求值到那里报不支持。
//!
//! The effects, NBT, team, lightning, player and fluid predicates live in
//! [`crate::entity_parts`]. Sub-predicates not modelled yet are recorded by name at
//! parse time and reported as unsupported when evaluated.

use std::collections::BTreeMap;

use mc_bamboo_blocks::BlockState;
use mc_bamboo_protocol::components::ComponentValue;
use serde_json::{Map, Value};

use crate::context::{DamageSourceView, EntityView, LevelView, LootContext, Position};
use crate::entity_parts::{
    FluidPredicate, LightningBoltPredicate, MobEffectsPredicate, NbtPredicate, PlayerPredicate,
    PropertyValue, namespaced,
};
use crate::item_parts::{self, ComponentSource, ItemSubPredicate};
use crate::json::{field, i32_value, invalid, object, opt_bool, required, string};
use crate::names::{self, Registry};
use crate::stack::LootStack;
use crate::{LootError, Result};

fn unsupported(what: impl Into<String>) -> LootError {
    LootError::Unsupported(what.into())
}

/// `MinMaxBounds.Ints`。`min` 和 `max` 都可以缺。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct IntBounds {
    pub min: Option<i32>,
    pub max: Option<i32>,
}

impl IntBounds {
    pub const ANY: Self = Self {
        min: None,
        max: None,
    };

    pub fn exactly(value: i32) -> Self {
        Self {
            min: Some(value),
            max: Some(value),
        }
    }

    /// 官方 codec 接受单个数字或者 `{min, max}`，上下界颠倒时数据非法。
    pub fn parse(value: &Value, what: &str) -> Result<Self> {
        let bounds = match value {
            Value::Number(_) => return Ok(Self::exactly(i32_value(value, what)?)),
            Value::Object(map) => Self {
                min: field(map, "min")
                    .map(|value| i32_value(value, what))
                    .transpose()?,
                max: field(map, "max")
                    .map(|value| i32_value(value, what))
                    .transpose()?,
            },
            _ => return Err(invalid(format!("{what} must be an int or an int range"))),
        };
        if let (Some(min), Some(max)) = (bounds.min, bounds.max)
            && min > max
        {
            return Err(invalid(format!("{what} has swapped bounds")));
        }
        Ok(bounds)
    }

    pub fn matches(&self, value: i32) -> bool {
        self.min.is_none_or(|min| min <= value) && self.max.is_none_or(|max| value <= max)
    }

    pub fn is_any(&self) -> bool {
        self.min.is_none() && self.max.is_none()
    }
}

/// `MinMaxBounds.Doubles`。平方上下界在构造时算好，和官方一样。
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct DoubleBounds {
    pub min: Option<f64>,
    pub max: Option<f64>,
    min_sqr: Option<f64>,
    max_sqr: Option<f64>,
}

impl DoubleBounds {
    pub const ANY: Self = Self {
        min: None,
        max: None,
        min_sqr: None,
        max_sqr: None,
    };

    pub fn new(min: Option<f64>, max: Option<f64>) -> Self {
        Self {
            min,
            max,
            min_sqr: min.map(|value| value * value),
            max_sqr: max.map(|value| value * value),
        }
    }

    pub fn parse(value: &Value, what: &str) -> Result<Self> {
        let bounds = match value {
            Value::Number(_) => {
                let value = value
                    .as_f64()
                    .ok_or_else(|| invalid(format!("{what} must be a double")))?;
                return Ok(Self::new(Some(value), Some(value)));
            }
            Value::Object(map) => Self::new(
                field(map, "min")
                    .map(|value| {
                        value
                            .as_f64()
                            .ok_or_else(|| invalid(format!("{what} must be a double")))
                    })
                    .transpose()?,
                field(map, "max")
                    .map(|value| {
                        value
                            .as_f64()
                            .ok_or_else(|| invalid(format!("{what} must be a double")))
                    })
                    .transpose()?,
            ),
            _ => {
                return Err(invalid(format!(
                    "{what} must be a double or a double range"
                )));
            }
        };
        if let (Some(min), Some(max)) = (bounds.min, bounds.max)
            && min > max
        {
            return Err(invalid(format!("{what} has swapped bounds")));
        }
        Ok(bounds)
    }

    pub fn matches(&self, value: f64) -> bool {
        self.min.is_none_or(|min| min <= value) && self.max.is_none_or(|max| value <= max)
    }

    pub fn matches_sqr(&self, value_sqr: f64) -> bool {
        self.min_sqr.is_none_or(|min| min <= value_sqr)
            && self.max_sqr.is_none_or(|max| value_sqr <= max)
    }
}

/// 一个附魔谓词：`enchantments` 是附魔集合，`level` 是等级范围。
#[derive(Debug, Clone)]
pub struct EnchantmentPredicate {
    pub enchantments: Option<Vec<i32>>,
    pub level: IntBounds,
}

impl EnchantmentPredicate {
    pub fn parse(value: &Value, what: &str) -> Result<Self> {
        let map = object(value, what)?;
        Ok(Self {
            enchantments: names::opt_holder_set(map, "enchantments", Registry::Enchantment, what)?,
            level: match field(map, "levels") {
                Some(value) => IntBounds::parse(value, what)?,
                None => IntBounds::ANY,
            },
        })
    }

    /// `EnchantmentPredicate.containedIn`。`levels` 只放等级大于 0 的附魔。
    pub fn contained_in(&self, levels: &BTreeMap<i32, i32>) -> bool {
        if let Some(enchantments) = &self.enchantments {
            return enchantments.iter().any(|enchantment| {
                levels.get(enchantment).is_some_and(|level| {
                    *level != 0 && (self.level.is_any() || self.level.matches(*level))
                })
            });
        }
        if !self.level.is_any() {
            return levels.values().any(|level| self.level.matches(*level));
        }
        !levels.is_empty()
    }
}

/// 组件谓词表里的一项，官方 `DataComponentPredicate.Type.CODEC`：键先按谓词类型注册表查，
/// 查不到再按组件类型查，后者是 `AnyValue`（组件在就行）。
///
/// One entry of the predicate map, the official `DataComponentPredicate.Type.CODEC`: the
/// key is looked up as a predicate type first and as a component type second; the latter
/// is an `AnyValue`, which only needs the component to be present.
#[derive(Debug, Clone)]
pub enum PartialComponent {
    /// 注册表里的 15 种子谓词之一。
    ///
    /// One of the 15 registered sub-predicates.
    Sub(ItemSubPredicate),
    /// `AnyValue`：组件存在即可。`kind` 是组件类型的注册表 ID。
    ///
    /// `AnyValue`: the component only has to be present. `kind` is its registry id.
    Present { name: String, kind: i32 },
}

/// `DataComponentExactPredicate` 的一项：组件名、期望值的 JSON，以及按存档 `Codec`
/// 解出来的类型化期望值（解不开时只能按 JSON 比）。
///
/// One entry of `DataComponentExactPredicate`: the component name, the expected JSON and
/// the expected value decoded through the archive codec. Without a decoded value the
/// comparison falls back to JSON equality.
#[derive(Debug, Clone)]
pub struct ExactComponent {
    pub name: String,
    pub value: Value,
    typed: Option<(i32, ComponentValue)>,
}

impl ExactComponent {
    fn new(name: &str, value: &Value) -> Self {
        let name = namespaced(name);
        let typed = item_parts::component_kind(&name)
            .and_then(|kind| item_parts::decode(kind, value).map(|typed| (kind, typed)));
        Self {
            name,
            value: value.clone(),
            typed,
        }
    }

    /// 官方 `DataComponentExactPredicate.test`：取出来的组件值和期望值 `equals`。
    ///
    /// The official `DataComponentExactPredicate.test`: the component equals the expected
    /// value.
    fn matches(&self, source: &dyn ComponentSource) -> bool {
        if source.raw(&self.name) == Some(&self.value) {
            return true;
        }
        self.typed.as_ref().is_some_and(|(kind, expected)| {
            source
                .component(*kind)
                .is_some_and(|actual| *actual == *expected)
        })
    }
}

/// `DataComponentMatchers`：精确组件相等，加上若干部分谓词。
#[derive(Debug, Clone, Default)]
pub struct ComponentMatchers {
    pub exact: Vec<ExactComponent>,
    pub partial: Vec<PartialComponent>,
}

impl ComponentMatchers {
    pub fn is_empty(&self) -> bool {
        self.exact.is_empty() && self.partial.is_empty()
    }

    /// 从 `DataComponentMatchers` 的字段解析：`components` 是精确表，`predicates` 是部分谓词。
    pub fn parse_fields(object: &Map<String, Value>, what: &str) -> Result<Self> {
        let exact = match field(object, "components") {
            Some(value) => Self::parse_exact_map(value, what)?,
            None => Vec::new(),
        };
        let partial = match field(object, "predicates") {
            Some(value) => Self::parse_partial_map(value, what)?,
            None => Vec::new(),
        };
        Ok(Self { exact, partial })
    }

    /// 实体谓词的 `minecraft:components`：精确表本身。
    ///
    /// The `minecraft:components` entity sub-predicate: the exact map itself.
    pub fn set_exact(&mut self, value: &Value, what: &str) -> Result<()> {
        self.exact = Self::parse_exact_map(value, what)?;
        Ok(())
    }

    /// 实体谓词的 `minecraft:predicates`：部分谓词表本身。
    ///
    /// The `minecraft:predicates` entity sub-predicate: the partial map itself.
    pub fn set_partial(&mut self, value: &Value, what: &str) -> Result<()> {
        self.partial = Self::parse_partial_map(value, what)?;
        Ok(())
    }

    fn parse_exact_map(value: &Value, what: &str) -> Result<Vec<ExactComponent>> {
        Ok(object(value, what)?
            .iter()
            .map(|(name, value)| ExactComponent::new(name, value))
            .collect())
    }

    fn parse_partial_map(value: &Value, what: &str) -> Result<Vec<PartialComponent>> {
        object(value, what)?
            .iter()
            .map(|(name, value)| Self::parse_partial_one(name, value, what))
            .collect()
    }

    /// 官方 `Codec.either(谓词类型, 组件类型)`：重名时谓词类型优先。`AnyValue` 的
    /// `MapCodec.unitCodec` 接受任何对象，不要求是空的。
    ///
    /// The official `Codec.either(predicate type, component type)`: a shared name is the
    /// predicate type. `MapCodec.unitCodec` of `AnyValue` accepts any object, not only an
    /// empty one.
    fn parse_partial_one(name: &str, value: &Value, what: &str) -> Result<PartialComponent> {
        let name = namespaced(name);
        if let Some(sub) = ItemSubPredicate::parse(&name, value, what)? {
            return Ok(PartialComponent::Sub(sub));
        }
        let kind = item_parts::component_kind(&name)
            .ok_or_else(|| invalid(format!("unknown component predicate `{name}` in {what}")))?;
        object(value, what)?;
        Ok(PartialComponent::Present { name, kind })
    }

    pub fn matches_stack(&self, stack: &LootStack) -> Result<bool> {
        self.matches_source(&item_parts::StackSource(stack))
    }

    /// 对一张没有默认组件的 JSON 组件表求值（实体、方块实体的组件）。
    ///
    /// Evaluates against a bare JSON component map (entity or block-entity components).
    pub fn matches_components(&self, components: &BTreeMap<String, Value>) -> Result<bool> {
        self.matches_source(&item_parts::MapSource(components))
    }

    /// 官方 `DataComponentMatchers.test`：先精确表，再逐个部分谓词。
    ///
    /// The official `DataComponentMatchers.test`: the exact map, then each partial
    /// predicate.
    pub fn matches_source(&self, source: &dyn ComponentSource) -> Result<bool> {
        Ok(self.matches_exact(source) && self.matches_partial(source)?)
    }

    /// 只看精确表（实体子谓词 `minecraft:components`，官方 `DataComponentExactPredicate`）。
    ///
    /// Only the exact map (the `minecraft:components` entity sub-predicate, official
    /// `DataComponentExactPredicate`).
    pub fn matches_exact(&self, source: &dyn ComponentSource) -> bool {
        self.exact.iter().all(|exact| exact.matches(source))
    }

    /// 只看部分谓词表（实体子谓词 `minecraft:predicates`）。
    ///
    /// Only the partial map (the `minecraft:predicates` entity sub-predicate).
    pub fn matches_partial(&self, source: &dyn ComponentSource) -> Result<bool> {
        for partial in &self.partial {
            let matched = match partial {
                PartialComponent::Sub(sub) => sub.matches(source)?,
                PartialComponent::Present { kind, .. } => source.component(*kind).is_some(),
            };
            if !matched {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

/// `StatePropertiesPredicate`：属性名到精确值或范围。
#[derive(Debug, Clone, Default)]
pub struct StatePropertiesPredicate {
    properties: Vec<(String, ValueMatcher)>,
}

#[derive(Debug, Clone)]
enum ValueMatcher {
    Exact(String),
    Ranged {
        min: Option<String>,
        max: Option<String>,
    },
}

impl StatePropertiesPredicate {
    pub fn parse(value: &Value, what: &str) -> Result<Self> {
        let map = object(value, what)?;
        let mut properties = Vec::with_capacity(map.len());
        for (name, value) in map {
            let matcher = match value {
                Value::String(text) => ValueMatcher::Exact(text.clone()),
                Value::Object(object) => ValueMatcher::Ranged {
                    min: field(object, "min")
                        .map(|value| string(value, what).map(str::to_owned))
                        .transpose()?,
                    max: field(object, "max")
                        .map(|value| string(value, what).map(str::to_owned))
                        .transpose()?,
                },
                _ => {
                    return Err(invalid(format!(
                        "{what} property `{name}` must be a string or a range"
                    )));
                }
            };
            properties.push((name.clone(), matcher));
        }
        Ok(Self { properties })
    }

    pub fn matches(&self, state: BlockState) -> bool {
        self.properties.iter().all(|(name, matcher)| match matcher {
            ValueMatcher::Exact(expected) => mc_bamboo_blocks::predicate::property_text_matches(
                state,
                name,
                Some(expected),
                None,
                None,
            ),
            ValueMatcher::Ranged { min, max } => {
                mc_bamboo_blocks::predicate::property_text_matches(
                    state,
                    name,
                    None,
                    min.as_deref(),
                    max.as_deref(),
                )
            }
        })
    }
}

impl StatePropertiesPredicate {
    /// 官方 `matches(StateHolder)` 用在没有方块状态表的持有者上（流体状态）：属性不存在
    /// 直接 false；精确值要求文本是合法值且相等；范围的两端同样先要是合法值。
    ///
    /// Official `matches(StateHolder)` for a holder without a block-state table (a fluid
    /// state). A missing property is false; an exact matcher needs a valid, equal value;
    /// both ends of a range must be valid values too.
    pub(crate) fn matches_values(&self, values: &[(&'static str, PropertyValue)]) -> bool {
        use std::cmp::Ordering;
        self.properties.iter().all(|(name, matcher)| {
            let Some((_, actual)) = values.iter().find(|(key, _)| key == name) else {
                return false;
            };
            match matcher {
                ValueMatcher::Exact(expected) => actual.compare(expected) == Some(Ordering::Equal),
                ValueMatcher::Ranged { min, max } => {
                    min.as_deref().is_none_or(|min| {
                        matches!(
                            actual.compare(min),
                            Some(Ordering::Equal | Ordering::Greater)
                        )
                    }) && max.as_deref().is_none_or(|max| {
                        matches!(actual.compare(max), Some(Ordering::Equal | Ordering::Less))
                    })
                }
            }
        })
    }
}

/// `ItemPredicate`。
#[derive(Debug, Clone, Default)]
pub struct ItemPredicate {
    pub items: Option<Vec<i32>>,
    pub count: IntBounds,
    pub components: ComponentMatchers,
}

impl ItemPredicate {
    /// 从物品过滤器的存档值解码，保留自定义数据中的数值标签类型。
    ///
    /// Decode a stored item filter, preserving numeric tag types in custom data.
    pub fn parse_tag(tag: &mc_bamboo_nbt::Tag) -> Result<Self> {
        use mc_bamboo_nbt::Tag;
        use mc_bamboo_protocol::components::archive::components::decode_value;
        let Tag::Compound(entries) = tag else {
            return Err(invalid("expected an item filter compound"));
        };
        let member = |name: &str| {
            entries
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value)
        };
        let mut json = crate::tag_to_json(tag);
        if let Some(Tag::Compound(partials)) = member("predicates") {
            for (name, value) in partials {
                if namespaced(name) == "minecraft:custom_data" && matches!(value, Tag::Compound(_))
                {
                    json["predicates"][name] = Value::String(value.to_snbt());
                }
            }
        }
        let mut predicate = Self::parse(&json, "item_filter")?;
        if let Some(Tag::Compound(exact)) = member("components") {
            for entry in &mut predicate.components.exact {
                let kind = item_parts::component_kind(&entry.name)
                    .ok_or_else(|| invalid(format!("unknown component {}", entry.name)))?;
                let value = exact
                    .iter()
                    .find(|(key, _)| namespaced(key) == entry.name)
                    .ok_or_else(|| invalid("missing component"))?;
                entry.typed = Some((
                    kind,
                    decode_value(kind, &value.1, 0).map_err(|e| invalid(e.to_string()))?,
                ));
            }
        }
        Ok(predicate)
    }

    pub fn parse(value: &Value, what: &str) -> Result<Self> {
        let map = object(value, what)?;
        Ok(Self {
            items: names::opt_holder_set(map, "items", Registry::Item, what)?,
            count: match field(map, "count") {
                Some(value) => IntBounds::parse(value, what)?,
                None => IntBounds::ANY,
            },
            components: ComponentMatchers::parse_fields(map, what)?,
        })
    }

    pub fn matches(&self, stack: &LootStack) -> Result<bool> {
        self.matches_source(stack.item, stack.count, &item_parts::StackSource(stack))
    }

    /// 官方 `ItemPredicate.test(ItemInstance)`：物品集合、数量、组件，按这个顺序。
    /// 组件由调用方给，真实物品堆和嵌套的物品模板都走这里。
    ///
    /// The official `ItemPredicate.test(ItemInstance)`: item set, count, components, in
    /// that order. The caller supplies the components, so real stacks and nested item
    /// templates share this path.
    pub fn matches_source(
        &self,
        item: i32,
        count: i32,
        source: &dyn ComponentSource,
    ) -> Result<bool> {
        if let Some(items) = &self.items
            && !items.contains(&item)
        {
            return Ok(false);
        }
        if !self.count.matches(count) {
            return Ok(false);
        }
        self.components.matches_source(source)
    }
}

/// `BlockPredicate`。
#[derive(Debug, Clone, Default)]
pub struct BlockPredicate {
    pub blocks: Option<Vec<i32>>,
    pub properties: Option<StatePropertiesPredicate>,
    /// 带完整元数据的方块实体标签。 / Block entity tag with full metadata.
    pub nbt: Option<NbtPredicate>,
    pub components: ComponentMatchers,
}

impl BlockPredicate {
    pub fn parse(value: &Value, what: &str) -> Result<Self> {
        let map = object(value, what)?;
        Ok(Self {
            blocks: names::opt_holder_set(map, "blocks", Registry::Block, what)?,
            properties: match field(map, "state") {
                Some(value) => Some(StatePropertiesPredicate::parse(value, what)?),
                None => None,
            },
            nbt: field(map, "nbt")
                .map(|v| NbtPredicate::parse(v, what))
                .transpose()?,
            components: ComponentMatchers::parse_fields(map, what)?,
        })
    }

    pub fn matches_state(&self, state: BlockState) -> bool {
        if let Some(blocks) = &self.blocks
            && !blocks.contains(&(state.block_id() as i32))
        {
            return false;
        }
        self.properties
            .as_ref()
            .is_none_or(|properties| properties.matches(state))
    }

    /// 谓词是否要读方块实体。
    pub fn will_match_block_entity(&self) -> bool {
        self.nbt.is_some() || !self.components.is_empty()
    }

    /// 对应官方 `BlockPredicate.matchesBlockEntity(LevelReader, BlockEntity)`。
    pub fn matches_block_entity(&self, context: &LootContext<'_, '_, '_>) -> Result<bool> {
        if !self.will_match_block_entity() {
            return Ok(true);
        }
        let Some(entity) = &context.params.block_entity else {
            return Ok(false);
        };
        if let Some(nbt) = &self.nbt {
            let Some(origin) = context.params.origin else {
                return Ok(false);
            };
            let (x, y, z) = origin.block_pos();
            if !context
                .params
                .level
                .and_then(|level| level.block_entity_nbt(x, y, z))
                .is_some_and(|tag| nbt.matches(&tag))
            {
                return Ok(false);
            }
        }
        self.components.matches_components(&entity.components)
    }

    /// 对应官方 `BlockPredicate.matches(ServerLevel, BlockPos)`。
    pub fn matches(
        &self,
        context: &LootContext<'_, '_, '_>,
        x: i32,
        y: i32,
        z: i32,
    ) -> Result<bool> {
        let level = context.level("block predicate")?;
        match level.is_loaded(x, y, z) {
            Some(true) => {}
            Some(false) => return Ok(false),
            None => {
                return Err(unsupported("block predicate needs LevelView::is_loaded"));
            }
        }
        let state = level
            .block_state(x, y, z)
            .ok_or_else(|| unsupported("block predicate needs LevelView::block_state"))?;
        if !self.matches_state(state) {
            return Ok(false);
        }
        if let Some(nbt) = &self.nbt
            && !level
                .block_entity_nbt(x, y, z)
                .is_some_and(|tag| nbt.matches(&tag))
        {
            return Ok(false);
        }
        if !self.components.is_empty() {
            let Some(components) = level.block_entity_components(x, y, z)? else {
                return Ok(false);
            };
            if !self.components.matches_components(&components)? {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

/// `LightPredicate`：`{"light": {min, max}}`。
#[derive(Debug, Clone, Copy, Default)]
pub struct LightPredicate {
    pub composite: IntBounds,
}

impl LightPredicate {
    pub fn parse(value: &Value, what: &str) -> Result<Self> {
        let map = object(value, what)?;
        Ok(Self {
            composite: match field(map, "light") {
                Some(value) => IntBounds::parse(value, what)?,
                None => IntBounds::ANY,
            },
        })
    }

    pub fn matches(&self, level: &dyn LevelView, x: i32, y: i32, z: i32) -> Result<bool> {
        match level.is_loaded(x, y, z) {
            Some(true) => {}
            Some(false) => return Ok(false),
            None => return Err(unsupported("light predicate needs LevelView::is_loaded")),
        }
        let light = level
            .light(x, y, z)
            .ok_or_else(|| unsupported("light predicate needs LevelView::light"))?;
        Ok(self.composite.matches(light))
    }
}

/// `LocationPredicate`。求值顺序和官方一致。
#[derive(Debug, Clone, Default)]
pub struct LocationPredicate {
    pub x: DoubleBounds,
    pub y: DoubleBounds,
    pub z: DoubleBounds,
    pub biomes: Option<Vec<i32>>,
    /// 结构的 `HolderSet`，在解析时展开标签。
    ///
    /// Structure names after resolving the holder set at parse time.
    pub structures: Option<Vec<String>>,
    pub dimension: Option<String>,
    pub smokey: Option<bool>,
    pub light: Option<LightPredicate>,
    pub block: Option<BlockPredicate>,
    pub fluid: Option<FluidPredicate>,
    pub can_see_sky: Option<bool>,
}

impl LocationPredicate {
    pub fn parse(value: &Value, what: &str) -> Result<Self> {
        let map = object(value, what)?;
        let mut predicate = Self::default();
        if let Some(position) = field(map, "position") {
            let position = object(position, what)?;
            predicate.x = match field(position, "x") {
                Some(value) => DoubleBounds::parse(value, what)?,
                None => DoubleBounds::ANY,
            };
            predicate.y = match field(position, "y") {
                Some(value) => DoubleBounds::parse(value, what)?,
                None => DoubleBounds::ANY,
            };
            predicate.z = match field(position, "z") {
                Some(value) => DoubleBounds::parse(value, what)?,
                None => DoubleBounds::ANY,
            };
        }
        predicate.biomes = names::opt_holder_set(map, "biomes", Registry::Biome, what)?;
        predicate.structures = field(map, "structures")
            .map(|value| {
                let mut structures = Vec::new();
                for name in crate::json::string_or_list(value, what)? {
                    if let Some(tag) = name.strip_prefix('#') {
                        let tag = namespaced(tag);
                        structures.extend(
                            mc_bamboo_data::expand_structure_map_destination(&format!("#{tag}"))
                                .ok_or(LootError::MissingTag(
                                    tag,
                                    "minecraft:worldgen/structure",
                                ))?,
                        );
                    } else {
                        structures.push(namespaced(name));
                    }
                }
                Ok(structures)
            })
            .transpose()?;
        predicate.dimension = field(map, "dimension")
            .map(|value| string(value, what).map(str::to_owned))
            .transpose()?;
        predicate.smokey = field(map, "smokey")
            .map(|value| {
                value
                    .as_bool()
                    .ok_or_else(|| invalid(format!("{what} smokey must be a bool")))
            })
            .transpose()?;
        predicate.light = field(map, "light")
            .map(|value| LightPredicate::parse(value, what))
            .transpose()?;
        predicate.block = field(map, "block")
            .map(|value| BlockPredicate::parse(value, what))
            .transpose()?;
        predicate.fluid = field(map, "fluid")
            .map(|value| FluidPredicate::parse(value, what))
            .transpose()?;
        predicate.can_see_sky = field(map, "can_see_sky")
            .map(|value| {
                value
                    .as_bool()
                    .ok_or_else(|| invalid(format!("{what} can_see_sky must be a bool")))
            })
            .transpose()?;
        Ok(predicate)
    }

    pub fn matches(
        &self,
        context: &LootContext<'_, '_, '_>,
        x: f64,
        y: f64,
        z: f64,
    ) -> Result<bool> {
        if !self.x.matches(x) || !self.y.matches(y) || !self.z.matches(z) {
            return Ok(false);
        }
        let level = context.level("location predicate")?;
        if let Some(dimension) = &self.dimension {
            match level.dimension() {
                Some(actual) if actual == dimension => {}
                Some(_) => return Ok(false),
                None => {
                    return Err(unsupported("location predicate needs LevelView::dimension"));
                }
            }
        }
        let (bx, by, bz) = Position::new(x, y, z).block_pos();
        let loaded = match level.is_loaded(bx, by, bz) {
            Some(loaded) => loaded,
            None => {
                return Err(unsupported("location predicate needs LevelView::is_loaded"));
            }
        };
        if let Some(biomes) = &self.biomes {
            if !loaded {
                return Ok(false);
            }
            let biome = level
                .biome(bx, by, bz)
                .ok_or_else(|| unsupported("location predicate needs LevelView::biome"))?;
            if !biomes.contains(&biome) {
                return Ok(false);
            }
        }
        if let Some(structures) = &self.structures {
            if !loaded {
                return Ok(false);
            }
            let inside = level
                .structure_with_piece_at(bx, by, bz, structures)
                .ok_or_else(|| {
                    unsupported("location predicate needs LevelView::structure_with_piece_at")
                })?;
            if !inside {
                return Ok(false);
            }
        }
        if let Some(smokey) = self.smokey {
            if !loaded {
                return Ok(false);
            }
            let actual = level
                .is_smokey(bx, by, bz)
                .ok_or_else(|| unsupported("location predicate needs LevelView::is_smokey"))?;
            if actual != smokey {
                return Ok(false);
            }
        }
        if let Some(light) = &self.light
            && !light.matches(level, bx, by, bz)?
        {
            return Ok(false);
        }
        if let Some(block) = &self.block
            && !block.matches(context, bx, by, bz)?
        {
            return Ok(false);
        }
        if let Some(fluid) = &self.fluid
            && !fluid.matches(level, bx, by, bz)?
        {
            return Ok(false);
        }
        if let Some(can_see_sky) = self.can_see_sky {
            let actual = level
                .can_see_sky(bx, by, bz)
                .ok_or_else(|| unsupported("location predicate needs LevelView::can_see_sky"))?;
            if actual != can_see_sky {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

/// `EntityFlagsPredicate`。
#[derive(Debug, Clone, Copy, Default)]
pub struct EntityFlagsPredicate {
    pub is_on_ground: Option<bool>,
    pub is_on_fire: Option<bool>,
    pub is_sneaking: Option<bool>,
    pub is_sprinting: Option<bool>,
    pub is_swimming: Option<bool>,
    pub is_flying: Option<bool>,
    pub is_baby: Option<bool>,
    pub is_in_water: Option<bool>,
    pub is_fall_flying: Option<bool>,
}

impl EntityFlagsPredicate {
    pub fn parse(value: &Value, what: &str) -> Result<Self> {
        let map = object(value, what)?;
        Ok(Self {
            is_on_ground: optional_bool(map, "is_on_ground", what)?,
            is_on_fire: optional_bool(map, "is_on_fire", what)?,
            is_sneaking: optional_bool(map, "is_sneaking", what)?,
            is_sprinting: optional_bool(map, "is_sprinting", what)?,
            is_swimming: optional_bool(map, "is_swimming", what)?,
            is_flying: optional_bool(map, "is_flying", what)?,
            is_baby: optional_bool(map, "is_baby", what)?,
            is_in_water: optional_bool(map, "is_in_water", what)?,
            is_fall_flying: optional_bool(map, "is_fall_flying", what)?,
        })
    }

    pub fn matches(&self, entity: &EntityView) -> bool {
        if self
            .is_on_ground
            .is_some_and(|value| value != entity.is_on_ground)
        {
            return false;
        }
        if self
            .is_on_fire
            .is_some_and(|value| value != entity.is_on_fire)
        {
            return false;
        }
        if self
            .is_sneaking
            .is_some_and(|value| value != entity.is_sneaking)
        {
            return false;
        }
        if self
            .is_sprinting
            .is_some_and(|value| value != entity.is_sprinting)
        {
            return false;
        }
        if self
            .is_swimming
            .is_some_and(|value| value != entity.is_swimming)
        {
            return false;
        }
        if self
            .is_flying
            .is_some_and(|value| value != entity.is_flying)
        {
            return false;
        }
        if self
            .is_in_water
            .is_some_and(|value| value != entity.is_in_water)
        {
            return false;
        }
        // 官方只在实体是 LivingEntity 时比较这两个标记。
        if entity.is_living {
            if self
                .is_fall_flying
                .is_some_and(|value| value != entity.is_fall_flying)
            {
                return false;
            }
            if self.is_baby.is_some_and(|value| value != entity.is_baby) {
                return false;
            }
        }
        true
    }
}

fn optional_bool(object: &Map<String, Value>, name: &str, what: &str) -> Result<Option<bool>> {
    field(object, name)
        .map(|value| {
            value
                .as_bool()
                .ok_or_else(|| invalid(format!("{what} `{name}` must be a bool")))
        })
        .transpose()
}

/// `EntityEquipmentPredicate`。
#[derive(Debug, Clone, Default)]
pub struct EntityEquipmentPredicate {
    slots: Vec<(crate::context::EquipmentSlot, ItemPredicate)>,
}

impl EntityEquipmentPredicate {
    pub fn parse(value: &Value, what: &str) -> Result<Self> {
        use crate::context::EquipmentSlot;
        let map = object(value, what)?;
        let mut slots = Vec::new();
        for (name, slot) in [
            ("head", EquipmentSlot::Head),
            ("chest", EquipmentSlot::Chest),
            ("legs", EquipmentSlot::Legs),
            ("feet", EquipmentSlot::Feet),
            ("body", EquipmentSlot::Body),
            ("mainhand", EquipmentSlot::Mainhand),
            ("offhand", EquipmentSlot::Offhand),
        ] {
            if let Some(predicate) = field(map, name) {
                slots.push((slot, ItemPredicate::parse(predicate, what)?));
            }
        }
        Ok(Self { slots })
    }

    pub fn matches(&self, entity: &EntityView) -> Result<bool> {
        if !entity.is_living {
            return Ok(false);
        }
        let empty = LootStack::empty();
        for (slot, predicate) in &self.slots {
            let stack = entity.equipment(*slot).unwrap_or(&empty);
            if !predicate.matches(stack)? {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

/// `SlotsPredicate`：`Codec.unboundedMap(SlotRanges.CODEC, ItemPredicate.CODEC)`。
/// 每个范围名解析成一组槽位编号；`matches` 对每个范围要求至少一格命中。
///
/// `SlotsPredicate`: `Codec.unboundedMap(SlotRanges.CODEC, ItemPredicate.CODEC)`.
/// Each range name resolves to a set of slot ids; `matches` requires at least one
/// matching slot per range.
#[derive(Debug, Clone, Default)]
pub struct SlotsPredicate {
    ranges: Vec<(Vec<i32>, ItemPredicate)>,
}

impl SlotsPredicate {
    pub fn parse(value: &Value, what: &str) -> Result<Self> {
        let map = object(value, what)?;
        let mut ranges = Vec::new();
        for (name, predicate) in map {
            let ids = mc_bamboo_data::slot_ranges::slots_of(name)
                .ok_or_else(|| invalid(format!("unknown slot range `{name}` in {what}")))?;
            ranges.push((ids.to_vec(), ItemPredicate::parse(predicate, what)?));
        }
        Ok(Self { ranges })
    }

    pub fn matches(&self, entity: &EntityView) -> Result<bool> {
        for (ids, predicate) in &self.ranges {
            let mut found = false;
            for id in ids {
                if let Some(stack) = entity.slots.get(id)
                    && predicate.matches(stack)?
                {
                    found = true;
                    break;
                }
            }
            if !found {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

/// `DistancePredicate`。差值先收窄成 `f32`，和官方一样。
#[derive(Debug, Clone, Copy, Default)]
pub struct DistancePredicate {
    pub x: DoubleBounds,
    pub y: DoubleBounds,
    pub z: DoubleBounds,
    pub horizontal: DoubleBounds,
    pub absolute: DoubleBounds,
}

impl DistancePredicate {
    pub fn parse(value: &Value, what: &str) -> Result<Self> {
        let map = object(value, what)?;
        let bounds = |name: &str| -> Result<DoubleBounds> {
            match field(map, name) {
                Some(value) => DoubleBounds::parse(value, what),
                None => Ok(DoubleBounds::ANY),
            }
        };
        Ok(Self {
            x: bounds("x")?,
            y: bounds("y")?,
            z: bounds("z")?,
            horizontal: bounds("horizontal")?,
            absolute: bounds("absolute")?,
        })
    }

    pub fn matches(&self, from: Position, to: Position) -> bool {
        let xd = (from.x - to.x) as f32;
        let yd = (from.y - to.y) as f32;
        let zd = (from.z - to.z) as f32;
        if !self.x.matches(f64::from(xd.abs()))
            || !self.y.matches(f64::from(yd.abs()))
            || !self.z.matches(f64::from(zd.abs()))
        {
            return false;
        }
        if !self.horizontal.matches_sqr(f64::from(xd * xd + zd * zd)) {
            return false;
        }
        self.absolute
            .matches_sqr(f64::from(xd * xd + yd * yd + zd * zd))
    }
}

/// `MovementPredicate`。速度是 `getKnownMovement()` 乘 20。
#[derive(Debug, Clone, Copy, Default)]
pub struct MovementPredicate {
    pub x: DoubleBounds,
    pub y: DoubleBounds,
    pub z: DoubleBounds,
    pub speed: DoubleBounds,
    pub horizontal_speed: DoubleBounds,
    pub vertical_speed: DoubleBounds,
    pub fall_distance: DoubleBounds,
}

impl MovementPredicate {
    pub fn parse(value: &Value, what: &str) -> Result<Self> {
        let map = object(value, what)?;
        let bounds = |name: &str| -> Result<DoubleBounds> {
            match field(map, name) {
                Some(value) => DoubleBounds::parse(value, what),
                None => Ok(DoubleBounds::ANY),
            }
        };
        Ok(Self {
            x: bounds("x")?,
            y: bounds("y")?,
            z: bounds("z")?,
            speed: bounds("speed")?,
            horizontal_speed: bounds("horizontal_speed")?,
            vertical_speed: bounds("vertical_speed")?,
            fall_distance: bounds("fall_distance")?,
        })
    }

    pub fn matches(&self, x: f64, y: f64, z: f64, fall_distance: f64) -> bool {
        if !self.x.matches(x) || !self.y.matches(y) || !self.z.matches(z) {
            return false;
        }
        let speed_sqr = x * x + y * y + z * z;
        if !self.speed.matches_sqr(speed_sqr) {
            return false;
        }
        let horizontal_sqr = x * x + z * z;
        if !self.horizontal_speed.matches_sqr(horizontal_sqr) {
            return false;
        }
        self.vertical_speed.matches(y.abs()) && self.fall_distance.matches(fall_distance)
    }
}

/// `EntityTagPredicate`：积分板标签。
#[derive(Debug, Clone, Default)]
pub struct EntityTagPredicate {
    pub any_of: Option<Vec<String>>,
    pub all_of: Option<Vec<String>>,
    pub none_of: Option<Vec<String>>,
}

impl EntityTagPredicate {
    pub fn parse(value: &Value, what: &str) -> Result<Self> {
        let map = object(value, what)?;
        let list = |name: &str| -> Result<Option<Vec<String>>> {
            field(map, name)
                .map(|value| super::json::string_list(value, what))
                .transpose()
        };
        Ok(Self {
            any_of: list("any_of")?,
            all_of: list("all_of")?,
            none_of: list("none_of")?,
        })
    }

    pub fn matches(&self, tags: &[String]) -> bool {
        let contains = |tag: &str| tags.iter().any(|actual| actual == tag);
        if self
            .any_of
            .as_ref()
            .is_some_and(|any_of| !any_of.iter().any(|tag| contains(tag)))
        {
            return false;
        }
        if self
            .none_of
            .as_ref()
            .is_some_and(|none_of| none_of.iter().any(|tag| contains(tag)))
        {
            return false;
        }
        self.all_of
            .as_ref()
            .is_none_or(|all_of| all_of.iter().all(|tag| contains(tag)))
    }
}

/// `EntityPredicate`：每个 `minecraft:` 子谓词是表里的一项。
#[derive(Debug, Clone, Default)]
pub struct EntityPredicate {
    pub entity_type: Option<Vec<i32>>,
    pub components: ComponentMatchers,
    pub flags: Option<EntityFlagsPredicate>,
    pub equipment: Option<EntityEquipmentPredicate>,
    pub slots: Option<SlotsPredicate>,
    pub vehicle: Option<Box<EntityPredicate>>,
    pub passenger: Option<Box<EntityPredicate>>,
    pub targeted_entity: Option<Box<EntityPredicate>>,
    pub location: Option<LocationPredicate>,
    pub stepping_on: Option<LocationPredicate>,
    pub movement_affected_by: Option<LocationPredicate>,
    pub distance: Option<DistancePredicate>,
    pub movement: Option<MovementPredicate>,
    pub cube_mob_size: Option<IntBounds>,
    pub fishing_hook_in_open_water: Option<bool>,
    pub sheep_sheared: Option<bool>,
    pub raider: Option<RaiderPredicate>,
    pub entity_tags: Option<EntityTagPredicate>,
    pub periodic_tick: Option<i32>,
    pub effects: Option<MobEffectsPredicate>,
    pub team: Option<String>,
    pub lightning: Option<LightningBoltPredicate>,
    pub player: Option<Box<PlayerPredicate>>,
    pub nbt: Option<NbtPredicate>,
    /// 本实现还不支持的子谓词名字。
    pub unsupported: Vec<String>,
    /// 子谓词按官方 `PREDICATE_TYPE_ORDER` 排好的求值顺序：先按档（实体类型 -1、
    /// 普通 0、载具 / 乘客 / 目标 / 闪电 / 玩家 1、NBT 2），同档内是键出现的顺序
    /// （官方 `dispatchedMap` 的插入顺序，`sorted` 是稳定排序）。
    ///
    /// The evaluation order of the sub-predicates per official `PREDICATE_TYPE_ORDER`: by
    /// rank first (entity type -1, plain 0, vehicle / passenger / target / lightning /
    /// player 1, NBT 2), and by key order within a rank (the insertion order of vanilla's
    /// `dispatchedMap`; `sorted` is stable).
    order: Vec<EntityPart>,
}

/// 实体谓词的一个子谓词，用来记求值顺序。
///
/// One sub-predicate of an entity predicate, used to record the evaluation order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EntityPart {
    EntityType,
    Components,
    Predicates,
    Flags,
    Equipment,
    Slots,
    Effects,
    Team,
    Location,
    SteppingOn,
    MovementAffectedBy,
    Distance,
    Movement,
    CubeMob,
    FishingHook,
    Sheep,
    Raider,
    EntityTags,
    PeriodicTick,
    /// `unsupported` 里的第几个。
    ///
    /// The index into `unsupported`.
    Unsupported(usize),
    Vehicle,
    Passenger,
    TargetedEntity,
    Lightning,
    Player,
    Nbt,
}

impl EntityPart {
    /// 官方 `PREDICATE_TYPE_ORDER` 的档。
    ///
    /// The rank of official `PREDICATE_TYPE_ORDER`.
    fn rank(self) -> i32 {
        match self {
            Self::EntityType => -1,
            Self::Vehicle
            | Self::Passenger
            | Self::TargetedEntity
            | Self::Lightning
            | Self::Player => 1,
            Self::Nbt => 2,
            _ => 0,
        }
    }

    /// 注册名对应的子谓词；不认识的返回 `None`。
    ///
    /// The sub-predicate of a registry name, or `None` for an unknown one.
    fn named(name: &str) -> Option<Self> {
        Some(match name {
            "minecraft:entity_type" => Self::EntityType,
            "minecraft:components" => Self::Components,
            "minecraft:predicates" => Self::Predicates,
            "minecraft:flags" => Self::Flags,
            "minecraft:equipment" => Self::Equipment,
            "minecraft:slots" => Self::Slots,
            "minecraft:effects" => Self::Effects,
            "minecraft:team" => Self::Team,
            "minecraft:location" => Self::Location,
            "minecraft:stepping_on" => Self::SteppingOn,
            "minecraft:movement_affected_by" => Self::MovementAffectedBy,
            "minecraft:distance" => Self::Distance,
            "minecraft:movement" => Self::Movement,
            "minecraft:type_specific/cube_mob" => Self::CubeMob,
            "minecraft:type_specific/fishing_hook" => Self::FishingHook,
            "minecraft:type_specific/sheep" => Self::Sheep,
            "minecraft:type_specific/raider" => Self::Raider,
            "minecraft:entity_tags" => Self::EntityTags,
            "minecraft:periodic_tick" => Self::PeriodicTick,
            "minecraft:vehicle" => Self::Vehicle,
            "minecraft:passenger" => Self::Passenger,
            "minecraft:targeted_entity" => Self::TargetedEntity,
            "minecraft:type_specific/lightning" => Self::Lightning,
            "minecraft:type_specific/player" => Self::Player,
            "minecraft:nbt" => Self::Nbt,
            _ => return None,
        })
    }
}

/// `RaiderPredicate`。
#[derive(Debug, Clone, Copy)]
pub struct RaiderPredicate {
    pub has_raid: bool,
    pub is_captain: bool,
}

impl RaiderPredicate {
    pub fn parse(value: &Value, what: &str) -> Result<Self> {
        let map = object(value, what)?;
        Ok(Self {
            has_raid: opt_bool(map, "has_raid", what, false)?,
            is_captain: opt_bool(map, "is_captain", what, false)?,
        })
    }
}

impl EntityPredicate {
    pub fn parse(value: &Value, what: &str) -> Result<Self> {
        let map = object(value, what)?;
        let mut predicate = Self::default();
        for (name, value) in map {
            // 官方按注册表名解码子谓词的键，没写命名空间等于 `minecraft:`。
            // Vanilla decodes sub-predicate keys as registry names, so a missing
            // namespace means `minecraft:`.
            let key = namespaced(name);
            let part = EntityPart::named(&key)
                .unwrap_or(EntityPart::Unsupported(predicate.unsupported.len()));
            if !predicate.order.contains(&part) {
                predicate.order.push(part);
            }
            match key.as_str() {
                "minecraft:effects" => {
                    predicate.effects = Some(MobEffectsPredicate::parse(value, what)?);
                }
                "minecraft:team" => {
                    predicate.team = Some(string(value, what)?.to_owned());
                }
                "minecraft:type_specific/lightning" => {
                    predicate.lightning = Some(LightningBoltPredicate::parse(value, what)?);
                }
                "minecraft:type_specific/player" => {
                    predicate.player = Some(Box::new(PlayerPredicate::parse(value, what)?));
                }
                "minecraft:nbt" => {
                    predicate.nbt = Some(NbtPredicate::parse(value, what)?);
                }
                "minecraft:entity_type" => {
                    predicate.entity_type =
                        Some(names::holder_set(value, Registry::EntityType, what)?);
                }
                "minecraft:components" => {
                    predicate.components.set_exact(value, what)?;
                }
                "minecraft:predicates" => {
                    predicate.components.set_partial(value, what)?;
                }
                "minecraft:flags" => {
                    predicate.flags = Some(EntityFlagsPredicate::parse(value, what)?);
                }
                "minecraft:equipment" => {
                    predicate.equipment = Some(EntityEquipmentPredicate::parse(value, what)?);
                }
                "minecraft:slots" => {
                    predicate.slots = Some(SlotsPredicate::parse(value, what)?);
                }
                "minecraft:vehicle" => {
                    predicate.vehicle = Some(Box::new(Self::parse(value, what)?));
                }
                "minecraft:passenger" => {
                    predicate.passenger = Some(Box::new(Self::parse(value, what)?));
                }
                "minecraft:targeted_entity" => {
                    predicate.targeted_entity = Some(Box::new(Self::parse(value, what)?));
                }
                "minecraft:location" => {
                    predicate.location = Some(LocationPredicate::parse(value, what)?);
                }
                "minecraft:stepping_on" => {
                    predicate.stepping_on = Some(LocationPredicate::parse(value, what)?);
                }
                "minecraft:movement_affected_by" => {
                    predicate.movement_affected_by = Some(LocationPredicate::parse(value, what)?);
                }
                "minecraft:distance" => {
                    predicate.distance = Some(DistancePredicate::parse(value, what)?);
                }
                "minecraft:movement" => {
                    predicate.movement = Some(MovementPredicate::parse(value, what)?);
                }
                "minecraft:entity_tags" => {
                    predicate.entity_tags = Some(EntityTagPredicate::parse(value, what)?);
                }
                "minecraft:periodic_tick" => {
                    predicate.periodic_tick = Some(i32_value(value, what)?);
                }
                "minecraft:type_specific/cube_mob" => {
                    let map = object(value, what)?;
                    predicate.cube_mob_size = Some(match field(map, "size") {
                        Some(value) => IntBounds::parse(value, what)?,
                        None => IntBounds::ANY,
                    });
                }
                "minecraft:type_specific/sheep" => {
                    let map = object(value, what)?;
                    predicate.sheep_sheared = optional_bool(map, "sheared", what)?;
                }
                "minecraft:type_specific/fishing_hook" => {
                    let map = object(value, what)?;
                    predicate.fishing_hook_in_open_water =
                        optional_bool(map, "in_open_water", what)?;
                }
                "minecraft:type_specific/raider" => {
                    predicate.raider = Some(RaiderPredicate::parse(value, what)?);
                }
                other => predicate.unsupported.push(other.to_owned()),
            }
        }
        predicate.order.sort_by_key(|part| part.rank());
        Ok(predicate)
    }

    /// 官方 `EntityPredicate.matches(ServerLevel, Vec3, Entity)`：实体为空直接 false，
    /// 否则按 [`EntityPredicate::order`] 逐个子谓词求值，遇到第一个不通过的就停。
    ///
    /// Official `EntityPredicate.matches(ServerLevel, Vec3, Entity)`: no entity is false;
    /// otherwise the sub-predicates run in [`EntityPredicate::order`] and the first
    /// failing one stops the walk.
    pub fn matches(
        &self,
        context: &LootContext<'_, '_, '_>,
        position: Option<Position>,
        entity: Option<&EntityView>,
    ) -> Result<bool> {
        let Some(entity) = entity else {
            return Ok(false);
        };
        for part in &self.order {
            if !self.part_matches(*part, context, position, entity)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn part_matches(
        &self,
        part: EntityPart,
        context: &LootContext<'_, '_, '_>,
        position: Option<Position>,
        entity: &EntityView,
    ) -> Result<bool> {
        let components = || item_parts::MapSource(&entity.components);
        Ok(match part {
            EntityPart::EntityType => self
                .entity_type
                .as_ref()
                .is_none_or(|types| types.contains(&entity.entity_type)),
            EntityPart::Components => self.components.matches_exact(&components()),
            EntityPart::Predicates => self.components.matches_partial(&components())?,
            EntityPart::Flags => self
                .flags
                .as_ref()
                .is_none_or(|flags| flags.matches(entity)),
            EntityPart::Equipment => match &self.equipment {
                Some(equipment) => equipment.matches(entity)?,
                None => true,
            },
            EntityPart::Slots => match &self.slots {
                Some(slots) => slots.matches(entity)?,
                None => true,
            },
            EntityPart::Effects => self
                .effects
                .as_ref()
                .is_none_or(|effects| effects.matches(entity)),
            // 官方 `TeamPredicate`：没有队伍判 false。
            // Official `TeamPredicate`: no team is false.
            EntityPart::Team => self
                .team
                .as_ref()
                .is_none_or(|team| entity.team.as_deref() == Some(team.as_str())),
            EntityPart::Location => match &self.location {
                Some(location) => {
                    let (x, y, z) = entity_position(entity)?;
                    location.matches(context, x, y, z)?
                }
                None => true,
            },
            EntityPart::SteppingOn => match &self.stepping_on {
                Some(stepping_on) => {
                    if !entity.is_on_ground {
                        return Ok(false);
                    }
                    let Some((x, y, z)) = entity.on_pos else {
                        return Err(unsupported("stepping_on needs EntityView::on_pos"));
                    };
                    stepping_on.matches(
                        context,
                        f64::from(x) + 0.5,
                        f64::from(y) + 0.5,
                        f64::from(z) + 0.5,
                    )?
                }
                None => true,
            },
            EntityPart::MovementAffectedBy => match &self.movement_affected_by {
                Some(affected_by) => {
                    let Some((x, y, z)) = entity.movement_affected_by_pos else {
                        return Err(unsupported(
                            "movement_affected_by needs EntityView::movement_affected_by_pos",
                        ));
                    };
                    affected_by.matches(
                        context,
                        f64::from(x) + 0.5,
                        f64::from(y) + 0.5,
                        f64::from(z) + 0.5,
                    )?
                }
                None => true,
            },
            EntityPart::Distance => match &self.distance {
                Some(distance) => {
                    let Some(from) = position else {
                        return Err(unsupported("distance needs the origin parameter"));
                    };
                    distance.matches(from, entity_position_object(entity)?)
                }
                None => true,
            },
            EntityPart::Movement => match &self.movement {
                Some(movement) => {
                    let Some(velocity) = entity.movement else {
                        return Err(unsupported("movement needs EntityView::movement"));
                    };
                    let Some(fall_distance) = entity.fall_distance else {
                        return Err(unsupported("movement needs EntityView::fall_distance"));
                    };
                    movement.matches(
                        velocity.x * 20.0,
                        velocity.y * 20.0,
                        velocity.z * 20.0,
                        fall_distance,
                    )
                }
                None => true,
            },
            EntityPart::CubeMob => self.cube_mob_size.as_ref().is_none_or(|size| {
                entity
                    .cube_mob_size
                    .is_some_and(|actual| size.matches(actual))
            }),
            EntityPart::FishingHook => self
                .fishing_hook_in_open_water
                .is_none_or(|open| entity.is_fishing_hook && entity.in_open_water == open),
            EntityPart::Sheep => self
                .sheep_sheared
                .is_none_or(|sheared| entity.is_sheep && entity.sheep_sheared == sheared),
            EntityPart::Raider => self.raider.as_ref().is_none_or(|raider| {
                entity.is_raider
                    && entity.has_raid == raider.has_raid
                    && entity.is_captain == raider.is_captain
            }),
            EntityPart::EntityTags => self
                .entity_tags
                .as_ref()
                .is_none_or(|tags| tags.matches(&entity.scoreboard_tags)),
            EntityPart::PeriodicTick => match self.periodic_tick {
                Some(periodic_tick) => {
                    let Some(tick_count) = entity.tick_count else {
                        return Err(unsupported("periodic_tick needs EntityView::tick_count"));
                    };
                    tick_count % periodic_tick == 0
                }
                None => true,
            },
            EntityPart::Unsupported(index) => {
                return Err(unsupported(format!(
                    "entity predicate part {}",
                    self.unsupported.get(index).map_or("?", String::as_str)
                )));
            }
            EntityPart::Vehicle => match &self.vehicle {
                Some(vehicle) => vehicle.matches(context, position, entity.vehicle.as_deref())?,
                None => true,
            },
            // 官方 `PassengerPredicate.matches` 遍历 `entity.getPassengers()` 的全部乘客，
            // 任一匹配就通过；空名单直接判假。
            // Official `PassengerPredicate.matches` walks every `entity.getPassengers()`;
            // any match passes and an empty list is false.
            EntityPart::Passenger => match &self.passenger {
                Some(passenger) => {
                    let mut matched = false;
                    for candidate in &entity.passengers {
                        if passenger.matches(context, position, Some(candidate))? {
                            matched = true;
                            break;
                        }
                    }
                    matched
                }
                None => true,
            },
            EntityPart::TargetedEntity => match &self.targeted_entity {
                Some(targeted) => {
                    targeted.matches(context, position, entity.targeted_entity.as_deref())?
                }
                None => true,
            },
            EntityPart::Lightning => match &self.lightning {
                Some(lightning) => lightning.matches(context, position, entity)?,
                None => true,
            },
            EntityPart::Player => match &self.player {
                Some(player) => player.matches(context, entity)?,
                None => true,
            },
            EntityPart::Nbt => match &self.nbt {
                Some(nbt) => {
                    let Some(actual) = &entity.nbt else {
                        return Err(unsupported("nbt needs EntityView::nbt"));
                    };
                    nbt.matches(actual)
                }
                None => true,
            },
        })
    }
}

fn entity_position(entity: &EntityView) -> Result<(f64, f64, f64)> {
    let position = entity_position_object(entity)?;
    Ok((position.x, position.y, position.z))
}

fn entity_position_object(entity: &EntityView) -> Result<Position> {
    entity
        .position
        .ok_or_else(|| unsupported("entity predicate needs EntityView::position"))
}

/// `DamageSourcePredicate`。
#[derive(Debug, Clone, Default)]
pub struct DamageSourcePredicate {
    /// 伤害类型标签和期望值。
    pub tags: Vec<(Vec<i32>, bool)>,
    pub direct_entity: Option<EntityPredicate>,
    pub source_entity: Option<EntityPredicate>,
    pub is_direct: Option<bool>,
}

impl DamageSourcePredicate {
    pub fn parse(value: &Value, what: &str) -> Result<Self> {
        let map = object(value, what)?;
        let mut tags = Vec::new();
        if let Some(list) = super::json::opt_array(map, "tags", what)? {
            for entry in list {
                let entry = object(entry, what)?;
                let id = required(entry, "id", what)?;
                let types = names::holder_set(id, Registry::DamageType, what)?;
                let expected = required(entry, "expected", what)?
                    .as_bool()
                    .ok_or_else(|| invalid(format!("{what} expected must be a bool")))?;
                tags.push((types, expected));
            }
        }
        Ok(Self {
            tags,
            direct_entity: field(map, "direct_entity")
                .map(|value| EntityPredicate::parse(value, what))
                .transpose()?,
            source_entity: field(map, "source_entity")
                .map(|value| EntityPredicate::parse(value, what))
                .transpose()?,
            is_direct: optional_bool(map, "is_direct", what)?,
        })
    }

    pub fn matches(
        &self,
        context: &LootContext<'_, '_, '_>,
        position: Option<Position>,
        source: &DamageSourceView,
    ) -> Result<bool> {
        for (types, expected) in &self.tags {
            if types.contains(&source.damage_type) != *expected {
                return Ok(false);
            }
        }
        if let Some(predicate) = &self.direct_entity
            && !predicate.matches(context, position, source.direct_entity.as_deref())?
        {
            return Ok(false);
        }
        if let Some(predicate) = &self.source_entity
            && !predicate.matches(context, position, source.source_entity.as_deref())?
        {
            return Ok(false);
        }
        if let Some(is_direct) = self.is_direct
            && source.is_direct != is_direct
        {
            return Ok(false);
        }
        Ok(true)
    }
}
