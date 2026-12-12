//! 官方 `Enchantment.DIRECT_CODEC`：校验包里的附魔定义，并按官方 `Codec` 的写法重新编成发给
//! 客户端的 NBT。每个记录按声明顺序放进 Java `HashMap`（见 [`top_level_order`]），带默认值的
//! 可选字段等于默认值时不写，单个元素的 `HolderSet` 写成裸字符串，`Vec3i` 是整数数组，`Vec3`
//! 是双精度列表。效果、条件和谓词里本模块逐字段建模了原版附魔用到的全部形状；其余合法的深层
//! 谓词按 JSON 原样转成 NBT（整数写成 `int`，小数写成 `double`），客户端照样能解。
//!
//! Official `Enchantment.DIRECT_CODEC`: validate an enchantment definition from a pack and re-encode
//! it into the NBT sent to clients the way the official `Codec` writes it. Every record is put into a
//! Java `HashMap` in declaration order (see [`top_level_order`]), optional fields equal to their
//! default are omitted, a one-element `HolderSet` is a bare string, a `Vec3i` is an int array and a
//! `Vec3` a list of doubles. Every shape vanilla enchantments use in effects, conditions and
//! predicates is modelled field by field; other valid deep predicates are converted from JSON as
//! they are (integers as `int`, fractions as `double`), which clients decode just the same.

use mc_bamboo_datapack::ident;
use mc_bamboo_nbt::Tag;
use serde_json::{Map, Value};

use super::{component, top_level_order, variants::sound};

type R<T> = Result<T, String>;

/// 附魔里服务端以后要用的内容；现在只校验和编码。
///
/// What the server takes from an enchantment; for now only validation and encoding.
pub(super) fn decode(value: &Value) -> R<Tag> {
    let mut record = Record::new(value)?;
    record.required("description", |value| component(value, "description"))?;
    record.required("supported_items", |value| holder_set(value, Registry::Item))?;
    record.optional("primary_items", |value| holder_set(value, Registry::Item))?;
    record.required("weight", |value| int_range(value, 1, 1024))?;
    record.required("max_level", |value| int_range(value, 1, 255))?;
    record.required("min_cost", cost)?;
    record.required("max_cost", cost)?;
    record.required("anvil_cost", |value| int_range(value, 0, i32::MAX))?;
    record.required("slots", |value| list(value, slot_group))?;
    record.defaulted(
        "exclusive_set",
        |value| holder_set(value, Registry::Enchantment),
        is_empty_list,
    )?;
    record.defaulted("effects", effect_components, is_empty_compound)?;
    Ok(record.finish())
}

/// 一条记录：按声明顺序收集字段，最后按 `HashMap` 的遍历顺序排好。
///
/// One record: fields collected in declaration order, finally arranged in `HashMap` order.
struct Record<'a> {
    fields: &'a Map<String, Value>,
    out: Vec<(String, Tag)>,
}

impl<'a> Record<'a> {
    fn new(value: &'a Value) -> R<Self> {
        match value {
            Value::Object(fields) => Ok(Self {
                fields,
                out: Vec::with_capacity(fields.len()),
            }),
            _ => Err(format!("Not a JSON object: {value}")),
        }
    }

    fn get(&self, name: &str) -> Option<&'a Value> {
        self.fields.get(name)
    }

    /// `fieldOf`。
    fn required(&mut self, name: &str, encode: impl FnOnce(&Value) -> R<Tag>) -> R<()> {
        let value = self.get(name).ok_or_else(|| format!("No key {name}"))?;
        let tag = encode(value).map_err(|error| format!("{name}: {error}"))?;
        self.out.push((name.to_owned(), tag));
        Ok(())
    }

    /// 没有默认值的 `optionalFieldOf`：有就写。
    fn optional(&mut self, name: &str, encode: impl FnOnce(&Value) -> R<Tag>) -> R<()> {
        if let Some(value) = self.get(name) {
            let tag = encode(value).map_err(|error| format!("{name}: {error}"))?;
            self.out.push((name.to_owned(), tag));
        }
        Ok(())
    }

    /// 带默认值的 `optionalFieldOf`：等于默认值时不写。
    fn defaulted(
        &mut self,
        name: &str,
        encode: impl FnOnce(&Value) -> R<Tag>,
        is_default: impl FnOnce(&Tag) -> bool,
    ) -> R<()> {
        if let Some(value) = self.get(name) {
            let tag = encode(value).map_err(|error| format!("{name}: {error}"))?;
            if !is_default(&tag) {
                self.out.push((name.to_owned(), tag));
            }
        }
        Ok(())
    }

    fn push(&mut self, name: &str, tag: Tag) {
        self.out.push((name.to_owned(), tag));
    }

    fn finish(self) -> Tag {
        top_level_order(self.out)
    }
}

fn is_empty_list(tag: &Tag) -> bool {
    matches!(tag, Tag::List(items) if items.is_empty())
}

fn is_empty_compound(tag: &Tag) -> bool {
    matches!(tag, Tag::Compound(fields) if fields.is_empty())
}

fn is_false(tag: &Tag) -> bool {
    matches!(tag, Tag::Byte(0))
}

fn is_zero_float(tag: &Tag) -> bool {
    matches!(tag, Tag::Float(value) if *value == 0.0)
}

fn is_zero_vec3(tag: &Tag) -> bool {
    matches!(tag, Tag::List(items) if items.iter().all(|item| matches!(item, Tag::Double(value) if *value == 0.0)))
}

fn is_zero_vec3i(tag: &Tag) -> bool {
    matches!(tag, Tag::IntArray(values) if values.iter().all(|value| *value == 0))
}

// ---- 基本类型 / primitives ----

