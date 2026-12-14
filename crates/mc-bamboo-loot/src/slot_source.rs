//! 战利品槽位来源：读取已捕获的实体和方块实体槽位，不访问或修改世界。
//!
//! Loot slot sources read captured entity and block entity slots without accessing or mutating the world.

use mc_bamboo_data::registries::data_component_type as kinds;
use mc_bamboo_protocol::components::ComponentValue;
use serde_json::Value;

use crate::context::{EntityTarget, EquipmentSlot, LootContext};
use crate::json::{object, opt_string, required, string, type_name};
use crate::{LootError, LootStack, Result};

pub(crate) fn items(source: &str, context: &LootContext<'_, '_, '_>) -> Result<Vec<LootStack>> {
    if let Some(items) = context
        .params
        .level
        .and_then(|level| level.slot_items(source))
    {
        return Ok(items);
    }
    let value = serde_json::from_str(source)
        .map_err(|error| LootError::Invalid(format!("invalid slot source: {error}")))?;
    read(&value, context, 0)
}

fn read(value: &Value, context: &LootContext<'_, '_, '_>, depth: u32) -> Result<Vec<LootStack>> {
    if depth > crate::entry::MAX_DEPTH {
        return Err(LootError::Invalid(
            "slot source nests too deeply".to_owned(),
        ));
    }
    if let Some(terms) = value.as_array() {
        return group(terms, context, depth);
    }
    if let Some(name) = value.as_str() {
        // 按名字引用的来源：这次求值所属那一代的 `slot_source` 注册表。
        // A source referred to by name: the `slot_source` registry of the generation this
        // evaluation belongs to.
        let name = crate::entity_parts::namespaced(name);
        let source = context.data().slot_source(&name).ok_or_else(|| {
            LootError::Unsupported(format!("unresolved named slot source {name}"))
        })?;
        return read(&source, context, depth + 1);
    }
    let map = object(value, "slot source")?;
    let inner = || {
        read(
            required(map, "slot_source", "slot source")?,
            context,
            depth + 1,
        )
    };
    match crate::entity_parts::namespaced(type_name(map, "slot source")?).as_str() {
        "minecraft:empty" => Ok(Vec::new()),
        "minecraft:group" => {
            let terms = required(map, "terms", "slot source")?;
            if let Some(tag) = terms.as_str().and_then(|name| name.strip_prefix('#')) {
                let name = crate::entity_parts::namespaced(tag);
                let names = context
                    .data()
                    .slot_source_tag(&name)
                    .ok_or_else(|| LootError::Invalid(format!("unknown slot source tag {name}")))?;
                let mut items = Vec::new();
                for name in names {
                    items.extend(read(&Value::String(name.clone()), context, depth + 1)?);
                }
                Ok(items)
            } else {
                read(terms, context, depth + 1)
            }
        }
        "minecraft:filtered" => {
            let filter = crate::predicate::ItemPredicate::parse(
                required(map, "item_filter", "filtered slot source")?,
                "item_filter",
            )?;
            let mut result = Vec::new();
            for item in inner()? {
                if filter.matches(&item)? {
                    result.push(item);
                }
            }
            Ok(result)
        }
        "minecraft:limit_slots" => {
            let limit = required(map, "limit", "limit_slots")?
                .as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .ok_or_else(|| LootError::Invalid("invalid slot limit".into()))?;
            let mut items = inner()?;
            items.truncate(limit);
            Ok(items)
        }
        "minecraft:contents" => {
            let name = string(required(map, "component", "contents")?, "component")?;
            let kind = crate::item_parts::component_kind(name)
                .ok_or_else(|| LootError::Invalid(format!("unknown component {name}")))?;
            let mut result = Vec::new();
            for stack in inner()? {
                if let Some(component) = stack.resolve_component(kind) {
                    result.extend(items_in(&component)?);
                }
            }
            Ok(result)
        }
        "minecraft:slot_range" => {
            let source = opt_string(map, "source", "slot range source")?.unwrap_or("container");
            let name = string(required(map, "slots", "slot range")?, "slots")?;
            let slots = mc_bamboo_data::slot_ranges::slots_of(name)
                .ok_or_else(|| LootError::Invalid(format!("unknown slot range {name}")))?;
            if source == "block_entity" {
                let Some(value) = context
                    .params
                    .block_entity
                    .as_ref()
                    .and_then(|view| view.components.get("minecraft:container"))
                else {
                    return Ok(Vec::new());
                };
                let Some(contents) = crate::item_parts::decode(kinds::CONTAINER, value) else {
                    return Ok(Vec::new());
                };
                let items = items_in(&contents)?;
                return Ok(slots
                    .iter()
                    .filter_map(|&id| items.get(id as usize).cloned())
                    .collect());
            }
            if source == "container" {
                return Ok(context.params.container_slots.as_ref().map_or_else(
                    Vec::new,
                    |items| {
                        slots
                            .iter()
                            .filter_map(|&id| items.get(id as usize).cloned())
                            .collect()
                    },
                ));
            }
            let Some(entity) =
                EntityTarget::from_name(source).and_then(|source| source.get(context.params))
            else {
                if context.params.level.is_none() {
                    return Err(LootError::Unsupported(format!(
                        "no inventory view for {source}"
                    )));
                }
                return Ok(Vec::new());
            };
            Ok(slots
                .iter()
                .filter_map(|&slot| {
                    if let Some(stack) = entity.slots.get(&slot) {
                        return Some(stack.clone());
                    }
                    if !entity.is_living {
                        return None;
                    }
                    let slot = equipment_slot(slot)?;
                    Some(
                        entity
                            .equipment(slot)
                            .cloned()
                            .unwrap_or_else(LootStack::empty),
                    )
                })
                .collect())
        }
        kind => Err(LootError::Unsupported(format!(
            "slot source {kind} needs a slot view"
        ))),
    }
}

