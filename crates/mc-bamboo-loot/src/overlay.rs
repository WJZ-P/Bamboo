//! 数据包对战利品表、谓词、物品修饰器的覆盖。
//!
//! 内置的表是生成器导出的 JSON 原文（`mc_bamboo_data::loot`），第一次用到时解析并按名字
//! 缓存。数据包的文件作为「覆盖层」放在这里：按名字查原文时先查覆盖层，没有才读内置的。
//! 覆盖层是进程里的一份（和 [`LootTable::from_name`](crate::LootTable::from_name) 的缓存
//! 一样），`/reload` 换代时整份换掉并清掉解析缓存。没有数据包提供这些文件时覆盖层是空的，
//! 多出来的只是一次读锁。
//!
//! Data pack overrides of loot tables, predicates and item modifiers.
//!
//! The built-in tables are raw JSON exported by the generator (`mc_bamboo_data::loot`),
//! parsed on first use and cached by name. Data pack files live here as an overlay: a
//! lookup of raw text by name checks the overlay first and the built-in data after. The
//! overlay is one per process (like the cache of
//! [`LootTable::from_name`](crate::LootTable::from_name)); a `/reload` swaps it whole and
//! clears the parse caches. Without such files in any pack the overlay is empty and costs
//! one read lock.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, RwLock},
};

use serde_json::Value;

use crate::LootFunction;

/// 一代数据包提供的原文：规范的 `命名空间:路径` → JSON 文本。每个名字取最上面那个包的
/// 文件（官方 `listResources`）。
///
/// The raw files one generation of data packs provides: canonical `namespace:path` → JSON
/// text. Each name takes the file of the topmost pack (official `listResources`).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Overlay {
    /// `loot_table/`。
    pub tables: HashMap<String, String>,
    /// `predicate/`。
    pub predicates: HashMap<String, String>,
    /// `item_modifier/`。
    pub item_modifiers: HashMap<String, String>,
}

impl Overlay {
    pub fn is_empty(&self) -> bool {
        self.tables.is_empty() && self.predicates.is_empty() && self.item_modifiers.is_empty()
    }
}

static ACTIVE: RwLock<Option<Arc<Overlay>>> = RwLock::new(None);

/// 解析好的物品修饰器，按名字缓存；`None` 是解析不了的。
///
/// Parsed item modifiers cached by name; `None` marks one that does not parse.
static MODIFIERS: Mutex<Option<HashMap<String, Option<Arc<LootFunction>>>>> = Mutex::new(None);

fn active() -> Option<Arc<Overlay>> {
    ACTIVE
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

/// 换上一代覆盖层。和现在的相同时什么都不做，返回假；变了就清掉按名字缓存的解析结果
/// （表、修饰器；谓词引用是解析表时内联进去的，跟着表一起重来），返回真。
///
/// Install one generation's overlay. Does nothing and returns false when it equals the
/// current one; otherwise the parse caches are cleared (tables and modifiers; predicate
/// references are inlined while a table parses, so they follow the tables) and true is
/// returned.
pub fn install(overlay: Overlay) -> bool {
    let mut slot = ACTIVE
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let unchanged = match slot.as_deref() {
        Some(current) => *current == overlay,
        None => overlay.is_empty(),
    };
    if unchanged {
        return false;
    }
    *slot = (!overlay.is_empty()).then(|| Arc::new(overlay));
    drop(slot);
    crate::table::clear_cache();
    *MODIFIERS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
    true
}

/// 一张战利品表的原文：覆盖层优先，否则内置的。
///
/// The raw text of a loot table: the overlay first, the built-in data otherwise.
pub(crate) fn table(name: &str) -> Option<String> {
    if let Some(text) = active().and_then(|overlay| overlay.tables.get(name).cloned()) {
        return Some(text);
    }
    mc_bamboo_data::loot::loot_table(name).map(str::to_owned)
}

/// 这个名字有没有战利品表。
///
/// Whether a loot table of this name exists.
pub(crate) fn has_table(name: &str) -> bool {
    active().is_some_and(|overlay| overlay.tables.contains_key(name))
        || mc_bamboo_data::loot::loot_table(name).is_some()
}

/// 一个谓词的原文：覆盖层优先，否则内置的。
///
/// The raw text of a predicate: the overlay first, the built-in data otherwise.
pub(crate) fn predicate(name: &str) -> Option<String> {
    if let Some(text) = active().and_then(|overlay| overlay.predicates.get(name).cloned()) {
        return Some(text);
    }
    mc_bamboo_data::loot::loot_predicate(name).map(str::to_owned)
}

/// 数据包里的一个物品修饰器（官方没有内置的）。文件是一个函数，或者一个函数数组
/// （官方 `LootItemFunctions.ROOT_CODEC`，数组按顺序应用）。解析不了的记成没有。
///
/// One item modifier from the data packs (the official data has none built in). A file is
/// one function or an array of functions (official `LootItemFunctions.ROOT_CODEC`; an
/// array applies in order). One that does not parse counts as missing.
pub fn item_modifier(name: &str) -> Option<Arc<LootFunction>> {
    let overlay = active()?;
    let raw = overlay.item_modifiers.get(name)?;
    let mut cache = MODIFIERS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let cache = cache.get_or_insert_with(HashMap::new);
    if let Some(known) = cache.get(name) {
        return known.clone();
    }
    let parsed = serde_json::from_str::<Value>(raw)
        .ok()
        .and_then(|value| LootFunction::parse(&value).ok().map(Arc::new));
    cache.insert(name.to_owned(), parsed.clone());
    parsed
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 物品修饰器文件的两种写法都解析得出来。
    ///
    /// Both spellings of an item modifier file parse.
    #[test]
    fn item_modifier_files_parse_as_one_function_or_an_array() {
        let single: Value =
            serde_json::from_str(r#"{"type": "minecraft:set_count", "count": 3}"#).unwrap();
        LootFunction::parse(&single).unwrap();
        let many: Value = serde_json::from_str(
            r#"[{"type": "minecraft:set_count", "count": 3},
                {"type": "minecraft:set_count", "count": 5}]"#,
        )
        .unwrap();
        LootFunction::parse(&many).unwrap();
    }
}