fn number(value: &Value) -> R<f64> {
    match value {
        Value::Number(number) => Ok(number.as_f64().unwrap_or(0.0)),
        Value::Bool(flag) => Ok(f64::from(u8::from(*flag))),
        _ => Err(format!("Not a number: {value}")),
    }
}

/// `Number.intValue()`：小数截断，超范围按 `long` 的低 32 位。
/// `Number.intValue()`: fractions truncate, out of range keeps the low 32 bits of the `long`.
fn int_value(value: &Value) -> R<i32> {
    match value {
        Value::Number(number) => Ok(match number.as_i64() {
            Some(whole) => whole as i32,
            None => number.as_f64().unwrap_or(0.0) as i64 as i32,
        }),
        Value::Bool(flag) => Ok(i32::from(*flag)),
        _ => Err(format!("Not a number: {value}")),
    }
}

fn float(value: &Value) -> R<Tag> {
    number(value).map(|value| Tag::Float(value as f32))
}

fn double(value: &Value) -> R<Tag> {
    number(value).map(Tag::Double)
}

fn int(value: &Value) -> R<Tag> {
    int_value(value).map(Tag::Int)
}

fn int_range(value: &Value, min: i32, max: i32) -> R<Tag> {
    let int = int_value(value)?;
    if (min..=max).contains(&int) {
        Ok(Tag::Int(int))
    } else {
        Err(format!("Value {int} outside of range [{min}:{max}]"))
    }
}

/// `Codec.BOOL`：布尔，或者数（非零为真）。
/// `Codec.BOOL`: a boolean, or a number (non-zero is true).
fn boolean(value: &Value) -> R<Tag> {
    match value {
        Value::Bool(flag) => Ok(Tag::Byte(i8::from(*flag))),
        Value::Number(number) => Ok(Tag::Byte(i8::from(
            number.as_f64().is_some_and(|value| value != 0.0),
        ))),
        _ => Err(format!("Not a boolean: {value}")),
    }
}

fn text(value: &Value) -> R<&str> {
    value
        .as_str()
        .ok_or_else(|| format!("Not a string: {value}"))
}

fn identifier(value: &Value) -> R<String> {
    let text = text(value)?;
    ident::parse(text).ok_or_else(|| format!("Not a valid resource location: {text}"))
}

fn identifier_tag(value: &Value) -> R<Tag> {
    identifier(value).map(Tag::String)
}

/// 枚举的序列化名。
/// The serialized name of an enum.
fn enum_tag(value: &Value, names: &[&str]) -> R<Tag> {
    let text = text(value)?;
    if names.contains(&text) {
        Ok(Tag::String(text.to_owned()))
    } else {
        Err(format!("Unknown element name: {text}"))
    }
}

fn list(value: &Value, element: impl Fn(&Value) -> R<Tag>) -> R<Tag> {
    match value {
        Value::Array(items) => items
            .iter()
            .map(&element)
            .collect::<R<Vec<_>>>()
            .map(Tag::List),
        _ => Err(format!("Not a list: {value}")),
    }
}

/// 官方 `Vec3.CODEC`：三个 `double`。
/// Official `Vec3.CODEC`: three doubles.
fn vec3(value: &Value) -> R<Tag> {
    match value {
        Value::Array(items) if items.len() == 3 => list(value, double),
        _ => Err(format!("Input is not a list of 3 elements: {value}")),
    }
}

/// 官方 `Vec3i.CODEC`：三个 `int` 组成的整数数组。
/// Official `Vec3i.CODEC`: an int array of three.
fn vec3i(value: &Value) -> R<Tag> {
    match value {
        Value::Array(items) if items.len() == 3 => items
            .iter()
            .map(int_value)
            .collect::<R<Vec<_>>>()
            .map(Tag::IntArray),
        _ => Err(format!("Input is not a list of 3 elements: {value}")),
    }
}

/// 通用兜底：没有逐字段建模的合法结构按 JSON 原样转（官方 `NbtOps.createList` 把全是 `int`
/// 的列表写成整数数组）。
///
/// The generic fallback for valid structures not modelled field by field (official
/// `NbtOps.createList` writes an all-`int` list as an int array).
fn generic(value: &Value) -> Tag {
    match value {
        Value::Null => Tag::Compound(Vec::new()),
        Value::Bool(flag) => Tag::Byte(i8::from(*flag)),
        Value::Number(number) => match number.as_i64() {
            Some(whole) if number.is_i64() || number.is_u64() => Tag::Int(whole as i32),
            _ => Tag::Double(number.as_f64().unwrap_or(0.0)),
        },
        Value::String(text) => Tag::String(text.clone()),
        Value::Array(items) => {
            let tags: Vec<Tag> = items.iter().map(generic).collect();
            if !tags.is_empty() && tags.iter().all(|tag| matches!(tag, Tag::Int(_))) {
                Tag::IntArray(
                    tags.iter()
                        .map(|tag| match tag {
                            Tag::Int(value) => *value,
                            _ => 0,
                        })
                        .collect(),
                )
            } else {
                Tag::List(tags)
            }
        }
        Value::Object(fields) => top_level_order(
            fields
                .iter()
                .map(|(key, value)| (key.clone(), generic(value)))
                .collect(),
        ),
    }
}

// ---- 注册表引用 / registry references ----

#[derive(Clone, Copy)]
enum Registry {
    Item,
    Block,
    Fluid,
    EntityType,
    MobEffect,
    Enchantment,
    DamageType,
    Biome,
    Structure,
}

