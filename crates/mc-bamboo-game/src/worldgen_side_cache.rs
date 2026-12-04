//! 挂在一份地形快照旁边的派生数据缓存。
//!
//! 一块 CARVERS 地形（`Arc<GeneratedChunk>`，不可变）会被周围 9 个区块的地物视图和
//! 9 个区块的光照视图各读一遍；从它的方块整块扫出来的东西（地物用的高度图、光照用的
//! 段）每个视图都一样，算一次留着就行。键是「配置 + 坐标 + 这个 `Arc` 的地址」：同一
//! 位置的另一份地形（带不带结构修整、读盘来的）是另一个条目。条目里留一个 `Weak`，
//! 表里还有它时这个地址不会被别的地形重用，也没人能就地改这份地形。
//!
//! Caches for data derived from one terrain snapshot. A CARVERS terrain
//! (`Arc<GeneratedChunk>`, immutable) is read by the feature views and the light
//! views of the nine chunks around it; whatever a whole-chunk scan of its blocks
//! yields (feature heightmaps, light sections) is the same for each view, so it is
//! computed once and kept. The key is "config + position + this `Arc`'s address":
//! another terrain at the same position (with or without structure adaptation,
//! or loaded from disk) is another entry. Each entry keeps a `Weak`, so while it
//! is cached the address cannot be reused by another terrain and nobody can
//! mutate this terrain in place.

use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex, OnceLock, Weak},
};

use crate::{
    world_options::WorldGenConfig,
    worldgen::GeneratedChunk,
    worldgen_features::{FeatureCacheKey, feature_cache_key},
};

type Key = (FeatureCacheKey, usize);
type Slot<T> = Arc<OnceLock<Result<Arc<T>, String>>>;

struct Entry<T> {
    slot: Slot<T>,
    _terrain: Weak<GeneratedChunk>,
}

struct Inner<T> {
    entries: HashMap<Key, Entry<T>>,
    order: VecDeque<Key>,
}

/// 一张按地形快照存 `T` 的表，最多留 `capacity` 条，先放进去的先淘汰。淘汰只影响
/// 速度：`T` 是地形方块的纯函数。
///
/// A table of `T` per terrain snapshot holding at most `capacity` entries, evicted
/// in insertion order. Eviction only costs time: `T` is a pure function of the
/// terrain blocks.
pub(crate) struct TerrainSideCache<T> {
    inner: OnceLock<Mutex<Inner<T>>>,
    capacity: usize,
}

impl<T> TerrainSideCache<T> {
    pub(crate) const fn new(capacity: usize) -> Self {
        Self {
            inner: OnceLock::new(),
            capacity,
        }
    }

    fn inner(&self) -> &Mutex<Inner<T>> {
        self.inner.get_or_init(|| {
            Mutex::new(Inner {
                entries: HashMap::new(),
                order: VecDeque::new(),
            })
        })
    }

    /// 取 `terrain` 的那一份，没有就用 `compute` 算。锁内只查表、放占位，计算在锁外；
    /// 别的线程正在算同一份时在它的占位上等，拿到同一个 `Arc`。失败的结果不留在表里。
    ///
    /// The entry of `terrain`, computed with `compute` when absent. The lock covers
    /// only the lookup and the placeholder; computing happens outside it, and a
    /// thread asking for an entry being computed waits on its placeholder and
    /// receives the same `Arc`. A failed result is not kept.
    pub(crate) fn get_or_compute(
        &self,
        config: &WorldGenConfig,
        x: i32,
        z: i32,
        terrain: &Arc<GeneratedChunk>,
        compute: impl FnOnce() -> Result<T, String>,
    ) -> Result<Arc<T>, String> {
        crate::worldgen_cache::touch();
        let key = (
            feature_cache_key(config, x, z),
            Arc::as_ptr(terrain) as usize,
        );
        let compute = || compute().map(Arc::new);
        let Ok(mut inner) = self.inner().lock() else {
            return compute();
        };
        let (slot, evicted) = if let Some(entry) = inner.entries.get(&key) {
            (Arc::clone(&entry.slot), None)
        } else {
            let slot: Slot<T> = Arc::new(OnceLock::new());
            let evicted = if inner.entries.len() >= self.capacity {
                inner
                    .order
                    .pop_front()
                    .and_then(|first| inner.entries.remove(&first))
            } else {
                None
            };
            inner.order.push_back(key.clone());
            inner.entries.insert(
                key.clone(),
                Entry {
                    slot: Arc::clone(&slot),
                    _terrain: Arc::downgrade(terrain),
                },
            );
            (slot, evicted)
        };
        drop(inner);
        drop(evicted);
        let result = slot.get_or_init(compute).clone();
        if result.is_err()
            && let Ok(mut inner) = self.inner().lock()
            && inner
                .entries
                .get(&key)
                .is_some_and(|entry| Arc::ptr_eq(&entry.slot, &slot))
        {
            inner.entries.remove(&key);
            inner.order.retain(|queued| *queued != key);
        }
        result
    }

    /// 清空（冷启动计时、空闲释放）。条目在锁外析构。
    ///
    /// Empty the table (cold-start timing, idle release); entries drop outside the
    /// lock.
    pub(crate) fn clear(&self) {
        let Some(inner) = self.inner.get() else {
            return;
        };
        let old = {
            let Ok(mut inner) = inner.lock() else {
                return;
            };
            (
                std::mem::take(&mut inner.entries),
                std::mem::take(&mut inner.order),
            )
        };
        drop(old);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    fn terrain(config: &WorldGenConfig) -> Arc<GeneratedChunk> {
        crate::worldgen_features::cached_generate_chunk_with_structures(config, 0, 0).unwrap()
    }

    /// 同一份地形只算一次；内容一样但不是同一个 `Arc` 的地形是另一个条目；
    /// 失败不留在表里；满了以后先放进去的先淘汰。
    ///
    /// One terrain is computed once; an equal terrain behind another `Arc` is
    /// another entry; failures are not kept; when full the oldest entry goes first.
    #[test]
    fn entries_follow_the_terrain_snapshot() {
        let config = WorldGenConfig::flat_template();
        let cache: TerrainSideCache<usize> = TerrainSideCache::new(2);
        let calls = AtomicUsize::new(0);
        let count = |cache: &TerrainSideCache<usize>, x: i32, terrain: &Arc<GeneratedChunk>| {
            cache
                .get_or_compute(&config, x, 0, terrain, || {
                    Ok(calls.fetch_add(1, Ordering::Relaxed))
                })
                .unwrap()
        };
        let first = terrain(&config);
        let a = count(&cache, 0, &first);
        let b = count(&cache, 0, &first);
        assert!(Arc::ptr_eq(&a, &b));
        assert_eq!(calls.load(Ordering::Relaxed), 1);

        let copy = Arc::new((*first).clone());
        let c = count(&cache, 0, &copy);
        assert_ne!(*a, *c);
        assert_eq!(calls.load(Ordering::Relaxed), 2);

        let failed = cache.get_or_compute(&config, 5, 0, &first, || Err("no".to_owned()));
        assert_eq!(failed.unwrap_err(), "no");
        // 失败的那次占过第三个位置、挤掉了最早的条目；它自己也不留。
        // The failure took the third place and evicted the oldest entry; it is
        // not kept either.
        let retried = count(&cache, 5, &first);
        assert_eq!(*retried, 2);
        let again = count(&cache, 0, &first);
        assert_eq!(*again, 3, "the oldest entry was evicted and recomputed");

        cache.clear();
        let after_clear = count(&cache, 5, &first);
        assert_eq!(*after_clear, 4);
    }
}
