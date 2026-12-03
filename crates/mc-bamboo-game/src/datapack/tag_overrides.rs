//! 数据包对标签的覆盖（用户决定 2026-11-28 第 2 条：全部标签可改，`/reload` 时预编译成
//! 位集）。
//!
//! 内置标签有两份导出：展开好的 ID 表（`mc_bamboo_data::tags::TAG_GROUPS`，没有数据包时
//! 直接用，零解析）和没展开的原文（`TAG_SOURCES`，条目里留着 `#` 引用）。有数据包动了
//! 某个注册表的标签时，把包里的文件叠在原文那一层上，照官方 `TagLoader` 重新展开全部
//! 标签——这样往 `#oak_logs` 里加一个方块，引用它的 `#logs`、`#logs_that_burn` 也跟着变，
//! 和官方一样。结果交给 `mc_bamboo_data::install_tags` 预编译成位集并生效。
//!
//! Data pack overrides of tags (user decision 2026-11-28, item 2: every tag can be
//! changed, precompiled into bitsets at `/reload`).
//!
//! The built-in tags are exported twice: resolved id tables
//! (`mc_bamboo_data::tags::TAG_GROUPS`, used as is without data packs, nothing to parse)
//! and the raw files (`TAG_SOURCES`, entries keeping their `#` references). When a data
//! pack touches the tags of a registry, its files stack on the raw layer and every tag is
//! resolved again as official `TagLoader` does — so adding a block to `#oak_logs` also
//! changes `#logs` and `#logs_that_burn`, which reference it, as on the official server.
//! The result goes to `mc_bamboo_data::install_tags`, which precompiles the bitsets and
//! puts them in effect.

use std::collections::HashMap;

use mc_bamboo_data::tag_set::{TAG_SOURCES, TagSourceGroup, TagTable, registry_entry_ids};
use mc_bamboo_datapack::{
    ResourceManager,
    tags::{self, Entry},
};

/// 官方 `Registries.tagsDirPath`：`tags/` 加注册表名的路径部分。
///
/// Official `Registries.tagsDirPath`: `tags/` plus the path of the registry name.
fn directory(registry: &str) -> String {
    format!(
        "tags/{}",
        registry.strip_prefix("minecraft:").unwrap_or(registry)
    )
}

/// 内置的那一层：每个标签的原文条目。
///
/// The built-in layer: the raw entries of every tag.
#[cfg(test)]
fn built_in_layer(group: &TagSourceGroup) -> HashMap<String, Vec<Entry>> {
    group
        .tags
        .iter()
        .map(|tag| {
            let entries = tag
                .entries
                .iter()
                .map(|text| {
                    let (text, required) = match text.strip_suffix('?') {
                        Some(text) => (text, false),
                        None => (*text, true),
                    };
                    let (id, tag) = match text.strip_prefix('#') {
                        Some(id) => (id, true),
                        None => (text, false),
                    };
                    Entry {
                        id: id.to_owned(),
                        tag,
                        required,
                        source: "vanilla".to_owned(),
                    }
                })
                .collect();
            (tag.name.to_owned(), entries)
        })
        .collect()
}

/// 把一层标签展开成 ID 表：内置的标签在前、保持内置的顺序（它们的下标编译在各处的常量
/// 里；展开失败的留一个空标签占位），数据包新加的按名字排在后面。
///
/// Resolve one layer into id tables: built-in tags first in their built-in order (their
/// indexes are compiled into constants everywhere; one that fails to resolve keeps an
/// empty placeholder), tags added by data packs after them, sorted by name.
fn resolve(
    group: &TagSourceGroup,
    layer: &HashMap<String, Vec<Entry>>,
) -> Option<Vec<(String, Vec<i32>)>> {
    let ids = registry_entry_ids(group.registry)?;
    let mut built = tags::build(layer, |name| ids.get(name).copied(), |a, b| a == b);
    let mut ordered: Vec<(String, Vec<i32>)> = group
        .tags
        .iter()
        .map(|tag| {
            (
                tag.name.to_owned(),
                built.remove(tag.name).unwrap_or_default(),
            )
        })
        .collect();
    let mut added: Vec<(String, Vec<i32>)> = built.into_iter().collect();
    added.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    ordered.extend(added);
    Some(ordered)
}

/// 选中的包覆盖以后的整张标签表；没有包动任何标签时是 `None`（用内置的，不解析任何
/// 东西）。
///
/// The whole tag table after the selected packs' overrides; `None` when no pack touches
/// a tag (the built-in tables are used and nothing is parsed).
pub(crate) fn build(resources: &ResourceManager) -> std::io::Result<Option<TagTable>> {
    if TAG_SOURCES
        .iter()
        .all(|group| resources.unchanged(&directory(group.registry), ".json", true))
    {
        return Ok(None);
    }
    let mut table = TagTable::new();
    for group in TAG_SOURCES {
        let layer = tags::load(resources, &directory(group.registry))?;
        let tags = resolve(group, &layer).ok_or_else(|| {
            std::io::Error::other(format!("unknown tag registry {}", group.registry))
        })?;
        table.push((group.registry.to_owned(), tags));
    }
    Ok(Some(table))
}

#[cfg(test)]
mod tests {
    use mc_bamboo_data::tags::TAG_GROUPS;

    use super::*;

    /// 整条路的核对：内置标签的原文照官方 `TagLoader` 的规则展开，要和生成器从官方进程里
    /// 导出的展开结果（`TAG_GROUPS`）逐个标签、逐个 ID、连顺序都相同。它同时守着条目名表
    /// （`registry_entry_ids`）和展开算法（依赖排序、去重顺序）。
    ///
    /// The check of the whole path: resolving the raw built-in tags by official
    /// `TagLoader` rules must equal what the generator exported from the official process
    /// (`TAG_GROUPS`), tag by tag and id by id, order included. It guards the entry name
    /// tables (`registry_entry_ids`) and the resolution (dependency order, first-seen
    /// deduplication) at once.
    #[test]
    fn the_raw_built_in_tags_resolve_to_the_generated_tables() {
        assert_eq!(TAG_SOURCES.len(), TAG_GROUPS.len());
        let mut tags = 0;
        for (sources, expected) in TAG_SOURCES.iter().zip(TAG_GROUPS) {
            assert_eq!(sources.registry, expected.registry);
            let resolved = resolve(sources, &built_in_layer(sources))
                .unwrap_or_else(|| panic!("{} 没有条目名表", sources.registry));
            assert_eq!(resolved.len(), expected.tags.len(), "{}", sources.registry);
            for ((name, ids), tag) in resolved.iter().zip(expected.tags) {
                assert_eq!(name, tag.name);
                assert_eq!(ids, tag.ids, "{} {name}", sources.registry);
                tags += 1;
            }
        }
        assert!(tags > 500, "只核对了 {tags} 个标签");
    }
}
