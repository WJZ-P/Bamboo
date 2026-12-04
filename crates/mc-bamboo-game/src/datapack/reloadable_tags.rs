//! 随可重载注册表一起冻结的服务端标签。
//! Server tags frozen together with reloadable registries.

use mc_bamboo_datapack::{ResourceManager, tags};
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
};

const REGISTRIES: [&str; 8] = [
    "loot_table",
    "predicate",
    "item_modifier",
    "context_int_provider",
    "context_float_provider",
    "slot_source",
    "advancement",
    "recipe",
];

#[derive(Default)]
pub(crate) struct ReloadableTags {
    groups: BTreeMap<&'static str, BTreeMap<String, Vec<String>>>,
}

impl ReloadableTags {
    pub(crate) fn build(resources: &ResourceManager) -> io::Result<Self> {
        let mut groups = BTreeMap::new();
        for registry in REGISTRIES {
            let directory = format!("tags/{registry}");
            if resources.unchanged(&directory, ".json", true) {
                continue;
            }
            let layer = tags::load(resources, &directory)?;
            if layer.is_empty() {
                continue;
            }
            let names: BTreeSet<_> = resources
                .list(registry, ".json")
                .iter()
                .map(|entry| entry.id(registry, ".json"))
                .collect();
            // 必需的元素走注册查找；冻结时没有定义的 holder 会使整个候选失败。
            // Required elements use registration lookup and unbound holders fail the freeze.
            let unbound: BTreeSet<_> = layer
                .values()
                .flatten()
                .filter(|entry| entry.required && !entry.tag && !names.contains(&entry.id))
                .map(|entry| entry.id.as_str())
                .collect();
            if !unbound.is_empty() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("Unbound values in {registry}: {unbound:?}"),
                ));
            }
            let bound = tags::build(&layer, |key| names.get(key).cloned(), String::eq);
            if !bound.is_empty() {
                groups.insert(registry, bound.into_iter().collect());
            }
        }
        Ok(Self { groups })
    }

    #[cfg(any(test, feature = "oracle-samples"))]
    pub(crate) fn groups(&self) -> &BTreeMap<&'static str, BTreeMap<String, Vec<String>>> {
        &self.groups
    }

    /// 一张表的全部标签：标签名 → 展开好的条目名。
    ///
    /// Every tag of one registry: tag name → the expanded element names.
    pub(crate) fn group(&self, registry: &str) -> Option<&BTreeMap<String, Vec<String>>> {
        self.groups.get(registry)
    }

    pub(crate) fn get(&self, registry: &str, name: &str) -> Option<&[String]> {
        self.groups.get(registry)?.get(name).map(Vec::as_slice)
    }
}
