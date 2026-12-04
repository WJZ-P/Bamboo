//! 战利品槽位来源：读取已捕获的实体装备，不访问或修改世界。
//!
//! Loot slot sources read captured entity equipment without accessing or mutating the world.

use serde_json::Value;

use crate::context::{EntityTarget, EquipmentSlot, LootContext};
use crate::json::{array, object, opt_string, required, string, type_name};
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
    match type_name(map, "slot source")? {
        "minecraft:empty" => Ok(Vec::new()),
        "minecraft:group" => group(
            array(required(map, "terms", "slot source")?, "slot source terms")?,
            context,
            depth,
        ),
        "minecraft:slot_range" => {
            let Some(target) =
                opt_string(map, "source", "slot range source")?.and_then(EntityTarget::from_name)
            else {
                return Err(LootError::Unsupported(
                    "slot range source needs an inventory view".to_owned(),
                ));
            };
            let slots = string(required(map, "slots", "slot range")?, "slots")?;
            let slots = equipment_range(slots).ok_or_else(|| {
                LootError::Unsupported(format!("slot range {slots} needs an inventory view"))
            })?;
            let Some(entity) = target.get(context.params).filter(|entity| entity.is_living) else {
                return Ok(Vec::new());
            };
            Ok(slots
                .iter()
                .map(|slot| {
                    entity
                        .equipment(*slot)
                        .cloned()
                        .unwrap_or_else(LootStack::empty)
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

fn equipment_range(name: &str) -> Option<&'static [EquipmentSlot]> {
    use EquipmentSlot::{Body, Chest, Feet, Head, Legs, Mainhand, Offhand, Saddle};
    Some(match name {
        "weapon" | "weapon.mainhand" => &[Mainhand],
        "weapon.offhand" => &[Offhand],
        "weapon.*" => &[Mainhand, Offhand],
        "armor.head" => &[Head],
        "armor.chest" => &[Chest],
        "armor.legs" => &[Legs],
        "armor.feet" => &[Feet],
        "armor.body" => &[Body],
        "armor.*" => &[Head, Chest, Legs, Feet, Body],
        "saddle" => &[Saddle],
        _ => return None,
    })
}