impl Registry {
    /// 静态注册表里这个键是否存在；世界注册表（附魔、伤害类型、群系、结构）不在这里查。
    /// Whether the key exists in a static registry; world registries are not checked here.
    fn knows(self, key: &str) -> bool {
        use mc_bamboo_data::registries;
        match self {
            Self::Item => mc_bamboo_data::item_by_name(key).is_some(),
            Self::Block => mc_bamboo_data::block_by_name(key).is_some(),
            Self::Fluid => registries::fluid::NAMES.contains(&key),
            Self::EntityType => registries::entity_type::NAMES.contains(&key),
            Self::MobEffect => registries::mob_effect::NAMES.contains(&key),
            Self::Enchantment | Self::DamageType | Self::Biome | Self::Structure => true,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Item => "minecraft:item",
            Self::Block => "minecraft:block",
            Self::Fluid => "minecraft:fluid",
            Self::EntityType => "minecraft:entity_type",
            Self::MobEffect => "minecraft:mob_effect",
            Self::Enchantment => "minecraft:enchantment",
            Self::DamageType => "minecraft:damage_type",
            Self::Biome => "minecraft:worldgen/biome",
            Self::Structure => "minecraft:worldgen/structure",
        }
    }
}

fn element(value: &Value, registry: Registry) -> R<String> {
    let key = identifier(value)?;
    if registry.knows(&key) {
        Ok(key)
    } else {
        Err(format!(
            "Failed to get element ResourceKey[{} / {key}]",
            registry.name()
        ))
    }
}

/// 官方 `RegistryCodecs.holderSet`：`#标签`、一个键，或者键的列表；一个元素的列表写成裸键。
/// Official `RegistryCodecs.holderSet`: `#tag`, one key or a list of keys; a one-element list is
/// written as the bare key.
fn holder_set(value: &Value, registry: Registry) -> R<Tag> {
    match value {
        Value::String(text) => match text.strip_prefix('#') {
            Some(tag) => ident::parse(tag)
                .map(|tag| Tag::String(format!("#{tag}")))
                .ok_or_else(|| format!("Not a valid resource location: {tag}")),
            None => element(value, registry).map(Tag::String),
        },
        Value::Array(items) => {
            let mut keys = items
                .iter()
                .map(|item| element(item, registry))
                .collect::<R<Vec<_>>>()?;
            if keys.len() == 1 {
                Ok(Tag::String(keys.remove(0)))
            } else {
                Ok(Tag::List(keys.into_iter().map(Tag::String).collect()))
            }
        }
        _ => Err(format!("Not a string or list: {value}")),
    }
}

// ---- 定义 / definition ----

/// 官方 `Enchantment.Cost.CODEC`。
fn cost(value: &Value) -> R<Tag> {
    let mut record = Record::new(value)?;
    record.required("base", int)?;
    record.required("per_level_above_first", int)?;
    Ok(record.finish())
}

/// 官方 `EquipmentSlotGroup.CODEC`。
fn slot_group(value: &Value) -> R<Tag> {
    enum_tag(
        value,
        &[
            "any", "mainhand", "offhand", "hand", "feet", "legs", "chest", "head", "armor", "body",
            "saddle",
        ],
    )
}

/// 记录里的 `type` 字段，规范成带命名空间的名字。
/// The `type` field of a record, normalized to a namespaced name.
fn type_name(value: &Value) -> R<String> {
    let fields = match value {
        Value::Object(fields) => fields,
        _ => return Err(format!("Not a JSON object: {value}")),
    };
    let text = fields
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| "No key type".to_owned())?;
    ident::parse(text).ok_or_else(|| format!("Not a valid resource location: {text}"))
}

/// 按 `type` 分派的记录：先写各字段，最后写 `type`（官方 `KeyDispatchCodec` 的顺序）。
/// A record dispatched on `type`: the fields first, then `type` (official `KeyDispatchCodec`).
fn dispatched(value: &Value, fields: impl FnOnce(&str, &mut Record) -> R<()>) -> R<Tag> {
    let name = type_name(value)?;
    let mut record = Record::new(value)?;
    fields(&name, &mut record)?;
    record.push("type", Tag::String(name));
    Ok(record.finish())
}

/// 官方 `EnchantmentEffectComponents.CODEC`：组件名到各自的 `Codec`，按文件顺序。
/// Official `EnchantmentEffectComponents.CODEC`: component name to its `Codec`, in file order.
fn effect_components(value: &Value) -> R<Tag> {
    let Value::Object(fields) = value else {
        return Err(format!("Not a JSON object: {value}"));
    };
    let mut out = Vec::with_capacity(fields.len());
    for (key, value) in fields {
        let name =
            ident::parse(key).ok_or_else(|| format!("Not a valid resource location: {key}"))?;
        let short = name.strip_prefix("minecraft:").unwrap_or("");
        let tag = match short {
            "damage_protection"
            | "damage"
            | "smash_damage_per_fallen_block"
            | "knockback"
            | "armor_effectiveness"
            | "item_damage"
            | "ammo_use"
            | "projectile_piercing"
            | "projectile_spread"
            | "projectile_count"
            | "trident_return_acceleration"
            | "fishing_time_reduction"
            | "fishing_luck_bonus"
            | "block_experience"
            | "mob_experience"
            | "repair_with_xp" => list(value, |value| conditional(value, value_effect)),
            "damage_immunity" => list(value, |value| conditional(value, unit)),
            "post_attack" => list(value, |value| targeted(value, entity_effect, true)),
            "post_piercing_attack" | "hit_block" | "tick" | "projectile_spawned" => {
                list(value, |value| conditional(value, entity_effect))
            }
            "equipment_drops" => list(value, |value| targeted(value, value_effect, false)),
            "location_changed" => list(value, |value| conditional(value, location_effect)),
            "attributes" => list(value, attribute_effect),
            "crossbow_charge_time" | "trident_spin_attack_strength" => value_effect(value),
            "crossbow_charging_sounds" => list(value, charging_sounds),
            "trident_sound" => list(value, sound_event),
            "prevent_equipment_drop" | "prevent_armor_change" => unit(value),
            _ => Err(format!("Unknown registry key in ResourceKey[minecraft:enchantment_effect_component_type]: {name}")),
        }
        .map_err(|error| format!("{name}: {error}"))?;
        out.push((name, tag));
    }
    Ok(top_level_order(out))
}

