//! 借用区块表的读方块：记住最近读到的区块，同一个区块里连着读时不再查区块表。
//!
//! 方块逻辑（红石、邻居更新、随机刻）一刻里读几万次方块，九成五和上一次落在同一个区块里，
//! 每次都要先算坐标的哈希、再在区块表里探测一次。这里把命中的区块记下来，
//! 坐标相同就直接读它。见 `docs/performance-optimizations.md` 里「读方块少查一次区块表」一节。
//!
//! 两种借法各一个视图：[`ChunkStoreMut`] 独占借用，给方块层（读写交错），记一个区块；
//! [`ChunkStoreRef`] 共享借用，给实体并行驱动的算阶段（只读，每批任务一份），记最近两个区块。
//!
//! Block reads through a borrowed chunk store remember recently read chunks,
//! so consecutive reads in one chunk skip the table lookup (hash plus probe).
//! [`ChunkStoreMut`] borrows exclusively for the block layer and remembers one
//! chunk; [`ChunkStoreRef`] borrows shared for the entity compute phase, one
//! per batch of jobs, and remembers the last two.

use std::{
    cell::Cell,
    ops::{Deref, DerefMut},
    ptr::NonNull,
};

use mc_bamboo_core::{BlockPos, ChunkPos};

use super::{ChunkStore, local};
use crate::chunk::{Chunk, HeightmapKind};

/// 独占借用的 [`ChunkStore`]。方块、地表高度和随机刻段掩码共用最近一次读到的区块；其余读写经
/// [`Deref`] / [`DerefMut`] 原样交给区块表。
///
/// 记住的是区块的地址，它只在两次可变借用之间用：
///
/// - 拿 `&mut ChunkStore` 只有 [`DerefMut`] 一条路，那里先把记住的区块清掉；`store` 字段只有
///   这个模块看得见，别处绕不过去。
/// - 两次可变借用之间只有共享借用，`ChunkStore` 改方块、装卸区块、搬区块表都要 `&mut self`
///   （区块表里也没有内部可变的部分会挪动区块），记下的区块一直在原地、内容也不变。
/// - 地址不会比 `'a` 活得长：这个结构本身借着区块表，`'a` 结束前它就没了。
///
/// The remembered chunk is a raw address that is only used between two
/// mutable borrows: `&mut ChunkStore` is only reachable through [`DerefMut`],
/// which forgets it first (the field is private to this module); between
/// mutable borrows the store only hands out shared borrows, and every path
/// that edits, loads, unloads or rehashes chunks takes `&mut self`, so the
/// chunk stays where it was. The address never outlives the `'a` borrow.
pub struct ChunkStoreMut<'a> {
    store: &'a mut ChunkStore,
    /// 上一次 [`block`](Self::block) 读到的区块和它的坐标；可变借用一次就清掉。
    last: Cell<Option<(ChunkPos, NonNull<Chunk>)>>,
}

impl<'a> ChunkStoreMut<'a> {
    /// 借着 `store`，还没记住任何区块。
    pub fn new(store: &'a mut ChunkStore) -> Self {
        Self {
            store,
            last: Cell::new(None),
        }
    }

    /// 同 [`ChunkStore::block`]，结果完全相同；和上一次读同一个区块时不查区块表。
    ///
    /// Same as [`ChunkStore::block`] with the same result; reading the chunk
    /// of the previous read skips the table lookup.
    #[inline(always)]
    pub fn block(&self, pos: BlockPos) -> Option<u32> {
        let offset = self.store.world_offset(pos.y)?;
        let chunk = self.cached_chunk(pos.chunk())?;
        Some(chunk.block_at_offset(local(pos.x), offset, local(pos.z)))
    }

    /// 同 [`ChunkStore::world_surface_y`]，和随后的方块读取共用一次区块查找。
    ///
    /// Like [`ChunkStore::world_surface_y`], sharing the lookup with subsequent block reads.
    #[inline]
    pub fn world_surface_y(&self, pos: BlockPos) -> Option<i32> {
        let chunk = self.cached_chunk(pos.chunk())?;
        Some(chunk.heightmap_y(HeightmapKind::WorldSurface, local(pos.x), local(pos.z)))
    }

