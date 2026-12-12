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
    let order = iteration_order(&values);
    let mut taken: Vec<Option<String>> = values.into_iter().map(Some).collect();
    order
        .into_iter()
        .filter_map(|index| taken.get_mut(index).and_then(Option::take))
        .collect()
}

/// 实体标签集合的桶数只增不减，和存档里的字符串列表分开保存。
/// Entity tag buckets survive removals and are separate from the saved strings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct TagCapacity(u16);

impl TagCapacity {
    /// 记录从存档或另一份集合接手的标签。最多 1024 个标签。
    /// Account for tags loaded from a save or another set. Entities hold up to 1024.
    pub fn observe(&mut self, tags: &[String]) {
        if tags.is_empty() {
            return;
        }
        let mut size = usize::from(self.0).max(INITIAL_CAPACITY);
        while size < 2048 && tags.len() > size * LOAD_NUMERATOR / LOAD_DENOMINATOR {
            size *= 2;
        }
        // 桶满时先扩容，达到 64 个桶后才会树化。
        // A crowded bucket grows the table first, up to 64 buckets.
        while size < MIN_TREEIFY_CAPACITY && tags.len() > TREEIFY_THRESHOLD {
            let mut counts = [0u8; MIN_TREEIFY_CAPACITY / 2];
            if !tags.iter().any(|tag| {
                let bin = &mut counts[spread(tag) as usize & (size - 1)];
                *bin += 1;
                usize::from(*bin) > TREEIFY_THRESHOLD
            }) {
                break;
            }
            size *= 2;
        }
        self.0 = size as u16;
    }

    /// 将已去重的标签按当前桶序排列，同桶保留原顺序。
    /// Place unique tags in bucket order, preserving order within each bucket.
    pub fn order(&mut self, tags: &mut [String]) {
        self.observe(tags);
        let mask = usize::from(self.0).saturating_sub(1);
        tags.sort_by_key(|tag| spread(tag) as usize & mask);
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

#[derive(Default)]
struct StringMap {
    buckets: Vec<Vec<Node>>,
    trees: std::collections::BTreeMap<usize, Tree>,
    len: usize,
}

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
        self.buckets.iter().enumerate().flat_map(|(bin, bucket)| {
            let tree = self.trees.get(&bin);
            (0..bucket.len()).map(move |at| bucket[tree.map_or(at, |t| t.index(at))].index)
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
                if let Some(tree) = self.trees.remove(&low)
                    && bucket.len() > 6
                {
                    self.trees.insert(to, tree);
                }
                self.buckets.swap(low, to);
                continue;
            }
            // 只有分到两边时才按原链顺序重建，短的一边退回普通桶。
            // Only split trees rebuild from linked order. Short sides revert to lists.
            let tree = self.trees.remove(&low);
            let old = std::mem::take(bucket);
            if let Some(tree) = tree {
                let mut nodes: Vec<_> = old.into_iter().map(Some).collect();
                for pos in 0..nodes.len() {
                    if let Some(node) = nodes[tree.index(pos)].take() {
                        self.buckets[if upper(&node) { high } else { low }].push(node);
                    }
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