/// 加载时的解码检查，对应官方 `SlotSources.DIRECT_CODEC`：带 `type` 的对象，或者内联的
/// 一组（数组）。按名字引用别的来源的地方记进引用表。求值还不支持的类型不算解码失败。
///
/// The decoding check at load time, after official `SlotSources.DIRECT_CODEC`: an object
/// with a `type`, or an inline group (an array). References to other sources by name are
/// recorded. A type evaluation does not support yet is not a decoding failure.
pub(crate) fn check(value: &Value) -> Result<()> {
    check_direct(value, 0)
}

/// 官方 `SlotSources.CODEC`：名字，或者内联的来源。
///
/// Official `SlotSources.CODEC`: a name or an inline source.
pub(crate) fn check_holder(value: &Value) -> Result<()> {
    check_holder_at(value, 0)
}

fn check_holder_at(value: &Value, depth: u32) -> Result<()> {
    match value.as_str() {
        Some(name) => {
            if name.starts_with('#') {
                return Err(LootError::Invalid(format!(
                    "slot source {name} must be one element, not a tag"
                )));
            }
            let name = crate::entity_parts::namespaced(name);
            crate::data::record(crate::data::Kind::SlotSource, &name);
            Ok(())
        }
        None => check_direct(value, depth),
    }
}

fn check_direct(value: &Value, depth: u32) -> Result<()> {
    if depth > crate::entry::MAX_DEPTH {
        return Err(LootError::Invalid(
            "slot source nests too deeply".to_owned(),
        ));
    }
    if let Some(terms) = value.as_array() {
        return terms
            .iter()
            .try_for_each(|term| check_holder_at(term, depth + 1));
    }
    let map = object(value, "slot source")?;
    let kind = type_name(map, "slot source")?;
    let inner = |what: &str| check_holder_at(required(map, "slot_source", what)?, depth + 1);
    match crate::entity_parts::namespaced(kind).as_str() {
        "minecraft:empty" => Ok(()),
        "minecraft:group" => {
            // `RegistryCodecs.holderSet`：一个名字、`#标签`，或者名字和内联来源的列表。
            // `RegistryCodecs.holderSet`: one name, a `#tag`, or a list of names and inline
            // sources.
            let terms = required(map, "terms", "slot source")?;
            match terms {
                Value::String(name) if name.starts_with('#') => Ok(()),
                Value::Array(terms) => terms
                    .iter()
                    .try_for_each(|term| check_holder_at(term, depth + 1)),
                other => check_holder_at(other, depth + 1),
            }
        }
        "minecraft:slot_range" => {
            if let Some(source) = opt_string(map, "source", "slot range source")?
                && EntityTarget::from_name(source).is_none()
                && !matches!(source, "block_entity" | "container")
            {
                return Err(LootError::Invalid(format!(
                    "unknown slot range source {source}"
                )));
            }
            let slots = string(required(map, "slots", "slot range")?, "slots")?;
            if mc_bamboo_data::slot_ranges::slots_of(slots).is_none() {
                return Err(LootError::Invalid(format!("unknown slot range {slots}")));
            }
            Ok(())
        }
        "minecraft:filtered" => {
            crate::predicate::ItemPredicate::parse(
                required(map, "item_filter", "filtered slot source")?,
                "item_filter",
            )?;
            inner("filtered slot source")
        }
        "minecraft:limit_slots" => {
            let limit = required(map, "limit", "limit_slots")?;
            if limit.as_i64().is_none_or(|limit| limit < 1) {
                return Err(LootError::Invalid(format!(
                    "limit_slots limit must be a positive int, got {limit}"
                )));
            }
            inner("limit_slots")
        }
        "minecraft:contents" => {
            string(required(map, "component", "contents")?, "component")?;
            inner("contents")
        }
        kind => Err(LootError::Invalid(format!("unknown slot source {kind}"))),
    }
}

fn group(terms: &[Value], context: &LootContext<'_, '_, '_>, depth: u32) -> Result<Vec<LootStack>> {
    let mut items = Vec::new();
    for term in terms {
        items.extend(read(term, context, depth + 1)?);
    }
    Ok(items)
}

fn items_in(component: &ComponentValue) -> Result<Vec<LootStack>> {
    match component {
        ComponentValue::Container(items) => items
            .iter()
            .map(|slot| match slot {
                Some(template) => LootStack::from_template(template),
                None => Ok(LootStack::empty()),
            })
            .collect(),
        ComponentValue::BundleContents(items) | ComponentValue::ChargedProjectiles(items) => {
            items.iter().map(LootStack::from_template).collect()
        }
        _ => Err(LootError::Invalid("expected a container component".into())),
    }
}

fn equipment_slot(id: i32) -> Option<EquipmentSlot> {
    use EquipmentSlot::{Body, Chest, Feet, Head, Legs, Mainhand, Offhand, Saddle};
    Some(match id {
        98 => Mainhand,
        99 => Offhand,
        100 => Feet,
        101 => Legs,
        102 => Chest,
        103 => Head,
        105 => Body,
        106 => Saddle,
        _ => return None,
    })
}