/// `Unit.CODEC`：空记录。
fn unit(value: &Value) -> R<Tag> {
    match value {
        Value::Object(_) => Ok(Tag::Compound(Vec::new())),
        _ => Err(format!("Not a JSON object: {value}")),
    }
}

/// 官方 `ConditionalEffect.codec`。
fn conditional(value: &Value, effect: impl FnOnce(&Value) -> R<Tag>) -> R<Tag> {
    let mut record = Record::new(value)?;
    record.required("effect", effect)?;
    record.optional("requirements", condition)?;
    Ok(record.finish())
}

/// 官方 `TargetedConditionalEffect.codec`（`affected` 为真）和 `equipmentDropsCodec`。
/// Official `TargetedConditionalEffect.codec` (with `affected`) and `equipmentDropsCodec`.
fn targeted(value: &Value, effect: impl FnOnce(&Value) -> R<Tag>, affected: bool) -> R<Tag> {
    let mut record = Record::new(value)?;
    if affected {
        record.required("enchanted", |value| {
            enum_tag(value, &["attacker", "damaging_entity", "victim"])
        })?;
        record.required("affected", |value| {
            enum_tag(value, &["attacker", "damaging_entity", "victim"])
        })?;
    } else {
        record.required("enchanted", |value| {
            enum_tag(value, &["attacker", "victim"])
        })?;
    }
    record.required("effect", effect)?;
    record.optional("requirements", condition)?;
    Ok(record.finish())
}

// ---- 等级值 / level-based values ----

/// 官方 `LevelBasedValue.CODEC`：常量写成裸 `float`。
/// Official `LevelBasedValue.CODEC`: a constant is a bare `float`.
fn level_value(value: &Value) -> R<Tag> {
    if !value.is_object() {
        return float(value);
    }
    dispatched(value, |name, record| match name {
        "minecraft:clamped" => {
            record.required("value", level_value)?;
            record.required("min", float)?;
            record.required("max", float)
        }
        "minecraft:exponent" => {
            record.required("base", level_value)?;
            record.required("power", level_value)
        }
        "minecraft:fraction" => {
            record.required("numerator", level_value)?;
            record.required("denominator", level_value)
        }
        "minecraft:levels_squared" => record.required("added", float),
        "minecraft:linear" => {
            record.required("base", float)?;
            record.required("per_level_above_first", float)
        }
        "minecraft:lookup" => {
            record.required("values", |value| list(value, float))?;
            record.required("fallback", level_value)
        }
        _ => Err(format!("Unknown level based value type: {name}")),
    })
}

/// 官方 `FloatProviders.CODEC`：常量写成裸 `float`，`constant` 类型也折成裸数。
/// Official `FloatProviders.CODEC`: a constant is a bare `float`, the `constant` type folds into it.
pub(super) fn float_provider(value: &Value) -> R<Tag> {
    if !value.is_object() {
        return float(value);
    }
    let name = type_name(value)?;
    if name == "minecraft:constant" {
        let record = Record::new(value)?;
        return float(record.get("value").ok_or("No key value")?);
    }
    dispatched(value, |name, record| match name {
        "minecraft:uniform" => {
            record.required("min_inclusive", float)?;
            record.required("max_exclusive", float)
        }
        "minecraft:clamped_normal" => {
            record.required("mean", float)?;
            record.required("deviation", float)?;
            record.required("min", float)?;
            record.required("max", float)
        }
        "minecraft:trapezoid" => {
            record.required("min", float)?;
            record.required("max", float)?;
            record.required("plateau", float)
        }
        _ => {
            for (key, value) in record.fields {
                if key != "type" {
                    let tag = generic(value);
                    record.push(key, tag);
                }
            }
            Ok(())
        }
    })
}

/// 官方 `ContextFloatProviders.CODEC`（`random_chance` 的 `chance`）：常量写成裸 `float`。
/// Official `ContextFloatProviders.CODEC` (the `chance` of `random_chance`): a constant is a bare
/// `float`.
fn context_float(value: &Value) -> R<Tag> {
    if !value.is_object() {
        return float(value);
    }
    let name = type_name(value)?;
    if name == "minecraft:constant" {
        let record = Record::new(value)?;
        return float(record.get("value").ok_or("No key value")?);
    }
    dispatched(value, |name, record| match name {
        "minecraft:enchantment_level" => record.required("amount", level_value),
        _ => {
            for (key, value) in record.fields {
                if key != "type" {
                    let tag = generic(value);
                    record.push(key, tag);
                }
            }
            Ok(())
        }
    })
}

// ---- 值效果 / value effects ----

/// 官方 `EnchantmentValueEffect.CODEC`。
fn value_effect(value: &Value) -> R<Tag> {
    dispatched(value, |name, record| match name {
        "minecraft:add" | "minecraft:set" => record.required("value", level_value),
        "minecraft:multiply" => record.required("factor", level_value),
        "minecraft:remove_binomial" => record.required("chance", level_value),
        "minecraft:exponential" => {
            record.required("base", level_value)?;
            record.required("exponent", level_value)
        }
        "minecraft:all_of" => record.required("effects", |value| list(value, value_effect)),
        _ => Err(format!("Unknown value effect type: {name}")),
    })
}

// ---- 实体与位置效果 / entity and location effects ----

/// 官方 `EnchantmentEntityEffect.CODEC`。
fn entity_effect(value: &Value) -> R<Tag> {
    dispatched(value, |name, record| match name {
        "minecraft:all_of" => record.required("effects", |value| list(value, entity_effect)),
        _ => shared_effect(name, record),
    })
}

