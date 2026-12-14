//! `test_instance` 和 `test_environment` 两张启动表：官方 `GameTestInstance.DIRECT_CODEC`、
//! `TestData.CODEC` 和 `TestEnvironmentDefinition.DIRECT_CODEC`。
//!
//! 解码同时写出网络 NBT：可省字段等于缺省值时不写（`optionalFieldOf(name, default)`），
//! 复合标签的键序由调用方按官方 `HashMap` 顺序整理。
//!
//! The `test_instance` and `test_environment` startup registries: vanilla
//! `GameTestInstance.DIRECT_CODEC`, `TestData.CODEC` and `TestEnvironmentDefinition.DIRECT_CODEC`.
//! Decoding also writes the network NBT: optional fields equal to their default are omitted
//! (`optionalFieldOf(name, default)`); the caller orders compound keys like vanilla's `HashMap`.

use std::sync::{Arc, OnceLock};

use mc_bamboo_datapack::ident;
use mc_bamboo_nbt::Tag;
use serde_json::Value;

/// 官方 `Rotation` 的序列化名，按序号排列。 / Vanilla `Rotation` names in ordinal order.
pub(crate) const ROTATIONS: [&str; 4] = ["none", "clockwise_90", "180", "counterclockwise_90"];

/// 一个测试环境的引用：注册名或内联定义（官方 `RegistryFileCodec`）。
///
/// A reference to a test environment: a registered name or an inline definition (vanilla
/// `RegistryFileCodec`).
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum EnvironmentRef {
    Named(String),
    Inline(Arc<Environment>),
}

impl EnvironmentRef {
    /// 官方 `Holder.getRegisteredName`：内联定义是 `[unregistered]`。
    ///
    /// Vanilla `Holder.getRegisteredName`: `[unregistered]` for an inline definition.
    pub(crate) fn registered_name(&self) -> &str {
        match self {
            Self::Named(name) => name,
            Self::Inline(_) => "[unregistered]",
        }
    }
}

/// 解码时能引用的两张表的键：本世界生效的时钟和时间线（官方 `RegistryFixedCodec`，只认注册名）。
///
/// The keys of the two tables a definition may refer to while decoding: this world's effective
/// clocks and timelines (vanilla `RegistryFixedCodec`, registered names only).
#[derive(Debug, Clone, Copy)]
pub(crate) struct Known<'a> {
    pub(crate) clocks: &'a [String],
    pub(crate) timelines: &'a [String],
}

impl Known<'static> {
    /// 核心包的时钟和时间线。 / The clocks and timelines of the core pack.
    pub(crate) fn core() -> Self {
        static CORE: OnceLock<(Vec<String>, Vec<String>)> = OnceLock::new();
        let entries = |name: &str| -> Vec<String> {
            mc_bamboo_data::registries::SYNCED_REGISTRIES
                .iter()
                .find(|registry| registry.name == name)
                .map_or(&[][..], |registry| registry.entries)
                .iter()
                .map(|key| (*key).to_owned())
                .collect()
        };
        let (clocks, timelines) = CORE.get_or_init(|| {
            (
                entries("minecraft:world_clock"),
                entries("minecraft:timeline"),
            )
        });
        Self { clocks, timelines }
    }
}

impl Known<'_> {
    /// 官方 `MappedRegistry.freeze`：引用了没有定义的键时整批失败。
    ///
    /// Vanilla `MappedRegistry.freeze`: a reference to an undefined key fails the batch.
    fn bound(keys: &[String], registry: &str, key: &str) -> Result<(), String> {
        if keys.iter().any(|known| known == key) {
            Ok(())
        } else {
            Err(format!(
                "Unbound values in registry ResourceKey[minecraft:root / {registry}]: [{key}]"
            ))
        }
    }
}

/// 官方 `Weather.Type`。 / Vanilla `Weather.Type`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WeatherKind {
    Clear,
    Rain,
    Thunder,
}

/// 官方 `TestEnvironmentDefinition` 的七种实现。
///
/// The seven implementations of vanilla `TestEnvironmentDefinition`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Environment {
    AllOf(Vec<EnvironmentRef>),
    ClockTime {
        clock: String,
        time: i32,
    },
    /// 难度的序号：0 和平到 3 困难。 / The difficulty ordinal: 0 peaceful to 3 hard.
    Difficulty(u8),
    Functions {
        setup: Option<String>,
        teardown: Option<String>,
    },
    /// 规则名（游戏规则注册表的完整名）和值。 / Rule names (full game rule ids) and values.
    GameRules(Vec<(String, RuleValue)>),
    Timelines(Vec<String>),
    Weather(WeatherKind),
}