    /// 同 [`ChunkStore::randomly_ticking_sections`]。只复用区块查找，每次都重新读段掩码。
    ///
    /// Like [`ChunkStore::randomly_ticking_sections`]. Reuse the chunk lookup but
    /// read the current mask each time.
    #[inline]
    pub fn randomly_ticking_sections(&self, pos: ChunkPos) -> u32 {
        self.cached_chunk(pos)
            .map_or(0, Chunk::randomly_ticking_sections)
    }

    #[inline]
    fn cached_chunk(&self, at: ChunkPos) -> Option<&Chunk> {
        let chunk = match self.last.get() {
            // SAFETY: 地址是上一次读时从 `&*self.store` 借出来的区块，之后没有可变借用
            // （`DerefMut` 会把它清掉），区块还在原地；借出的引用活不过 `&self`。
            // SAFETY: the address came from `&*self.store` on an earlier read
            // with no mutable borrow since (`DerefMut` clears it), so the chunk
            // is still in place; the reference does not outlive `&self`.
            Some((last, chunk)) if last == at => unsafe { chunk.as_ref() },
            _ => {
                let chunk = self.store.loaded_chunk(at)?;
                self.last.set(Some((at, NonNull::from(chunk))));
                chunk
            }
        };
        Some(chunk)
    }
}

impl Deref for ChunkStoreMut<'_> {
    type Target = ChunkStore;

    #[inline(always)]
    fn deref(&self) -> &ChunkStore {
        self.store
    }
}

impl DerefMut for ChunkStoreMut<'_> {
    /// 先忘掉记住的区块：拿到 `&mut` 以后区块可能被改写、挪走或卸掉。
    ///
    /// Forget the remembered chunk first: with `&mut` it may be rewritten,
    /// moved or unloaded.
    #[inline(always)]
    fn deref_mut(&mut self) -> &mut ChunkStore {
        self.last.set(None);
        self.store
    }
}

/// 共享借用的 [`ChunkStore`]，只读。[`block`](Self::block) 记住最近读到的两个区块；别的读经
/// [`Deref`] 原样交给区块表。
///
/// 记两个而不是一个：实体的碰撞箱、寻路邻域常常压在区块边界上，逐行扫的时候在两个区块之间
/// 来回跳，只记一个时每次过界都要查表（刷怪塔场景只有 79% 的读和上一次同区块，记两个是 98.7%）。
/// 和上一次同区块时路径和只记一个完全一样，多出来的比较只发生在原本就要查表的那一下。
///
/// 记住的是带 `'a` 的普通引用，没有裸指针、没有 `unsafe`，也不需要失效：
///
/// - 这个结构活着，`'a` 的共享借用就活着，借用检查器不让任何人拿到 `&mut ChunkStore`。
///   改方块、装卸区块、表扩容搬家全都要 `&mut self`，所以记下的区块一直在原地、内容不变。
///   区块里唯一的内部可变部分是段的方块哈希（`OnceLock`，只缓存哈希），不挪区块、不改方块。
/// - 引用活不过 `'a`：缓存不在 [`ChunkStore`] 里，克隆区块表、把区块表交给别的线程都带不走它。
/// - 带 `Cell`，所以不是 `Sync`：一份视图只在一条线程上用，几条线程共享同一张区块表时各建
///   各的。它是 `Send`（里面只有共享引用），可以建好再交给另一条线程。
///
/// The view remembers the two most recently read chunks: entity boxes and
/// path neighbourhoods often straddle a chunk border, and row-by-row scans
/// then alternate between two chunks (only 79% of the mob tower's reads hit
/// the previous chunk, 98.7% hit one of the last two). A read in the most
/// recent chunk takes exactly the single-entry path; the extra comparison
/// only happens where a table lookup was due anyway.
///
/// The remembered chunks are plain `'a` references: no raw pointer, no
/// `unsafe`, and nothing to invalidate. While this view lives the shared
/// borrow lives, so nobody can obtain `&mut ChunkStore`, and every path that
/// edits, loads, unloads or rehashes chunks takes `&mut self`. The `Cell`
/// makes it `!Sync`: one view per thread; threads sharing a store each build
/// their own. It is `Send`, holding only shared references.
pub struct ChunkStoreRef<'a> {
    store: &'a ChunkStore,
    /// 最近一次 [`block`](Self::block) 读到的区块和它的坐标。
    last: Cell<Option<(ChunkPos, &'a Chunk)>>,
    /// 在 `last` 之前读到的另一个区块。
    previous: Cell<Option<(ChunkPos, &'a Chunk)>>,
}

impl<'a> ChunkStoreRef<'a> {
    /// 借着 `store`，还没记住任何区块。
    pub const fn new(store: &'a ChunkStore) -> Self {
        Self {
            store,
            last: Cell::new(None),
            previous: Cell::new(None),
        }
    }

    /// 同 [`ChunkStore::block`]，结果完全相同；和最近读过的两个区块之一相同时不查区块表。
    ///
    /// Same as [`ChunkStore::block`] with the same result; reading one of the
    /// two most recently read chunks skips the table lookup.
    #[inline(always)]
    pub fn block(&self, pos: BlockPos) -> Option<u32> {
        let offset = self.store.world_offset(pos.y)?;
        let at = pos.chunk();
        let last = self.last.get();
        let chunk = match last {
            Some((last, chunk)) if last == at => chunk,
            _ => {
                let chunk = match self.previous.get() {
                    Some((previous, chunk)) if previous == at => chunk,
                    // 没加载的位置不记：最近的两个仍是之前那两个加载着的区块。
                    // An unloaded position is not remembered; the two previous
                    // loaded chunks stay.
                    _ => self.store.loaded_chunk(at)?,
                };
                // 刚读的这个换到最前面，原来最前面的退到第二个。
                // The chunk just read moves to the front and the old front
                // becomes the second.
                self.previous.set(last);
                self.last.set(Some((at, chunk)));
                chunk
            }
        };
        Some(chunk.block_at_offset(local(pos.x), offset, local(pos.z)))
    }
}

impl Deref for ChunkStoreRef<'_> {
    type Target = ChunkStore;

    #[inline(always)]
    fn deref(&self) -> &ChunkStore {
        self.store
    }
}

