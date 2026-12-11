//! 管理名单在官方 `StoredUserList.map` 里的遍历顺序。
//!
//! 官方每份名单是 `Maps.newHashMap()` 建的 `HashMap<String, V>`，键是 UUID 文本（玩家名单）
//! 或 IP。名单文件（`save` 遍历 `map.values()`）、`/banlist`（`getEntries`）和
//! `/whitelist list`（`getUserList`）都按它的遍历顺序：先按桶号，同一个桶里按放进去的先后
//! （新键接在链表末尾，扩容拆分时保持相对顺序）。桶数组第一次放入时是 16，元素数超过
//! 0.75 倍时翻倍，删掉元素和 `clear()` 都不缩。
//!
//! The iteration order of the admin lists in vanilla `StoredUserList.map`.
//!
//! Each vanilla list is a `HashMap<String, V>` from `Maps.newHashMap()`, keyed by the UUID text
//! (player lists) or the IP. The list files (`save` walks `map.values()`), `/banlist`
//! (`getEntries`) and `/whitelist list` (`getUserList`) all follow its iteration order: by
//! bucket, then by insertion within a bucket (new keys go to the chain's tail and a resize split
//! keeps the relative order). The bucket array is 16 on the first put and doubles once the size
//! exceeds 0.75 of it; neither removal nor `clear()` shrinks it.

use std::collections::HashMap;

/// 官方 `HashMap` 第一次放入时的桶数组长度。
///
/// The bucket array length on vanilla `HashMap`'s first put.
const INITIAL_CAPACITY: usize = 16;

/// 一份名单在官方 `HashMap` 里的遍历顺序。
///
/// The iteration order of one list in vanilla's `HashMap`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HashOrder {
    /// 键 → 放进去的序号。
    ///
    /// Key → insertion sequence number.
    inserted: HashMap<String, u64>,
    next: u64,
    /// 桶数组长度；还没放过东西时是 0。
    ///
    /// The bucket array length; 0 before anything was put.
    capacity: usize,
}

impl HashOrder {
    /// 按这些键依次放进一张新表（官方开服时 `load` 进一张新建的 `HashMap`）。
    ///
    /// Put these keys in turn into a fresh map (vanilla `load`s into a new `HashMap` at
    /// start-up).
    pub fn loaded<'a>(keys: impl IntoIterator<Item = &'a str>) -> Self {
        let mut order = Self::default();
        for key in keys {
            order.insert(key);
        }
        order
    }

    /// `map.put`：新键排到它那个桶的末尾；已有的键只换值，位置不变。
    ///
    /// `map.put`: a new key goes to the tail of its bucket; an existing key only gets its value
    /// replaced and keeps its place.
    pub fn insert(&mut self, key: &str) {
        if self.inserted.contains_key(key) {
            return;
        }
        if self.capacity == 0 {
            self.capacity = INITIAL_CAPACITY;
        }
        self.inserted.insert(key.to_owned(), self.next);
        self.next += 1;
        // `putVal`：`++size > threshold` 时 `resize()`，`threshold` 是容量的 0.75 倍。
        if self.inserted.len() > self.capacity / 4 * 3 {
            self.capacity *= 2;
        }
    }

    /// `map.remove`：桶数组不缩。
    ///
    /// `map.remove`: the bucket array does not shrink.
    pub fn remove(&mut self, key: &str) {
        self.inserted.remove(key);
    }

    /// `StoredUserList.load`：`map.clear()`（桶数组不缩）后按文件顺序放回去。
    ///
    /// `StoredUserList.load`: `map.clear()` (the bucket array stays) and put the file's entries
    /// back in order.
    pub fn reload<'a>(&mut self, keys: impl IntoIterator<Item = &'a str>) {
        self.inserted.clear();
        for key in keys {
            self.insert(key);
        }
    }

    /// 按官方遍历顺序排好。不在表里的键（直接改了名单、没记顺序的）排在最后，保持原来的
    /// 先后。
    ///
    /// Sort into vanilla's iteration order. Keys missing from the order (lists changed without
    /// recording it) go last, keeping their relative order.
    pub fn sort<T>(&self, items: &mut [T], key: impl Fn(&T) -> String) {
        items.sort_by_cached_key(|item| self.rank(&key(item)));
    }

    fn rank(&self, key: &str) -> (usize, u64) {
        match self.inserted.get(key) {
            Some(&sequence) => (bucket(key, self.capacity), sequence),
            None => (usize::MAX, u64::MAX),
        }
    }
}

/// `HashMap.hash(key) & (n - 1)`：`String.hashCode` 按 UTF-16 码元算，再把高 16 位折进来。
///
/// `HashMap.hash(key) & (n - 1)`: `String.hashCode` over UTF-16 code units, with the high 16
/// bits folded in.
fn bucket(key: &str, capacity: usize) -> usize {
    let hash = key.encode_utf16().fold(0_i32, |hash, unit| {
        hash.wrapping_mul(31).wrapping_add(i32::from(unit))
    });
    let spread = (hash as u32) ^ ((hash as u32) >> 16);
    spread as usize & capacity.saturating_sub(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sorted(order: &HashOrder, keys: &[&str]) -> Vec<String> {
        let mut items: Vec<String> = keys.iter().map(|key| (*key).to_owned()).collect();
        order.sort(&mut items, Clone::clone);
        items
    }

    /// 和 `java.util.HashMap` 的 `keySet()` 顺序对照（值取自 Java 25：
    /// `new HashMap<>()` 依次 `put` 这些键后的遍历顺序）。
    ///
    /// Against `java.util.HashMap`'s `keySet()` order (values from Java 25: the iteration
    /// order after `put`ting these keys into a `new HashMap<>()` in turn).
    #[test]
    fn follows_java_hash_map_iteration() {
        let keys = ["10.0.0.1", "127.0.0.1", "192.168.1.20", "Aa", "BB", "a"];
        let order = HashOrder::loaded(keys);
        assert_eq!(
            sorted(&order, &keys),
            ["Aa", "BB", "a", "192.168.1.20", "10.0.0.1", "127.0.0.1"]
        );
    }

    /// 扩到 32 后删掉大半再放新键：Java 的结果是 `[k11, k10, k12, z]`。
    ///
    /// Grown to 32, mostly removed, then a new key: Java gives `[k11, k10, k12, z]`.
    #[test]
    fn keeps_the_grown_table_after_removals() {
        let mut order = HashOrder::default();
        for index in 0..13 {
            order.insert(&format!("k{index}"));
        }
        for index in 0..10 {
            order.remove(&format!("k{index}"));
        }
        order.insert("z");
        assert_eq!(
            sorted(&order, &["k10", "k11", "k12", "z"]),
            ["k11", "k10", "k12", "z"]
        );
    }

    /// 超过 12 个时桶数组翻到 32，删到少于 12 个也不缩回。
    ///
    /// Past 12 entries the bucket array doubles to 32 and stays there after removals.
    #[test]
    fn grows_past_twelve_and_never_shrinks() {
        let mut order = HashOrder::default();
        for index in 0..13 {
            order.insert(&format!("k{index}"));
        }
        assert_eq!(order.capacity, 32);
        for index in 0..10 {
            order.remove(&format!("k{index}"));
        }
        assert_eq!(order.capacity, 32);
        order.reload(["x"]);
        assert_eq!(order.capacity, 32);
        assert_eq!(HashOrder::loaded(["x"]).capacity, 16);
    }
}
