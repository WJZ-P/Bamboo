//! Java 8 `HashMap<String, ?>` 的遍历顺序。
//!
//! 官方 `CompoundTag` 用 `HashMap`，`write` 走 `keySet()`，不是插入顺序。
//! 组件 `Codec` 把字段按声明顺序 `put` 进一张新表，再按桶序写出。
//! 这里复刻那张表，好让重新编码的 NBT 和官方逐字节相同。
//!
//! Java 8 `HashMap<String, ?>` iteration order.
//!
//! `CompoundTag` stores entries in a `HashMap`, and `write` follows `keySet()`,
//! not insertion order. A component `Codec` `put`s fields in declaration order
//! into a fresh map and then writes bucket order. This table reproduces that
//! so a re-encoded compound matches the official bytes.

mod tree;

use mc_bamboo_nbt::Tag;
use tree::Tree;

/// `HashMap` 第一次 `put` 时的容量。
const INITIAL_CAPACITY: usize = 16;
/// `DEFAULT_LOAD_FACTOR` 的 3/4。
const LOAD_NUMERATOR: usize = 3;
const LOAD_DENOMINATOR: usize = 4;
/// `TREEIFY_THRESHOLD`。放进第 9 个结点时尝试树化。
const TREEIFY_THRESHOLD: usize = 8;
/// `MIN_TREEIFY_CAPACITY`：容量不到它就只扩容。
const MIN_TREEIFY_CAPACITY: usize = 64;

/// 按插入顺序放进 Java `HashMap` 之后的遍历下标。
///
/// 键已经在表里时只换值，位置不动。容量至少 64 且某个桶超过 8 个结点时，
/// 按红黑树选插入位置，树根排在桶首。
///
/// Indexes in Java `HashMap` iteration order after inserting `keys` in order.
///
/// An existing key only replaces the value and stays put. A bin that grows past
/// eight nodes at capacity 64 or more uses a red-black tree for insertion and
/// moves its root to the front.
pub fn iteration_order(keys: &[String]) -> Vec<usize> {
    let mut map = StringMap::default();
    for (index, key) in keys.iter().enumerate() {
        map.put(key, index);
    }
    map.iter().collect()
}

/// 按顺序 `add` 进一个新的 Java `HashSet<String>` 以后的遍历顺序：重复的只留一个
/// （实体标签 `Entity.tags` 读档时的 `addAll`）。
///
/// The iteration order of a fresh Java `HashSet<String>` after `add`ing `values` in order;
/// duplicates collapse to one (the `addAll` of `Entity.tags` on load).
pub fn hash_set_order(values: Vec<String>) -> Vec<String> {
    TagCapacity::default().reload(values)
}

/// 普通标签只记扩容后的桶数。只有树化后才保留可供后续增删使用的树和链。
/// Ordinary sets keep just the table size. Retain tree and traversal state only
/// for sets with tree bins.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TagCapacity {
    size: usize,
    tree_map: Option<std::sync::Arc<StringMap>>,
}

impl TagCapacity {
    /// 读取 `Entity.load` 的 `Tags`，跳过非字符串元素。
    /// Read `Tags` as in `Entity.load`, skipping non-string entries.
    pub fn read(&mut self, tag: Option<&Tag>) -> Vec<String> {
        let Some(Tag::List(values)) = tag else {
            self.tree_map = None;
            return Vec::new();
        };
        self.reload(
            values
                .iter()
                .filter_map(|value| match value {
                    Tag::String(text) => Some(text.clone()),
                    _ => None,
                })
                .collect(),
        )
    }

    /// 原地清空后按提供的顺序加回标签，保留已有桶数。
    /// Clear and repopulate a set in input order without shrinking its table.
    pub fn reload(&mut self, values: Vec<String>) -> Vec<String> {
        self.tree_map = None;
        if values.is_empty() {
            return values;
        }
        let mut map = StringMap::default();
        map.buckets.resize_with(self.size, Vec::new);
        for (i, value) in values.iter().enumerate() {
            map.put(value, i);
        }
        let mut taken: Vec<_> = values.into_iter().map(Some).collect();
        let tags = map.iter().filter_map(|index| taken[index].take()).collect();
        self.size = map.buckets.len();
        if !map.trees.is_empty() {
            self.tree_map = Some(std::sync::Arc::new(map));
        }
        tags
    }