/// 游戏规则的值。 / A game rule value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RuleValue {
    Bool(bool),
    Int(i32),
}

/// 官方 `GameTestInstance` 的两种类型。 / The two kinds of vanilla `GameTestInstance`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TestKind {
    /// `minecraft:function`：内置的测试函数键。 / A built-in test function key.
    Function(String),
    /// `minecraft:block_based`：结构里的测试方块决定结果。
    ///
    /// The test blocks in the structure decide the result.
    BlockBased,
}

/// 官方 `TestData`。 / Vanilla `TestData`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Instance {
    pub(crate) kind: TestKind,
    pub(crate) environment: EnvironmentRef,
    pub(crate) dimension: String,
    pub(crate) structure: String,
    pub(crate) max_ticks: i32,
    pub(crate) setup_ticks: i32,
    pub(crate) required: bool,
    /// `Rotation` 的序号。 / The `Rotation` ordinal.
    pub(crate) rotation: u8,
    pub(crate) manual_only: bool,
    pub(crate) max_attempts: i32,
    pub(crate) required_successes: i32,
    pub(crate) sky_access: bool,
    pub(crate) padding: i32,
}

/// 一个世界的两张表，按本世界的数字 ID 排列。
///
/// One world's two tables in this world's numeric id order.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Registry {
    pub(crate) environments: Vec<(String, Arc<Environment>)>,
    pub(crate) instances: Vec<(String, Arc<Instance>)>,
}

impl Registry {
    /// 核心包的两张表（`minecraft:default` 和 `minecraft:always_pass`）。
    ///
    /// The core pack's two tables (`minecraft:default` and `minecraft:always_pass`).
    pub(crate) fn core() -> &'static Arc<Registry> {
        static CORE: OnceLock<Arc<Registry>> = OnceLock::new();
        CORE.get_or_init(|| {
            let mut registry = Registry::default();
            for (file, text) in mc_bamboo_data::world_registries::CORE_FILES {
                let Some(rest) = file.strip_prefix("minecraft/") else {
                    continue;
                };
                let Ok(json) = serde_json::from_str::<Value>(text) else {
                    continue;
                };
                if let Some(name) = rest
                    .strip_prefix("test_environment/")
                    .and_then(|name| name.strip_suffix(".json"))
                    && let Ok((environment, _)) = decode_environment(&json, Known::core())
                {
                    registry
                        .environments
                        .push((format!("minecraft:{name}"), Arc::new(environment)));
                } else if let Some(name) = rest
                    .strip_prefix("test_instance/")
                    .and_then(|name| name.strip_suffix(".json"))
                    && let Ok((instance, _)) = decode_instance(&json, Known::core())
                {
                    registry
                        .instances
                        .push((format!("minecraft:{name}"), Arc::new(instance)));
                }
            }
            Arc::new(registry)
        })
    }

    /// 按注册名找测试。 / Find a test by registered name.
    pub(crate) fn instance(&self, name: &str) -> Option<&Arc<Instance>> {
        self.instances
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, instance)| instance)
    }

    /// 官方 `MappedRegistry.validateWrite`：测试和组合环境引用的环境注册名都要有定义，否则
    /// 整批失败（`Unbound values in registry ...`）。
    ///
    /// Vanilla `MappedRegistry.validateWrite`: every environment name referenced by a test or a
    /// composite environment must be defined, or the batch fails (`Unbound values in registry`).
    pub(crate) fn unbound(&self) -> Option<String> {
        fn walk<'a>(reference: &'a EnvironmentRef, out: &mut Vec<&'a str>) {
            match reference {
                EnvironmentRef::Named(name) => out.push(name),
                EnvironmentRef::Inline(environment) => {
                    if let Environment::AllOf(definitions) = &**environment {
                        for definition in definitions {
                            walk(definition, out);
                        }
                    }
                }
            }
        }
        let mut referenced = Vec::new();
        for (_, instance) in &self.instances {
            walk(&instance.environment, &mut referenced);
        }
        for (_, environment) in &self.environments {
            if let Environment::AllOf(definitions) = &**environment {
                for definition in definitions {
                    walk(definition, &mut referenced);
                }
            }
        }
        let mut missing: Vec<&str> = referenced
            .into_iter()
            .filter(|name| !self.environments.iter().any(|(key, _)| key == name))
            .collect();
        missing.sort_unstable();
        missing.dedup();
        (!missing.is_empty()).then(|| {
            format!(
                "Unbound values in registry ResourceKey[minecraft:root / minecraft:test_environment]: [{}]",
                missing.join(", ")
            )
        })
    }

    /// 按引用找环境定义；注册名找不到时是 `None`。
    ///
    /// Resolve an environment reference; `None` for an unknown registered name.
    pub(crate) fn environment(&self, reference: &EnvironmentRef) -> Option<Arc<Environment>> {
        match reference {
            EnvironmentRef::Inline(environment) => Some(environment.clone()),
            EnvironmentRef::Named(name) => self
                .environments
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, environment)| environment.clone()),
        }
    }
}

