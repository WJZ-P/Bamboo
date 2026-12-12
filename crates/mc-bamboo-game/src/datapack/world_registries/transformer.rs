//! 物品使用时的方块转换。与附魔共用方块状态和谓词的网络编码。
//! Item-use transformations share the block state and predicate codecs with enchantments.

use std::{collections::HashMap, sync::Arc};

use super::{
    enchantment::{block_predicate, decoded_state},
    int, string, top_level_order,
    variants::{identifier, object, sound},
};
use mc_bamboo_core::Direction;
use mc_bamboo_data::{
    block_id_by_name,
    enchantment::HolderSet,
    registries::fluid,
    transformer::{Predicate, Provider, StateTest, Transform},
    variant::SoundRef,
};
use mc_bamboo_nbt::Tag;
use serde_json::Value;

type R<T> = Result<T, String>;

fn holder_set(tag: &Tag, id: impl Fn(&str) -> Option<i32>) -> R<HolderSet> {
    if let Tag::String(key) = tag
        && let Some(name) = key.strip_prefix('#')
    {
        return Ok(HolderSet::Tag(name.into()));
    }
    let tags = match tag {
        Tag::List(tags) => tags,
        _ => std::slice::from_ref(tag),
    };
    tags.iter()
        .map(|tag| match tag {
            Tag::String(key) => id(key).ok_or_else(|| format!("Unknown holder {key}")),
            _ => Err("Invalid holder".into()),
        })
        .collect::<R<Vec<_>>>()
        .map(HolderSet::Ids)
}

// 在规整后的网络表示上建谓词，单个条目、列表和标签只需规整一次。
// Build the predicate from the normalized tag so singleton, list and tag forms normalize once.
fn predicate(tag: &Tag) -> R<Predicate> {
    let Tag::Compound(fields) = tag else {
        return Err("Expected block predicate".into());
    };
    let get = |name| {
        fields
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, tag)| tag)
    };
    let required = |name| get(name).ok_or_else(|| format!("No key {name}"));
    let Tag::String(kind) = required("type")? else {
        return Err("Expected predicate type".into());
    };
    let offset = match get("offset") {
        Some(Tag::IntArray(values)) if values.iter().all(|v| v.unsigned_abs() <= 16) => values
            .as_slice()
            .try_into()
            .map_err(|_| "Expected three coordinates")?,
        None => [0; 3],
        _ => return Err("Invalid block predicate offset".into()),
    };
    let test = match kind.as_str() {
        "minecraft:true" => return Ok(Predicate::All(Vec::new())),
        "minecraft:all_of" | "minecraft:any_of" => {
            let Tag::List(values) = required("predicates")? else {
                return Err("Expected predicates".into());
            };
            let parts = values.iter().map(predicate).collect::<R<_>>()?;
            return Ok(if kind == "minecraft:all_of" {
                Predicate::All(parts)
            } else {
                Predicate::Any(parts)
            });
        }
        "minecraft:not" => return Ok(Predicate::Not(Box::new(predicate(required("predicate")?)?))),
        "minecraft:matching_block_tag" => {
            let Tag::String(key) = required("tag")? else {
                return Err("Expected block tag".into());
            };
            StateTest::Blocks(HolderSet::Tag(key.clone()))
        }
        "minecraft:matching_blocks" => {
            StateTest::Blocks(holder_set(required("blocks")?, block_id_by_name)?)
        }
        "minecraft:matching_fluids" => StateTest::Fluids(holder_set(required("fluids")?, |key| {
            fluid::NAMES
                .iter()
                .position(|name| *name == key)
                .map(|index| index as i32)
        })?),
        "minecraft:solid" => StateTest::Solid,
        "minecraft:replaceable" => StateTest::Replaceable,
        "minecraft:unobstructed" => StateTest::Unobstructed,
        "minecraft:inside_world_bounds" => StateTest::InsideWorldBounds,
        _ => return Err(format!("Unsupported block predicate {kind}")),
    };
    Ok(Predicate::At(offset, test))
}

// 加权列表用 BlockState.CODEC，默认状态总写成键。裸提供器用 FULL_CODEC。
// Weighted entries use BlockState.CODEC, which emits a key for defaults. Bare providers use FULL_CODEC.
pub(super) fn compact_state(value: &Value) -> R<(u32, Tag)> {
    if value.is_string() {
        let key = identifier(Some(value), "data")?;
        let block =
            mc_bamboo_data::block_by_name(&key).ok_or_else(|| format!("Unknown block {key}"))?;
        return Ok((block.default_state, Tag::String(key)));
    }
    let (state, tag) = decoded_state(value)?;
    let block = mc_bamboo_blocks::BlockState(state).block();
    if block.default_state == state {
        Ok((state, Tag::String(block.name.to_owned())))
    } else {
        Ok((state, tag))
    }
}