/// [`ChunkStoreRef`] 是 `Send`、不是 `Sync`，编译期钉住：以后有人给它加了 `Sync`
/// （比如把 `Cell` 换成原子量），第二个断言会因为两个实现都适用而编译不过。
///
/// Pins at compile time that [`ChunkStoreRef`] is `Send` and not `Sync`: if it
/// ever became `Sync`, both impls below would apply and the second assertion
/// would stop compiling.
const _: fn() = || {
    fn assert_send<T: Send>() {}
    assert_send::<ChunkStoreRef<'static>>();

    trait AmbiguousIfSync<Marker> {
        fn check() {}
    }
    impl<T: ?Sized> AmbiguousIfSync<()> for T {}
    impl<T: ?Sized + Sync> AmbiguousIfSync<u8> for T {}
    let _ = <ChunkStoreRef<'static> as AmbiguousIfSync<_>>::check;
};

#[cfg(test)]
mod tests {
    use mc_bamboo_data::blocks;

    use super::*;
    use crate::column::ChunkColumn;

    fn loaded_square(radius: i32) -> ChunkStore {
        let mut store = ChunkStore::loaded();
        for x in -radius..=radius {
            for z in -radius..=radius {
                store.load(ChunkPos::new(x, z), Box::new(ChunkColumn::from_template()));
            }
        }
        store
    }