/// 官方 `EnchantmentLocationBasedEffect.CODEC`：实体效果加上 `attribute`。
/// Official `EnchantmentLocationBasedEffect.CODEC`: the entity effects plus `attribute`.
fn location_effect(value: &Value) -> R<Tag> {
    dispatched(value, |name, record| match name {
        "minecraft:all_of" => record.required("effects", |value| list(value, location_effect)),
        "minecraft:attribute" => attribute_fields(record),
        _ => shared_effect(name, record),
    })
}

/// 两种效果共有的类型。
/// The types both effect kinds share.
fn shared_effect(name: &str, record: &mut Record) -> R<()> {
    match name {
        "minecraft:apply_mob_effect" => {
            record.required("to_apply", |value| holder_set(value, Registry::MobEffect))?;
            record.required("min_duration", level_value)?;
            record.required("max_duration", level_value)?;
            record.required("min_amplifier", level_value)?;
            record.required("max_amplifier", level_value)
        }
        "minecraft:change_item_damage" | "minecraft:apply_exhaustion" => {
            record.required("amount", level_value)
        }
        "minecraft:damage_entity" => {
            record.required("min_damage", level_value)?;
            record.required("max_damage", level_value)?;
            record.required("damage_type", |value| {
                element(value, Registry::DamageType).map(Tag::String)
            })
        }
        "minecraft:explode" => explode(record),
        "minecraft:ignite" => record.required("duration", level_value),
        "minecraft:apply_impulse" => {
            record.required("direction", vec3)?;
            record.required("coordinate_scale", vec3)?;
            record.required("magnitude", level_value)
        }
        "minecraft:play_sound" => {
            record.required("sound", sound_list)?;
            record.required("volume", float_provider)?;
            record.required("pitch", float_provider)
        }
        "minecraft:replace_block" => {
            record.defaulted("offset", vec3i, is_zero_vec3i)?;
            record.optional("predicate", block_predicate)?;
            record.required("block_state", state_provider)?;
            record.optional("trigger_game_event", identifier_tag)
        }
        "minecraft:replace_disk" => {
            record.required("radius", level_value)?;
            record.required("height", level_value)?;
            record.defaulted("offset", vec3i, is_zero_vec3i)?;
            record.optional("predicate", block_predicate)?;
            record.required("block_state", state_provider)?;
            record.optional("trigger_game_event", identifier_tag)
        }
        "minecraft:run_function" => record.required("function", identifier_tag),
        "minecraft:set_block_properties" => {
            record.required("properties", |value| match value {
                Value::Object(_) => Ok(generic(value)),
                _ => Err(format!("Not a JSON object: {value}")),
            })?;
            record.defaulted("offset", vec3i, is_zero_vec3i)?;
            record.optional("trigger_game_event", identifier_tag)
        }
        "minecraft:spawn_particles" => {
            record.required("particle", particle)?;
            record.required("horizontal_position", position_source)?;
            record.required("vertical_position", position_source)?;
            record.required("horizontal_velocity", velocity_source)?;
            record.required("vertical_velocity", velocity_source)?;
            record.defaulted("speed", float_provider, is_zero_float)
        }
        "minecraft:summon_entity" => {
            record.required("entity", |value| holder_set(value, Registry::EntityType))?;
            record.defaulted("join_team", boolean, is_false)
        }
        _ => Err(format!("Unknown effect type: {name}")),
    }
}

/// 官方 `ExplodeEffect.CODEC`。
fn explode(record: &mut Record) -> R<()> {
    record.defaulted("attribute_to_user", boolean, is_false)?;
    record.optional("damage_type", |value| {
        element(value, Registry::DamageType).map(Tag::String)
    })?;
    record.optional("knockback_multiplier", level_value)?;
    record.optional("immune_blocks", |value| holder_set(value, Registry::Block))?;
    record.defaulted("offset", vec3, is_zero_vec3)?;
    record.required("radius", level_value)?;
    record.defaulted("create_fire", boolean, is_false)?;
    record.required("block_interaction", |value| {
        enum_tag(value, &["none", "block", "mob", "tnt", "trigger"])
    })?;
    record.required("small_particle", particle)?;
    record.required("large_particle", particle)?;
    record.defaulted(
        "block_particles",
        |value| match value {
            Value::Array(_) => Ok(generic(value)),
            _ => Err(format!("Not a list: {value}")),
        },
        |tag| matches!(tag, Tag::List(items) if items.is_empty()),
    )?;
    record.required("sound", sound_event)
}

/// 官方 `EnchantmentAttributeEffect.MAP_CODEC` 的字段。
fn attribute_fields(record: &mut Record) -> R<()> {
    record.required("id", identifier_tag)?;
    record.required("attribute", |value| {
        let key = identifier(value)?;
        if mc_bamboo_data::registries::attribute::NAMES.contains(&key.as_str()) {
            Ok(Tag::String(key))
        } else {
            Err(format!(
                "Failed to get element ResourceKey[minecraft:attribute / {key}]"
            ))
        }
    })?;
    record.required("amount", level_value)?;
    record.required("operation", |value| {
        enum_tag(
            value,
            &["add_value", "add_multiplied_base", "add_multiplied_total"],
        )
    })
}

/// `attributes` 组件里的一条（没有 `type`）。
fn attribute_effect(value: &Value) -> R<Tag> {
    let mut record = Record::new(value)?;
    attribute_fields(&mut record)?;
    Ok(record.finish())
}

/// 官方 `SoundEvent.CODEC`：注册表里的键，或者内联的 `{sound_id, range}`。
fn sound_event(value: &Value) -> R<Tag> {
    sound(Some(value), "sound").map(|(_, tag)| tag)
}

