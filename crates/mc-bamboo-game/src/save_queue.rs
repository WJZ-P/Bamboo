//! 等着交给 IO 线程的区块快照队列。先进先出，另按坐标索引：同一区块只留一份快照，每次
//! 入队都要先找它现有的那份；`/save-all` 一次入队上万份，线性找就是平方级。
//!
//! The queue of chunk snapshots waiting for the IO thread. First in, first out,
//! plus an index by position: a chunk keeps one snapshot, so every enqueue looks
//! its current one up, and `/save-all` enqueues ten thousand at once, which a
//! linear search turns quadratic.

use std::collections::{BTreeMap, HashMap};

use mc_bamboo_core::ChunkPos;
use mc_bamboo_world::{director::SaveSeq, ticket::ChunkHasherBuilder};

/// 一次待落盘的区块快照。`entities_only` 时只写实体那一份，`chunk` / `poi` 不用，
/// 盘上的方块和 POI 保持不动。
///
/// A chunk snapshot waiting to be written. With `entities_only` only the
/// entity file is written; `chunk` / `poi` are unused and stay as on disk.
#[derive(Debug)]
pub(crate) struct PendingWrite {
    pub(crate) pos: ChunkPos,
    pub(crate) seq: SaveSeq,
    pub(crate) chunk: Option<Vec<u8>>,
    pub(crate) entities: Option<Vec<u8>>,
    pub(crate) poi: Option<Vec<u8>>,
    pub(crate) entities_only: bool,
}

/// 见模块说明。 / See the module docs.
#[derive(Debug, Default)]
pub(crate) struct SaveQueue {
    /// 入队序号 → 快照，出队从最小的开始。
    /// Enqueue number → snapshot, dequeued from the smallest.
    queue: BTreeMap<u64, PendingWrite>,
    /// 每个区块那一份的入队序号，和 `queue` 逐项一致。
    /// Each chunk's enqueue number, matching `queue` entry for entry.
    by_pos: HashMap<ChunkPos, u64, ChunkHasherBuilder>,
    next: u64,
}

impl SaveQueue {
    pub(crate) fn len(&self) -> usize {
        self.queue.len()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }

    /// 排到队尾。这个区块已经有一份时，新的顶掉它。
    /// Append at the back, superseding this chunk's current snapshot if any.
    pub(crate) fn push_back(&mut self, pending: PendingWrite) {
        let at = self.next;
        self.next += 1;
        if let Some(old) = self.by_pos.insert(pending.pos, at) {
            self.queue.remove(&old);
        }
        self.queue.insert(at, pending);
    }

    pub(crate) fn pop_front(&mut self) -> Option<PendingWrite> {
        let (_, pending) = self.queue.pop_first()?;
        self.by_pos.remove(&pending.pos);
        Some(pending)
    }

    /// 按先后取走全部。 / Take everything, oldest first.
    pub(crate) fn take_all(&mut self) -> impl Iterator<Item = PendingWrite> + use<> {
        self.by_pos.clear();
        std::mem::take(&mut self.queue).into_values()
    }

    pub(crate) fn get(&self, pos: ChunkPos) -> Option<&PendingWrite> {
        self.queue.get(self.by_pos.get(&pos)?)
    }

    pub(crate) fn get_mut(&mut self, pos: ChunkPos) -> Option<&mut PendingWrite> {
        self.queue.get_mut(self.by_pos.get(&pos)?)
    }

    pub(crate) fn remove(&mut self, pos: ChunkPos) -> Option<PendingWrite> {
        self.queue.remove(&self.by_pos.remove(&pos)?)
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = &PendingWrite> {
        self.queue.values()
    }

    #[cfg(test)]
    pub(crate) fn clear(&mut self) {
        drop(self.take_all());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(x: i32, seq: u64) -> PendingWrite {
        PendingWrite {
            pos: ChunkPos::new(x, 0),
            seq,
            chunk: None,
            entities: None,
            poi: None,
            entities_only: false,
        }
    }

    /// 先进先出，每个区块只有一份，中间抽走的不影响别的先后。
    /// First in, first out, one entry per chunk; removing from the middle keeps
    /// the order of the rest.
    #[test]
    fn the_queue_is_fifo_with_one_entry_per_chunk() {
        let mut queue = SaveQueue::default();
        for x in 0..5 {
            queue.push_back(write(x, x as u64));
        }
        assert_eq!(queue.get(ChunkPos::new(3, 0)).unwrap().seq, 3);
        assert_eq!(queue.remove(ChunkPos::new(1, 0)).unwrap().seq, 1);
        assert!(queue.remove(ChunkPos::new(1, 0)).is_none());
        queue.push_back(write(0, 9));
        assert_eq!(queue.len(), 4);
        assert_eq!(queue.pop_front().unwrap().seq, 2);
        assert!(queue.get(ChunkPos::new(2, 0)).is_none());
        let rest: Vec<u64> = queue.take_all().map(|pending| pending.seq).collect();
        assert_eq!(rest, [3, 4, 9]);
        assert!(queue.is_empty() && queue.pop_front().is_none());
        assert!(queue.get(ChunkPos::new(3, 0)).is_none());
    }
}
