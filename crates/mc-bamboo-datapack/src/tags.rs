//! 标签文件的读取和展开（官方 `TagFile`、`TagEntry`、`TagLoader`、`DependencySorter`）。
//!
//! Reading and resolving tag files (official `TagFile`, `TagEntry`, `TagLoader` and
//! `DependencySorter`).

use std::collections::{HashMap, HashSet};

use serde_json::Value;
use tracing::error;

use crate::{ident, resources::ResourceManager};

/// 官方 `TagEntry`：一个元素或者另一个标签，可以标成非必需。
///
/// Official `TagEntry`: an element or another tag, optionally not required.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// 规范的 `namespace:path`，不带 `#`。
    ///
    /// The canonical `namespace:path`, without `#`.
    pub id: String,
    pub tag: bool,
    pub required: bool,
    /// 来自哪个包，只用于报错。
    ///
    /// The pack it came from, for error messages only.
    pub source: String,
}

impl std::fmt::Display for Entry {
    /// 官方 `TagLoader.EntryWithSource.toString`。
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let hash = if self.tag { "#" } else { "" };
        let optional = if self.required { "" } else { "?" };
        write!(
            formatter,
            "{hash}{}{optional} (from {})",
            self.id, self.source
        )
    }
}

/// 官方 `ExtraCodecs.TAG_OR_ELEMENT_ID`。
///
/// Official `ExtraCodecs.TAG_OR_ELEMENT_ID`.
fn read_id(text: &str) -> Result<(String, bool), String> {
    let (name, tag) = match text.strip_prefix('#') {
        Some(name) => (name, true),
        None => (text, false),
    };
    ident::parse(name)
        .map(|id| (id, tag))
        .ok_or_else(|| format!("Not a valid resource location: {name}"))
}

/// 官方 `TagEntry.CODEC`：字符串，或者 `{id, required}`。
///
/// Official `TagEntry.CODEC`: a string, or `{id, required}`.
fn read_entry(value: &Value, source: &str) -> Result<Entry, String> {
    let (text, required) = match value {
        Value::String(text) => (text.as_str(), true),
        Value::Object(fields) => {
            let id = fields
                .get("id")
                .and_then(Value::as_str)
                .ok_or("No key id")?;
            let required = match fields.get("required") {
                None => true,
                Some(Value::Bool(required)) => *required,
                Some(other) => return Err(format!("Not a boolean: {other}")),
            };
            (id, required)
        }
        other => return Err(format!("Not a tag entry: {other}")),
    };
    let (id, tag) = read_id(text)?;
    Ok(Entry {
        id,
        tag,
        required,
        source: source.to_owned(),
    })
}

/// 官方 `TagFile.CODEC`：`{values: [...], replace: false}`。返回条目和 `replace`。
///
/// Official `TagFile.CODEC`: `{values: [...], replace: false}`. Returns the entries and
/// `replace`.
pub fn read_file(text: &str, source: &str) -> Result<(Vec<Entry>, bool), String> {
    let root: Value = serde_json::from_str(text).map_err(|error| error.to_string())?;
    let values = root
        .get("values")
        .and_then(Value::as_array)
        .ok_or("No key values")?;
    let replace = match root.get("replace") {
        None => false,
        Some(Value::Bool(replace)) => *replace,
        Some(other) => return Err(format!("Not a boolean: {other}")),
    };
    let entries = values
        .iter()
        .map(|value| read_entry(value, source))
        .collect::<Result<Vec<_>, _>>()?;
    Ok((entries, replace))
}

/// 官方 `TagLoader.load`：把 `directory` 下每个标签在各包里的文件自下而上合起来，
/// `replace` 清掉之前的。读不了的文件记一条错误后跳过。
///
/// Official `TagLoader.load`: merge every pack's file of each tag under `directory`,
/// bottom up, with `replace` clearing what came before. Unreadable files are logged and
/// skipped.
pub fn load(resources: &ResourceManager, directory: &str) -> HashMap<String, Vec<Entry>> {
    let mut builders: HashMap<String, Vec<Entry>> = HashMap::new();
    load_onto(&mut builders, resources, directory);
    builders
}

