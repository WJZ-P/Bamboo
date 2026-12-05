//! 物品组件子谓词，官方 `DataComponentPredicates` 注册表里的全部 15 种。
//!
//! 每个子谓词照官方同名类的 `CODEC` 解析、照它的 `matches` 求值。组件值不走 JSON：
//! 调用方通过 [`ComponentSource`] 给出类型化的 [`ComponentValue`]（补丁盖在物品的默认组件
//! 上，和官方 `DataComponentGetter` 一样），所以战利品表里的物品堆、容器锁手里的真实
//! 物品堆、以及 `container` / `bundle_contents` 里嵌套的物品模板用的是同一份求值代码。
//!
//! The item component sub-predicates: all 15 entries of the official
//! `DataComponentPredicates` registry. Each one is parsed like the `CODEC` of the class
//! with the same name and evaluated like its `matches`. Component values are typed
//! [`ComponentValue`]s handed over through [`ComponentSource`] (a patch on top of the
//! item's prototype, as the official `DataComponentGetter`), so loot stacks, the real
//! stack a container lock looks at and the nested templates inside `container` and
//! `bundle_contents` share one evaluator.

use std::{borrow::Cow, collections::BTreeMap};

use mc_bamboo_data::{
    component_enums::names as enum_names, potions, registries::data_component_type as kinds,
};
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::{
    components::{
        ComponentPatch, ComponentValue,
        archive::{components as archive, read, text as archive_text},
        cursor::{Holder, Registry as WireRegistry},
        defaults,
        value::{AttributeEntry, FireworkExplosion, MobEffectInstance},
    },
    text::Component,
};
use serde_json::{Map, Value};

use crate::{
    Result,
    context::EffectView,
    entity_parts::{MobEffectsPredicate, NbtPredicate, namespaced},
    json::{array, field, invalid, object, string, string_or_list},
    names,
    nbt_json::json_to_tag,
    predicate::{DoubleBounds, EnchantmentPredicate, IntBounds, ItemPredicate},
    stack::LootStack,
};

/// 官方 `DataComponentGetter`：按组件类型取值，补丁优先，其次是物品的默认组件。
///
/// The official `DataComponentGetter`: a component by type, the patch first and the
/// item's prototype second.
pub trait ComponentSource {
    /// `kind` 是 `minecraft:data_component_type` 的注册表 ID。
    ///
    /// `kind` is a `minecraft:data_component_type` registry id.
    fn component(&self, kind: i32) -> Option<Cow<'_, ComponentValue>>;

    /// 还没解码的 JSON 形式，只给「精确组件」在解不开时兜底比较用。
    ///
    /// The undecoded JSON form, used only as a fallback by the exact matcher.
    fn raw(&self, _name: &str) -> Option<&Value> {
        None
    }
}

/// 类型化补丁加物品默认组件，对应真实的 `ItemStack` 和 `ItemStackTemplate`。
///
/// A typed patch over the item's prototype: a real `ItemStack` or `ItemStackTemplate`.
#[derive(Debug, Clone, Copy)]
pub struct PatchSource<'a> {
    pub item: i32,
    pub patch: &'a ComponentPatch,
}

impl ComponentSource for PatchSource<'_> {
    fn component(&self, kind: i32) -> Option<Cow<'_, ComponentValue>> {
        defaults::resolve(self.item, self.patch, kind).map(Cow::Borrowed)
    }
}

/// 战利品表里的物品堆：JSON 补丁盖在物品默认组件上。`!名字` 和 `null` 是移除。
///
/// A loot stack: a JSON patch over the item's prototype. `!name` and `null` remove.
pub(crate) struct StackSource<'a>(pub &'a LootStack);

impl ComponentSource for StackSource<'_> {
    fn component(&self, kind: i32) -> Option<Cow<'_, ComponentValue>> {
        let name = component_name(kind)?;
        let components = &self.0.components;
        if components.contains_key(&format!("!{name}")) {
            return None;
        }
        match components.get(&*name) {
            Some(Value::Null) => None,
            Some(value) => decode(kind, value).map(Cow::Owned),
            None => defaults::of_item(self.0.item).get(kind).map(Cow::Borrowed),
        }
    }

    fn raw(&self, name: &str) -> Option<&Value> {
        self.0.components.get(name)
    }
}

/// 一张 JSON 组件表，没有默认组件：实体和方块实体的组件。
///
/// A bare JSON component map without a prototype: entity and block-entity components.
pub(crate) struct MapSource<'a>(pub &'a BTreeMap<String, Value>);

