//! 文档里写的数目由契约算出来核对，加了函数没改文档就会失败。
//! Counts written in the docs are checked against the contract, so adding a function without
//! touching the docs fails here.
use std::collections::BTreeSet;

/// 函数表里的函数名，按顺序。 / Functions of the host table, in order.
fn functions(header: &str) -> Vec<&str> {
    let (_, table) = header
        .split_once("typedef struct BambooHostTable {\n")
        .unwrap();
    let (table, _) = table.split_once("\n}").unwrap();
    table
        .lines()
        .filter_map(|line| line.trim().strip_suffix(';')?.split_once("Fn "))
        .map(|(_, name)| name)
        .collect()
}

/// 事件数。 / Number of events.
fn events(header: &str) -> usize {
    header
        .lines()
        .filter(|line| line.starts_with("#define ") && line.contains("((uint16_t)"))
        .filter(|line| {
            !["ABI_MAJOR", "ABI_MINOR", "CANCELLED"]
                .iter()
                .any(|name| line.contains(&format!("BAMBOO_{name} ")))
        })
        .count()
}

/// `text` 里每一处 `unit` 前面的数，允许千分号和加粗。
/// The number before every `unit` in `text`, allowing thousands separators and bold.
fn numbers(text: &str, unit: &str) -> Vec<usize> {
    text.match_indices(unit)
        .filter_map(|(at, _)| {
            let before = text[..at].trim_end();
            let start = before
                .rfind(|c: char| !c.is_ascii_digit() && c != ',')
                .map_or(0, |i| i + before[i..].chars().next().unwrap().len_utf8());
            before[start..].replace(',', "").parse().ok()
        })
        .collect()
}

/// 组件契约里和原生对应的函数、事件各有几个。补全、网络回复和 `kv-*` 是组件自己的，不算。
/// Functions and events the component contract shares with the native one. Suggestions, network
/// replies and `kv-*` are the components' own and do not count.
fn component(root: &std::path::Path) -> (usize, usize) {
    let versions = root.join("../../plugins/wasm-host/wit");
    let minor = mc_bamboo_plugin_abi::ABI_MINOR;
    let contract = versions.join(format!("1.{minor}.0/plugin.wit"));
    let contract = std::fs::read_to_string(contract).unwrap();
    let own = |name: &&str| {
        !(name.starts_with("kv-") || ["add-suggestion", "network-reply"].contains(name))
    };
    let imports = contract.lines().filter_map(|line| {
        let (name, _) = line
            .trim_start()
            .strip_prefix("import ")?
            .split_once(": func(")?;
        Some(name)
    });
    // 只有事件导出收事件记录和标志。 / Only event exports take an event record and flags.
    let events = contract
        .lines()
        .filter(|line| line.trim_start().starts_with("export on-") && line.contains("(event: "));
    (imports.filter(own).count(), events.count())
}

#[test]
fn the_docs_count_functions_and_events_like_the_contract() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let docs = root.join("../../docs");
    if !docs.join("plugin-api.md").exists() {
        // 打包出去的 SDK 不带这几份文档。 / The exported SDK does not carry these documents.
        assert!(!root.join("../../site").exists(), "the docs moved");
        return;
    }
    let read = |path: std::path::PathBuf| std::fs::read_to_string(path).unwrap();
    // 每个小版本的函数，最后一份是现在的。 / Functions of every minor version, the current last.
    let mut versions = Vec::new();
    for minor in 0..mc_bamboo_plugin_abi::ABI_MINOR {
        versions.push(read(
            root.join(format!("tests/snapshots/bamboo_plugin_1_{minor}.h")),
        ));
    }
    versions.push(read(root.join("include/bamboo_plugin.h")));

    let api = read(docs.join("plugin-api.md"));
    for (minor, pair) in versions.windows(2).enumerate() {
        let (old, new) = (functions(&pair[0]), functions(&pair[1]));
        assert!(new.starts_with(&old));
        let told = format!(
            "1.{} 在 1.{minor} 的 `{}` 之后追加 {} 个函数，以 `{}` 结尾",
            minor + 1,
            old.last().unwrap(),
            new.len() - old.len(),
            new.last().unwrap()
        );
        assert!(api.contains(&told), "plugin-api.md does not say: {told}");
    }

    // 哪个版本的总数都算对，组件的另外数：它们有几个用不上的函数。
    // Any version's total is right. Components are counted on their own, as a few functions are of
    // no use to them.
    let mut known: BTreeSet<_> = versions.iter().map(|v| functions(v).len()).collect();
    let mut known_events: BTreeSet<_> = versions.iter().map(|v| events(v)).collect();
    let (component_functions, component_events) = component(root);
    known.insert(component_functions);
    known_events.insert(component_events);
    let told = format!("组件有 **{component_functions} 个宿主接口、{component_events} 个事件**");
    assert!(api.contains(&told), "plugin-api.md does not say: {told}");
    let mut seen = 0;
    for name in [
        "plugin-api.md",
        "plugin-api-1.3.md",
        "plugin-guide.md",
        "plugin-reference.md",
    ] {
        let text = read(docs.join(name));
        for unit in ["个宿主接口", "个宿主入口", "个函数指针"] {
            for number in numbers(&text, unit) {
                assert!(known.contains(&number), "{name}: {number} {unit}");
                seen += 1;
            }
        }
        // 「224 个宿主接口、205 个事件」这样连着写的。 / Counts written right after those.
        for unit in ["个宿主接口", "个宿主入口"] {
            for (_, tail) in text.match_indices(unit).map(|(at, _)| text.split_at(at)) {
                let tail = tail.trim_start_matches(unit);
                let Some(tail) = tail
                    .strip_prefix('、')
                    .or_else(|| tail.strip_prefix("和"))
                    .or_else(|| tail.strip_prefix(" 和"))
                else {
                    continue;
                };
                let next: String = tail.chars().take(8).collect();
                for number in numbers(&next, "个事件") {
                    assert!(known_events.contains(&number), "{name}: {number} 个事件");
                    seen += 1;
                }
            }
        }
    }
    assert!(
        seen >= 7,
        "only {seen} counts found, did the wording change?"
    );
}