/// `PlaySoundEffect` 的 `sound`：一个声音或者 1 到 255 个声音的列表，一个元素的列表写成裸值。
/// The `sound` of `PlaySoundEffect`: one sound or a list of 1 to 255; a one-element list is bare.
fn sound_list(value: &Value) -> R<Tag> {
    match value {
        Value::Array(items) => {
            if items.is_empty() || items.len() > 255 {
                return Err(format!("List must have 1 to 255 elements: {value}"));
            }
            let mut tags = items.iter().map(sound_event).collect::<R<Vec<_>>>()?;
            if tags.len() == 1 {
                Ok(tags.remove(0))
            } else {
                Ok(Tag::List(tags))
            }
        }
        _ => sound_event(value),
    }
}

/// 官方 `CrossbowItem.ChargingSounds.CODEC`。
fn charging_sounds(value: &Value) -> R<Tag> {
    let mut record = Record::new(value)?;
    record.optional("start", sound_event)?;
    record.optional("mid", sound_event)?;
    record.optional("end", sound_event)?;
    Ok(record.finish())
}

/// 官方 `ParticleTypes.CODEC`：按 `type` 分派，简单粒子只有 `type`。
/// Official `ParticleTypes.CODEC`: dispatched on `type`; a simple particle has only `type`.
pub(super) fn particle(value: &Value) -> R<Tag> {
    let name = type_name(value)?;
    let short = name.strip_prefix("minecraft:").unwrap_or(&name);
    if !mc_bamboo_data::registries::particle_type::NAMES.contains(&name.as_str())
        && !mc_bamboo_data::registries::particle_type::NAMES.contains(&short)
    {
        return Err(format!(
            "Failed to get element ResourceKey[minecraft:particle_type / {name}]"
        ));
    }
    dispatched(value, |_, record| {
        for (key, value) in record.fields {
            if key != "type" {
                let tag = generic(value);
                record.push(key, tag);
            }
        }
        Ok(())
    })
}

/// 官方 `SpawnParticlesEffect.PositionSource.CODEC`。
fn position_source(value: &Value) -> R<Tag> {
    let mut record = Record::new(value)?;
    record.required("type", |value| {
        enum_tag(value, &["entity_position", "in_bounding_box"])
    })?;
    record.defaulted("offset", float, is_zero_float)?;
    record.defaulted(
        "scale",
        float,
        |tag| matches!(tag, Tag::Float(value) if *value == 1.0),
    )?;
    Ok(record.finish())
}

/// 官方 `SpawnParticlesEffect.VelocitySource.CODEC`。
fn velocity_source(value: &Value) -> R<Tag> {
    let mut record = Record::new(value)?;
    record.defaulted("movement_scale", float, is_zero_float)?;
    record.defaulted("base", float_provider, is_zero_float)?;
    Ok(record.finish())
}

/// 官方 `BlockStateProvider.CODEC`：简单方块直接写成方块状态，其余按 `type` 分派。
/// Official `BlockStateProvider.CODEC`: a simple provider is the block state itself, others are
/// dispatched on `type`.
fn state_provider(value: &Value) -> R<Tag> {
    let Value::Object(fields) = value else {
        return identifier_tag(value);
    };
    if !fields.contains_key("type") {
        return block_state(value);
    }
    let name = type_name(value)?;
    if name == "minecraft:simple_state_provider" {
        let record = Record::new(value)?;
        return block_state(record.get("state").ok_or("No key state")?);
    }
    Ok(generic(value))
}

/// 官方 `BlockState.FULL_CODEC`：`id` 和全部属性（按 `StateDefinition` 的顺序）。
/// Official `BlockState.FULL_CODEC`: `id` and every property (in `StateDefinition` order).
fn block_state(value: &Value) -> R<Tag> {
    decoded_state(value).map(|(_, tag)| tag)
}

pub(super) fn decoded_state(value: &Value) -> R<(u32, Tag)> {
    let record = Record::new(value)?;
    let id = identifier(record.get("id").ok_or("No key id")?)?;
    let block = mc_bamboo_data::block_by_name(&id)
        .ok_or_else(|| format!("Failed to get element ResourceKey[minecraft:block / {id}]"))?;
    let mut state = mc_bamboo_blocks::BlockState(block.default_state);
    if let Some(Value::Object(properties)) = record.get("properties") {
        for (name, value) in properties {
            let text = match value {
                Value::String(text) => text.clone(),
                other => other.to_string(),
            };
            state = state
                .try_with_text(name, &text)
                .ok_or_else(|| format!("Unable to read property: {name} with value: {text}"))?;
        }
    }
    let mut out = vec![("id".to_owned(), Tag::String(id))];
    if !block.properties.is_empty() {
        // 每次追加属性都把新属性放在第二项，成对编码时先写第二项。
        // Each appended property is the second codec in a pair, encoded before the first.
        let properties = block
            .properties
            .iter()
            .rev()
            .filter_map(|property| {
                state
                    .property_text(property.name)
                    .map(|text| (property.name.to_owned(), Tag::String(text.to_owned())))
            })
            .collect();
        out.push(("properties".to_owned(), top_level_order(properties)));
    }
    Ok((state.0, top_level_order(out)))
}

pub(super) fn block_set(value: &Value) -> R<Tag> {
    holder_set(value, Registry::Block)
}