    /// 读写交错时，每一次读都和直接读区块表一样：写同一个区块、装卸区块、
    /// 让区块表扩容搬家以后都不会读到旧的区块。
    #[test]
    fn reads_match_the_store_across_writes_loads_and_unloads() {
        let mut store = loaded_square(1);
        let mut borrowed = ChunkStoreMut::new(&mut store);
        let pos = BlockPos::new(3, -60, 5);
        assert_eq!(borrowed.block(pos), Some(blocks::AIR));
        assert!(borrowed.set_block(pos, blocks::STONE));
        assert_eq!(borrowed.block(pos), Some(blocks::STONE));
        assert_eq!(borrowed.block(pos), borrowed.store.block(pos));

        // 卸掉正记着的区块：之后读到的是「没加载」。
        borrowed.finish_light_updates();
        let column = borrowed.unload(ChunkPos::new(0, 0)).expect("光照已算完");
        assert_eq!(borrowed.block(pos), None);
        // 装回来，再装一大片让区块表扩容、区块挪地方，读到的仍是新地址上的内容。
        assert_eq!(borrowed.block(BlockPos::new(17, -60, 0)), Some(blocks::AIR));
        borrowed.load(ChunkPos::new(0, 0), column);
        for x in 2..40 {
            for z in -1..=1 {
                borrowed.load(ChunkPos::new(x, z), Box::new(ChunkColumn::from_template()));
            }
        }
        for x in -16..40 * 16 {
            let pos = BlockPos::new(x, -60, 5);
            assert_eq!(borrowed.block(pos), borrowed.store.block(pos), "{pos:?}");
        }
        assert_eq!(
            borrowed.block(BlockPos::new(3, -60, 5)),
            Some(blocks::STONE)
        );
    }

    /// 世界外、没加载的位置和直接读一样，也不会把「上一次」换成别的区块。
    #[test]
    fn surface_and_block_reads_share_a_live_column_across_writes_and_unloads() {
        let mut store = loaded_square(1);
        let mut view = ChunkStoreMut::new(&mut store);
        let pos = BlockPos::new(-1, 91, 3);
        let other = BlockPos::new(15, 91, 3);
        assert_eq!(view.world_surface_y(pos), view.store.world_surface_y(pos));
        assert!(view.set_block(pos, blocks::STONE));
        for query in [pos, other, pos, BlockPos::new(-1, i32::MIN, 3)] {
            assert_eq!(
                view.world_surface_y(query),
                view.store.world_surface_y(query)
            );
            assert_eq!(view.block(query), view.store.block(query));
        }
        assert_eq!(view.world_surface_y(pos), Some(92));
        view.finish_light_updates();
        let column = view.unload(pos.chunk()).unwrap();
        assert_eq!(view.world_surface_y(pos), None);
        view.load(pos.chunk(), column);
        assert_eq!(view.world_surface_y(pos), Some(92));
    }

    #[test]
    fn random_section_masks_follow_edits_and_unloads_between_block_reads() {
        let mut store = loaded_square(1);
        let mut view = ChunkStoreMut::new(&mut store);
        let pos = BlockPos::new(-1, 105, 0);
        let chunk = pos.chunk();
        let initial = view.randomly_ticking_sections(chunk);
        assert_eq!(initial, view.store.randomly_ticking_sections(chunk));
        assert_eq!(view.block(pos), Some(blocks::AIR));
        assert!(view.set_block(pos, blocks::WHEAT));
        assert_eq!(view.block(pos), Some(blocks::WHEAT));
        let changed = view.randomly_ticking_sections(chunk);
        assert_ne!(changed, initial);
        assert_eq!(changed, view.store.randomly_ticking_sections(chunk));
        assert!(view.set_block(pos, blocks::AIR));
        assert_eq!(view.randomly_ticking_sections(chunk), initial);
        view.finish_light_updates();
        let column = view.unload(chunk).unwrap();
        assert_eq!(view.randomly_ticking_sections(chunk), 0);
        view.load(chunk, column);
        assert_eq!(view.randomly_ticking_sections(chunk), initial);
    }

    #[test]
    fn out_of_world_and_unloaded_reads_match_the_store() {
        let mut store = loaded_square(0);
        let borrowed = ChunkStoreMut::new(&mut store);
        for pos in [
            BlockPos::new(1, -60, 1),
            BlockPos::new(1, -65, 1),
            BlockPos::new(1, 320, 1),
            BlockPos::new(16, -60, 1),
            BlockPos::new(-1, -60, 1),
            BlockPos::new(1, -60, 1),
        ] {
            assert_eq!(borrowed.block(pos), borrowed.store.block(pos), "{pos:?}");
        }
    }

