//! 数据包相关的服务端补全：函数名 / 函数标签名、计划事件 id、启用 / 未启用包 id。
//! 官方把这些参数节点标成 `minecraft:ask_server`，候选由服务端在收到补全请求时产生。
//!
//! Server-side suggestions for data packs: function names / function tag names,
//! scheduled-event ids, and selected / unselected pack ids. The official tree marks
//! these argument nodes `minecraft:ask_server`, and the server produces the candidates
//! when a suggestion request arrives.

use std::cell::RefCell;

use mc_bamboo_command::{
    Value,
    argument::{matches_sub_str, suggest_identifier},
};

/// 一次补全计算期间可见的数据包状态。补全在岛上处理、函数指针拿不到世界，所以主控
/// 在把请求交给岛之前，从权威副本 `Global.packs` 拷一份快照，经线程局部变量传进来。
///
/// The data pack state visible during one suggestion computation. Suggestions run on an
/// island and the function pointers cannot reach the world, so the master copies a
/// snapshot from the authoritative `Global.packs` before handing the request over, and
/// it is passed in thread-locally.
pub(crate) struct Snapshot {
    pub function_names: Vec<String>,
    pub tag_names: Vec<String>,
    pub schedule_ids: Vec<String>,
    /// 已启用的包 id，按优先级顺序，已经过 `escapeIfRequired`。
    ///
    /// Selected pack ids in priority order, already passed through `escapeIfRequired`.
    pub selected_packs: Vec<String>,
    /// 可启用、还没启用的包 id，已过滤 feature 并经过 `escapeIfRequired`。
    ///
    /// Available, not-yet-selected pack ids, feature-filtered and passed through
    /// `escapeIfRequired`.
    pub unselected_packs: Vec<String>,
}

thread_local! {
    static ASKING: RefCell<Option<Snapshot>> = const { RefCell::new(None) };
}

/// 在一次补全计算期间记下快照（照 `trigger::while_suggesting` 的惯例）。
///
/// Remember the snapshot for the duration of one suggestion computation (following the
/// `trigger::while_suggesting` convention).
pub(crate) fn while_suggesting<T>(snapshot: Snapshot, compute: impl FnOnce() -> T) -> T {
    ASKING.with(|asking| *asking.borrow_mut() = Some(snapshot));
    let result = compute();
    ASKING.with(|asking| *asking.borrow_mut() = None);
    result
}

fn with_snapshot(out: &mut Vec<String>, produce: impl FnOnce(&Snapshot, &mut Vec<String>)) {
    ASKING.with(|asking| {
        if let Some(snapshot) = asking.borrow().as_ref() {
            produce(snapshot, out);
        }
    });
}

/// 官方 `FunctionCommand.SUGGEST_FUNCTION`：先建议带 `#` 前缀的标签名，再建议函数名。
///
/// Official `FunctionCommand.SUGGEST_FUNCTION`: tag names prefixed with `#` first, then
/// function names.
pub(crate) fn suggest_functions(
    _arguments: &[(String, Value)],
    lower: &str,
    out: &mut Vec<String>,
) {
    with_snapshot(out, |snapshot, out| {
        // `suggestResource(tags, builder, "#")`：只有输入为空或以 `#` 开头时才建议标签，
        // 公共前缀 `#` 剥掉后按普通资源名匹配，建议值再加回 `#`。
        // `suggestResource(tags, builder, "#")`: tags are suggested only when the input
        // is empty or starts with `#`; the common `#` prefix is stripped before matching
        // an ordinary resource name, then added back to each suggestion.
        let stripped = if lower.is_empty() {
            Some("")
        } else {
            lower.strip_prefix('#')
        };
        if let Some(contents) = stripped {
            for tag in &snapshot.tag_names {
                let mut matched = Vec::new();
                suggest_identifier(tag, contents, &mut matched);
                for name in matched {
                    out.push(format!("#{name}"));
                }
            }
        }
        // `suggestResource(functions, builder)`：按资源名匹配，值不带前缀。
        // `suggestResource(functions, builder)`: match as resources, with no prefix.
        for function in &snapshot.function_names {
            suggest_identifier(function, lower, out);
        }
    });
}

/// 官方 `ScheduleCommand.SUGGEST_SCHEDULE`：把计划事件 id 当资源名建议。
///
/// Official `ScheduleCommand.SUGGEST_SCHEDULE`: suggest scheduled-event ids as resources.
pub(crate) fn suggest_schedule(_arguments: &[(String, Value)], lower: &str, out: &mut Vec<String>) {
    with_snapshot(out, |snapshot, out| {
        for id in &snapshot.schedule_ids {
            suggest_identifier(id, lower, out);
        }
    });
}

