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
/// `listResources` 加逐个解析）。无效 JSON 记录后跳过，IO 错误使候选加载失败。
///
/// Read the winner for every name in the directory. Log invalid JSON and propagate IO errors.
fn read(resources: &ResourceManager, directory: &str) -> std::io::Result<HashMap<String, String>> {
    let mut out = HashMap::new();
    if resources.unchanged(directory, ".json", false) {
        return Ok(out);
    }
    for resource in resources.list(directory, ".json") {
        if resource.is_builtin() {
            continue;
        }
        let id = resource.id(directory, ".json");
        let text = String::from_utf8(resource.read()?)
            .map_err(|failure| failure.to_string())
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
    Ok(out)
}

/// 选中的包提供的覆盖层；没有这些文件时是空的。
///
/// The overlay the selected packs provide; empty without such files.
pub(crate) fn build(resources: &ResourceManager) -> std::io::Result<Overlay> {
    Ok(Overlay {
        tables: read(resources, "loot_table")?,
        predicates: read(resources, "predicate")?,
        item_modifiers: read(resources, "item_modifier")?,
    })
}