/// 官方世界生成 `BlockPredicate.CODEC`（`replace_block`、`replace_disk` 用）。
/// Official worldgen `BlockPredicate.CODEC` (used by `replace_block` and `replace_disk`).
pub(super) fn block_predicate(value: &Value) -> R<Tag> {
    dispatched(value, |name, record| match name {
        "minecraft:matching_block_tag" => {
            record.defaulted("offset", vec3i, is_zero_vec3i)?;
            record.required("tag", identifier_tag)
        }
        "minecraft:matching_blocks" => {
            record.defaulted("offset", vec3i, is_zero_vec3i)?;
            record.required("blocks", |value| holder_set(value, Registry::Block))
        }
        "minecraft:matching_fluids" => {
            record.defaulted("offset", vec3i, is_zero_vec3i)?;
            record.required("fluids", |value| holder_set(value, Registry::Fluid))
        }
        "minecraft:unobstructed"
        | "minecraft:solid"
        | "minecraft:replaceable"
        | "minecraft:inside_world_bounds" => record.defaulted("offset", vec3i, is_zero_vec3i),
        "minecraft:all_of" | "minecraft:any_of" => {
            record.required("predicates", |value| list(value, block_predicate))
        }
        "minecraft:not" => record.required("predicate", block_predicate),
        "minecraft:true" => Ok(()),
        _ => {
            for (key, value) in record.fields {
                if key != "type" {
                    let tag = generic(value);
                    record.push(key, tag);
                }
            }
            Ok(())
        }
    })
}

// ---- 条件 / conditions ----

/// 官方 `LootItemCondition.CODEC`：谓词注册表里的键，或者按 `type` 分派的条件。
/// Official `LootItemCondition.CODEC`: a key of the predicate registry, or a condition dispatched
/// on `type`.
fn condition(value: &Value) -> R<Tag> {
    if value.is_string() {
        return identifier_tag(value);
    }
    dispatched(value, |name, record| match name {
        "minecraft:all_of" | "minecraft:any_of" => {
            record.required("terms", |value| list(value, condition))
        }
        "minecraft:inverted" => record.required("term", condition),
        "minecraft:random_chance" => record.required("chance", context_float),
        "minecraft:random_chance_with_enchanted_bonus" => {
            record.required("unenchanted_chance", |value| {
                let chance = number(value)? as f32;
                if (0.0..=1.0).contains(&chance) {
                    Ok(Tag::Float(chance))
                } else {
                    Err(format!("Value {chance} outside of range [0.0:1.0]"))
                }
            })?;
            record.required("enchanted_chance", level_value)?;
            record.required("enchantment", |value| {
                element(value, Registry::Enchantment).map(Tag::String)
            })
        }
        "minecraft:entity_properties" => {
            record.optional("predicate", entity_predicate)?;
            record.required("entity", entity_target)
        }
        "minecraft:killed_by_player" | "minecraft:survives_explosion" => Ok(()),
        "minecraft:match_tool" => record.optional("predicate", item_predicate),
        "minecraft:damage_source_properties" => {
            record.optional("predicate", damage_source_predicate)
        }
        "minecraft:location_check" => {
            record.optional("predicate", location_predicate)?;
            record.defaulted("offsetX", int, |tag| matches!(tag, Tag::Int(0)))?;
            record.defaulted("offsetY", int, |tag| matches!(tag, Tag::Int(0)))?;
            record.defaulted("offsetZ", int, |tag| matches!(tag, Tag::Int(0)))
        }
        "minecraft:weather_check" => {
            record.optional("raining", boolean)?;
            record.optional("thundering", boolean)
        }
        "minecraft:enchantment_active_check" => record.required("active", boolean),
        "minecraft:table_bonus" => {
            record.required("enchantment", |value| {
                element(value, Registry::Enchantment).map(Tag::String)
            })?;
            record.required("chances", |value| list(value, float))
        }
        "minecraft:reference" => record.required("name", identifier_tag),
        "minecraft:entity_scores"
        | "minecraft:block_state_property"
        | "minecraft:time_check"
        | "minecraft:value_check"
        | "minecraft:float_value_check"
        | "minecraft:int_value_check"
        | "minecraft:environment_attribute_check" => {
            for (key, value) in record.fields {
                if key != "type" {
                    let tag = generic(value);
                    record.push(key, tag);
                }
            }
            Ok(())
        }
        _ => Err(format!("Unknown loot condition type: {name}")),
    })
}

/// 官方 `LootContext.EntityTarget.CODEC`。
fn entity_target(value: &Value) -> R<Tag> {
    enum_tag(
        value,
        &[
            "this",
            "attacker",
            "direct_attacker",
            "attacking_player",
            "target_entity",
            "interacting_entity",
        ],
    )
}

/// 官方 `MinMaxBounds.Doubles` / `Ints`：两端相同写成裸数，否则写 `{min, max}`。
/// Official `MinMaxBounds.Doubles` / `Ints`: equal ends are a bare number, else `{min, max}`.
fn bounds(value: &Value, integer: bool) -> R<Tag> {
    let make = |value: &Value| -> R<Tag> { if integer { int(value) } else { double(value) } };
    match value {
        Value::Object(fields) => {
            let min = fields.get("min").map(make).transpose()?;
            let max = fields.get("max").map(make).transpose()?;
            match (min, max) {
                (Some(min), Some(max)) if min == max => Ok(min),
                (min, max) => {
                    let mut out = Vec::new();
                    if let Some(min) = min {
                        out.push(("min".to_owned(), min));
                    }
                    if let Some(max) = max {
                        out.push(("max".to_owned(), max));
                    }
                    Ok(top_level_order(out))
                }
            }
        }
        _ => make(value),
    }
}

fn double_bounds(value: &Value) -> R<Tag> {
    bounds(value, false)
}

fn is_any_bounds(tag: &Tag) -> bool {
    is_empty_compound(tag)
}