/// 官方 `DataPackCommand.SELECTED_PACKS`：建议已启用的包 id。
///
/// Official `DataPackCommand.SELECTED_PACKS`: the ids of selected packs.
pub(crate) fn suggest_selected_packs(
    _arguments: &[(String, Value)],
    lower: &str,
    out: &mut Vec<String>,
) {
    with_snapshot(out, |snapshot, out| {
        for id in &snapshot.selected_packs {
            suggest_pack(id, lower, out);
        }
    });
}

/// 官方 `DataPackCommand.UNSELECTED_PACKS`：建议可启用、还没启用的包 id。
///
/// Official `DataPackCommand.UNSELECTED_PACKS`: available, not-yet-selected pack ids.
pub(crate) fn suggest_unselected_packs(
    _arguments: &[(String, Value)],
    lower: &str,
    out: &mut Vec<String>,
) {
    with_snapshot(out, |snapshot, out| {
        for id in &snapshot.unselected_packs {
            suggest_pack(id, lower, out);
        }
    });
}

/// 官方 `SharedSuggestionProvider.suggest(Iterable<String>, builder)`：
/// `matchesSubStr(lowerPrefix, name.toLowerCase(ROOT))` 命中才算一条。
///
/// Official `SharedSuggestionProvider.suggest(Iterable<String>, builder)`: a candidate
/// is kept when `matchesSubStr(lowerPrefix, name.toLowerCase(ROOT))` holds.
fn suggest_pack(id: &str, lower: &str, out: &mut Vec<String>) {
    if matches_sub_str(lower, &id.to_lowercase()) {
        out.push(id.to_owned());
    }
}

#[cfg(test)]
mod tests {
    use mc_bamboo_command::graph::BuiltinSuggest;

    use super::*;

    fn snapshot() -> Snapshot {
        Snapshot {
            function_names: vec![
                "minecraft:foo".to_owned(),
                "minecraft:bar".to_owned(),
                "custom:baz".to_owned(),
            ],
            tag_names: vec!["minecraft:load".to_owned(), "minecraft:tick".to_owned()],
            schedule_ids: vec!["minecraft:foo".to_owned(), "#minecraft:tick".to_owned()],
            selected_packs: vec!["vanilla".to_owned(), "file/mypack".to_owned()],
            unselected_packs: vec!["file/other".to_owned()],
        }
    }

    fn suggest(provider: BuiltinSuggest, lower: &str) -> Vec<String> {
        let mut out = Vec::new();
        while_suggesting(snapshot(), || provider(&[], lower, &mut out));
        out
    }

    #[test]
    fn empty_input_suggests_every_tag_and_function() {
        let out = suggest(suggest_functions, "");
        assert!(out.contains(&"#minecraft:load".to_owned()));
        assert!(out.contains(&"#minecraft:tick".to_owned()));
        assert!(out.contains(&"minecraft:foo".to_owned()));
        assert!(out.contains(&"custom:baz".to_owned()));
    }

    #[test]
    fn tags_are_only_suggested_with_a_hash_prefix() {
        let out = suggest(suggest_functions, "minecraft");
        assert!(out.iter().all(|value| !value.starts_with('#')));
        assert!(out.contains(&"minecraft:foo".to_owned()));
        assert!(out.contains(&"minecraft:bar".to_owned()));
        assert!(!out.contains(&"custom:baz".to_owned()));
    }

    #[test]
    fn hash_prefix_filters_tags_by_the_resource_name() {
        let out = suggest(suggest_functions, "#minecraft:l");
        assert_eq!(out, ["#minecraft:load"]);
    }

    #[test]
    fn schedule_ids_are_matched_as_resources() {
        let out = suggest(suggest_schedule, "minecraft");
        assert!(out.contains(&"minecraft:foo".to_owned()));
    }

    #[test]
    fn selected_and_unselected_packs_come_from_the_snapshot() {
        let selected = suggest(suggest_selected_packs, "");
        assert_eq!(selected, ["vanilla", "file/mypack"]);
        let unselected = suggest(suggest_unselected_packs, "");
        assert_eq!(unselected, ["file/other"]);
    }

    #[test]
    fn pack_suggestions_match_at_word_starts() {
        assert_eq!(suggest(suggest_unselected_packs, "other"), ["file/other"]);
        assert!(suggest(suggest_selected_packs, "mypack").contains(&"file/mypack".to_owned()));
        // 官方 `matchesSubStr` 只在词的开头匹配，词中间的子串不算。
        // Official `matchesSubStr` only matches at a word start, not an inner substring.
        assert!(suggest(suggest_selected_packs, "pack").is_empty());
        assert!(suggest(suggest_selected_packs, "zzz").is_empty());
    }

    #[test]
    fn without_a_snapshot_the_providers_add_nothing() {
        let mut out = Vec::new();
        suggest_functions(&[], "", &mut out);
        suggest_schedule(&[], "", &mut out);
        suggest_selected_packs(&[], "", &mut out);
        suggest_unselected_packs(&[], "", &mut out);
        assert!(out.is_empty());
    }
}
