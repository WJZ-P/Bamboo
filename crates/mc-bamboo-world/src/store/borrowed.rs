//! 独占借用区块表的读方块：记住上一次读到的区块，同一个区块里连着读时不再查区块表。
//!
//! 方块逻辑（红石、邻居更新、随机刻）一刻里读几万次方块，九成五和上一次落在同一个区块里，
//! 每次都要先算坐标的哈希、再在区块表里探测一次。这里把上一次命中的区块记下来，
//! 坐标相同就直接读它。见 `docs/performance-optimizations.md` 里「读方块少查一次区块表」一节。
//!
//! Block reads through an exclusively borrowed chunk store remember the chunk
//! of the previous read, so consecutive reads in one chunk skip the table
//! lookup (hash plus probe).

use std::{
    cell::Cell,
    ops::{Deref, DerefMut},
    ptr::NonNull,
};

use mc_bamboo_core::{BlockPos, ChunkPos};

use super::{ChunkStore, local};
use crate::chunk::Chunk;

/// 独占借用的 [`ChunkStore`]。[`block`](Self::block) 记住上一次读到的区块；别的读写经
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
        let at = pos.chunk();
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
        Some(chunk.block_at_offset(local(pos.x), offset, local(pos.z)))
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