/// 官方 `DamageSourcePredicate.CODEC`。
fn damage_source_predicate(value: &Value) -> R<Tag> {
    let mut record = Record::new(value)?;
    record.defaulted(
        "tags",
        |value| {
            list(value, |value| {
                let mut record = Record::new(value)?;
                record.required("id", |value| {
                    let text = text(value)?;
                    let tag = text.strip_prefix('#').unwrap_or(text);
                    ident::parse(tag)
                        .map(|tag| Tag::String(format!("#{tag}")))
                        .ok_or_else(|| format!("Not a valid resource location: {text}"))
                })?;
                record.required("expected", boolean)?;
                Ok(record.finish())
            })
        },
        is_empty_list,
    )?;
    record.optional("direct_entity", entity_predicate)?;
    record.optional("source_entity", entity_predicate)?;
    record.optional("is_direct", boolean)?;
    Ok(record.finish())
}

/// 官方 26.3 `EntityPredicate.CODEC`：子谓词类型到内容的表。
/// Official 26.3 `EntityPredicate.CODEC`: a map from sub-predicate type to its content.
fn entity_predicate(value: &Value) -> R<Tag> {
    let Value::Object(fields) = value else {
        return Err(format!("Not a JSON object: {value}"));
    };
    let mut out = Vec::with_capacity(fields.len());
    for (key, value) in fields {
        let name =
            ident::parse(key).ok_or_else(|| format!("Not a valid resource location: {key}"))?;
        let tag = match name.as_str() {
            "minecraft:entity_type" => holder_set(value, Registry::EntityType),
            "minecraft:flags" => entity_flags(value),
            "minecraft:movement" => movement(value),
            "minecraft:location" | "minecraft:stepping_on" | "minecraft:movement_affected_by" => {
                location_predicate(value)
            }
            "minecraft:vehicle" | "minecraft:passenger" | "minecraft:targeted_entity" => {
                entity_predicate(value)
            }
            "minecraft:periodic_tick" => int(value),
            _ => Ok(generic(value)),
        }
        .map_err(|error| format!("{name}: {error}"))?;
        out.push((name, tag));
    }
    Ok(top_level_order(out))
}

/// 官方 `EntityFlagsPredicate.CODEC`。
fn entity_flags(value: &Value) -> R<Tag> {
    let mut record = Record::new(value)?;
    for name in [
        "is_on_ground",
        "is_on_fire",
        "is_sneaking",
        "is_sprinting",
        "is_swimming",
        "is_flying",
        "is_baby",
        "is_in_water",
        "is_fall_flying",
    ] {
        record.optional(name, boolean)?;
    }
    Ok(record.finish())
}

/// 官方 `MovementPredicate.CODEC`。
fn movement(value: &Value) -> R<Tag> {
    let mut record = Record::new(value)?;
    for name in [
        "x",
        "y",
        "z",
        "speed",
        "horizontal_speed",
        "vertical_speed",
        "fall_distance",
    ] {
        record.defaulted(name, double_bounds, is_any_bounds)?;
    }
    Ok(record.finish())
}

/// 官方 `LocationPredicate.CODEC`。
fn location_predicate(value: &Value) -> R<Tag> {
    let mut record = Record::new(value)?;
    record.optional("position", |value| {
        let mut record = Record::new(value)?;
        for name in ["x", "y", "z"] {
            record.defaulted(name, double_bounds, is_any_bounds)?;
        }
        Ok(record.finish())
    })?;
    record.optional("biomes", |value| holder_set(value, Registry::Biome))?;
    record.optional("structures", |value| holder_set(value, Registry::Structure))?;
    record.optional("dimension", identifier_tag)?;
    record.optional("smokey", boolean)?;
    record.optional("light", |value| Ok(generic(value)))?;
    record.optional("block", |value| {
        let mut record = Record::new(value)?;
        record.optional("blocks", |value| holder_set(value, Registry::Block))?;
        for (key, value) in record.fields {
            if key != "blocks" {
                let tag = generic(value);
                record.push(key, tag);
            }
        }
        Ok(record.finish())
    })?;
    record.optional("fluid", |value| Ok(generic(value)))?;
    record.optional("can_see_sky", boolean)?;
    Ok(record.finish())
}

/// 官方 `ItemPredicate.CODEC`：`items`、`count`，组件和子谓词原样转。
/// Official `ItemPredicate.CODEC`: `items` and `count`; components and sub-predicates as they are.
fn item_predicate(value: &Value) -> R<Tag> {
    let mut record = Record::new(value)?;
    record.optional("items", |value| holder_set(value, Registry::Item))?;
    record.defaulted("count", |value| bounds(value, true), is_any_bounds)?;
    for (key, value) in record.fields {
        if key != "items" && key != "count" {
            let tag = generic(value);
            record.push(key, tag);
        }
    }
    Ok(record.finish())
}

/// 把一张包改过的附魔表的网络 NBT 解析成服务端模型，下标同 `keys`。
///
/// Parse the network NBT of a pack-changed enchantment table into the server model, indexed like
/// `keys`.
pub(super) fn table(
    keys: &[String],
    tags: &[Tag],
) -> mc_bamboo_data::enchantment::EnchantmentTable {
    let particle = |tag: &Tag| {
        let bytes = mc_bamboo_command::argument::particle::encode_particle_tag(tag)?;
        let (kind, read) = mc_bamboo_protocol::codec::decode_varint(&bytes).ok()?;
        Some(mc_bamboo_data::enchantment::Particle {
            kind,
            options: bytes[read..].to_vec(),
        })
    };
    let env = mc_bamboo_blocks::enchantment::parse::ParseEnv {
        enchantment_keys: keys,
        particle: &particle,
    };
    mc_bamboo_data::enchantment::EnchantmentTable {
        enchantments: keys
            .iter()
            .zip(tags)
            .map(|(key, tag)| mc_bamboo_blocks::enchantment::parse::enchantment(key, tag, &env))
            .collect(),
    }
}