impl ComponentSource for MapSource<'_> {
    fn component(&self, kind: i32) -> Option<Cow<'_, ComponentValue>> {
        let value = self.0.get(&*component_name(kind)?)?;
        decode(kind, value).map(Cow::Owned)
    }

    fn raw(&self, name: &str) -> Option<&Value> {
        self.0.get(name)
    }
}

fn component_name(kind: i32) -> Option<Cow<'static, str>> {
    read::id_name(WireRegistry::DATA_COMPONENT_TYPE, kind).ok()
}

/// 组件名查注册表 ID，没写命名空间按 `minecraft:`。
///
/// A component name to its registry id; a missing namespace means `minecraft:`.
pub(crate) fn component_kind(name: &str) -> Option<i32> {
    read::name_id(WireRegistry::DATA_COMPONENT_TYPE, &namespaced(name))
}

/// 官方存档 `Codec` 把一个 JSON 组件值解成类型化的值，解不开就是没有。
///
/// Decodes one JSON component value through the archive codec; `None` if it fails.
pub(crate) fn decode(kind: i32, value: &Value) -> Option<ComponentValue> {
    archive::decode_value(kind, &json_to_tag(value), 0).ok()
}

/// `CollectionPredicate<T, P>`：`contains`、`count` 和 `size` 三项都可以缺。
///
/// `CollectionPredicate<T, P>`: `contains`, `count` and `size` are each optional.
#[derive(Debug, Clone)]
pub struct Collection<P> {
    contains: Option<Vec<P>>,
    counts: Option<Vec<(P, IntBounds)>>,
    size: Option<IntBounds>,
}

impl<P> Collection<P> {
    fn parse(
        value: &Value,
        what: &str,
        element: impl Fn(&Value, &str) -> Result<P> + Copy,
    ) -> Result<Self> {
        let map = object(value, what)?;
        let contains = field(map, "contains")
            .map(|value| {
                array(value, what)?
                    .iter()
                    .map(|value| element(value, what))
                    .collect::<Result<Vec<_>>>()
            })
            .transpose()?;
        let counts = field(map, "count")
            .map(|value| {
                array(value, what)?
                    .iter()
                    .map(|value| count_entry(value, what, element))
                    .collect::<Result<Vec<_>>>()
            })
            .transpose()?;
        let size = field(map, "size")
            .map(|value| IntBounds::parse(value, what))
            .transpose()?;
        Ok(Self {
            contains,
            counts,
            size,
        })
    }

    /// 官方 `CollectionPredicate.test`：先 `contains`，再 `count`，最后 `size`。
    ///
    /// `contains` 是「每个谓词都至少被一个元素满足」（官方 `Multiple` 逐个元素把满足的
    /// 谓词划掉，划完为真；空表恒真）；`count` 的每一项数出满足的元素个数再比范围。
    ///
    /// The official `CollectionPredicate.test`: `contains`, then `count`, then `size`.
    /// `contains` needs every predicate to be satisfied by at least one element (vanilla
    /// `Multiple` strikes satisfied predicates off element by element, and an empty list
    /// is always true). Each `count` entry counts the matching elements.
    fn test<T>(&self, values: &[T], test: impl Fn(&P, &T) -> Result<bool>) -> Result<bool> {
        if let Some(contains) = &self.contains {
            for predicate in contains {
                if !any(values, |value| test(predicate, value))? {
                    return Ok(false);
                }
            }
        }
        if let Some(counts) = &self.counts {
            for (predicate, bounds) in counts {
                let mut count = 0;
                for value in values {
                    if test(predicate, value)? {
                        count += 1;
                    }
                }
                if !bounds.matches(count) {
                    return Ok(false);
                }
            }
        }
        let size = i32::try_from(values.len()).unwrap_or(i32::MAX);
        Ok(self.size.is_none_or(|bounds| bounds.matches(size)))
    }
}