/// 同 [`load`]，但从 `builders` 里已有的一层（内置标签的原文）往上叠：包里的文件接在
/// 后面，`replace` 把下面的全清掉。返回有没有读到任何文件。
///
/// Like [`load`], but stacking on the layer already in `builders` (the raw built-in
/// tags): pack files append and `replace` clears everything below. Returns whether any
/// file was read.
pub fn load_onto(
    builders: &mut HashMap<String, Vec<Entry>>,
    resources: &ResourceManager,
    directory: &str,
) -> bool {
    let mut any = false;
    for stack in resources.list_stacks(directory, ".json") {
        for resource in stack {
            let id = resource.id(directory, ".json");
            let parsed = resource
                .read()
                .map_err(|error| error.to_string())
                .and_then(|bytes| read_file(&String::from_utf8_lossy(&bytes), &resource.pack));
            // 官方先 `computeIfAbsent` 再解析，所以坏文件也会留下一个空标签。
            // The official code calls `computeIfAbsent` before decoding, so a broken file
            // still leaves an empty tag behind.
            any = true;
            let contents = builders.entry(id.clone()).or_default();
            match parsed {
                Ok((entries, replace)) => {
                    if replace {
                        contents.clear();
                    }
                    contents.extend(entries);
                }
                Err(error) => error!(
                    "Couldn't read tag list {id} from {}:{} in data pack {}: {error}",
                    resource.namespace, resource.path, resource.pack
                ),
            }
        }
    }
    any
}

/// 官方 `TagLoader.build`：按依赖顺序展开每个标签。`element` 查一个元素（查不到返回
/// `None`）。缺必需引用的标签整个丢掉并记一条错误。结果里的元素按首次出现的顺序去重。
///
/// Official `TagLoader.build`: resolve every tag in dependency order. `element` looks one
/// element up (`None` when missing). A tag missing a required reference is dropped with
/// an error. Elements are deduplicated in order of first appearance.
pub fn build<T: Clone>(
    builders: &HashMap<String, Vec<Entry>>,
    element: impl Fn(&str) -> Option<T>,
    same: impl Fn(&T, &T) -> bool,
) -> HashMap<String, Vec<T>> {
    let mut built: HashMap<String, Vec<T>> = HashMap::new();
    for id in order(builders) {
        let Some(entries) = builders.get(id) else {
            continue;
        };
        let mut values: Vec<T> = Vec::new();
        let mut missing = Vec::new();
        for entry in entries {
            let found: Option<Vec<T>> = if entry.tag {
                built.get(&entry.id).cloned()
            } else {
                element(&entry.id).map(|value| vec![value])
            };
            match found {
                Some(found) => {
                    for value in found {
                        if !values.iter().any(|known| same(known, &value)) {
                            values.push(value);
                        }
                    }
                }
                None if entry.required => missing.push(entry.to_string()),
                None => {}
            }
        }
        if missing.is_empty() {
            built.insert(id.clone(), values);
        } else {
            error!(
                "Couldn't load tag {id} as it is missing following references: {}",
                missing.join(", ")
            );
        }
    }
    built
}

/// 官方 `DependencySorter.orderByDependencies`：先加必需依赖、再加可选依赖，会成环的
/// 边不加；然后深度优先，依赖在前。
///
/// Official `DependencySorter.orderByDependencies`: add required dependencies, then
/// optional ones, skipping edges that would close a cycle; then visit depth first,
/// dependencies before dependents.
fn order(builders: &HashMap<String, Vec<Entry>>) -> Vec<&String> {
    let keys = java_hash_map_order(builders.keys());
    let mut edges: HashMap<&str, Vec<&str>> = HashMap::new();
    for required in [true, false] {
        for &id in &keys {
            let entries = &builders[id];
            for entry in entries {
                if entry.tag && entry.required == required && !cyclic(&edges, id, &entry.id) {
                    let targets = edges.entry(id).or_default();
                    if !targets.contains(&entry.id.as_str()) {
                        targets.push(&entry.id);
                    }
                }
            }
        }
    }
    let mut visited: HashSet<&str> = HashSet::new();
    let mut out = Vec::new();
    for id in keys {
        visit(builders, &edges, &mut visited, id, &mut out);
    }
    out
}