    /// 记下已经排过序的标签的桶数。
    /// Observe the bucket count for tags already in iteration order.
    pub fn observe(&mut self, tags: &[String]) {
        if self.size == 0 && !tags.is_empty() {
            self.size = INITIAL_CAPACITY;
            while tags.len() > self.size * LOAD_NUMERATOR / LOAD_DENOMINATOR {
                self.size *= 2;
            }
        }
    }

    /// 加入一个新标签。调用方已经排除重复值。
    /// Add a new tag after the caller has ruled out duplicates.
    pub fn insert(&mut self, tags: &mut Vec<String>, name: &str) {
        self.observe(tags);
        self.size = self.size.max(INITIAL_CAPACITY);
        if let Some(table) = &mut self.tree_map {
            std::sync::Arc::make_mut(table).put(name, tags.len());
            tags.push(name.to_owned());
            self.sync(tags);
            return;
        }
        let mask = self.size - 1;
        let bin = spread(name) as usize & mask;
        let crowded = tags.len() >= TREEIFY_THRESHOLD
            && tags
                .iter()
                .filter(|tag| spread(tag) as usize & mask == bin)
                .nth(TREEIFY_THRESHOLD - 1)
                .is_some();
        if !crowded && tags.len() < self.size * LOAD_NUMERATOR / LOAD_DENOMINATOR {
            let at = tags.partition_point(|tag| (spread(tag) as usize & mask) <= bin);
            tags.insert(at, name.to_owned());
            return;
        }
        tags.push(name.to_owned());
        if crowded && self.size >= MIN_TREEIFY_CAPACITY {
            // 扩到 64 桶时旧链可能已经有十个元素。只有这次插入才触发树化。
            // A list may already hold ten entries on reaching 64 bins. Treeify only now.
            let mut map = StringMap::default();
            map.buckets.resize_with(self.size, Vec::new);
            for (index, key) in tags.iter().enumerate() {
                let hash = spread(key);
                map.buckets[hash as usize & mask].push(Node {
                    hash,
                    key: key.clone(),
                    index,
                });
            }
            map.len = tags.len();
            map.trees.insert(bin, Tree::build(&map.buckets[bin]));
            if tags.len() > self.size * LOAD_NUMERATOR / LOAD_DENOMINATOR {
                map.resize();
            }
            self.tree_map = Some(std::sync::Arc::new(map));
            self.sync(tags);
            return;
        }
        if crowded || tags.len() > self.size * LOAD_NUMERATOR / LOAD_DENOMINATOR {
            self.size *= 2;
        }
        tags.sort_by_key(|tag| spread(tag) as usize & (self.size - 1));
    }

    /// 删除时桶数不缩。树形变化会把新的根移到桶首。
    /// Removal retains capacity and may move a new root to the front of the bin.
    pub fn remove(&mut self, tags: &mut Vec<String>, name: &str) {
        self.observe(tags);
        tags.retain(|tag| tag != name);
        if let Some(table) = &mut self.tree_map {
            std::sync::Arc::make_mut(table).remove(name);
            self.sync(tags);
        }
    }

    fn sync(&mut self, tags: &mut [String]) {
        if let Some(table) = &self.tree_map {
            self.size = table.buckets.len();
            for (tag, node) in tags.iter_mut().zip(table.nodes()) {
                tag.clone_from(&node.key);
            }
            if table.trees.is_empty() {
                self.tree_map = None;
            }
        }
    }
}