/// 官方 `CompoundTag` 底下是 `HashMap`：网络 NBT 里每一层复合标签的键都按它的遍历顺序写。
///
/// Vanilla `CompoundTag` is backed by a `HashMap`: every compound level of the network NBT
/// writes its keys in that iteration order.
fn ordered(tag: Tag) -> Tag {
    match tag {
        Tag::Compound(fields) => {
            let keys: Vec<String> = fields.iter().map(|(key, _)| key.clone()).collect();
            let order = mc_bamboo_protocol::components::java_hash::iteration_order(&keys);
            let mut fields: Vec<Option<(String, Tag)>> = fields
                .into_iter()
                .map(|(key, value)| Some((key, ordered(value))))
                .collect();
            Tag::Compound(
                order
                    .into_iter()
                    .filter_map(|index| fields.get_mut(index).and_then(Option::take))
                    .collect(),
            )
        }
        Tag::List(items) => Tag::List(items.into_iter().map(ordered).collect()),
        other => other,
    }
}

fn identifier(value: Option<&Value>, name: &str) -> Result<String, String> {
    let value = value.ok_or_else(|| format!("No key {name}"))?;
    let text = value
        .as_str()
        .ok_or_else(|| format!("{name}: Not a string: {value}"))?;
    ident::parse(text).ok_or_else(|| format!("{name}: Not a valid resource location: {text}"))
}

fn int(value: Option<&Value>, name: &str) -> Result<i32, String> {
    let value = value.ok_or_else(|| format!("No key {name}"))?;
    let Value::Number(number) = value else {
        return Err(format!("{name}: Not a number: {value}"));
    };
    Ok(match number.as_i64() {
        Some(integer) => integer as i32,
        None => number.as_f64().unwrap_or(0.0) as i64 as i32,
    })
}

fn boolean(value: Option<&Value>, name: &str, default: bool) -> Result<bool, String> {
    match value {
        None => Ok(default),
        Some(Value::Bool(flag)) => Ok(*flag),
        Some(Value::Number(number)) => Ok(number.as_f64().is_some_and(|n| n != 0.0)),
        Some(other) => Err(format!("{name}: Not a boolean: {other}")),
    }
}

/// `ExtraCodecs.POSITIVE_INT` / `NON_NEGATIVE_INT` / `intRange`：越界时整条失败。
///
/// `ExtraCodecs.POSITIVE_INT` / `NON_NEGATIVE_INT` / `intRange`: out of range fails the entry.
fn ranged(
    value: Option<&Value>,
    name: &str,
    default: Option<i32>,
    range: std::ops::RangeInclusive<i32>,
) -> Result<i32, String> {
    let number = match (value, default) {
        (None, Some(default)) => return Ok(default),
        _ => int(value, name)?,
    };
    if range.contains(&number) {
        Ok(number)
    } else if *range.start() == 1 && *range.end() == i32::MAX {
        Err(format!("{name}: Value must be positive: {number}"))
    } else if *range.start() == 0 && *range.end() == i32::MAX {
        Err(format!("{name}: Value must be non-negative: {number}"))
    } else {
        Err(format!(
            "{name}: Value {number} outside of range [{}:{}]",
            range.start(),
            range.end()
        ))
    }
}

fn type_name(json: &Value) -> Result<String, String> {
    identifier(json.get("type"), "type")
}

