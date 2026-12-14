//! 一个区块的 quart 群系格（`ChunkStatus.BIOMES` 的产物）的缓存。
//!
//! 生成一块地形要先算 3×3 共 9 块的群系格，所以每块的群系格会被周围 9 个中心各要一次。
//! 群系格不是区块坐标的纯函数：R 树查找带着「上一次命中的叶子」当初始候选，平局时上一次
//! 赢（见 [`crate::climate`]），而上一次是谁取决于前面查过哪一块。不过一块里的查询是固定
//! 顺序的一串，第一格查完以后「上一次」就是第一格命中的叶子，后面每一格都由它决定。所以
//! 整块的结果只由「区块坐标 + 第一格命中哪片叶子」决定。
//!
//! 缓存就按这个存：每块记下第一格的气候目标点，再按第一格命中的叶子各存一份结果和查完
//! 最后一格时的叶子。取的时候拿当前的「上一次」对第一格的目标点真查一次，命中的叶子有
//! 存货就直接用，并把「上一次」拨到存的那片叶子上，和从头算一遍留下的状态一样。
//!
//! A cache of one chunk's quart biome cells (the `ChunkStatus.BIOMES` output).
//!
//! Terrain for one chunk first needs the biome cells of its 3×3, so each chunk's
//! cells are requested once by each of nine centres. The cells are not a pure
//! function of the chunk position: the R-tree lookup starts from the last hit
//! leaf, which wins ties (see [`crate::climate`]), and that leaf depends on which
//! chunk was queried before. But a chunk's queries form one fixed sequence, and
//! after the first cell the last hit is the first cell's leaf, which determines
//! every later cell. The whole result is therefore a function of "chunk position
//! + the leaf the first cell hit".
//!
//! The cache stores exactly that: the first cell's climate target per chunk, and
//! per first-cell leaf one result plus the leaf left after the final cell. A
//! lookup really searches the first cell's target with the current last hit; if
//! that leaf has a stored result it is used and the last hit is moved to the
//! stored final leaf, the same state a full computation would leave.
//!
//! 一块正在从头算时，别的线程要同一块就先等它算完再查表，不重复算。
//!
//! While one thread computes a chunk from scratch, others asking for the same
//! chunk wait for it and then look the table up again instead of computing it
//! twice.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
};

use crate::climate::{ParameterList, TargetPoint};

/// 最多留多少块。一份结果约 7 KB（主世界 24 段 × 64 格），2048 块约 14 MB。一块的群系格
/// 被周围 9 份地形各要一次，多人飞行时这 9 次之间隔着一两千块别的群系计算；512 块时
/// 一半以上的群系计算是重算。
///
/// Maximum chunks kept. One result is about 7 KB (24 sections × 64 cells in the
/// overworld), so 2048 chunks are about 14 MB. A chunk's cells are requested by
/// the nine terrains around it, and in a multiplayer flight one or two thousand
/// other chunks' biomes are computed between those requests; with 512 chunks
/// more than half of all biome computations were repeats.
const CAPACITY: usize = 2048;

/// 每个 section 的 64 个 quart 格的群系 ID。
/// The biome ids of each section's 64 quart cells.
pub(crate) type Sections = Vec<Vec<u32>>;

/// 一次从头计算交出来的东西。
/// What one full computation hands back.
pub(crate) struct Computed {
    /// 第一格的气候目标点。
    /// The first cell's climate target.
    pub(crate) first_target: TargetPoint,
    /// 第一格命中的叶子。
    /// The leaf the first cell hit.
    pub(crate) first_leaf: usize,
    pub(crate) sections: Arc<Sections>,
}

struct Variant {
    first_leaf: usize,
    /// 查完最后一格时「上一次命中的叶子」。
    /// The last hit leaf after the final cell.
    final_leaf: usize,
    sections: Arc<Sections>,
}

struct Entry {
    first_target: TargetPoint,
    variants: Vec<Variant>,
}

#[derive(Default)]
struct Table {
    entries: HashMap<(i32, i32), Entry>,
    /// 进表的先后，满了从最早的开始丢。
    /// Insertion order; the oldest goes first when full.
    order: VecDeque<(i32, i32)>,
    /// 正在从头算的块。
    /// Chunks being computed from scratch.
    computing: HashSet<(i32, i32)>,
}

/// 见模块说明。一个 [`Generator`](crate::chunk::Generator) 一份（种子、噪声设置和参数表
/// 都固定），各线程共用。
///
/// See the module docs. One per [`Generator`](crate::chunk::Generator) (fixed
/// seed, noise settings and parameter list), shared by all threads.
#[derive(Default)]
pub(crate) struct BiomeCache {
    table: Mutex<Table>,
    /// 有块算完（或算失败）时通知等它的线程。
    /// Wakes the threads waiting when a chunk finishes (or fails) computing.
    finished: Condvar,
}