/// 把复合标签的键按「当前顺序就是 `put` 顺序」重排成 `HashMap` 的遍历顺序。
///
/// 嵌套的复合标签同样处理。列表保持原顺序，因为 `ListTag` 是 `ArrayList`。
/// 嵌套走堆上的栈：512 层是合法的 NBT，不能靠调用栈。
///
/// Reorder a compound as if its current key order were the `put` order.
///
/// Nested compounds are reordered the same way. Lists stay put because `ListTag`
/// is an `ArrayList`. Nesting uses a heap stack: 512 levels are legal NBT and
/// must not use the call stack.
pub fn hash_order(tag: Tag) -> Tag {
    enum Job {
        Enter(Tag),
        FinishCompound(Vec<String>),
        FinishList(usize),
    }

    let mut jobs = vec![Job::Enter(tag)];
    let mut results = Vec::new();
    while let Some(job) = jobs.pop() {
        match job {
            Job::Enter(Tag::Compound(entries)) => {
                let mut keys = Vec::with_capacity(entries.len());
                let mut values = Vec::with_capacity(entries.len());
                for (key, value) in entries {
                    keys.push(key);
                    values.push(value);
                }
                jobs.push(Job::FinishCompound(keys));
                for value in values.into_iter().rev() {
                    jobs.push(Job::Enter(value));
                }
            }
            Job::Enter(Tag::List(items)) => {
                let count = items.len();
                jobs.push(Job::FinishList(count));
                for item in items.into_iter().rev() {
                    jobs.push(Job::Enter(item));
                }
            }
            Job::Enter(other) => results.push(other),
            Job::FinishCompound(keys) => {
                let start = results.len() - keys.len();
                let children: Vec<Tag> = results.drain(start..).collect();
                let entries: Vec<(String, Tag)> = keys.into_iter().zip(children).collect();
                let order = iteration_order(
                    &entries
                        .iter()
                        .map(|(key, _)| key.clone())
                        .collect::<Vec<_>>(),
                );
                let mut sources: Vec<Option<(String, Tag)>> =
                    entries.into_iter().map(Some).collect();
                let mut ordered = Vec::with_capacity(sources.len());
                for index in order {
                    ordered.push(sources[index].take().expect("each key is visited once"));
                }
                results.push(Tag::Compound(ordered));
            }
            Job::FinishList(count) => {
                let start = results.len() - count;
                let children = results.drain(start..).collect();
                results.push(Tag::List(children));
            }
        }
    }
    results.pop().expect("hash order produces one tag")
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct StringMap {
    buckets: Vec<Vec<Node>>,
    trees: std::collections::BTreeMap<usize, Tree>,
    len: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Node {
    hash: u32,
    key: String,
    index: usize,
}

impl StringMap {
    fn put(&mut self, key: &str, index: usize) {
        if self.buckets.is_empty() {
            self.buckets.resize_with(INITIAL_CAPACITY, Vec::new);
        }
        let hash = spread(key);
        let bucket_index = hash as usize & (self.buckets.len() - 1);
        let existing = {
            let bucket = &mut self.buckets[bucket_index];
            if let Some(node) = bucket.iter_mut().find(|node| node.key == key) {
                node.index = index;
                return;
            }
            let existing = bucket.len();
            bucket.push(Node {
                hash,
                key: key.to_owned(),
                index,
            });
            existing
        };
        if let Some(tree) = self.trees.get_mut(&bucket_index) {
            tree.insert(&self.buckets[bucket_index]);
        } else if existing >= TREEIFY_THRESHOLD {
            if self.buckets.len() < MIN_TREEIFY_CAPACITY {
                self.resize();
            } else {
                self.trees
                    .insert(bucket_index, Tree::build(&self.buckets[bucket_index]));
            }
        }
        self.len += 1;
        if self.len * LOAD_DENOMINATOR > self.buckets.len() * LOAD_NUMERATOR {
            self.resize();
        }
    }

    fn iter(&self) -> impl Iterator<Item = usize> + '_ {
        self.nodes().map(|node| node.index)
    }

    fn remove(&mut self, key: &str) {
        let bin = spread(key) as usize & (self.buckets.len() - 1);
        let bucket = &mut self.buckets[bin];
        if let Some(i) = bucket.iter().position(|n| n.key == key) {
            bucket.remove(i);
            self.len -= 1;
            if let Some(mut tree) = self.trees.remove(&bin) {
                if tree.remove(i) {
                    self.trees.insert(bin, tree);
                } else {
                    *bucket = tree.into_list(std::mem::take(bucket));
                }
            }
        }
    }

    fn nodes(&self) -> impl Iterator<Item = &Node> {
        self.buckets.iter().enumerate().flat_map(|(bin, bucket)| {
            let tree = self.trees.get(&bin);
            (0..bucket.len()).map(move |at| &bucket[tree.map_or(at, |t| t.index(at))])
        })
    }

    fn resize(&mut self) {
        let old_capacity = self.buckets.len();
        self.buckets.resize_with(2 * old_capacity, Vec::new);
        for low in 0..old_capacity {
            let high = low + old_capacity;
            let bucket = &mut self.buckets[low];
            if bucket.is_empty() {
                continue;
            }
            let upper = |node: &Node| (node.hash as usize & old_capacity) != 0;
            if bucket.iter().all(|node| upper(node) == upper(&bucket[0])) {
                let to = if upper(&bucket[0]) { high } else { low };
                if let Some(tree) = self.trees.remove(&low) {
                    if bucket.len() > 6 {
                        self.trees.insert(to, tree);
                    } else {
                        *bucket = tree.into_list(std::mem::take(bucket));
                    }
                }
                self.buckets.swap(low, to);
                continue;
            }
            // 只有分到两边时才按原链顺序重建，短的一边退回普通桶。
            // Only split trees rebuild from linked order. Short sides revert to lists.
            let tree = self.trees.remove(&low);
            let old = std::mem::take(bucket);
            if let Some(tree) = tree {
                for node in tree.into_list(old) {
                    self.buckets[if upper(&node) { high } else { low }].push(node);
                }
                for bin in [low, high] {
                    if self.buckets[bin].len() > 6 {
                        self.trees.insert(bin, Tree::build(&self.buckets[bin]));
                    }
                }
            } else {
                for node in old {
                    self.buckets[if upper(&node) { high } else { low }].push(node);
                }
            }
        }
    }
}

/// `String.hashCode()` 再做 `HashMap.hash` 的扰动 `h ^ (h >>> 16)`。
///
/// `String.hashCode()` then `HashMap.hash`, which is `h ^ (h >>> 16)`.
fn spread(key: &str) -> u32 {
    let mut hash: i32 = 0;
    for unit in key.encode_utf16() {
        hash = hash.wrapping_mul(31).wrapping_add(i32::from(unit));
    }
    let hash = hash as u32;
    hash ^ (hash >> 16)
}

#[cfg(test)]
mod tests {
    use super::hash_set_order;

    #[test]
    fn a_tree_bin_moves_the_root_and_inserts_after_the_parent() {
        let keys: Vec<String> = (0..16)
            .map(|i| {
                (0..4)
                    .rev()
                    .map(|bit| if i & (1 << bit) == 0 { "Aa" } else { "BB" })
                    .collect()
            })
            .collect();
        assert_eq!(
            iteration_order(&keys),
            [3, 0, 1, 2, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15]
        );
    }

    #[test]
    fn deleting_a_tree_root_keeps_the_successor_at_the_front() {
        let keys: Vec<String> = (0..16)
            .map(|i| {
                (0..4)
                    .rev()
                    .map(|bit| if i & (1 << bit) == 0 { "Aa" } else { "BB" })
                    .collect()
            })
            .collect();
        let mut capacity = super::TagCapacity::default();
        let mut tags = capacity.reload(keys.clone());
        capacity.remove(&mut tags, &keys[3]);
        assert_eq!(tags[0], keys[4]);
        assert!(!tags.contains(&keys[3]));
        for tag in &keys {
            capacity.remove(&mut tags, tag);
        }
        assert!(tags.is_empty());
        assert!(capacity.tree_map.is_none());
        assert_eq!(capacity.size, 64);
    }

    #[test]
    fn hash_set_order_drops_duplicates_and_follows_buckets() {
        let values = ["b", "a", "b", "c"].map(str::to_owned).to_vec();
        // "a" / "b" / "c" 的哈希是 97 / 98 / 99，16 个桶里按桶号排。
        // The hashes of "a" / "b" / "c" are 97 / 98 / 99, ordered by bucket out of 16.
        assert_eq!(hash_set_order(values), ["a", "b", "c"]);
        assert!(hash_set_order(Vec::new()).is_empty());
    }

    use super::iteration_order;

    /// 答案来自真的 `java.util.HashMap`（Java 26）。
    #[test]
    fn string_keys_follow_java_hash_map() {
        let keys = ["items", "count", "components", "predicates"].map(str::to_owned);
        let order = iteration_order(&keys);
        let ordered: Vec<&str> = order.iter().map(|&index| keys[index].as_str()).collect();
        assert_eq!(ordered, ["components", "predicates", "count", "items"]);
    }
}