/// 官方 `TestEnvironmentDefinition.CODEC`（`RegistryFileCodec`）：字符串是注册名，对象是内联定义。
///
/// Vanilla `TestEnvironmentDefinition.CODEC` (`RegistryFileCodec`): a string names a registered
/// definition, an object is inline.
fn environment_ref(
    value: &Value,
    name: &str,
    known: Known<'_>,
) -> Result<(EnvironmentRef, Tag), String> {
    match value {
        Value::String(text) => {
            let key = ident::parse(text)
                .ok_or_else(|| format!("{name}: Not a valid resource location: {text}"))?;
            Ok((EnvironmentRef::Named(key.clone()), Tag::String(key)))
        }
        Value::Object(_) => {
            let (environment, tag) = decode_environment(value, known)?;
            Ok((EnvironmentRef::Inline(Arc::new(environment)), tag))
        }
        other => Err(format!("{name}: Not a string or object: {other}")),
    }
}

/// 官方 `TestEnvironmentDefinition.DIRECT_CODEC`。`known` 是时钟和时间线引用能落到的键。
///
/// Vanilla `TestEnvironmentDefinition.DIRECT_CODEC`. `known` holds the keys clock and timeline
/// references may land on.
pub(crate) fn decode_environment(
    json: &Value,
    known: Known<'_>,
) -> Result<(Environment, Tag), String> {
    let kind = type_name(json)?;
    let mut out = vec![("type".to_owned(), Tag::String(kind.clone()))];
    let environment = match kind.as_str() {
        "minecraft:all_of" => {
            let list = json
                .get("definitions")
                .ok_or("No key definitions")?
                .as_array()
                .ok_or("definitions: Not a list")?;
            let mut definitions = Vec::with_capacity(list.len());
            let mut tags = Vec::with_capacity(list.len());
            for entry in list {
                let (reference, tag) = environment_ref(entry, "definitions", known)?;
                definitions.push(reference);
                tags.push(tag);
            }
            out.push(("definitions".to_owned(), Tag::List(tags)));
            Environment::AllOf(definitions)
        }
        "minecraft:clock_time" => {
            let clock = identifier(json.get("clock"), "clock")?;
            let time = ranged(json.get("time"), "time", None, 0..=i32::MAX)?;
            Known::bound(known.clocks, "minecraft:world_clock", &clock)?;
            out.push(("clock".to_owned(), Tag::String(clock.clone())));
            out.push(("time".to_owned(), Tag::Int(time)));
            Environment::ClockTime { clock, time }
        }
        "minecraft:difficulty" => {
            let name = json
                .get("difficulty")
                .and_then(Value::as_str)
                .ok_or("No key difficulty")?;
            let ordinal = ["peaceful", "easy", "normal", "hard"]
                .iter()
                .position(|candidate| *candidate == name)
                .ok_or_else(|| format!("difficulty: Unknown element name:{name}"))?;
            out.push(("difficulty".to_owned(), Tag::String(name.to_owned())));
            Environment::Difficulty(ordinal as u8)
        }
        "minecraft:function" => {
            let optional = |field: &str| {
                json.get(field)
                    .map(|value| identifier(Some(value), field))
                    .transpose()
            };
            let setup = optional("setup")?;
            let teardown = optional("teardown")?;
            for (field, value) in [("setup", &setup), ("teardown", &teardown)] {
                if let Some(value) = value {
                    out.push((field.to_owned(), Tag::String(value.clone())));
                }
            }
            Environment::Functions { setup, teardown }
        }
        "minecraft:game_rules" => {
            let rules = json
                .get("rules")
                .ok_or("No key rules")?
                .as_object()
                .ok_or("rules: Not a map")?;
            let mut values = Vec::with_capacity(rules.len());
            let mut tags = Vec::with_capacity(rules.len());
            for (name, value) in rules {
                let key =
                    ident::parse(name).ok_or_else(|| format!("rules: Unknown game rule {name}"))?;
                let rule = mc_bamboo_data::gamerules::find(&key)
                    .and_then(|index| mc_bamboo_data::gamerules::RULES.get(index))
                    .ok_or_else(|| format!("rules: Unknown game rule {key}"))?;
                let (value, tag) = match (rule.kind, value) {
                    (mc_bamboo_data::gamerules::GameRuleKind::Bool, Value::Bool(flag)) => {
                        (RuleValue::Bool(*flag), Tag::Byte(i8::from(*flag)))
                    }
                    (mc_bamboo_data::gamerules::GameRuleKind::Int, Value::Number(_)) => {
                        let number = int(Some(value), &key)?;
                        (RuleValue::Int(number), Tag::Int(number))
                    }
                    _ => return Err(format!("rules: {key}: Wrong value type: {value}")),
                };
                values.push((key.clone(), value));
                tags.push((key, tag));
            }
            out.push(("rules".to_owned(), Tag::Compound(tags)));
            Environment::GameRules(values)
        }
        "minecraft:timeline_attributes" => {
            let list = json
                .get("timelines")
                .ok_or("No key timelines")?
                .as_array()
                .ok_or("timelines: Not a list")?;
            let timelines = list
                .iter()
                .map(|value| identifier(Some(value), "timelines"))
                .collect::<Result<Vec<_>, _>>()?;
            for name in &timelines {
                Known::bound(known.timelines, "minecraft:timeline", name)?;
            }
            out.push((
                "timelines".to_owned(),
                Tag::List(timelines.iter().cloned().map(Tag::String).collect()),
            ));
            Environment::Timelines(timelines)
        }
        "minecraft:weather" => {
            let name = json
                .get("weather")
                .and_then(Value::as_str)
                .ok_or("No key weather")?;
            let weather = match name {
                "clear" => WeatherKind::Clear,
                "rain" => WeatherKind::Rain,
                "thunder" => WeatherKind::Thunder,
                _ => return Err(format!("weather: Unknown element name:{name}")),
            };
            out.push(("weather".to_owned(), Tag::String(name.to_owned())));
            Environment::Weather(weather)
        }
        other => return Err(format!("type: Unknown registry key: {other}")),
    };
    Ok((environment, ordered(Tag::Compound(out))))
}