/// 官方 `DependencySorter.contents`（一个 `HashMap<Identifier, …>`）的遍历顺序。成环时
/// 哪条边留下取决于它，所以照官方算，不用 Rust `HashMap` 每次启动都不一样的顺序：
/// 先按桶（`Identifier.hashCode` 经 `HashMap.hash` 打散，按 `contents` 的最终容量取余），
/// 同一个桶里按资源列表（`TreeMap`，`Identifier.compareTo` 先比路径再比命名空间）的**倒序**：
/// `TagLoader.load` 用 `computeIfAbsent` 建 `builders`，新节点插在桶头；`contents` 再按
/// `builders` 的遍历顺序 `put`（接在桶尾），扩容拆桶都保持桶内先后。一个桶里挤满 8 个、表又
/// 不小于 64 时官方改成红黑树，这里不模拟（标签名的哈希几乎不会这样撞）。
///
/// The iteration order of official `DependencySorter.contents` (a `HashMap<Identifier,
/// ...>`). Which edge of a cycle stays depends on it, so it is computed as the official
/// server does instead of Rust's `HashMap` order, which changes every start: by bucket
/// first (`Identifier.hashCode` spread by `HashMap.hash`, modulo the final capacity of
/// `contents`), and within a bucket in **reverse** resource listing order (`TreeMap`,
/// `Identifier.compareTo` comparing the path, then the namespace): `TagLoader.load` fills
/// `builders` with `computeIfAbsent`, which puts a new node at the head of its bucket;
/// `contents` is then filled with `put` (appending at the tail) in `builders` iteration
/// order, and resizes keep the order within a bucket. A bucket of 8 in a table of at
/// least 64 becomes a red-black tree in the official code; that is not modelled (tag name
/// hashes practically never collide like that).
fn java_hash_map_order<'a>(keys: impl Iterator<Item = &'a String>) -> Vec<&'a String> {
    let mut keys: Vec<&String> = keys.collect();
    let mut capacity = 16_usize;
    while keys.len() > capacity / 4 * 3 {
        capacity *= 2;
    }
    let split = |id: &'a String| id.split_once(':').unwrap_or(("minecraft", id.as_str()));
    keys.sort_by(|a, b| {
        let (a_namespace, a_path) = split(a);
        let (b_namespace, b_path) = split(b);
        // 同一个桶里倒着：`TagLoader.load` 用 `computeIfAbsent` 建表，它把新节点插在桶头。
        // Reversed within a bucket: `TagLoader.load` fills the map with `computeIfAbsent`,
        // which puts a new node at the head of its bucket.
        java_bucket(a, capacity)
            .cmp(&java_bucket(b, capacity))
            .then_with(|| (b_path, b_namespace).cmp(&(a_path, a_namespace)))
    });
    keys
}

/// `HashMap` 里放 `Identifier` 的桶号：`hashCode` 是 `31 * namespace.hashCode() +
/// path.hashCode()`，`HashMap.hash` 把高 16 位异或进来，再按容量（2 的幂）取低位。
///
/// The bucket of an `Identifier` in a `HashMap`: `hashCode` is `31 *
/// namespace.hashCode() + path.hashCode()`, `HashMap.hash` folds in the high 16 bits, and
/// the capacity (a power of two) keeps the low bits.
fn java_bucket(id: &str, capacity: usize) -> usize {
    let (namespace, path) = id.split_once(':').unwrap_or(("minecraft", id));
    let hash = java_string_hash(namespace)
        .wrapping_mul(31)
        .wrapping_add(java_string_hash(path)) as u32;
    ((hash ^ (hash >> 16)) as usize) & (capacity - 1)
}

