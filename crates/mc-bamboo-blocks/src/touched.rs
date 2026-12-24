//! 「借出过可变引用、写过」的区块，给卸载时判断「真的没改过吗」兜底。
//!
//! 平常的存盘看各处自己标的脏；这里由表自己记，新写的代码忘了标脏也漏不掉。只多记不少记：
//! 借出去没改也算。不影响平常每刻的存盘，只让卸载和停服多写一次。
//!
//! Chunks written to or lent out mutably, a backstop for "is it really unchanged" at unload.
//! Paced saves go by the marks each writer sets; the tables keep this one themselves, so code
//! that forgets to mark is still caught. It may name too many chunks, never too few, and only
//! makes unloads and shutdown write once more.

use std::{
    collections::{BTreeSet, HashSet},
    hash::BuildHasherDefault,
};

use mc_bamboo_core::ChunkPos;

use crate::ticks::ChunkHasher;

#[derive(Debug, Clone, Default)]
pub struct TouchedChunks {
    chunks: HashSet<ChunkPos, BuildHasherDefault<ChunkHasher>>,
    /// 最近记下的那个，还在集合里：同一个区块往往连着碰十几次。
    /// The latest one, still in the set: the same chunk tends to be touched in a row.
    last: Option<ChunkPos>,
}

impl TouchedChunks {
    pub fn mark(&mut self, chunk: ChunkPos) {
        if self.last != Some(chunk) {
            self.chunks.insert(chunk);
            self.last = Some(chunk);
        }
    }

    pub fn contains(&self, chunk: ChunkPos) -> bool {
        self.chunks.contains(&chunk)
    }

    /// 整柱拍过快照或者卸载了：不再算碰过。返回原来算不算。
    /// The chunk was snapshot whole or unloaded: forget it. Returns whether it was marked.
    pub fn take(&mut self, chunk: ChunkPos) -> bool {
        self.last = None;
        self.chunks.remove(&chunk)
    }

    pub fn split_off(&mut self, chunks: &BTreeSet<ChunkPos>) -> Self {
        self.last = None;
        Self {
            chunks: self.chunks.extract_if(|pos| chunks.contains(pos)).collect(),
            last: None,
        }
    }

    pub fn absorb(&mut self, other: Self) {
        self.chunks.extend(other.chunks);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_survive_a_split_and_a_repeat_after_take() {
        let [a, b] = [ChunkPos::new(0, 0), ChunkPos::new(5, 0)];
        let mut touched = TouchedChunks::default();
        touched.mark(a);
        touched.mark(a);
        assert!(touched.take(a) && !touched.take(a));
        touched.mark(a);
        touched.mark(b);
        let moved = touched.split_off(&[b].into());
        assert!(touched.contains(a) && !touched.contains(b) && moved.contains(b));
        touched.mark(b);
        assert!(touched.contains(b), "拆走以后再碰照样记上");
        touched.take(b);
        touched.absorb(moved);
        assert!(touched.contains(a) && touched.contains(b));
    }
}
