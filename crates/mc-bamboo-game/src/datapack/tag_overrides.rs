//! 数据包对标签的覆盖（用户决定 2026-11-28 第 2 条：全部标签可改，`/reload` 时预编译成
//! 位集）。
//!
//! 内置标签有两份导出：展开好的 ID 表（`mc_bamboo_data::tags::TAG_GROUPS`，没有数据包时
//! 直接用，零解析）和没展开的原文（`TAG_SOURCES`，条目里留着 `#` 引用）。有数据包动了
//! 某个注册表的标签时，把包里的文件叠在原文那一层上，照官方 `TagLoader` 重新展开全部
//! 标签——这样往 `#oak_logs` 里加一个方块，引用它的 `#logs`、`#logs_that_burn` 也跟着变，
//! 和官方一样。结果由这一代用 `mc_bamboo_data::TagSet::from_table` 预编译成位集，归这一代所有。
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
//! The generation precompiles the result into bitsets with
//! `mc_bamboo_data::TagSet::from_table` and owns them.

#[cfg(test)]
use std::collections::HashMap;

#[cfg(test)]
use mc_bamboo_data::tag_set::TagSourceGroup;
use mc_bamboo_data::{
    tag_set::{BOOTSTRAP_TAGS, TAG_SOURCES, registry_entry_ids},
    tag_snapshot::TagSnapshot,
};
#[cfg(test)]
use mc_bamboo_datapack::tags::Entry;
use mc_bamboo_datapack::{ResourceManager, tags};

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

/// 只有找到可绑定的名字时才替换整个注册表的标签。
/// Rebind a registry only when the loader resolves at least one named tag.
pub(crate) fn build(
    resources: &ResourceManager,
    previous: Option<&TagSnapshot>,
    world: Option<&mc_bamboo_data::world_registries::WorldTables>,
) -> std::io::Result<TagSnapshot> {
    let mut snapshot = TagSnapshot::default();
    for registry in TAG_SOURCES.iter().map(|group| group.registry).chain(
        mc_bamboo_data::registries::SYNCED_REGISTRIES
            .iter()
            .map(|r| r.name)
            .filter(|name| !TAG_SOURCES.iter().any(|g| g.registry == *name)),
    ) {
        let directory = directory(registry);
        // 启动表在本世界换了数字 ID 时，标签文件没变也要按新 ID 重新绑定。
        // A startup table renumbered for this world rebinds its tags even when no tag file changed.
        let world_keys = world.and_then(|tables| tables.keys(registry));
        if world_keys.is_none() && resources.unchanged(&directory, ".json", true) {
            if !TAG_SOURCES.iter().any(|group| group.registry == registry)
                && let Some(previous) = previous
            {
                snapshot.retain_group(registry, previous);
            }
            continue;
        }
        let layer = tags::load(resources, &directory)?;
        let renumbered = world_keys.is_some();
        let ids = match world_keys {
            Some(keys) => keys
                .into_iter()
                .enumerate()
                .map(|(id, key)| (key.to_owned(), id as i32))
                .collect(),
            None => registry_entry_ids(registry)
                .ok_or_else(|| std::io::Error::other(format!("unknown tag registry {registry}")))?,
        };
        let resolved = tags::build(&layer, |name| ids.get(name).copied(), |a, b| a == b);
        if !resolved.is_empty() || (previous.is_none() && renumbered) {
            snapshot.bind(registry, resolved.into_iter().collect());
        } else if let Some(previous) = previous {
            snapshot.retain_group(registry, previous);
        } else {
            let names = BOOTSTRAP_TAGS
                .iter()
                .find(|group| group.registry == registry)
                .into_iter()
                .flat_map(|g| g.tags)
                .map(|tag| (tag.name.to_owned(), tag.ids.to_vec()))
                .collect();
            snapshot.bind(registry, names);
        }
    }
    const DIRECTORY: &str = "tags/worldgen/structure";
    if !resources.unchanged(DIRECTORY, ".json", true) {
        // 已支持的结构按核心键放置，重载不从包中重新发现结构定义。
        // Supported structures use core keys. Reload does not rediscover structure definitions.
        let structures = mc_bamboo_data::world_registries::CORE_TABLES
            .iter()
            .find(|table| table.name == "minecraft:worldgen/structure")
            .map_or(&[][..], |table| table.keys);
        let resolved = tags::build(
            &tags::load(resources, DIRECTORY)?,
            |id| structures.contains(&id).then(|| id.to_owned()),
            String::eq,
        );
        snapshot.structures = match previous {
            Some(last) if resolved.is_empty() => last.structures.clone(),
            _ => Some(std::sync::Arc::new(resolved.into_iter().collect())),
        };
    }
    Ok(snapshot)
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
            let ids = registry_entry_ids(sources.registry).expect("registry entry ids");
            let resolved = tags::build(
                &built_in_layer(sources),
                |name| ids.get(name).copied(),
                |a, b| a == b,
            );
            assert_eq!(resolved.len(), expected.tags.len(), "{}", sources.registry);
            for tag in expected.tags {
                assert_eq!(
                    resolved.get(tag.name).map(Vec::as_slice),
                    Some(tag.ids),
                    "{} {}",
                    sources.registry,
                    tag.name
                );
                tags += 1;
            }
        }
        assert!(tags > 500, "只核对了 {tags} 个标签");
    }
}
