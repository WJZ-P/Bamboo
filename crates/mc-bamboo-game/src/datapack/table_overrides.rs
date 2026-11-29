//! 数据包里的战利品表、谓词、物品修饰器：后台加载线程读出原文，换代时交给
//! `mc_bamboo_loot::overlay`。
//!
//! Loot tables, predicates and item modifiers from data packs: the background loader reads
//! the raw files and a swap hands them to `mc_bamboo_loot::overlay`.

use std::collections::HashMap;

use mc_bamboo_datapack::ResourceManager;
use mc_bamboo_loot::overlay::Overlay;
use tracing::error;

/// 一个目录下每个名字最上面那个包的文件（官方 `SimpleJsonResourceReloadListener`：
/// `listResources` 加逐个解析，读不了或者不是 JSON 的记一条错误后跳过）。
///
/// The topmost pack's file of every name in one directory (official
/// `SimpleJsonResourceReloadListener`: `listResources` plus a parse of each; one that
/// cannot be read or is not JSON is logged and skipped).
fn read(resources: &ResourceManager, directory: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for resource in resources.list(directory, ".json") {
        let id = resource.id(directory, ".json");
        let text = resource
            .read()
            .map_err(|failure| failure.to_string())
            .and_then(|bytes| String::from_utf8(bytes).map_err(|failure| failure.to_string()))
            .and_then(|text| {
                serde_json::from_str::<serde_json::Value>(&text)
                    .map(|_| text)
                    .map_err(|failure| failure.to_string())
            });
        match text {
            Ok(text) => {
                out.insert(id, text);
            }
            Err(failure) => error!(
                "Couldn't parse data file '{id}' from '{}:{}': {failure}",
                resource.namespace, resource.path
            ),
        }
    }
    out
}

/// 选中的包提供的覆盖层；没有这些文件时是空的。
///
/// The overlay the selected packs provide; empty without such files.
pub(crate) fn build(resources: &ResourceManager) -> Overlay {
    Overlay {
        tables: read(resources, "loot_table"),
        predicates: read(resources, "predicate"),
        item_modifiers: read(resources, "item_modifier"),
    }
}