/// Java `String.hashCode`：按 UTF-16 码元。
///
/// Java `String.hashCode`, over UTF-16 code units.
fn java_string_hash(text: &str) -> i32 {
    text.encode_utf16().fold(0_i32, |hash, unit| {
        hash.wrapping_mul(31).wrapping_add(i32::from(unit))
    })
}

/// 官方 `DependencySorter.isCyclic`：从 `to` 出发能不能回到 `from`。图里没有环，所以
/// 递归会停。
///
/// Official `DependencySorter.isCyclic`: whether `from` is reachable from `to`. The graph
/// is acyclic, so the recursion ends.
fn cyclic(edges: &HashMap<&str, Vec<&str>>, from: &str, to: &str) -> bool {
    let mut stack = vec![to];
    let mut seen: HashSet<&str> = HashSet::new();
    while let Some(node) = stack.pop() {
        if !seen.insert(node) {
            continue;
        }
        for &next in edges.get(node).map(Vec::as_slice).unwrap_or_default() {
            if next == from {
                return true;
            }
            stack.push(next);
        }
    }
    false
}

fn visit<'a>(
    builders: &'a HashMap<String, Vec<Entry>>,
    edges: &HashMap<&'a str, Vec<&'a str>>,
    visited: &mut HashSet<&'a str>,
    id: &'a str,
    out: &mut Vec<&'a String>,
) {
    // 显式的栈：标签可以嵌套得很深，不拿线程栈去赌。
    // An explicit stack: tags may nest deeply, so the thread stack is not relied on.
    let mut stack: Vec<(&'a str, usize)> = Vec::new();
    if visited.insert(id) {
        stack.push((id, 0));
    }
    while let Some((node, next)) = stack.pop() {
        let targets = edges.get(node).map(Vec::as_slice).unwrap_or_default();
        if let Some(&target) = targets.get(next) {
            stack.push((node, next + 1));
            if visited.insert(target) {
                stack.push((target, 0));
            }
        } else if let Some((key, _)) = builders.get_key_value(node) {
            out.push(key);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn builders(tags: &[(&str, &str)]) -> HashMap<String, Vec<Entry>> {
        tags.iter()
            .map(|(id, json)| {
                let (entries, _) = read_file(json, "test").expect("标签文件有效");
                ((*id).to_owned(), entries)
            })
            .collect()
    }

    fn resolve(tags: &[(&str, &str)]) -> HashMap<String, Vec<String>> {
        build(
            &builders(tags),
            |id| id.starts_with("a:").then(|| id.to_owned()),
            |left, right| left == right,
        )
    }

    #[test]
    fn files_accept_both_entry_forms() {
        let (entries, replace) = read_file(
            r##"{"replace": true, "values": ["x", "#b:t", {"id": "c:y", "required": false}]}"##,
            "p",
        )
        .expect("标签文件有效");
        assert!(replace);
        let shown: Vec<String> = entries.iter().map(Entry::to_string).collect();
        assert_eq!(
            shown,
            ["minecraft:x (from p)", "#b:t (from p)", "c:y? (from p)"]
        );
        assert!(read_file(r#"{"values": ["Bad"]}"#, "p").is_err());
        assert!(read_file(r#"{"replace": false}"#, "p").is_err());
    }

    #[test]
    fn nested_tags_expand_in_order_without_duplicates() {
        let built = resolve(&[
            ("t:outer", r##"{"values": ["a:1", "#t:inner", "a:2"]}"##),
            ("t:inner", r#"{"values": ["a:2", "a:3", "a:1"]}"#),
        ]);
        assert_eq!(built["t:outer"], ["a:1", "a:2", "a:3"]);
        assert_eq!(built["t:inner"], ["a:2", "a:3", "a:1"]);
    }

    #[test]
    fn missing_required_references_drop_the_tag_and_its_dependents() {
        let built = resolve(&[
            ("t:broken", r#"{"values": ["a:1", "z:missing"]}"#),
            ("t:uses", r##"{"values": ["#t:broken"]}"##),
            (
                "t:optional",
                r##"{"values": [{"id": "z:missing", "required": false},
                    {"id": "#t:broken", "required": false}, "a:2"]}"##,
            ),
        ]);
        assert!(!built.contains_key("t:broken") && !built.contains_key("t:uses"));
        assert_eq!(built["t:optional"], ["a:2"]);
    }

    /// 经可选引用成环时，官方 `DependencySorter` 按 `HashMap` 的遍历顺序加边，先遍历到的
    /// 那个标签的边留下，后一个的边因为会成环而丢掉。官方的顺序是固定的（`Identifier.hashCode`
    /// 决定桶的先后）：`t:p` 在 `t:c` 前面，所以 `t:p → t:c` 留下、`t:c` 先展开、看不到 `t:p`。
    /// 每次启动都要展开得一样。
    ///
    /// With a cycle through optional references, official `DependencySorter` adds edges in
    /// `HashMap` iteration order: the edge of the tag visited first stays and the other is
    /// dropped as cyclic. The official order is fixed (`Identifier.hashCode` decides the
    /// bucket order): `t:p` comes before `t:c`, so `t:p → t:c` stays and `t:c` resolves
    /// first without seeing `t:p`. Every start must resolve the same.
    #[test]
    fn optional_cycles_resolve_like_the_official_loader_every_time() {
        for _ in 0..16 {
            let built = resolve(&[
                (
                    "t:p",
                    r##"{"values": ["a:1", {"id": "#t:c", "required": false}]}"##,
                ),
                (
                    "t:c",
                    r##"{"values": ["a:2", {"id": "#t:p", "required": false}]}"##,
                ),
            ]);
            assert_eq!(built["t:p"], ["a:1", "a:2"]);
            assert_eq!(built["t:c"], ["a:2"]);
        }
    }

    /// 遍历顺序和官方一样：期望值是在 JDK 26 上把同样的 `Identifier` 按资源列表的顺序放进
    /// `HashMap`、再 `forEach` 出来的结果（`hashCode` 和 `compareTo` 照 `Identifier`）。
    ///
    /// The iteration order matches the official one: the expected value is what JDK 26
    /// prints when the same `Identifier`s go into a `HashMap` in resource listing order and
    /// come out of `forEach` (`hashCode` and `compareTo` as in `Identifier`).
    #[test]
    fn tags_iterate_in_the_official_hash_map_order() {
        let ids: Vec<String> = [
            "minecraft:logs",
            "minecraft:oak_logs",
            "minecraft:a/b",
            "minecraft:a",
            "x:z",
            "minecraft:zz",
            "q:aa",
            "minecraft:mineable/axe",
            "minecraft:mineable/pickaxe",
            "minecraft:wool",
            "minecraft:planks",
            "minecraft:stairs",
            "minecraft:slabs",
            "minecraft:fences",
        ]
        .map(str::to_owned)
        .into();
        let order: Vec<&str> = java_hash_map_order(ids.iter())
            .into_iter()
            .map(String::as_str)
            .collect();
        assert_eq!(
            order,
            [
                "minecraft:wool",
                "minecraft:zz",
                "x:z",
                "minecraft:stairs",
                "minecraft:a",
                "minecraft:logs",
                "minecraft:mineable/axe",
                "minecraft:planks",
                "q:aa",
                "minecraft:slabs",
                "minecraft:a/b",
                "minecraft:fences",
                "minecraft:mineable/pickaxe",
                "minecraft:oak_logs",
            ]
        );
    }

    #[test]
    fn cycles_do_not_hang_and_lose_the_closing_edge() {
        let built = resolve(&[
            ("t:a", r##"{"values": ["a:1", "#t:b"]}"##),
            ("t:b", r##"{"values": ["a:2", "#t:a"]}"##),
        ]);
        // 成环的那条边不加：先建的那个引用不到对方被丢掉，后建的那个引用的正是它，也丢掉。
        // The closing edge is not added: the tag built first cannot see the other and is
        // dropped, and the other one references exactly that tag, so it goes too.
        assert!(built.is_empty());
    }
}