    /// 共享借用的视图：一串跨区块、跨段、出世界、踩到没加载区块的读，每一次都和直接读
    /// 区块表一样；内容不同的相邻区块不会读串。
    ///
    /// The shared view: a run of reads crossing chunks and sections, leaving
    /// the world and touching unloaded chunks matches the store every time,
    /// and neighbouring chunks with different contents are never mixed up.
    #[test]
    fn shared_reads_match_the_store_across_chunks() {
        let mut store = loaded_square(1);
        // 每个区块在同一个局部坐标上放不同的方块：拿错区块一定读错。
        // A different block at the same local cell of every chunk, so reading
        // the wrong chunk always shows.
        let marks = [blocks::STONE, blocks::DIRT, blocks::GRASS_BLOCK];
        for x in -1..=1_i32 {
            for z in -1..=1_i32 {
                let by_x = marks[(x + 1) as usize];
                assert!(store.set_block(BlockPos::new(x * 16 + 3, -60, z * 16 + 5), by_x));
                let by_z = marks[(z + 1) as usize];
                assert!(store.set_block(BlockPos::new(x * 16 + 4, 70, z * 16 + 5), by_z));
            }
        }
        let view = ChunkStoreRef::new(&store);
        // 沿 x 来回穿过区块边界，再沿 z 穿；中间夹着世界外和没加载的位置。
        // Back and forth over chunk borders along x, then along z, with
        // out-of-world and unloaded positions in between.
        let mut path = Vec::new();
        for x in -40..40 {
            path.push(BlockPos::new(x, -60, 5));
            path.push(BlockPos::new(x, 70, 5));
            path.push(BlockPos::new(-x, -60, 5));
        }
        for z in -40..40 {
            path.push(BlockPos::new(3, -60, z));
            path.push(BlockPos::new(4, 70, z));
            path.push(BlockPos::new(3, -65, z));
            path.push(BlockPos::new(3, 320, z));
            path.push(BlockPos::new(3 + 16, -60, -z));
            path.push(BlockPos::new(4 - 16, 70, z));
        }
        let mut loaded = 0;
        let mut unloaded = 0;
        for pos in path {
            let direct = store.block(pos);
            assert_eq!(view.block(pos), direct, "{pos:?}");
            loaded += usize::from(direct.is_some());
            unloaded += usize::from(direct.is_none());
        }
        assert!(loaded > 300 && unloaded > 100, "{loaded} / {unloaded}");
    }

    /// 没加载的位置读成 `None`，也不顶掉「上一次」：紧接着读回原来的区块仍然对，
    /// 读另一个加载着的区块也不会拿到之前记的那个。
    ///
    /// An unloaded position reads `None` without replacing the remembered
    /// chunk: the next read of the old chunk is still right, and a read of
    /// another loaded chunk does not get the remembered one.
    #[test]
    fn shared_reads_of_unloaded_chunks_never_fall_back_to_the_last_chunk() {
        let mut store = loaded_square(0);
        let here = BlockPos::new(3, -60, 5);
        assert!(store.set_block(here, blocks::STONE));
        let view = ChunkStoreRef::new(&store);
        assert_eq!(view.block(here), Some(blocks::STONE));
        // 同一个局部坐标、隔壁没加载的区块。
        // The same local cell in the unloaded neighbour.
        assert_eq!(view.block(BlockPos::new(3 + 16, -60, 5)), None);
        assert_eq!(view.block(BlockPos::new(3, -60, 5 - 16)), None);
        assert_eq!(view.block(here), Some(blocks::STONE));
        // 世界外的高度不查区块表，也不动「上一次」。
        // Heights outside the world neither look a chunk up nor touch the memory.
        assert_eq!(view.block(BlockPos::new(3, 400, 5)), None);
        assert_eq!(view.block(here), Some(blocks::STONE));
    }