pub(super) type Holders = HashMap<String, Arc<Provider>>;

#[cfg(test)]
pub(super) fn provider(value: &Value) -> R<(Provider, Tag)> {
    direct(value, &Holders::new())
}

fn holder(value: &Value, holders: &Holders) -> R<(Provider, Tag)> {
    if value.is_string() {
        let key = identifier(Some(value), "block_state_provider")?;
        let source = holders
            .get(&key)
            .ok_or_else(|| format!("Unknown block_state_provider {key}"))?;
        return Ok((Provider::Named(source.clone()), Tag::String(key)));
    }
    direct(value, holders)
}

pub(super) fn direct(value: &Value, holders: &Holders) -> R<(Provider, Tag)> {
    let fields = object(value, "block_state_provider")?;
    let required = |key: &str| fields.get(key).ok_or_else(|| format!("No key {key}"));
    if !fields.contains_key("type") {
        return decoded_state(value).map(|(id, tag)| (Provider::Simple(id), tag));
    }
    let name = identifier(fields.get("type"), "type")?;
    let mut out = Vec::new();
    let result = match name.as_str() {
        "minecraft:simple" => {
            return decoded_state(required("state")?).map(|(id, tag)| (Provider::Simple(id), tag));
        }
        "minecraft:noise" | "minecraft:dual_noise" | "minecraft:noise_threshold" => {
            return super::state_providers::noise(value, name);
        }
        "minecraft:rotated" => {
            let (source, tag) = holder(required("state")?, holders)?;
            out.push(("state".into(), tag));
            let direction = if let Some(value) = fields.get("direction") {
                let name = string(Some(value), "direction")?;
                let direction = Direction::ALL
                    .into_iter()
                    .find(|d| d.name() == name)
                    .ok_or_else(|| format!("Unknown direction {name}"))?;
                out.push(("direction".into(), Tag::String(name.into())));
                Some(direction)
            } else {
                None
            };
            Provider::Rotated(Box::new(source), direction)
        }
        "minecraft:randomized_int" => {
            let (source, tag) = holder(required("source")?, holders)?;
            let property = string(fields.get("property"), "property")?;
            let values = required("values")?;
            let uniform = values.is_object();
            let (min, max, values) = if uniform {
                let kind = identifier(values.get("type"), "type")?;
                if kind != "minecraft:uniform" {
                    return Err(format!("Unsupported integer provider {kind}"));
                }
                let min = int(values.get("min_inclusive"), "min_inclusive")?;
                let max = int(values.get("max_inclusive"), "max_inclusive")?;
                if max < min || i64::from(max) - i64::from(min) >= i64::from(i32::MAX) {
                    return Err("Invalid integer provider range".into());
                }
                (
                    min,
                    max,
                    top_level_order(vec![
                        ("min_inclusive".into(), Tag::Int(min)),
                        ("max_inclusive".into(), Tag::Int(max)),
                        ("type".into(), Tag::String(kind)),
                    ]),
                )
            } else {
                let constant = int(Some(values), "values")?;
                (constant, constant, Tag::Int(constant))
            };
            out.extend([
                ("source".into(), tag),
                ("property".into(), Tag::String(property.into())),
                ("values".into(), values),
            ]);
            Provider::RandomizedInt {
                source: Box::new(source),
                property: property.into(),
                min,
                max,
                uniform,
            }
        }
        "minecraft:copy_properties" => {
            let (source, tag) = holder(required("source")?, holders)?;
            out.push(("source".into(), tag));
            Provider::CopyProperties(Box::new(source))
        }
        "minecraft:rule_based" => {
            let mut fallback = None;
            if let Some(value) = fields.get("fallback") {
                let (source, tag) = holder(value, holders)?;
                fallback = Some(Box::new(source));
                out.push(("fallback".into(), tag));
            }
            let mut rules = Vec::new();
            let mut tags = Vec::new();
            for rule in required("rules")?.as_array().ok_or("Expected rules")? {
                let condition = block_predicate(rule.get("if_true").ok_or("No key if_true")?)?;
                let (then, tag) = holder(rule.get("then").ok_or("No key then")?, holders)?;
                rules.push((predicate(&condition)?, then));
                tags.push(top_level_order(vec![
                    ("if_true".into(), condition),
                    ("then".into(), tag),
                ]));
            }
            out.push(("rules".into(), Tag::List(tags)));
            Provider::RuleBased { rules, fallback }
        }
        "minecraft:weighted" => {
            let mut entries = Vec::new();
            let mut tags = Vec::new();
            let mut total = 0i32;
            for entry in required("entries")?.as_array().ok_or("Expected entries")? {
                let (state, tag) = compact_state(entry.get("data").ok_or("No key data")?)?;
                let weight = int(entry.get("weight"), "weight")?;
                if weight < 0 {
                    return Err("Negative weight".into());
                }
                total = total.checked_add(weight).ok_or("Total weight too large")?;
                entries.push((weight, state));
                tags.push(top_level_order(vec![
                    ("data".into(), tag),
                    ("weight".into(), Tag::Int(weight)),
                ]));
            }
            if total == 0 {
                return Err("Empty weighted provider".into());
            }
            out.push(("entries".into(), Tag::List(tags)));
            Provider::Weighted { entries, total }
        }
        "minecraft:random_block" => {
            let tag = super::enchantment::block_set(required("blocks")?)?;
            let blocks = holder_set(&tag, block_id_by_name)?;
            out.push(("blocks".into(), tag));
            Provider::RandomBlock(blocks)
        }
        _ => return Err(format!("Unsupported block state provider {name}")),
    };
    out.push(("type".into(), Tag::String(name)));
    Ok((result, top_level_order(out)))
}

