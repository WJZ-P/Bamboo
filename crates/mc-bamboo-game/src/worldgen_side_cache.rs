//! 挂在一份地形快照旁边的派生数据缓存。
//!
//! 一块 CARVERS 地形（`Arc<GeneratedChunk>`，不可变）会被周围 9 个区块的地物视图和
//! 9 个区块的光照视图各读一遍；从它的方块整块扫出来的东西（地物用的高度图、光照用的
//! 段）每个视图都一样，算一次留着就行。键是「配置 + 坐标 + 这份地形的身份」：地形缓存
//! 交出的按版本号认（[`terrain_version`]），同一个版本从冷层解码出来是另一个 `Arc`，
//! 内容却一样，照样共享；别的地形（读盘来的、绕开缓存现算的）按 `Arc` 地址认，条目里
//! 留一个 `Weak`，表里还有它时这个地址不会被别的地形重用。同一位置的另一份地形（带不带
//! 结构修整、另一个版本、读盘来的）是另一个条目。
//!
//! Caches for data derived from one terrain snapshot. A CARVERS terrain
//! (`Arc<GeneratedChunk>`, immutable) is read by the feature views and the light
//! views of the nine chunks around it; whatever a whole-chunk scan of its blocks
//! yields (feature heightmaps, light sections) is the same for each view, so it is
//! computed once and kept. The key is "config + position + this terrain's
//! identity": terrain handed out by the terrain cache is known by its version
//! ([`terrain_version`]), so a copy of one version decoded from the cold tier,
//! another `Arc` with the same content, still shares the entry; any other terrain
//! (loaded from disk, generated around the cache) is known by its `Arc` address,
//! and the entry keeps a `Weak` so the address cannot be reused by another
//! terrain while it is cached. Another terrain at the same position (with or
//! without structure adaptation, another version, loaded from disk) is another
//! entry.

use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex, OnceLock, Weak},
};

use crate::{
    world_options::WorldGenConfig,
    worldgen::{GeneratedChunk, terrain_version},
    worldgen_features::{FeatureCacheKey, feature_cache_key},
};

/// 一份地形快照在表里的身份。
/// A terrain snapshot's identity in the table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Snapshot {
    /// 地形缓存交出的这个版本。
    /// This version of the terrain cache's output.
    Version(u64),
    /// 不是地形缓存交出的，按 `Arc` 地址认。
    /// Not from the terrain cache, known by its `Arc` address.
    Address(usize),
}

type Key = (FeatureCacheKey, Snapshot);
type Slot<T> = Arc<OnceLock<Result<Arc<T>, String>>>;

/// 一个视图的 9 格都取过。
/// Every one of a view's nine cells has taken the entry.
const ALL_VIEWS: u16 = (1 << 9) - 1;

struct Entry<T> {
    slot: Slot<T>,
    /// 放进表时的序号，跳过 `order` 里同一个键的旧记录用。
    /// Insertion stamp, to skip stale `order` records of the same key.
    stamp: u64,
    /// 按地址认的条目留着它，表里还有这一条时地址不会被重用。
    /// Kept for an entry known by address so the address is not reused meanwhile.
    _terrain: Option<Weak<GeneratedChunk>>,
    /// 哪几个以它为邻格的视图已经取过（见 [`TerrainSideCache::get_or_compute_in_view`]）。
    /// Which of the views around it have taken it (see
    /// [`TerrainSideCache::get_or_compute_in_view`]).
    viewed: u16,
}

struct Inner<T> {
    entries: HashMap<Key, Entry<T>>,
    order: VecDeque<(Key, u64)>,
    next_stamp: u64,
    /// 上次 [`TerrainSideCache::release_stale`] 时的 `next_stamp`。
    /// `next_stamp` at the last [`TerrainSideCache::release_stale`].
    swept: u64,
}

impl<T> Inner<T> {
    /// 按放进去的先后丢掉最旧的一条（跳过已经不在表里的旧记录）。
    /// Drop the oldest entry in insertion order, skipping stale records.
    fn evict_oldest(&mut self) -> Option<Entry<T>> {
        while let Some((key, stamp)) = self.order.pop_front() {
            if self
                .entries
                .get(&key)
                .is_some_and(|entry| entry.stamp == stamp)
            {
                return self.entries.remove(&key);
            }
        }
        None
    }