fn any<T>(values: &[T], mut test: impl FnMut(&T) -> Result<bool>) -> Result<bool> {
    for value in values {
        if test(value)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// `CollectionCountsPredicate.Entry`：`test` 和 `count` 都必填。
///
/// `CollectionCountsPredicate.Entry`: both `test` and `count` are required.
fn count_entry<P>(
    value: &Value,
    what: &str,
    element: impl Fn(&Value, &str) -> Result<P>,
) -> Result<(P, IntBounds)> {
    let map = object(value, what)?;
    let test = field(map, "test").ok_or_else(|| invalid(format!("{what} count needs test")))?;
    let count = field(map, "count").ok_or_else(|| invalid(format!("{what} count needs count")))?;
    Ok((element(test, what)?, IntBounds::parse(count, what)?))
}

fn opt_collection<P>(
    map: &Map<String, Value>,
    name: &str,
    what: &str,
    element: impl Fn(&Value, &str) -> Result<P> + Copy,
) -> Result<Option<Collection<P>>> {
    field(map, name)
        .map(|value| Collection::parse(value, what, element))
        .transpose()
}

/// `Codec.BOOL`：JSON 布尔；从 NBT 转来的谓词里是数字，非零为真。
///
/// `Codec.BOOL`: a JSON boolean, or a number (non-zero is true) when the predicate came
/// from NBT.
fn flag(value: &Value, what: &str) -> Result<bool> {
    match value {
        Value::Bool(value) => Ok(*value),
        Value::Number(number) => Ok(number.as_f64().is_some_and(|value| value != 0.0)),
        _ => Err(invalid(format!("{what} must be a bool"))),
    }
}

fn opt_flag(map: &Map<String, Value>, name: &str, what: &str) -> Result<Option<bool>> {
    field(map, name).map(|value| flag(value, what)).transpose()
}

fn opt_int_bounds(map: &Map<String, Value>, name: &str, what: &str) -> Result<IntBounds> {
    match field(map, name) {
        Some(value) => IntBounds::parse(value, what),
        None => Ok(IntBounds::ANY),
    }
}

/// `RegistryCodecs.holderSet`：单个名字、`#标签` 或它们的列表，查协议层的注册表。
///
/// `RegistryCodecs.holderSet`: one name, a `#tag` or a list, resolved against a registry
/// of the protocol crate.
fn holder_set(value: &Value, registry: WireRegistry, what: &str) -> Result<Vec<i32>> {
    let mut ids = Vec::new();
    for raw in string_or_list(value, what)? {
        if let Some(tag) = raw.strip_prefix('#') {
            let found = names::tag_ids(registry.name, &namespaced(tag)).ok_or_else(|| {
                invalid(format!("unknown {} tag `{raw}` in {what}", registry.name))
            })?;
            ids.extend_from_slice(&found);
        } else {
            ids.push(
                read::name_id(registry, &namespaced(raw)).ok_or_else(|| {
                    invalid(format!("unknown {} `{raw}` in {what}", registry.name))
                })?,
            );
        }
    }
    Ok(ids)
}

fn opt_holder_set(
    map: &Map<String, Value>,
    name: &str,
    registry: WireRegistry,
    what: &str,
) -> Result<Option<Vec<i32>>> {
    field(map, name)
        .map(|value| holder_set(value, registry, what))
        .transpose()
}

/// `StringRepresentable` 枚举的名字查序号。
///
/// The ordinal of a `StringRepresentable` enum name.
fn enum_id(names: &[&str], value: &Value, what: &str) -> Result<i32> {
    let name = string(value, what)?;
    names
        .iter()
        .position(|entry| *entry == name)
        .map(|index| index as i32)
        .ok_or_else(|| invalid(format!("unknown value `{name}` in {what}")))
}

/// `AttributeModifiersPredicate.EntryPredicate`。
#[derive(Debug, Clone)]
pub struct AttributeEntryPredicate {
    attribute: Option<Vec<i32>>,
    id: Option<String>,
    amount: DoubleBounds,
    operation: Option<i32>,
    slot: Option<i32>,
}

impl AttributeEntryPredicate {
    fn parse(value: &Value, what: &str) -> Result<Self> {
        let map = object(value, what)?;
        Ok(Self {
            attribute: opt_holder_set(map, "attribute", WireRegistry::ATTRIBUTE, what)?,
            id: field(map, "id")
                .map(|value| string(value, what).map(namespaced))
                .transpose()?,
            amount: match field(map, "amount") {
                Some(value) => DoubleBounds::parse(value, what)?,
                None => DoubleBounds::ANY,
            },
            operation: field(map, "operation")
                .map(|value| enum_id(enum_names::ATTRIBUTE_OPERATION, value, what))
                .transpose()?,
            slot: field(map, "slot")
                .map(|value| enum_id(enum_names::EQUIPMENT_SLOT_GROUP, value, what))
                .transpose()?,
        })
    }

    /// 官方 `test`：`slot` 比的是槽位组本身相等，不是「组里包含」。
    ///
    /// The official `test`: `slot` compares the slot group for equality, not membership.
    fn test(&self, entry: &AttributeEntry) -> bool {
        self.attribute
            .as_ref()
            .is_none_or(|ids| ids.contains(&entry.attribute))
            && self
                .id
                .as_ref()
                .is_none_or(|id| *id == namespaced(&entry.modifier.id))
            && self.amount.matches(entry.modifier.amount)
            && self
                .operation
                .is_none_or(|operation| operation == entry.modifier.operation)
            && self.slot.is_none_or(|slot| slot == entry.slot)
    }
}

/// `FireworkExplosionPredicate.FireworkPredicate`。
#[derive(Debug, Clone)]
pub struct FireworkPredicate {
    shape: Option<i32>,
    twinkle: Option<bool>,
    trail: Option<bool>,
}

impl FireworkPredicate {
    fn parse(value: &Value, what: &str) -> Result<Self> {
        let map = object(value, what)?;
        Ok(Self {
            shape: field(map, "shape")
                .map(|value| enum_id(enum_names::FIREWORK_SHAPE, value, what))
                .transpose()?,
            twinkle: opt_flag(map, "has_twinkle", what)?,
            trail: opt_flag(map, "has_trail", what)?,
        })
    }

    fn test(&self, explosion: &FireworkExplosion) -> bool {
        self.shape.is_none_or(|shape| shape == explosion.shape)
            && self
                .twinkle
                .is_none_or(|twinkle| twinkle == explosion.has_twinkle)
            && self.trail.is_none_or(|trail| trail == explosion.has_trail)
    }
}

/// 一个 `DataComponentPredicate`，变体名就是官方注册名。
///
/// One `DataComponentPredicate`; the variants are named after the registry entries.
#[derive(Debug, Clone)]
pub enum ItemSubPredicate {
    /// `damage`：`DamagePredicate`。
    Damage {
        durability: IntBounds,
        damage: IntBounds,
    },
    /// `enchantments` / `stored_enchantments`：`EnchantmentsPredicate`。
    Enchantments {
        stored: bool,
        predicates: Vec<EnchantmentPredicate>,
    },
    /// `potion_contents`：`PotionsPredicate`。
    Potions {
        potions: Option<Vec<i32>>,
        effects: Option<Collection<MobEffectsPredicate>>,
    },
    /// `custom_data`：`CustomDataPredicate`。
    CustomData(NbtPredicate),
    /// `container`：`ContainerPredicate`。
    Container(Option<Collection<ItemPredicate>>),
    /// `bundle_contents`：`BundlePredicate`。
    Bundle(Option<Collection<ItemPredicate>>),
    /// `firework_explosion`：`FireworkExplosionPredicate`。
    FireworkExplosion(FireworkPredicate),
    /// `fireworks`：`FireworksPredicate`。
    Fireworks {
        explosions: Option<Collection<FireworkPredicate>>,
        flight_duration: IntBounds,
    },
    /// `writable_book_content`：`WritableBookPredicate`。
    WritableBook(Option<Collection<String>>),
    /// `written_book_content`：`WrittenBookPredicate`。
    WrittenBook {
        pages: Option<Collection<Component>>,
        author: Option<String>,
        title: Option<String>,
        generation: IntBounds,
        resolved: Option<bool>,
    },
    /// `attribute_modifiers`：`AttributeModifiersPredicate`。
    AttributeModifiers(Option<Collection<AttributeEntryPredicate>>),
    /// `trim`：`TrimPredicate`。
    Trim {
        material: Option<Vec<i32>>,
        pattern: Option<Vec<i32>>,
    },
    /// `jukebox_playable`：`JukeboxPlayablePredicate`。
    JukeboxPlayable(Option<Vec<i32>>),
    /// `villager/variant`：`VillagerTypePredicate`。
    VillagerVariant(Vec<i32>),
}

impl ItemSubPredicate {
    /// 按 `minecraft:data_component_predicate_type` 的注册名解析。`name` 要带命名空间；
    /// 不是谓词类型时返回 `None`（调用方再按组件名当 `AnyValue` 处理）。
    ///
    /// Parses by the `minecraft:data_component_predicate_type` name, which must carry its
    /// namespace. `None` means the name is not a predicate type, and the caller then
    /// treats it as a component name (`AnyValue`).
    pub fn parse(name: &str, value: &Value, what: &str) -> Result<Option<Self>> {
        Ok(Some(match name {
            "minecraft:damage" => {
                let map = object(value, what)?;
                Self::Damage {
                    durability: opt_int_bounds(map, "durability", what)?,
                    damage: opt_int_bounds(map, "damage", what)?,
                }
            }
            "minecraft:enchantments" => Self::Enchantments {
                stored: false,
                predicates: enchantment_predicates(value, what)?,
            },
            "minecraft:stored_enchantments" => Self::Enchantments {
                stored: true,
                predicates: enchantment_predicates(value, what)?,
            },
            "minecraft:potion_contents" => {
                let map = object(value, what)?;
                Self::Potions {
                    potions: opt_holder_set(map, "potions", WireRegistry::POTION, what)?,
                    effects: opt_collection(map, "effects", what, MobEffectsPredicate::parse)?,
                }
            }
            "minecraft:custom_data" => Self::CustomData(NbtPredicate::parse(value, what)?),
            "minecraft:container" => Self::Container(opt_collection(
                object(value, what)?,
                "items",
                what,
                ItemPredicate::parse,
            )?),
            "minecraft:bundle_contents" => Self::Bundle(opt_collection(
                object(value, what)?,
                "items",
                what,
                ItemPredicate::parse,
            )?),
            "minecraft:firework_explosion" => {
                Self::FireworkExplosion(FireworkPredicate::parse(value, what)?)
            }
            "minecraft:fireworks" => {
                let map = object(value, what)?;
                Self::Fireworks {
                    explosions: opt_collection(map, "explosions", what, FireworkPredicate::parse)?,
                    flight_duration: opt_int_bounds(map, "flight_duration", what)?,
                }
            }
            "minecraft:writable_book_content" => Self::WritableBook(opt_collection(
                object(value, what)?,
                "pages",
                what,
                |value, what| string(value, what).map(str::to_owned),
            )?),
            "minecraft:written_book_content" => parse_written_book(object(value, what)?, what)?,
            "minecraft:attribute_modifiers" => Self::AttributeModifiers(opt_collection(
                object(value, what)?,
                "modifiers",
                what,
                AttributeEntryPredicate::parse,
            )?),
            "minecraft:trim" => {
                let map = object(value, what)?;
                Self::Trim {
                    material: opt_holder_set(map, "material", WireRegistry::TRIM_MATERIAL, what)?,
                    pattern: opt_holder_set(map, "pattern", WireRegistry::TRIM_PATTERN, what)?,
                }
            }
            "minecraft:jukebox_playable" => Self::JukeboxPlayable(opt_holder_set(
                object(value, what)?,
                "song",
                WireRegistry::JUKEBOX_SONG,
                what,
            )?),
            "minecraft:villager/variant" => {
                Self::VillagerVariant(holder_set(value, WireRegistry::VILLAGER_TYPE, what)?)
            }
            _ => return Ok(None),
        }))
    }

    /// 官方 `DataComponentPredicate.matches(DataComponentGetter)`。
    ///
    /// 除 `damage`（自己读两个组件）和 `custom_data`（没有组件时按空复合标签比）以外，
    /// 都是 `SingleComponentItemPredicate`：组件不在就是 false。
    ///
    /// The official `DataComponentPredicate.matches(DataComponentGetter)`. Apart from
    /// `damage`, which reads two components, and `custom_data`, which compares against an
    /// empty compound when the component is absent, every entry is a
    /// `SingleComponentItemPredicate`: a missing component is false.
    pub fn matches(&self, source: &dyn ComponentSource) -> Result<bool> {
        match self {
            Self::Damage { durability, damage } => Ok(damage_matches(source, durability, damage)),
            Self::Enchantments { stored, predicates } => {
                Ok(enchantments_match(source, *stored, predicates))
            }
            Self::Potions { potions, effects } => potions_match(source, potions, effects),
            Self::CustomData(predicate) => Ok(custom_data_matches(source, predicate)),
            Self::Container(items) => container_matches(source, items),
            Self::Bundle(items) => bundle_matches(source, items),
            Self::FireworkExplosion(predicate) => Ok(matches!(
                source.component(kinds::FIREWORK_EXPLOSION).as_deref(),
                Some(ComponentValue::FireworkExplosion(explosion)) if predicate.test(explosion)
            )),
            Self::Fireworks {
                explosions,
                flight_duration,
            } => fireworks_match(source, explosions, flight_duration),
            Self::WritableBook(pages) => writable_book_matches(source, pages),
            Self::WrittenBook { .. } => self.written_book_matches(source),
            Self::AttributeModifiers(modifiers) => attribute_modifiers_match(source, modifiers),
            Self::Trim { material, pattern } => Ok(trim_matches(source, material, pattern)),
            Self::JukeboxPlayable(song) => Ok(jukebox_matches(source, song)),
            Self::VillagerVariant(ids) => Ok(matches!(
                source.component(kinds::VILLAGER_VARIANT).as_deref(),
                Some(ComponentValue::VillagerVariant(id)) if ids.contains(id)
            )),
        }
    }

    /// 官方 `WrittenBookPredicate.matches`：作者、标题、代数、`resolved`，最后才是书页。
    ///
    /// The official `WrittenBookPredicate.matches`: author, title, generation, `resolved`
    /// and only then the pages.
    fn written_book_matches(&self, source: &dyn ComponentSource) -> Result<bool> {
        let Self::WrittenBook {
            pages,
            author,
            title,
            generation,
            resolved,
        } = self
        else {
            return Ok(false);
        };
        let component = source.component(kinds::WRITTEN_BOOK_CONTENT);
        let Some(ComponentValue::WrittenBookContent {
            title: actual_title,
            author: actual_author,
            generation: actual_generation,
            pages: actual_pages,
            resolved: actual_resolved,
        }) = component.as_deref()
        else {
            return Ok(false);
        };
        if author
            .as_ref()
            .is_some_and(|author| author != actual_author)
            || title
                .as_ref()
                .is_some_and(|title| *title != actual_title.raw)
            || !generation.matches(*actual_generation)
            || resolved.is_some_and(|resolved| resolved != *actual_resolved)
        {
            return Ok(false);
        }
        match pages {
            Some(pages) => pages.test(actual_pages, |expected, page| {
                Ok(same_text(expected, &page.raw))
            }),
            None => Ok(true),
        }
    }
}

fn enchantment_predicates(value: &Value, what: &str) -> Result<Vec<EnchantmentPredicate>> {
    array(value, what)?
        .iter()
        .map(|value| EnchantmentPredicate::parse(value, what))
        .collect()
}

fn parse_written_book(map: &Map<String, Value>, what: &str) -> Result<ItemSubPredicate> {
    let text = |value: &Value, what: &str| {
        archive_text::decode(&json_to_tag(value))
            .map_err(|error| invalid(format!("{what} page: {error}")))
    };
    let owned = |name: &str| {
        field(map, name)
            .map(|value| string(value, what).map(str::to_owned))
            .transpose()
    };
    Ok(ItemSubPredicate::WrittenBook {
        pages: opt_collection(map, "pages", what, text)?,
        author: owned("author")?,
        title: owned("title")?,
        generation: opt_int_bounds(map, "generation", what)?,
        resolved: opt_flag(map, "resolved", what)?,
    })
}

/// 官方 `DamagePredicate.matches`：没有 `damage` 组件就是 false，`max_damage` 缺省 0。
///
/// The official `DamagePredicate.matches`: no `damage` component is false, and
/// `max_damage` defaults to 0.
fn damage_matches(
    source: &dyn ComponentSource,
    durability: &IntBounds,
    damage: &IntBounds,
) -> bool {
    let Some(ComponentValue::Damage(value)) = source.component(kinds::DAMAGE).as_deref().cloned()
    else {
        return false;
    };
    let max = match source.component(kinds::MAX_DAMAGE).as_deref() {
        Some(ComponentValue::MaxDamage(max)) => *max,
        _ => 0,
    };
    durability.matches(max - value) && damage.matches(value)
}

fn enchantments_match(
    source: &dyn ComponentSource,
    stored: bool,
    predicates: &[EnchantmentPredicate],
) -> bool {
    let kind = if stored {
        kinds::STORED_ENCHANTMENTS
    } else {
        kinds::ENCHANTMENTS
    };
    let component = source.component(kind);
    let (Some(ComponentValue::Enchantments(levels))
    | Some(ComponentValue::StoredEnchantments(levels))) = component.as_deref()
    else {
        return false;
    };
    let levels: BTreeMap<i32, i32> = levels
        .iter()
        .filter(|(_, level)| *level != 0)
        .copied()
        .collect();
    predicates
        .iter()
        .all(|predicate| predicate.contained_in(&levels))
}

/// 官方 `PotionsPredicate.matches`：`potions` 写了就要求药水在集合里；`effects` 对
/// `getAllEffects()`（药水自带的效果在前，自定义效果在后）做集合谓词。
///
/// The official `PotionsPredicate.matches`: with `potions` the potion must be in the set,
/// and `effects` is a collection predicate over `getAllEffects()`, the potion's own
/// effects followed by the custom ones.
fn potions_match(
    source: &dyn ComponentSource,
    potions: &Option<Vec<i32>>,
    effects: &Option<Collection<MobEffectsPredicate>>,
) -> Result<bool> {
    let component = source.component(kinds::POTION_CONTENTS);
    let Some(ComponentValue::PotionContents {
        potion,
        custom_effects,
        ..
    }) = component.as_deref()
    else {
        return Ok(false);
    };
    if let Some(potions) = potions
        && !potion.is_some_and(|potion| potions.contains(&potion))
    {
        return Ok(false);
    }
    let Some(effects) = effects else {
        return Ok(true);
    };
    let all = all_effects(*potion, custom_effects);
    effects.test(&all, |predicate, effect| Ok(predicate.test(effect)))
}

/// 官方 `PotionContents.getAllEffects`。药水自带的效果都是 `new MobEffectInstance(效果,
/// 时长, 等级)`：不是环境效果、显示粒子。
///
/// The official `PotionContents.getAllEffects`. A potion's own effects are all built with
/// `new MobEffectInstance(effect, duration, amplifier)`: not ambient, particles visible.
fn all_effects(potion: Option<i32>, custom: &[MobEffectInstance]) -> Vec<EffectView> {
    let base = potion.and_then(potions::effects).unwrap_or(&[]);
    base.iter()
        .map(|&(effect, duration, amplifier)| EffectView {
            effect,
            amplifier,
            duration,
            ambient: false,
            visible: true,
        })
        .chain(custom.iter().map(|instance| EffectView {
            effect: instance.effect,
            amplifier: instance.details.amplifier,
            duration: instance.details.duration,
            ambient: instance.details.ambient,
            visible: instance.details.show_particles,
        }))
        .collect()
}

/// 官方 `NbtPredicate.matches(DataComponentGetter)`：`getOrDefault(CUSTOM_DATA, EMPTY)`，
/// 没有这个组件时按空复合标签比。
///
/// The official `NbtPredicate.matches(DataComponentGetter)`: `getOrDefault(CUSTOM_DATA,
/// EMPTY)`, so a missing component compares as an empty compound.
fn custom_data_matches(source: &dyn ComponentSource, predicate: &NbtPredicate) -> bool {
    match source.component(kinds::CUSTOM_DATA).as_deref() {
        Some(ComponentValue::CustomData(entries)) => {
            predicate.matches(&Tag::Compound(entries.clone()))
        }
        _ => predicate.matches(&Tag::Compound(Vec::new())),
    }
}

/// 一个物品模板过 `ItemPredicate`：数量、物品，组件是模板的补丁盖在默认组件上。
///
/// One item template against an `ItemPredicate`: count, item, and the template's patch
/// over the prototype as its components.
fn template_matches(
    predicate: &ItemPredicate,
    item: i32,
    count: i32,
    patch: &ComponentPatch,
) -> Result<bool> {
    predicate.matches_source(item, count, &PatchSource { item, patch })
}

/// 官方 `ContainerPredicate.matches`：只看 `nonEmptyItems()`。
///
/// The official `ContainerPredicate.matches`, over `nonEmptyItems()` only.
fn container_matches(
    source: &dyn ComponentSource,
    items: &Option<Collection<ItemPredicate>>,
) -> Result<bool> {
    let component = source.component(kinds::CONTAINER);
    let Some(ComponentValue::Container(slots)) = component.as_deref() else {
        return Ok(false);
    };
    let Some(items) = items else {
        return Ok(true);
    };
    let filled: Vec<_> = slots.iter().flatten().collect();
    items.test(&filled, |predicate, template| {
        template_matches(
            predicate,
            template.item,
            template.count,
            &template.components,
        )
    })
}

fn bundle_matches(
    source: &dyn ComponentSource,
    items: &Option<Collection<ItemPredicate>>,
) -> Result<bool> {
    let component = source.component(kinds::BUNDLE_CONTENTS);
    let Some(ComponentValue::BundleContents(contents)) = component.as_deref() else {
        return Ok(false);
    };
    let Some(items) = items else {
        return Ok(true);
    };
    items.test(contents, |predicate, template| {
        template_matches(
            predicate,
            template.item,
            template.count,
            &template.components,
        )
    })
}

/// 官方 `FireworksPredicate.matches`：先爆炸列表，再飞行时长。
///
/// The official `FireworksPredicate.matches`: the explosions, then the flight duration.
fn fireworks_match(
    source: &dyn ComponentSource,
    explosions: &Option<Collection<FireworkPredicate>>,
    flight_duration: &IntBounds,
) -> Result<bool> {
    let component = source.component(kinds::FIREWORKS);
    let Some(ComponentValue::Fireworks {
        flight_duration: actual_flight,
        explosions: actual,
    }) = component.as_deref()
    else {
        return Ok(false);
    };
    if let Some(explosions) = explosions
        && !explosions.test(actual, |predicate, explosion| Ok(predicate.test(explosion)))?
    {
        return Ok(false);
    }
    Ok(flight_duration.matches(*actual_flight))
}

fn writable_book_matches(
    source: &dyn ComponentSource,
    pages: &Option<Collection<String>>,
) -> Result<bool> {
    let component = source.component(kinds::WRITABLE_BOOK_CONTENT);
    let Some(ComponentValue::WritableBookContent(actual)) = component.as_deref() else {
        return Ok(false);
    };
    match pages {
        Some(pages) => pages.test(actual, |expected, page| Ok(*expected == page.raw)),
        None => Ok(true),
    }
}

fn attribute_modifiers_match(
    source: &dyn ComponentSource,
    modifiers: &Option<Collection<AttributeEntryPredicate>>,
) -> Result<bool> {
    let component = source.component(kinds::ATTRIBUTE_MODIFIERS);
    let Some(ComponentValue::AttributeModifiers(entries)) = component.as_deref() else {
        return Ok(false);
    };
    match modifiers {
        Some(modifiers) => modifiers.test(entries, |predicate, entry| Ok(predicate.test(entry))),
        None => Ok(true),
    }
}

/// 官方 `TrimPredicate.matches`。内联定义的材料 / 纹样不是注册表里的 holder，
/// `HolderSet.contains` 对它恒为 false。
///
/// The official `TrimPredicate.matches`. An inline material or pattern is not a registry
/// holder, so `HolderSet.contains` is always false for it.
fn trim_matches(
    source: &dyn ComponentSource,
    material: &Option<Vec<i32>>,
    pattern: &Option<Vec<i32>>,
) -> bool {
    let component = source.component(kinds::TRIM);
    let Some(ComponentValue::Trim {
        material: actual_material,
        pattern: actual_pattern,
    }) = component.as_deref()
    else {
        return false;
    };
    material
        .as_ref()
        .is_none_or(|ids| holder_in(actual_material, ids))
        && pattern
            .as_ref()
            .is_none_or(|ids| holder_in(actual_pattern, ids))
}

fn holder_in<T>(holder: &Holder<T>, ids: &[i32]) -> bool {
    match holder {
        Holder::Id(id) => ids.contains(id),
        Holder::Inline(_) => false,
    }
}

/// 官方 `JukeboxPlayablePredicate.matches`：没写 `song` 恒真；否则按注册表键比较，
/// 内联定义的唱片没有键，对不上。
///
/// The official `JukeboxPlayablePredicate.matches`: no `song` is always true; otherwise
/// registry keys are compared and an inline song has no key, so it never matches.
fn jukebox_matches(source: &dyn ComponentSource, song: &Option<Vec<i32>>) -> bool {
    let component = source.component(kinds::JUKEBOX_PLAYABLE);
    let Some(ComponentValue::JukeboxPlayable(actual)) = component.as_deref() else {
        return false;
    };
    song.as_ref().is_none_or(|ids| holder_in(actual, ids))
}

/// 两段文本组件是否相等。官方比的是解码后的 `Component.equals`；这里比存档形式，
/// 并把只有 `text` 一个键的复合标签和纯字符串当成同一个（两者解码结果相同）。
/// 复合标签的键序不算数：数据包 JSON 的键序和存档里官方写出的键序可以不同。
///
/// Whether two text components are equal. Vanilla compares decoded `Component.equals`;
/// this compares the archive form and treats a compound holding only `text` like the
/// plain string, since both decode to the same literal. Compound key order does not
/// count, because data-pack JSON and the archive written by vanilla may order keys
/// differently.
fn same_text(expected: &Component, actual: &Component) -> bool {
    same_text_tag(expected.tag(), actual.tag())
}

fn same_text_tag(expected: &Tag, actual: &Tag) -> bool {
    match (plain_text(expected), plain_text(actual)) {
        (Tag::Compound(expected), Tag::Compound(actual)) => {
            expected.len() == actual.len()
                && expected.iter().all(|(key, value)| {
                    actual
                        .iter()
                        .find(|(name, _)| name == key)
                        .is_some_and(|(_, found)| same_text_tag(value, found))
                })
        }
        (Tag::List(expected), Tag::List(actual)) => {
            expected.len() == actual.len()
                && expected
                    .iter()
                    .zip(actual)
                    .all(|(expected, actual)| same_text_tag(expected, actual))
        }
        (expected, actual) => expected == actual,
    }
}

fn plain_text(tag: &Tag) -> &Tag {
    match tag {
        Tag::Compound(entries) if entries.len() == 1 && entries[0].0 == "text" => &entries[0].1,
        other => other,
    }
}