fn transform(value: &Value, holders: &Holders) -> R<(Transform, Tag)> {
    let fields = object(value, "block_transformer")?;
    let (provider, tag) = holder(
        fields
            .get("block_state_provider")
            .ok_or("No key block_state_provider")?,
        holders,
    )?;
    let mut out = vec![("block_state_provider".to_owned(), tag)];
    let mut effect = None;
    if let Some(value) = fields.get("sound") {
        let (sound, tag) = sound(Some(value), "sound")?;
        if sound != SoundRef::Registered("minecraft:intentionally_empty") {
            out.push(("sound".into(), tag));
            effect = Some(sound);
        }
    }
    let mut faces = 0u8;
    if let Some(values) = fields.get("disallowed_faces") {
        let mut tags = Vec::new();
        for value in values.as_array().ok_or("Expected disallowed_faces list")? {
            let name = string(Some(value), "face")?;
            let face = Direction::ALL
                .into_iter()
                .find(|f| f.name() == name)
                .ok_or_else(|| format!("Unknown face {name}"))?;
            faces |= 1 << face.id();
            tags.push(Tag::String(name.into()));
        }
        if !tags.is_empty() {
            out.push(("disallowed_faces".into(), Tag::List(tags)));
        }
    }
    let loot = fields
        .get("loot")
        .map(|v| identifier(Some(v), "loot"))
        .transpose()?;
    if let Some(key) = &loot {
        out.push(("loot".into(), Tag::String(key.clone())));
    }
    let damage = fields
        .get("item_damage_per_use")
        .map(|v| int(Some(v), "item_damage_per_use"))
        .transpose()?
        .unwrap_or(0);
    if damage < 0 {
        return Err("Negative item_damage_per_use".into());
    }
    if damage > 0 {
        out.push(("item_damage_per_use".into(), Tag::Int(damage)));
    }
    let mut choice = |key: &str, choices: &[&str]| -> R<usize> {
        let Some(value) = fields.get(key) else {
            return Ok(0);
        };
        let name = string(Some(value), key)?;
        let index = choices
            .iter()
            .position(|&entry| entry == name)
            .ok_or_else(|| format!("Unknown {key}: {name}"))?;
        if index != 0 {
            out.push((key.into(), Tag::String(name.into())));
        }
        Ok(index)
    };
    let particle =
        [0, 3005, 3003, 3004][choice("particle", &["none", "scrape", "wax_on", "wax_off"])?];
    let clicked_face = choice("drop_strategy", &["from_middle", "clicked_face"])? != 0;
    let copper_chest = choice("transform_type", &["single_block", "copper_chest"])? != 0;
    let mut flag = |key: &str| -> R<bool> {
        let Some(value) = fields.get(key) else {
            return Ok(true);
        };
        let enabled = value
            .as_bool()
            .ok_or_else(|| format!("Expected boolean {key}"))?;
        if !enabled {
            out.push((key.into(), Tag::Byte(0)));
        }
        Ok(enabled)
    };
    let rule = Transform {
        provider,
        disallowed_faces: faces,
        sound: effect,
        particle,
        loot,
        clicked_face,
        update_from_neighbors: flag("update_from_neighbors")?,
        copper_chest,
        consume_on_use: flag("consume_on_use")?,
        item_damage_per_use: damage,
    };
    Ok((rule, top_level_order(out)))
}

pub(super) fn decode(value: &Value, holders: &Holders) -> R<(Vec<Transform>, Tag)> {
    let entries = value.as_array().ok_or("Expected block transformer list")?;
    if !(1..=200).contains(&entries.len()) {
        return Err("Expected 1..200 block transforms".into());
    }
    let (rules, tags) = entries
        .iter()
        .map(|v| transform(v, holders))
        .collect::<R<Vec<_>>>()?
        .into_iter()
        .unzip();
    Ok((rules, Tag::List(tags)))
}
