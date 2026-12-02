//! 改过的区块的包体缓存，以及所有区块的完整帧缓存。
//!
//! 一个区块包的内容只取决于这个区块和它那一列光照，[`ChunkStore::revision`] 在它们每次被写时都会换新值。
//! 包体缓存记下编码时的版本号，版本号没变就直接用上次的字节，和重新编码一个字节都不差；变了就当场重新编码。
//! 帧缓存按同样的版本号判断新鲜：区块变了就重做帧，多名玩家拿到的还是同一份帧。
//!
//! 内存有两道限制：
//!
//! - 每 tick 发完区块后，丢掉谁的跟踪范围（包括还没发的 `pending`）里都没有的区块，
//!   所以条目数不超过所有玩家跟踪范围的并集里改过的区块数；
//! - 包体条目加起来不超过 [`MAX_BYTES`]，满了就不再收新的，多出来的区块照旧每次现编。
//!   帧缓存的条目由同一个清理动作按坐标丢掉，所以条目数也跟着跟踪范围走。

use std::{borrow::Cow, collections::HashMap, sync::Arc};

use mc_bamboo_core::ChunkPos;
use mc_bamboo_world::{
    store::{ChunkRevision, ChunkStore},
    ticket::ChunkHasherBuilder,
};

use super::encode_chunk;
use crate::outgoing::SharedFrames;

/// 包体缓存最多占这么多字节。超平坦世界里改过的区块编出来 7 到 10 KB，够放七千到九千个，
/// 比一名视距 32 的玩家跟踪的 3725 个区块多一倍。
const MAX_BYTES: usize = 64 << 20;

/// 区块的编码结果，世界线程独占，不用锁。
#[derive(Debug)]
pub(crate) struct ChunkCache {
    bodies: HashMap<ChunkPos, CachedBody, ChunkHasherBuilder>,
    /// 按坐标缓存的完整帧，包头里有坐标，所以每个位置的帧都不同。
    frames: HashMap<ChunkPos, CachedFrame, ChunkHasherBuilder>,
    /// 所有包体条目的字节数。
    bytes: usize,
    max_bytes: usize,
}

#[derive(Debug)]
struct CachedBody {
    /// 编码时区块的版本号。
    revision: ChunkRevision,
    body: Box<[u8]>,
}

#[derive(Debug)]
struct CachedFrame {
    revision: ChunkRevision,
    frames: Arc<SharedFrames>,
}

impl Default for ChunkCache {
    fn default() -> Self {
        Self::with_limit(MAX_BYTES)
    }
}

impl ChunkCache {
    fn with_limit(max_bytes: usize) -> Self {
        Self {
            bodies: HashMap::with_hasher(ChunkHasherBuilder::default()),
            frames: HashMap::with_hasher(ChunkHasherBuilder::default()),
            bytes: 0,
            max_bytes,
        }
    }