    /// 给一条记上取过它的视图；周围 9 个视图都取过就删掉它，交回调用方在锁外释放。
    /// Mark the views that took an entry; once all nine around it did, remove it
    /// and hand it back to be freed outside the lock.
    fn mark_viewed(&mut self, key: &Key, viewed: u16) -> Option<Entry<T>> {
        let entry = self.entries.get_mut(key)?;
        entry.viewed |= viewed;
        if entry.viewed != ALL_VIEWS {
            return None;
        }
        let dropped = self.entries.remove(key);
        self.compact_order();
        dropped
    }

    /// 按视图用完删掉的条目在 `order` 里留着旧记录；攒多了压一遍。
    /// Entries dropped once every view took them leave stale `order` records;
    /// compact them when they pile up.
    fn compact_order(&mut self) {
        if self.order.len() > 2 * self.entries.len() + 64 {
            let entries = &self.entries;
            self.order
                .retain(|(key, stamp)| entries.get(key).is_some_and(|entry| entry.stamp == *stamp));
        }
    }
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
                next_stamp: 0,
                swept: 0,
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
        self.lookup(config, x, z, terrain, None, compute)
    }

    /// 和 [`get_or_compute`](Self::get_or_compute) 一样，但这次是以 `(x, z)` 为第
    /// `view_cell` 格（0..9）的那个 3×3 视图来取；周围 9 个视图都取过以后这一条就没人
    /// 再要，当场删掉。
    ///
    /// Like [`get_or_compute`](Self::get_or_compute), taken by the 3×3 view that
    /// has `(x, z)` as its cell `view_cell` (0..9); once all nine views around it
    /// have taken the entry nobody needs it any more and it is dropped.
    pub(crate) fn get_or_compute_in_view(
        &self,
        config: &WorldGenConfig,
        x: i32,
        z: i32,
        terrain: &Arc<GeneratedChunk>,
        view_cell: usize,
        compute: impl FnOnce() -> Result<T, String>,
    ) -> Result<Arc<T>, String> {
        debug_assert!(view_cell < 9);
        self.lookup(config, x, z, terrain, Some(view_cell), compute)
    }

    /// 地形缓存里版本号为 `version` 的那份地形的条目，已经算好时交出它（同样记上
    /// 第 `view_cell` 格的视图），不用先拿到地形；没有或者还在算时是 `None`。
    ///
    /// The entry of the terrain cache's terrain of `version`, handed out (and
    /// marked for the view's cell `view_cell` as usual) when already computed,
    /// without needing the terrain itself; `None` when absent or still computing.
    pub(crate) fn get_ready_in_view(
        &self,
        config: &WorldGenConfig,
        x: i32,
        z: i32,
        version: u64,
        view_cell: usize,
    ) -> Option<Arc<T>> {
        debug_assert!(view_cell < 9);
        let key = (feature_cache_key(config, x, z), Snapshot::Version(version));
        let mut inner = self.inner().lock().ok()?;
        let Some(Ok(value)) = inner.entries.get(&key)?.slot.get() else {
            return None;
        };
        let value = Arc::clone(value);
        let dropped = inner.mark_viewed(&key, 1 << view_cell);
        drop(inner);
        drop(dropped);
        Some(value)
    }

    fn lookup(
        &self,
        config: &WorldGenConfig,
        x: i32,
        z: i32,
        terrain: &Arc<GeneratedChunk>,
        view_cell: Option<usize>,
        compute: impl FnOnce() -> Result<T, String>,
    ) -> Result<Arc<T>, String> {
        crate::worldgen_cache::touch();
        let (snapshot, weak) = match terrain_version(terrain) {
            Some(version) => (Snapshot::Version(version), None),
            None => (
                Snapshot::Address(Arc::as_ptr(terrain) as usize),
                Some(Arc::downgrade(terrain)),
            ),
        };
        let key = (feature_cache_key(config, x, z), snapshot);
        let viewed = view_cell.map_or(0, |cell| 1 << cell);
        let compute = || compute().map(Arc::new);
        let Ok(mut inner) = self.inner().lock() else {
            return compute();
        };
        let (slot, dropped) = if let Some(entry) = inner.entries.get(&key) {
            let slot = Arc::clone(&entry.slot);
            (slot, inner.mark_viewed(&key, viewed))
        } else {
            let slot: Slot<T> = Arc::new(OnceLock::new());
            // 条数上限和地形缓存一起随玩家数放大。
            // The entry limit grows with the player count, like the terrain cache.
            let capacity = crate::worldgen_cache::scaled(self.capacity);
            let dropped = if inner.entries.len() >= capacity {
                inner.evict_oldest()
            } else {
                None
            };
            let stamp = inner.next_stamp;
            inner.next_stamp = stamp.wrapping_add(1);
            inner.order.push_back((key.clone(), stamp));
            inner.entries.insert(
                key.clone(),
                Entry {
                    slot: Arc::clone(&slot),
                    stamp,
                    _terrain: weak,
                    viewed,
                },
            );
            (slot, dropped)
        };
        drop(inner);
        drop(dropped);
        let result = slot.get_or_init(compute).clone();
        if result.is_err()
            && let Ok(mut inner) = self.inner().lock()
            && inner
                .entries
                .get(&key)
                .is_some_and(|entry| Arc::ptr_eq(&entry.slot, &slot))
        {
            inner.entries.remove(&key);
        }
        result
    }

    /// 丢掉上一次调用时就已经在表里的条目（正在算的除外），所以一条至少留够两次调用的
    /// 间隔。最外几圈的条目要等玩家走过来才凑齐 9 个视图，留着不如到时候重算。
    ///
    /// Drop the entries that were already here at the previous call (except ones
    /// still computing), so an entry lives for at least the interval between two
    /// calls. Entries of the outermost rings only collect their nine views once a
    /// player walks that way; recomputing them then beats keeping them.
    pub(crate) fn release_stale(&self) {
        let Some(inner) = self.inner.get() else {
            return;
        };
        let stale: Vec<Entry<T>> = {
            let Ok(mut inner) = inner.lock() else {
                return;
            };
            let before = inner.swept;
            inner.swept = inner.next_stamp;
            let stale = inner
                .entries
                .extract_if(|_, entry| entry.stamp < before && entry.slot.get().is_some())
                .map(|(_, entry)| entry)
                .collect();
            inner.compact_order();
            stale
        };
        drop(stale);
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

    /// 同一个版本的另一份（从冷层解码出来的）共用一条；同一位置的另一个版本、不是地形
    /// 缓存交出的地形各是一条。
    ///
    /// Another copy of one version (decoded from the cold tier) shares the entry;
    /// another version at the same position and terrain the terrain cache did not
    /// hand out are entries of their own.
    #[test]
    fn entries_follow_the_terrain_version() {
        let config = WorldGenConfig::flat_template();
        let cache: TerrainSideCache<usize> = TerrainSideCache::new(8);
        let calls = AtomicUsize::new(0);
        let count = |terrain: &Arc<GeneratedChunk>| {
            *cache
                .get_or_compute(&config, 0, 0, terrain, || {
                    Ok(calls.fetch_add(1, Ordering::Relaxed))
                })
                .unwrap()
        };
        let first = terrain(&config);
        let decoded = crate::worldgen::same_version_copy(&first);
        assert!(!Arc::ptr_eq(&first, &decoded));
        assert_eq!(count(&first), 0);
        assert_eq!(
            count(&decoded),
            0,
            "a copy of the same version shares the entry"
        );
        let recomputed = crate::worldgen::new_version_copy(&first);
        assert_eq!(count(&recomputed), 1, "another version is another entry");
        let outside = Arc::new((*first).clone());
        assert_eq!(
            count(&outside),
            2,
            "terrain from elsewhere is another entry"
        );
        assert_eq!(count(&outside), 2);
        assert_eq!(count(&decoded), 0);
    }

    /// 周围 9 个视图都取过就删；只差一个时还留着。
    ///
    /// The entry goes once all nine views around it took it, and stays while one
    /// is still missing.
    #[test]
    fn an_entry_goes_once_every_view_took_it() {
        let config = WorldGenConfig::flat_template();
        let cache: TerrainSideCache<usize> = TerrainSideCache::new(8);
        let calls = AtomicUsize::new(0);
        let first = terrain(&config);
        let take = |cell| {
            *cache
                .get_or_compute_in_view(&config, 0, 0, &first, cell, || {
                    Ok(calls.fetch_add(1, Ordering::Relaxed))
                })
                .unwrap()
        };
        for cell in [0, 1, 2, 3, 5, 6, 7, 8] {
            assert_eq!(take(cell), 0);
        }
        assert_eq!(take(0), 0, "a view taking it again does not count twice");
        assert_eq!(take(4), 0, "the ninth view still receives the entry");
        assert_eq!(take(4), 1, "after the ninth view it is gone");
        // 删掉的条目不再占表里的位置：再放 7 条，8 条都还在。
        // The dropped entry no longer takes a place: seven more fit and all
        // eight stay.
        let others: Vec<usize> = (1..8)
            .map(|x| {
                *cache
                    .get_or_compute(&config, x, 0, &first, || {
                        Ok(calls.fetch_add(1, Ordering::Relaxed))
                    })
                    .unwrap()
            })
            .collect();
        assert_eq!(others, (2..9).collect::<Vec<_>>());
        assert_eq!(take(4), 1, "eight entries fit in a table of eight");
    }

    /// 并发下同一个版本只算一次，各线程拿到同一个 `Arc`，哪怕手里是不同的地形 `Arc`。
    ///
    /// Under concurrency one version is computed once and every thread receives
    /// the same `Arc`, even when each holds a different terrain `Arc`.
    #[test]
    fn concurrent_requests_for_one_version_compute_once() {
        let config = WorldGenConfig::flat_template();
        let cache: TerrainSideCache<usize> = TerrainSideCache::new(8);
        let calls = AtomicUsize::new(0);
        let first = terrain(&config);
        let copies: Vec<_> = (0..8)
            .map(|_| crate::worldgen::same_version_copy(&first))
            .collect();
        let barrier = std::sync::Barrier::new(copies.len());
        let results: Vec<Arc<usize>> = std::thread::scope(|scope| {
            let handles: Vec<_> = copies
                .iter()
                .enumerate()
                .map(|(cell, copy)| {
                    let (cache, config, calls, barrier) = (&cache, &config, &calls, &barrier);
                    scope.spawn(move || {
                        barrier.wait();
                        cache
                            .get_or_compute_in_view(config, 0, 0, copy, cell, || {
                                calls.fetch_add(1, Ordering::Relaxed);
                                std::thread::sleep(std::time::Duration::from_millis(20));
                                Ok(7)
                            })
                            .unwrap()
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|handle| handle.join().unwrap())
                .collect()
        });
        assert_eq!(calls.load(Ordering::Relaxed), 1);
        assert!(
            results
                .iter()
                .all(|result| Arc::ptr_eq(result, &results[0]))
        );
    }

    /// 清扫丢掉上一次清扫时就在的条目，之后放进来的留到下一次。
    ///
    /// A sweep drops the entries present at the previous one and keeps newer ones
    /// until the next.
    #[test]
    fn a_sweep_drops_entries_from_before_the_previous_sweep() {
        let config = WorldGenConfig::flat_template();
        let cache: TerrainSideCache<i32> = TerrainSideCache::new(8);
        let terrain = terrain(&config);
        let computed = AtomicUsize::new(0);
        let get = |x: i32| {
            cache
                .get_or_compute(&config, x, 0, &terrain, || {
                    computed.fetch_add(1, Ordering::Relaxed);
                    Ok(x)
                })
                .unwrap();
            computed.swap(0, Ordering::Relaxed)
        };
        assert_eq!(get(1), 1);
        cache.release_stale();
        assert_eq!(get(1), 0, "younger than one interval");
        assert_eq!(get(2), 1);
        cache.release_stale();
        assert_eq!(get(2), 0);
        assert_eq!(get(1), 1, "dropped by the second sweep");
    }
}
