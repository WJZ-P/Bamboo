//! 掉落结算时实体可能已经离表，仅用捕获的来源和本刻快照解析。
//! The source may have left the entity store. Use the captured source and tick snapshot.

use mc_bamboo_loot::EntityView;
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::{components::text::checked_component, text::Component};
use serde_json::{Value, json};

use crate::global::GlobalView;

pub(super) fn resolve(
    level: &super::ChunkLevel<'_>,
    global: &GlobalView,
    source: &EntityView,
    lines: &[Value],
) -> Vec<Value> {
    let count = std::cell::Cell::new(0);
    lines
        .iter()
        .map(|line| resolve_part(level, global, source, line, 0, &count))
        .collect()
}

fn resolve_part(
    level: &super::ChunkLevel<'_>,
    global: &GlobalView,
    source: &EntityView,
    line: &Value,
    depth: u32,
    count: &std::cell::Cell<u32>,
) -> Value {
    if depth > 64 {
        return Value::String(String::new());
    }
    let child = |part: &Value| resolve_part(level, global, source, part, depth + 1, count);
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
        let selected;
        let holder = match score["name"].as_str() {
            Some("*" | "@s") => source.scoreboard_name.as_deref(),
            Some(name) if !name.starts_with('@') => Some(name),
            Some(pattern) => {
                let Some(targets) = level.text_targets(source, pattern) else {
                    return line.clone();
                };
                match targets.as_slice() {
                    [target] => {
                        selected = level.text_holder(*target);
                        selected.as_deref()
                    }
                    [] => Some(pattern),
                    _ => return line.clone(),
                }
            }
            None => return line.clone(),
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
        let Some(name) = source_name(level, global, source) else {
            return line.clone();
        };
        mc_bamboo_loot::inline_to_json(name.tag(), None)
    } else if let Some(pattern) = line["selector"].as_str() {
        let Some(targets) = level.text_targets(source, pattern) else {
            return line.clone();
        };
        result.remove("selector");
        let separator = result
            .remove("separator")
            .unwrap_or_else(|| json!({"text":", ","color":"gray"}));
        let mut names = targets
            .into_iter()
            .filter_map(|target| level.text_name(target))
            .map(|name| mc_bamboo_loot::inline_to_json(name.tag(), None));
        match names.next() {
            None => json!(""),
            Some(first) => {
                let mut extra = Vec::new();
                for name in names {
                    extra.push(separator.clone());
                    extra.push(name);
                }
                if extra.is_empty() {
                    first
                } else {
                    extra.insert(0, first);
                    extra.extend(
                        result
                            .remove("extra")
                            .and_then(|v| v.as_array().cloned())
                            .unwrap_or_default(),
                    );
                    result.insert("extra".into(), Value::Array(extra));
                    json!("")
                }
            }
        }
    } else if line["nbt"].is_string() {
        if count.get() > 65_536 {
            return json!("");
        }
        count.set(count.get() + 1);
        let Tag::Compound(entries) = mc_bamboo_loot::json_to_tag(line) else {
            return line.clone();
        };
        let stored;
        let roots: &[Tag] = if line["entity"] == "@s" {
            source.nbt.as_slice()
        } else if let Some(pattern) = line["entity"].as_str() {
            let Some(targets) = level.text_targets(source, pattern) else {
                return line.clone();
            };
            stored = targets
                .into_iter()
                .filter_map(|target| level.text_tag(target))
                .collect::<Vec<_>>();
            &stored
        } else if let Some(name) = line["storage"].as_str() {
            stored = vec![global.command_storage.get(name)];
            &stored
        } else {
            return line.clone();
        };
        let mut parts = Vec::new();
        for component in crate::command::text::nbt_parts(&entries, roots, |tag| {
            let resolved = child(&mc_bamboo_loot::inline_to_json(tag, None));
            checked_component(&mc_bamboo_loot::json_to_tag(&resolved))
        }) {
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
        // NbtContents 用第一项作根，分隔符和后续各项追加为子项。
        // NbtContents appends separators and later matches to the first match.
        let mut parts = parts.into_iter();
        let mut first = parts.next().unwrap_or_else(|| json!(""));
        let tail = parts.chain(
            result
                .remove("extra")
                .and_then(|v| v.as_array().cloned())
                .unwrap_or_default(),
        );
        for part in tail {
            if let Value::String(text) = first {
                first = json!({"text":text});
            }
            if let Some(object) = first.as_object_mut()
                && let Some(extra) = object
                    .entry("extra")
                    .or_insert_with(|| json!([]))
                    .as_array_mut()
            {
                extra.push(part);
            }
        }
        first
    } else {
        return Value::Object(result);
    };
    result.remove("type");
    if result.is_empty() {
        return content;
    }
    if let Value::Object(mut values) = content {
        // 自己的子项接在名字的后面（队伍的前后缀也是子项）。
        // Its own siblings follow the name's (a team's prefix and suffix are siblings too).
        if let (Some(Value::Array(own)), Some(Value::Array(extra))) =
            (values.get_mut("extra"), result.get_mut("extra"))
        {
            own.append(extra);
            result.remove("extra");
        }
        values.extend(result);
        Value::Object(values)
    } else {
        result.insert("text".to_owned(), content);
        Value::Object(result)
    }
}

/// 来源的 `Entity.getDisplayName()`：种类不认识时是 `None`。
/// The source's `Entity.getDisplayName()`; `None` for an unknown type.
fn source_name(
    level: &super::ChunkLevel<'_>,
    global: &GlobalView,
    source: &EntityView,
) -> Option<Component> {
    let board = &global.scoreboard;
    let holder = source.scoreboard_name.as_deref().unwrap_or_default();
    if source.player.is_some() {
        let player = level
            .players
            .and_then(|players| players.values().find(|player| player.name == holder));
        return Some(match player {
            Some(player) => {
                crate::player_death::player_display_name(board, holder, *player.uuid.as_bytes())
            }
            None => board.format_player_name(holder),
        });
    }
    let kind = mc_bamboo_loot::entity_type_name(source.entity_type)?;
    let custom = match (source.components.get("minecraft:custom_name"), &source.nbt) {
        (Some(name), _) => Some(mc_bamboo_loot::json_to_tag(name)),
        (None, Some(Tag::Compound(tag))) => tag
            .iter()
            .find(|(key, _)| key == "CustomName")
            .map(|(_, name)| name.clone()),
        _ => None,
    };
    let uuid = uuid::Uuid::parse_str(holder).unwrap_or_default();
    Some(crate::vehicle_display_name::mob(
        board,
        *uuid.as_bytes(),
        kind,
        custom.as_ref(),
    ))
}