/// 占着「正在算」的标记，析构时（算完、出错或展开）去掉标记并叫醒等的线程。
///
/// Holds a chunk's "being computed" mark; dropping it (done, failed or
/// unwinding) clears the mark and wakes the waiting threads.
struct Computing<'a> {
    cache: &'a BiomeCache,
    key: (i32, i32),
}

impl Drop for Computing<'_> {
    fn drop(&mut self) {
        self.cache.lock().computing.remove(&self.key);
        self.cache.finished.notify_all();
    }
}

impl std::fmt::Debug for BiomeCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BiomeCache").finish_non_exhaustive()
    }
}

impl BiomeCache {
    /// 取 `(chunk_x, chunk_z)` 的群系格：有存货就用，没有就调 `compute` 从头算并存下。
    ///
    /// `compute` 必须用 `parameters` 在当前线程上按固定顺序查完这一块的每一格（这样
    /// 「上一次命中的叶子」才是它留下的）。返回值和这条线程查完之后的「上一次」，都和
    /// 不经缓存直接调 `compute` 相同。
    ///
    /// The biome cells of `(chunk_x, chunk_z)`: served from the cache when
    /// stored, otherwise computed by `compute` and stored. `compute` must look
    /// every cell of the chunk up through `parameters` on the current thread in
    /// the fixed order (so that the last hit leaf is the one it leaves). Both the
    /// returned cells and this thread's last hit afterwards equal a direct call
    /// to `compute` without the cache.
    pub(crate) fn get_or_compute<T>(
        &self,
        parameters: &ParameterList<T>,
        chunk_x: i32,
        chunk_z: i32,
        compute: impl FnOnce() -> Result<Computed, String>,
    ) -> Result<Arc<Sections>, String> {
        let key = (chunk_x, chunk_z);
        let entering = parameters.last_leaf();
        let computing = loop {
            let mut table = self.lock();
            // 别的线程正在算这一块：等它算完再查，它存下的多半就是这里要的那份。
            // Another thread is computing this chunk: wait, then look again; what
            // it stores is almost always the variant wanted here.
            while table.computing.contains(&key) {
                table = self
                    .finished
                    .wait(table)
                    .unwrap_or_else(PoisonError::into_inner);
            }
            // 锁内只拷第一格的目标点；R 树查询在锁外做。
            // Copy only the first cell's target under the lock; search outside it.
            let Some(first_target) = table.entries.get(&key).map(|entry| entry.first_target) else {
                table.computing.insert(key);
                break Computing { cache: self, key };
            };
            drop(table);
            let first_leaf = parameters.find_leaf(first_target);
            let mut table = self.lock();
            let stored = table.entries.get(&key).and_then(|entry| {
                let variant = entry
                    .variants
                    .iter()
                    .find(|variant| variant.first_leaf == first_leaf)?;
                Some((Arc::clone(&variant.sections), variant.final_leaf))
            });
            if let Some((sections, final_leaf)) = stored {
                drop(table);
                parameters.set_last_leaf(Some(final_leaf));
                return Ok(sections);
            }
            // 这片叶子开头的还没算过：把「上一次」拨回进来时的样子，从头算；查表的
            // 间隙里别的线程开始算这一块时，先回去等它。
            // No result for this first leaf yet: restore the entering last hit and
            // compute from scratch; if another thread started on this chunk in the
            // meantime, go back and wait for it first.
            parameters.set_last_leaf(entering);
            if !table.computing.contains(&key) {
                table.computing.insert(key);
                break Computing { cache: self, key };
            }
        };
        let computed = compute()?;
        let Some(final_leaf) = parameters.last_leaf() else {
            // `compute` 没查过表（不该发生）：不存，结果照样交回。
            // `compute` never searched (should not happen): return without storing.
            return Ok(computed.sections);
        };
        self.lock().insert(key, &computed, final_leaf);
        drop(computing);
        Ok(computed.sections)
    }

    /// 表里的东西在每次改动后都是完整的，锁中毒也照常用。
    /// The table is consistent after every change, so a poisoned lock is still used.
    fn lock(&self) -> MutexGuard<'_, Table> {
        self.table.lock().unwrap_or_else(PoisonError::into_inner)
    }

    #[cfg(test)]
    fn stored(&self) -> (usize, usize) {
        let table = self.lock();
        (
            table.entries.len(),
            table
                .entries
                .values()
                .map(|entry| entry.variants.len())
                .sum(),
        )
    }
}