    /// 这个区块此刻的包体。版本号没变时用缓存，不然重新编码；放得下的话存起来，替换旧的。
    pub(crate) fn body(&mut self, store: &ChunkStore, pos: ChunkPos) -> Cow<'_, [u8]> {
        let revision = store.revision(pos);
        if !self.is_fresh(pos, revision) {
            self.remove(pos);
            let body = encode_chunk(store, pos);
            if self.bytes + body.len() > self.max_bytes {
                return Cow::Owned(body);
            }
            self.insert(pos, revision, body);
        }
        Cow::Borrowed(&self.bodies[&pos].body)
    }

    /// 缓存里的帧条目数，测试用。
    #[cfg(test)]
    pub(crate) fn frame_count(&self) -> usize {
        self.frames.len()
    }

    /// 有没有缓存着空帧，测试用。
    #[cfg(test)]
    pub(crate) fn has_empty_frame(&self) -> bool {
        self.frames
            .values()
            .any(|entry| entry.frames.raw().is_empty())
    }

    /// 这个区块此刻的完整帧。版本号没变时直接借出缓存里的那份。
    pub(crate) fn frame(&self, store: &ChunkStore, pos: ChunkPos) -> Option<Arc<SharedFrames>> {
        let revision = store.revision(pos);
        self.frames
            .get(&pos)
            .and_then(|entry| (entry.revision == revision).then(|| Arc::clone(&entry.frames)))
    }

    /// 放进刚做好的帧，替换这个坐标的旧帧。
    pub(crate) fn insert_frame(
        &mut self,
        store: &ChunkStore,
        pos: ChunkPos,
        raw: Vec<u8>,
    ) -> Arc<SharedFrames> {
        let frames = Arc::new(SharedFrames::new(raw));
        self.frames.insert(
            pos,
            CachedFrame {
                revision: store.revision(pos),
                frames: Arc::clone(&frames),
            },
        );
        frames
    }

    /// 这个区块此刻有没有新鲜的缓存包体。
    ///
    /// Whether the cache currently holds a fresh body for this chunk.
    pub(crate) fn has_fresh_body(&self, store: &ChunkStore, pos: ChunkPos) -> bool {
        self.is_fresh(pos, store.revision(pos))
    }

    /// 调试构建核对用：只读借出当前新鲜的缓存包体（不触发编码或改动缓存）。
    ///
    /// Debug-only check: borrow the current fresh cached body without encoding
    /// or mutating the cache.
    #[cfg(debug_assertions)]
    pub(crate) fn fresh_body(&self, store: &ChunkStore, pos: ChunkPos) -> Option<&[u8]> {
        let revision = store.revision(pos);
        self.bodies
            .get(&pos)
            .and_then(|entry| (entry.revision == revision).then_some(entry.body.as_ref()))
    }

    /// 放进已经编好的包体（预编码或并行编码的结果），替换旧条目；超过容量上限时把原包体退回。
    ///
    /// Store an already-encoded body (pre-encoded or parallel-encoded), replacing
    /// any previous entry; returns `Err(body)` without storing if it exceeds `max_bytes`.
    pub(crate) fn insert_body(
        &mut self,
        pos: ChunkPos,
        revision: ChunkRevision,
        body: Box<[u8]>,
    ) -> Result<(), Box<[u8]>> {
        self.remove(pos);
        if self.bytes + body.len() > self.max_bytes {
            return Err(body);
        }
        self.bytes += body.len();
        self.bodies.insert(pos, CachedBody { revision, body });
        Ok(())
    }

    /// 仅磁盘元数据变化（如清空 `PostProcessing` 表）换了版本号、但网络包体字节完全未变时，
    /// 把匹配旧版本号的缓存条目改挂到新版本号，避免预编码包体白白失效。
    ///
    /// Re-key cached entries for `pos` from `old` to `new` when only disk-only
    /// metadata changed (e.g. clearing the `PostProcessing` table) and the
    /// network bytes are unchanged, keeping pre-encoded bodies valid.
    pub(crate) fn rekey_revision(&mut self, pos: ChunkPos, old: ChunkRevision, new: ChunkRevision) {
        if let Some(entry) = self.bodies.get_mut(&pos)
            && entry.revision == old
        {
            entry.revision = new;
        }
        if let Some(entry) = self.frames.get_mut(&pos)
            && entry.revision == old
        {
            entry.revision = new;
        }
    }

    /// 丢掉单个坐标的包体和帧。
    ///
    /// Drop the cached body and frame for a single position.
    pub(crate) fn remove_pos(&mut self, pos: ChunkPos) {
        self.remove(pos);
        self.frames.remove(&pos);
    }

    /// 调试构建核对用：缓存里的全部包体与帧是否都满足 `pred`。
    ///
    /// Debug-only check: whether every cached body and frame satisfies `pred`.
    #[cfg(debug_assertions)]
    pub(crate) fn all_match(&self, mut pred: impl FnMut(ChunkPos) -> bool) -> bool {
        self.bodies.keys().all(|&pos| pred(pos)) && self.frames.keys().all(|&pos| pred(pos))
    }

    fn is_fresh(&self, pos: ChunkPos, revision: ChunkRevision) -> bool {
        self.bodies
            .get(&pos)
            .is_some_and(|entry| entry.revision == revision)
    }

    fn insert(&mut self, pos: ChunkPos, revision: ChunkRevision, body: Vec<u8>) {
        let body = body.into_boxed_slice();
        self.bytes += body.len();
        self.bodies.insert(pos, CachedBody { revision, body });
    }

    fn remove(&mut self, pos: ChunkPos) {
        if let Some(entry) = self.bodies.remove(&pos) {
            self.bytes -= entry.body.len();
        }
    }

    /// 只留下 `keep` 选中的区块，包体和帧一起清理。
    /// 有缓存条目的位置，测试核对拆合用。
    #[cfg(test)]
    pub(crate) fn positions(&self) -> std::collections::BTreeSet<ChunkPos> {
        self.bodies
            .keys()
            .chain(self.frames.keys())
            .copied()
            .collect()
    }

    /// 丢掉 `chunks` 这些区块的包体和帧（岛拆分时原岛丢掉被拆走的那部分）。区块比
    /// 缓存条目少时逐个删，否则扫一遍缓存；两种做法结果相同。
    ///
    /// Drop the bodies and frames of `chunks` (an island split drops the part
    /// that moved). Removes one by one when there are fewer chunks than cache
    /// entries, otherwise scans the cache once; the result is the same.
    pub(crate) fn forget(&mut self, chunks: &std::collections::BTreeSet<ChunkPos>) {
        if chunks.len() < self.bodies.len() + self.frames.len() {
            for &pos in chunks {
                self.remove(pos);
                self.frames.remove(&pos);
            }
        } else {
            self.retain(|pos| !chunks.contains(&pos));
        }
    }

    pub(crate) fn retain(&mut self, mut keep: impl FnMut(ChunkPos) -> bool) {
        let bytes = &mut self.bytes;
        self.bodies.retain(|&pos, entry| {
            let kept = keep(pos);
            if !kept {
                *bytes -= entry.body.len();
            }
            kept
        });
        self.frames.retain(|&pos, _| keep(pos));
    }
}

#[cfg(test)]
mod tests;