/// 官方 `GameTestInstance.DIRECT_CODEC`：`type` 分派到 `function` 或 `block_based`，两者都平铺
/// `TestData.CODEC` 的字段。
///
/// Vanilla `GameTestInstance.DIRECT_CODEC`: `type` dispatches to `function` or `block_based`,
/// both inlining the fields of `TestData.CODEC`.
pub(crate) fn decode_instance(json: &Value, known: Known<'_>) -> Result<(Instance, Tag), String> {
    let kind_name = type_name(json)?;
    let mut out = vec![("type".to_owned(), Tag::String(kind_name.clone()))];
    let kind = match kind_name.as_str() {
        "minecraft:function" => {
            let function = identifier(json.get("function"), "function")?;
            out.push(("function".to_owned(), Tag::String(function.clone())));
            TestKind::Function(function)
        }
        "minecraft:block_based" => TestKind::BlockBased,
        other => return Err(format!("type: Unknown registry key: {other}")),
    };
    let (environment, environment_tag) = environment_ref(
        json.get("environment").ok_or("No key environment")?,
        "environment",
        known,
    )?;
    out.push(("environment".to_owned(), environment_tag));
    let dimension = match json.get("dimension") {
        None => "minecraft:overworld".to_owned(),
        value => identifier(value, "dimension")?,
    };
    if dimension != "minecraft:overworld" {
        out.push(("dimension".to_owned(), Tag::String(dimension.clone())));
    }
    let structure = identifier(json.get("structure"), "structure")?;
    out.push(("structure".to_owned(), Tag::String(structure.clone())));
    let max_ticks = ranged(json.get("max_ticks"), "max_ticks", None, 1..=i32::MAX)?;
    out.push(("max_ticks".to_owned(), Tag::Int(max_ticks)));
    let mut int_field = |name: &str, default: i32, range| -> Result<i32, String> {
        let value = ranged(json.get(name), name, Some(default), range)?;
        if value != default {
            out.push((name.to_owned(), Tag::Int(value)));
        }
        Ok(value)
    };
    let setup_ticks = int_field("setup_ticks", 0, 0..=i32::MAX)?;
    let max_attempts = int_field("max_attempts", 1, 1..=i32::MAX)?;
    let required_successes = int_field("required_successes", 1, 1..=i32::MAX)?;
    let padding = int_field("padding", 0, 0..=128)?;
    let mut bool_field = |name: &str, default: bool| -> Result<bool, String> {
        let value = boolean(json.get(name), name, default)?;
        if value != default {
            out.push((name.to_owned(), Tag::Byte(i8::from(value))));
        }
        Ok(value)
    };
    let required = bool_field("required", true)?;
    let manual_only = bool_field("manual_only", false)?;
    let sky_access = bool_field("sky_access", false)?;
    let rotation = match json.get("rotation") {
        None => 0,
        Some(value) => {
            let name = value
                .as_str()
                .ok_or_else(|| format!("rotation: Not a string: {value}"))?;
            ROTATIONS
                .iter()
                .position(|candidate| *candidate == name)
                .ok_or_else(|| format!("rotation: Unknown element name:{name}"))? as u8
        }
    };
    if rotation != 0 {
        out.push((
            "rotation".to_owned(),
            Tag::String(ROTATIONS[usize::from(rotation)].to_owned()),
        ));
    }
    let instance = Instance {
        kind,
        environment,
        dimension,
        structure,
        max_ticks,
        setup_ticks,
        required,
        rotation,
        manual_only,
        max_attempts,
        required_successes,
        sky_access,
        padding,
    };
    Ok((instance, ordered(Tag::Compound(out))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_core_tables_hold_the_default_environment_and_always_pass() {
        let core = Registry::core();
        assert_eq!(core.environments.len(), 1);
        assert_eq!(core.environments[0].0, "minecraft:default");
        assert_eq!(*core.environments[0].1, Environment::AllOf(Vec::new()));
        let pass = core.instance("minecraft:always_pass").unwrap();
        assert_eq!(
            pass.kind,
            TestKind::Function("minecraft:always_pass".into())
        );
        assert_eq!(pass.structure, "minecraft:empty");
        assert_eq!((pass.max_ticks, pass.setup_ticks), (1, 1));
        assert!(!pass.required);
        assert_eq!(pass.dimension, "minecraft:overworld");
        assert_eq!(
            core.environment(&pass.environment),
            Some(core.environments[0].1.clone())
        );
    }

    #[test]
    fn fields_follow_the_codec_ranges() {
        let base = |extra: &str| {
            serde_json::from_str::<Value>(&format!(
                r#"{{"type":"block_based","environment":"default","structure":"a","max_ticks":5{extra}}}"#
            ))
            .unwrap()
        };
        let (instance, _) = decode_instance(&base(""), Known::core()).unwrap();
        assert_eq!(instance.kind, TestKind::BlockBased);
        assert_eq!(
            instance.environment,
            EnvironmentRef::Named("minecraft:default".into())
        );
        assert_eq!(instance.structure, "minecraft:a");
        assert!(instance.required);
        assert!(decode_instance(&base(r#","padding":129"#), Known::core()).is_err());
        assert!(decode_instance(&base(r#","max_attempts":0"#), Known::core()).is_err());
        assert!(decode_instance(&base(r#","setup_ticks":-1"#), Known::core()).is_err());
        let (instance, _) = decode_instance(
            &base(r#","rotation":"180","sky_access":true"#),
            Known::core(),
        )
        .unwrap();
        assert_eq!(instance.rotation, 2);
        assert!(instance.sky_access);
        let clock = |name: &str| serde_json::json!({"type":"clock_time","clock":name,"time":6000});
        let lines =
            |name: &str| serde_json::json!({"type":"timeline_attributes","timelines":[name]});
        assert!(decode_environment(&clock("the_end"), Known::core()).is_ok());
        assert!(decode_environment(&lines("moon"), Known::core()).is_ok());
        assert_eq!(
            decode_environment(&clock("probe:noon"), Known::core()).unwrap_err(),
            "Unbound values in registry ResourceKey[minecraft:root / minecraft:world_clock]: [probe:noon]"
        );
        assert!(decode_environment(&lines("probe:tide"), Known::core()).is_err());
        let clocks = ["minecraft:overworld".to_owned(), "probe:noon".to_owned()];
        let timelines = ["probe:tide".to_owned()];
        let pack = Known {
            clocks: &clocks,
            timelines: &timelines,
        };
        assert!(decode_environment(&clock("probe:noon"), pack).is_ok());
        assert!(decode_environment(&lines("probe:tide"), pack).is_ok());
        // 测试里内联的环境也照同一份表核对。
        // An environment inlined in a test is checked against the same tables.
        let inline = |name: &str| serde_json::json!({"type":"block_based","environment":clock(name),"structure":"a","max_ticks":5});
        assert!(decode_instance(&inline("probe:noon"), pack).is_ok());
        assert!(decode_instance(&inline("probe:noon"), Known::core()).is_err());
        let zero = serde_json::json!({"type":"function","function":"x","environment":"default","structure":"a","max_ticks":0});
        assert!(decode_instance(&zero, Known::core()).is_err());
    }
}