impl Table {
    fn insert(&mut self, key: (i32, i32), computed: &Computed, final_leaf: usize) {
        if !self.entries.contains_key(&key) {
            while self.entries.len() >= CAPACITY {
                let Some(oldest) = self.order.pop_front() else {
                    break;
                };
                self.entries.remove(&oldest);
            }
            self.order.push_back(key);
        }
        let entry = self.entries.entry(key).or_insert_with(|| Entry {
            first_target: computed.first_target,
            variants: Vec::new(),
        });
        // 两条线程同时算了同一份时只留先到的（内容相同）。
        // When two threads computed the same variant keep the first (identical).
        if entry
            .variants
            .iter()
            .all(|variant| variant.first_leaf != computed.first_leaf)
        {
            entry.variants.push(Variant {
                first_leaf: computed.first_leaf,
                final_leaf,
                sections: Arc::clone(&computed.sections),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::climate::ParameterPoint;

    /// 平局很多的一张小表：温度 / 湿度各三档的 9 个格子，每格两条完全重合的条目。
    ///
    /// A small table full of ties: a 3×3 grid over temperature / humidity with
    /// two fully overlapping entries per cell.
    fn tied_parameters() -> ParameterList<u32> {
        let mut entries = Vec::new();
        for temperature in 0..3_i64 {
            for humidity in 0..3_i64 {
                for copy in 0..2 {
                    let point = ParameterPoint::from_quantized([
                        temperature * 100,
                        (temperature + 1) * 100,
                        humidity * 100,
                        (humidity + 1) * 100,
                        0,
                        0,
                        0,
                        0,
                        0,
                        0,
                        0,
                        0,
                        0,
                    ]);
                    entries.push((point, (temperature * 6 + humidity * 2 + copy) as u32));
                }
            }
        }
        ParameterList::with_children_per_node(entries, 4)
    }

    /// 一块的目标点：由坐标定下来的一串，很多落在格子的公共边上（和两边的条目都平局）。
    ///
    /// A chunk's targets: a sequence fixed by the position, many of them on the
    /// shared edges of the grid (tied between the entries on both sides).
    fn targets(chunk_x: i32, chunk_z: i32) -> Vec<TargetPoint> {
        let mut state = (chunk_x as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15)
            ^ (chunk_z as u64).wrapping_mul(0xc2b2_ae3d_27d4_eb4f)
            ^ 0x1234_5678;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        (0..12)
            .map(|_| TargetPoint {
                temperature: (next() % 7) as i64 * 50,
                humidity: (next() % 7) as i64 * 50,
                continentalness: 0,
                erosion: 0,
                depth: 0,
                weirdness: 0,
            })
            .collect()
    }

    /// 不经缓存从头查一块，四格一段。
    /// Look a chunk up from scratch without the cache, four cells per section.
    fn direct(parameters: &ParameterList<u32>, chunk_x: i32, chunk_z: i32) -> Computed {
        let targets = targets(chunk_x, chunk_z);
        let mut first_leaf = None;
        let mut cells = Vec::new();
        for &target in &targets {
            let leaf = parameters.find_leaf(target);
            first_leaf.get_or_insert(leaf);
            cells.push(*parameters.value_of(leaf));
        }
        Computed {
            first_target: targets[0],
            first_leaf: first_leaf.unwrap(),
            sections: Arc::new(cells.chunks(4).map(<[u32]>::to_vec).collect()),
        }
    }

    /// 任意顺序、任意「上一次」下，缓存交回的格子和留下的「上一次」都和从头查相同；
    /// 而且确实出现过同一块因第一格平局而存了不止一份。
    ///
    /// In any order and from any last hit, the cached cells and the last hit left
    /// behind equal a from-scratch lookup; and some chunk really did store more
    /// than one result because its first cell was tied.
    #[test]
    fn cached_cells_and_last_hit_match_a_direct_lookup() {
        let parameters = tied_parameters();
        let reference = parameters.fork();
        let cache = BiomeCache::default();
        let mut state = 0x2545_f491_4f6c_dd1d_u64;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let mut hits = 0;
        for round in 0..4000 {
            // 偶尔把两边的「上一次」拨到同一片随机叶子上或清掉，模拟别的查询插进来。
            // Now and then move both last hits to the same random leaf or clear
            // them, like unrelated lookups in between.
            match next() % 5 {
                0 => {
                    let leaf = Some((next() % 18) as usize);
                    parameters.set_last_leaf(leaf);
                    reference.set_last_leaf(leaf);
                }
                1 => {
                    parameters.reset();
                    reference.reset();
                }
                _ => {}
            }
            let (x, z) = ((next() % 6) as i32 - 3, (next() % 6) as i32 - 3);
            let expected = direct(&reference, x, z);
            let mut computed = false;
            let got = cache
                .get_or_compute(&parameters, x, z, || {
                    computed = true;
                    Ok(direct(&parameters, x, z))
                })
                .unwrap();
            hits += usize::from(!computed);
            assert_eq!(got, expected.sections, "round {round} chunk {x},{z}");
            assert_eq!(
                parameters.last_leaf(),
                reference.last_leaf(),
                "round {round} chunk {x},{z}"
            );
        }
        let (chunks, variants) = cache.stored();
        assert_eq!(chunks, 36);
        assert!(variants > chunks, "{variants} results for {chunks} chunks");
        assert!(hits > 3000, "only {hits} hits");
    }

    /// 满了从最早进表的开始丢，丢掉的再要就重新算。
    /// When full the oldest entries go first, and are recomputed when asked again.
    #[test]
    fn the_oldest_chunks_are_dropped_when_full() {
        let parameters = tied_parameters();
        let cache = BiomeCache::default();
        let mut computations = 0;
        let mut get = |x: i32| {
            cache
                .get_or_compute(&parameters, x, 0, || {
                    computations += 1;
                    Ok(direct(&parameters, x, 0))
                })
                .unwrap();
        };
        for x in 0..CAPACITY as i32 + 10 {
            parameters.reset();
            get(x);
        }
        assert_eq!(cache.stored().0, CAPACITY);
        parameters.reset();
        get(CAPACITY as i32 + 9);
        parameters.reset();
        get(0);
        drop(get);
        assert_eq!(computations, CAPACITY + 10 + 1);
    }

    /// 几条线程同时要同一块：只算一次，别的线程等它算完后拿同一份结果，「上一次」也和
    /// 从头查一样。
    ///
    /// Several threads asking for one chunk at once compute it once; the others
    /// wait and receive the same result, with the same last hit as a fresh lookup.
    #[test]
    fn concurrent_requests_for_one_chunk_compute_it_once() {
        let parameters = tied_parameters();
        let reference = parameters.fork();
        let expected = direct(&reference, 2, -1);
        let expected_leaf = reference.last_leaf();
        let cache = BiomeCache::default();
        let computations = std::sync::atomic::AtomicUsize::new(0);
        let start = std::sync::Barrier::new(4);
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    start.wait();
                    let got = cache
                        .get_or_compute(&parameters, 2, -1, || {
                            computations.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            std::thread::sleep(std::time::Duration::from_millis(50));
                            Ok(direct(&parameters, 2, -1))
                        })
                        .unwrap();
                    assert_eq!(got, expected.sections);
                    assert_eq!(parameters.last_leaf(), expected_leaf);
                });
            }
        });
        assert_eq!(computations.into_inner(), 1);
        assert_eq!(cache.stored(), (1, 1));
    }

    /// 算的那条线程失败时，等它的线程自己再算；失败的不留在表里。
    ///
    /// When the computing thread fails, a waiting thread computes on its own;
    /// the failure is not stored.
    #[test]
    fn a_waiting_thread_computes_after_a_failure() {
        let parameters = tied_parameters();
        let cache = BiomeCache::default();
        let computations = std::sync::atomic::AtomicUsize::new(0);
        let start = std::sync::Barrier::new(2);
        let results: Vec<_> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..2)
                .map(|_| {
                    scope.spawn(|| {
                        start.wait();
                        cache.get_or_compute(&parameters, 0, 0, || {
                            let first = computations
                                .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
                                == 0;
                            std::thread::sleep(std::time::Duration::from_millis(50));
                            if first {
                                Err("boom".to_owned())
                            } else {
                                Ok(direct(&parameters, 0, 0))
                            }
                        })
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|handle| handle.join().unwrap())
                .collect()
        });
        assert_eq!(computations.into_inner(), 2);
        assert_eq!(results.iter().filter(|result| result.is_err()).count(), 1);
        assert_eq!(cache.stored(), (1, 1));
    }

    /// `compute` 失败时什么都不存，错误原样交回。
    /// A failing `compute` stores nothing and returns its error.
    #[test]
    fn a_failed_computation_is_not_stored() {
        let parameters = tied_parameters();
        let cache = BiomeCache::default();
        let result = cache.get_or_compute(&parameters, 1, 2, || Err("boom".to_owned()));
        assert_eq!(result, Err("boom".to_owned()));
        assert_eq!(cache.stored(), (0, 0));
    }
}