    /// 共享视图记两个区块：在三个内容不同的区块之间按各种顺序轮着读（第二个命中换位、
    /// 第三个顶掉最旧的、中间夹着没加载和世界外的位置），每一次都和直接读区块表一样。
    ///
    /// The shared view remembers two chunks: rotating among three chunks with
    /// different contents in every order (a hit in the second entry swaps, a
    /// third chunk evicts the oldest, unloaded and out-of-world reads in
    /// between) matches the store on every read.
    #[test]
    fn shared_reads_rotating_among_three_chunks_match_the_store() {
        let mut store = loaded_square(1);
        let cell = |x: i32, z: i32| BlockPos::new(x * 16 + 7, 12, z * 16 + 9);
        let chunks = [(0, 0), (1, 0), (0, 1), (-1, -1)];
        let marks = [
            blocks::STONE,
            blocks::DIRT,
            blocks::GRASS_BLOCK,
            blocks::SAND,
        ];
        for (&(x, z), &mark) in chunks.iter().zip(&marks) {
            assert!(store.set_block(cell(x, z), mark));
        }
        let unloaded = BlockPos::new(2 * 16 + 7, 12, 9);
        let outside = BlockPos::new(7, 400, 9);
        let view = ChunkStoreRef::new(&store);
        // 先走一遍手排的顺序，每种情况至少出现一次。
        // A hand-written order first, so every case shows up at least once.
        let a = cell(0, 0);
        let b = cell(1, 0);
        let c = cell(0, 1);
        let fixed = [
            a, b, a, b, c, a, c, unloaded, c, a, outside, a, b, unloaded, c, b, a,
        ];
        for pos in fixed {
            assert_eq!(view.block(pos), store.block(pos), "{pos:?}");
        }
        // 再走一长串伪随机顺序，四个区块加没加载、世界外。
        // Then a long pseudo-random order over four chunks plus the unloaded
        // and out-of-world positions.
        let mut state = 0x2545_f491_u32;
        let mut seen = [0_usize; 6];
        for _ in 0..4000 {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let pick = (state >> 16) as usize % 6;
            seen[pick] += 1;
            let pos = match pick {
                4 => unloaded,
                5 => outside,
                i => {
                    let (x, z) = chunks[i];
                    // 区块里的另一格也读一读：没改过的格子读到的是模板里的空气。
                    // Also other cells of the chunk, which read the template air.
                    if state & (1 << 20) == 0 {
                        cell(x, z)
                    } else {
                        BlockPos::new(x * 16 + 2, 12, z * 16 + 3)
                    }
                }
            };
            assert_eq!(view.block(pos), store.block(pos), "{pos:?}");
        }
        assert!(seen.iter().all(|&n| n > 400), "{seen:?}");
    }

    /// 视图是按借用建的：区块表改过以后新建的视图读到新内容（旧视图在改之前就得放掉，
    /// 借用检查器不让它活到那时候）。无限模式下没改过的位置读共用的模板。
    ///
    /// Views are built per borrow: a view made after an edit reads the new
    /// contents (an older view must be dropped before the edit; the borrow
    /// checker does not let it live that long). Infinite mode reads the
    /// shared template for untouched positions.
    #[test]
    fn a_fresh_shared_view_sees_edits_and_the_template() {
        let mut store = ChunkStore::flat();
        let far = BlockPos::new(1000, -64, 1000);
        {
            let view = ChunkStoreRef::new(&store);
            assert_eq!(view.block(far), Some(blocks::BEDROCK));
            assert_eq!(view.block(far.above()), view.store.block(far.above()));
        }
        assert!(store.set_block(far, blocks::STONE));
        let view = ChunkStoreRef::new(&store);
        assert_eq!(view.block(far), Some(blocks::STONE));
        assert_eq!(
            view.block(BlockPos::new(1000, -64, 1100)),
            Some(blocks::BEDROCK)
        );
        // 别的读原样交给区块表。
        // Other reads go to the store unchanged.
        assert!(view.is_loaded(far.chunk()));
    }

    /// 无限超平坦模式：没改过的位置读共用的模板，记住模板也没问题。
    #[test]
    fn infinite_mode_reads_the_template() {
        let mut store = ChunkStore::flat();
        let mut borrowed = ChunkStoreMut::new(&mut store);
        let far = BlockPos::new(1000, -64, 1000);
        assert_eq!(borrowed.block(far), Some(blocks::BEDROCK));
        assert!(borrowed.set_block(far, blocks::STONE));
        assert_eq!(borrowed.block(far), Some(blocks::STONE));
        assert_eq!(
            borrowed.block(BlockPos::new(1000, -64, 1100)),
            Some(blocks::BEDROCK)
        );
    }
}
