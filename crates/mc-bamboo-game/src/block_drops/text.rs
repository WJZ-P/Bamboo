//! 掉落结算时实体可能已经离表，仅用捕获的来源和本刻快照解析。
//! The source may have left the entity store. Use the captured source and tick snapshot.

use mc_bamboo_loot::EntityView;
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::components::text::checked_component;
use serde_json::{Value, json};

use crate::global::GlobalView;

pub(super) fn resolve(global: &GlobalView, source: &EntityView, lines: &[Value]) -> Vec<Value> {
    lines
        .iter()
        .map(|line| resolve_part(global, source, line, 0))
        .collect()
}

fn resolve_part(global: &GlobalView, source: &EntityView, line: &Value, depth: u32) -> Value {
    if depth > 64 {
        return Value::String(String::new());
    }
    let child = |part| resolve_part(global, source, part, depth + 1);
    if let Value::Array(parts) = line {
        return Value::Array(parts.iter().map(child).collect());
    }
    let Some(fields) = line.as_object() else {
        return line.clone();
    };
    let mut result = fields.clone();
    for key in ["extra", "with", "separator"] {
        if let Some(part) = fields.get(key) {
            result.insert(key.to_owned(), child(part));
        }
    }
    let content = if let Some(score) = fields.get("score") {
        let holder = match score["name"].as_str() {
            Some("*" | "@s") => source.scoreboard_name.as_deref(),
            Some(name) if !name.starts_with('@') => Some(name),
            _ => return line.clone(),
        };
        result.remove("score");
        holder
            .and_then(|name| {
                global
                    .scoreboard
                    .formatted_score(name, score["objective"].as_str()?)
            })
            .map(|component| mc_bamboo_loot::inline_to_json(component.tag(), None))
            .unwrap_or_else(|| json!(""))
    } else if line["selector"] == "@s" {
        result.remove("selector");
        if let Some(name) = source.components.get("minecraft:custom_name") {
            name.clone()
        } else if source.player.is_some() {
            json!(source.scoreboard_name.as_deref().unwrap_or_default())
        } else if let Some(Tag::Compound(tag)) = &source.nbt
            && let Some((_, name)) = tag.iter().find(|(key, _)| key == "CustomName")
        {
            mc_bamboo_loot::inline_to_json(name, None)
        } else {
            let Some(name) = mc_bamboo_loot::entity_type_name(source.entity_type) else {
                return line.clone();
            };
            json!({"translate":format!("entity.{}",name.replace(':',"."))})
        }
    } else if line["nbt"].is_string() {
        let Tag::Compound(entries) = mc_bamboo_loot::json_to_tag(line) else {
            return line.clone();
        };
        let stored;
        let root = if line["entity"] == "@s" {
            source.nbt.as_ref()
        } else if let Some(name) = line["storage"].as_str() {
            stored = global.command_storage.get(name);
            Some(&stored)
        } else {
            return line.clone();
        };
        let mut parts = Vec::new();
        for component in crate::command::text::nbt_parts(
            &entries,
            root.map_or(&[][..], std::slice::from_ref),
            checked_component,
        ) {
            if !parts.is_empty() {
                parts.push(
                    result
                        .get("separator")
                        .cloned()
                        .unwrap_or_else(|| json!(", ")),
                );
            }
            parts.push(mc_bamboo_loot::inline_to_json(component.tag(), None));
        }
        for key in [
            "nbt",
            "entity",
            "storage",
            "interpret",
            "separator",
            "plain",
        ] {
            result.remove(key);
        }
        parts.extend(
            result
                .remove("extra")
                .and_then(|v| v.as_array().cloned())
                .unwrap_or_default(),
        );
        if !parts.is_empty() {
            result.insert("extra".to_owned(), Value::Array(parts));
        }
        json!("")
    } else {
        return Value::Object(result);
    };
    result.remove("type");
    if result.is_empty() {
        return content;
    }
    if let Value::Object(mut values) = content {
        values.extend(result);
        Value::Object(values)
    } else {
        result.insert("text".to_owned(), content);
        Value::Object(result)
    }
}
