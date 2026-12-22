//! 改过的区块的包体缓存，以及所有区块的完整帧缓存。
//!
//! 一个区块包的内容只取决于这个区块和它那一列光照，[`ChunkStore::revision`] 在它们每次被写时都会换新值。
//! 包体缓存记下编码时的版本号，版本号没变就直接用上次的字节，和重新编码一个字节都不差；变了就当场重新编码。
//! 帧缓存按同样的版本号判断新鲜：区块变了就重做帧，多名玩家拿到的还是同一份帧。
//!
//! 包体只在做出帧之前有用：帧里已经有同一份字节，帧做好就把包体丢掉。留在包体缓存里的
//! 主要是计算池预编码好、还没发给任何人的区块（交付时在视距外圈，没有观察者），玩家进
//! 视距后第一次发送直接拿它做帧。
//!
//! 内存有两道限制：
//!
//! - 帧只留有人跟踪（包括还没发的 `pending`）的区块，最后一个观察者离开时连同包体一起丢掉；
//!   还有玩家等着要的都留着，没人等的只留最近两批（见 [`RECENT_FRAMES`]），避免长期保留
//!   整个视野的原始帧和压缩副本。
//!   区块卸载、重新交付、拆岛搬走时两样也都丢掉；
//! - 帧和包体放进来 [`KEEP_TICKS`] 刻以后丢掉。走在一起的玩家前后几秒内就收到同一个
//!   区块，往前走的玩家十几秒内走到外圈的区块；没人往前走时，外圈的包体和最后一批帧
//!   原来会一直留着，每个岛二十多 MB。过后真要发时照旧现编；
//! - 包体条目加起来不超过 [`MAX_BYTES`]。交付时放进来的预编码包体放不下就按放入的先后
//!   淘汰最早的（飞行时最早交付的不是已经发过，就是落在航线两侧、不会再发）；现场编码的
//!   包体放不下就不存，照旧现编。
//!
//! A body is only useful until its frame exists (the frame holds the same
//! bytes), so it is dropped once the frame is built. What stays in the body
//! cache is mostly pre-encoded bodies of chunks nobody has been sent yet
//! (delivered in the ring outside every view); their first send builds the
//! frame from them. Both are dropped [`KEEP_TICKS`] after they were stored:
//! players walking together receive a chunk within seconds of each other and a
//! moving player reaches the outer ring soon, while a settled group would
//! otherwise hold over 20 MB per island for chunks nobody asks for again.
//! Frames exist only for tracked chunks; bodies are capped at
//! [`MAX_BYTES`], pre-encoded ones evicting the oldest insertions and bodies
//! encoded on demand simply not being stored when there is no room.

use std::{
    borrow::Cow,
    collections::{HashMap, VecDeque},
    sync::Arc,
};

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

/// 最多记住最近做出的这么多个帧。一起加载的玩家网速不同，进度能差出整个视野，窗口只有
/// 两批时会互相挤掉对方要的帧，同一个区块反复编码、反复压缩。没人再要的早就由
/// [`ChunkCache::release_frames`] 丢掉了，平时到不了这个数。
/// The most recent frames to remember. Players loading together drift apart by up to a whole
/// view; with only two batches they evict what the others still need and every chunk is encoded
/// and compressed over and over. [`ChunkCache::release_frames`] normally keeps far fewer.
const FRAME_WINDOW: usize = 1024;

/// 没人在等的帧只留最近这么多个：每位玩家每刻最多收 64 个区块，留两批给相继走到的玩家复用。
/// Frames nobody waits for: keep two batches of up to 64 chunks for players arriving one after
/// another.
const RECENT_FRAMES: usize = 128;

/// 帧和预编码的包体放进来以后留这么多刻（15 秒）。
///
/// Frames and pre-encoded bodies are kept this many ticks (15 seconds).
const KEEP_TICKS: u64 = 300;

/// 区块的编码结果，世界线程独占，不用锁。
#[derive(Debug)]
pub(crate) struct ChunkCache {
    bodies: HashMap<ChunkPos, CachedBody, ChunkHasherBuilder>,
    /// 按坐标缓存的完整帧，包头里有坐标，所以每个位置的帧都不同。
    frames: HashMap<ChunkPos, CachedFrame, ChunkHasherBuilder>,
    frame_order: VecDeque<Stored>,
    /// 所有包体条目的字节数。
    bytes: usize,
    max_bytes: usize,
    /// 包体放入的先后，淘汰用。条目被别的途径删掉后这里的记录留着，靠 `stamp` 认出来
    /// 跳过，攒多了再整理。
    ///
    /// Insertion order of the bodies, for eviction. Records of entries removed
    /// some other way stay behind, are recognised by `stamp` and skipped, and
    /// are compacted once they pile up.
    order: VecDeque<Stored>,
    next_stamp: u64,
    /// 现在是第几刻，由 [`Self::expire`] 更新。
    now: u64,
}

/// 一次放入：位置、序号和那时是第几刻。
#[derive(Debug, Clone, Copy)]
struct Stored {
    pos: ChunkPos,
    stamp: u64,
    tick: u64,
}

#[derive(Debug)]
struct CachedBody {
    /// 编码时区块的版本号。
    revision: ChunkRevision,
    body: Box<[u8]>,
    /// 放入时的序号，和 `order` 里的记录对得上才是同一次放入。
    stamp: u64,
}

#[derive(Debug)]
struct CachedFrame {
    stamp: u64,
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
            frame_order: VecDeque::new(),
            bytes: 0,
            max_bytes,
            order: VecDeque::new(),
            next_stamp: 0,
            now: 0,
        }
    }

    /// 每刻调用一次，丢掉放进来超过 [`KEEP_TICKS`] 刻的帧和包体。只看队首，没有到期的
    /// 就什么也不做。
    ///
    /// Called once per tick: drop frames and bodies stored more than
    /// [`KEEP_TICKS`] ago. Looks at the queue heads only.
    pub(crate) fn expire(&mut self, now: u64) {
        self.now = now;
        let due = |entry: &mut Stored| now.saturating_sub(entry.tick) > KEEP_TICKS;
        while let Some(old) = self.frame_order.pop_front_if(due) {
            self.drop_frame(old);
        }
        while let Some(old) = self.order.pop_front_if(due) {
            self.drop_body(old);
        }
    }

    /// 丢掉这一次放入的帧。坐标上已经是另一次放入的帧时不动。
    fn drop_frame(&mut self, old: Stored) {
        if self
            .frames
            .get(&old.pos)
            .is_some_and(|frame| frame.stamp == old.stamp)
        {
            self.frames.remove(&old.pos);
        }
    }

    /// 丢掉这一次放入的包体，规则同 [`Self::drop_frame`]。
    fn drop_body(&mut self, old: Stored) {
        if self
            .bodies
            .get(&old.pos)
            .is_some_and(|entry| entry.stamp == old.stamp)
        {
            self.remove(old.pos);
        }
    }

    /// 给一次放入领序号。
    fn stored(&mut self, pos: ChunkPos) -> Stored {
        let stamp = self.next_stamp;
        self.next_stamp += 1;
        Stored {
            pos,
            stamp,
            tick: self.now,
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

    /// 放进刚做好的帧，替换这个坐标的旧帧。帧里已经有包体的全部字节，这个坐标的包体
    /// 不再需要，一并丢掉。
    ///
    /// Store a freshly built frame, replacing the old one. The frame carries
    /// every byte of the body, so the cached body of this position is dropped.
    pub(crate) fn insert_frame(
        &mut self,
        store: &ChunkStore,
        pos: ChunkPos,
        raw: Vec<u8>,
    ) -> Arc<SharedFrames> {
        self.remove(pos);
        let frames = Arc::new(SharedFrames::new(raw));
        // 旧帧可能提前失效。同一坐标已有新帧时，过期记录不淘汰新帧。
        // Earlier removal or replacement can leave a stale queue entry.
        if self.frame_order.len() == FRAME_WINDOW
            && let Some(old) = self.frame_order.pop_front()
        {
            self.drop_frame(old);
        }
        let stored = self.stored(pos);
        self.frame_order.push_back(stored);
        self.frames.insert(
            pos,
            CachedFrame {
                stamp: stored.stamp,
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

    /// 放进计算池预编码好的包体，替换旧条目，留到这个区块第一次发送。放不下时按放入的
    /// 先后淘汰最早的条目；单个包体就超过容量上限时把它退回。
    ///
    /// Store a body pre-encoded on the compute pool, replacing any previous
    /// entry, and keep it until the chunk is first sent. When it does not fit,
    /// the oldest insertions are evicted; a body larger than the whole cap is
    /// handed back.
    pub(crate) fn insert_body(
        &mut self,
        pos: ChunkPos,
        revision: ChunkRevision,
        body: Box<[u8]>,
    ) -> Result<(), Box<[u8]>> {
        self.remove(pos);
        if body.len() > self.max_bytes {
            return Err(body);
        }
        while self.bytes + body.len() > self.max_bytes {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            self.drop_body(oldest);
        }
        self.store(pos, revision, body);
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

    /// 帧多过 [`RECENT_FRAMES`] 个，该用 [`Self::release_frames`] 收一收了。
    ///
    /// Whether there are frames for [`Self::release_frames`] to look at.
    pub(crate) fn has_spare_frames(&self) -> bool {
        self.frames.len() > RECENT_FRAMES
    }

    /// 最近 [`RECENT_FRAMES`] 个以外的帧，只留下 `wanted` 选中的。
    ///
    /// Beyond the [`RECENT_FRAMES`] newest frames, keep only those `wanted` selects.
    pub(crate) fn release_frames(&mut self, wanted: impl Fn(ChunkPos) -> bool) {
        if !self.has_spare_frames() {
            return;
        }
        let mut stamps: Vec<u64> = self.frames.values().map(|frame| frame.stamp).collect();
        let first_recent = stamps.len() - RECENT_FRAMES;
        let (_, &mut first_recent, _) = stamps.select_nth_unstable(first_recent);
        self.frames
            .retain(|&pos, frame| frame.stamp >= first_recent || wanted(pos));
    }

    /// 丢掉单个坐标的包体和帧。
    ///
    /// Drop the cached body and frame for a single position.
    pub(crate) fn remove_pos(&mut self, pos: ChunkPos) {
        self.remove(pos);
        self.frames.remove(&pos);
    }

    /// 调试构建核对用：缓存里的全部帧是否都满足 `frame`、全部包体是否都满足 `body`。
    ///
    /// Debug-only check: whether every cached frame satisfies `frame` and every
    /// cached body satisfies `body`.
    #[cfg(debug_assertions)]
    pub(crate) fn all_match(
        &self,
        mut frame: impl FnMut(ChunkPos) -> bool,
        mut body: impl FnMut(ChunkPos) -> bool,
    ) -> bool {
        self.frames.keys().all(|&pos| frame(pos)) && self.bodies.keys().all(|&pos| body(pos))
    }

    fn is_fresh(&self, pos: ChunkPos, revision: ChunkRevision) -> bool {
        self.bodies
            .get(&pos)
            .is_some_and(|entry| entry.revision == revision)
    }

    fn insert(&mut self, pos: ChunkPos, revision: ChunkRevision, body: Vec<u8>) {
        self.store(pos, revision, body.into_boxed_slice());
    }

    /// 存一个条目并记下放入的先后。调用方已经删掉这个坐标的旧条目、留好了容量。
    fn store(&mut self, pos: ChunkPos, revision: ChunkRevision, body: Box<[u8]>) {
        // 被别的途径删掉的条目在 `order` 里留下的记录比活着的多出一倍时整理一次，
        // 所以 `order` 的长度始终和条目数同阶。
        // Compact once the records left behind by entries removed some other way
        // outnumber the live ones two to one, keeping `order` proportional to
        // the entry count.
        if self.order.len() > 2 * self.bodies.len() + 64 {
            let bodies = &self.bodies;
            self.order.retain(|old| {
                bodies
                    .get(&old.pos)
                    .is_some_and(|entry| entry.stamp == old.stamp)
            });
        }
        let stored = self.stored(pos);
        self.bytes += body.len();
        self.order.push_back(stored);
        self.bodies.insert(
            pos,
            CachedBody {
                revision,
                body,
                stamp: stored.stamp,
            },
        );
    }

    fn remove(&mut self, pos: ChunkPos) {
        if let Some(entry) = self.bodies.remove(&pos) {
            self.bytes -= entry.body.len();
        }
    }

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

    /// 只留下 `keep` 选中的区块，包体和帧一起清理。
    ///
    /// Keep only the chunks `keep` selects, dropping bodies and frames alike.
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

#[cfg(test)]
mod frame_tests {
    use super::*;

    #[test]
    fn frames_someone_waits_for_outlive_the_recent_ones() {
        let mut cache = ChunkCache::default();
        let store = ChunkStore::flat();
        let at = |x| ChunkPos::new(x, 0);
        for x in 0..RECENT_FRAMES as i32 {
            cache.insert_frame(&store, at(x), vec![1]);
        }
        assert!(!cache.has_spare_frames());
        cache.release_frames(|_| false);
        assert_eq!(cache.frame_count(), RECENT_FRAMES);

        for x in 0..10 {
            cache.insert_frame(&store, at(1000 + x), vec![1]);
        }
        assert!(cache.has_spare_frames());
        cache.release_frames(|pos| pos == at(3));
        assert_eq!(cache.frame_count(), RECENT_FRAMES + 1);
        assert!(cache.frame(&store, at(3)).is_some(), "还有人等着");
        assert!(cache.frame(&store, at(9)).is_none(), "没人等的旧帧");
        assert!(cache.frame(&store, at(10)).is_some(), "最近的两批");

        cache.release_frames(|_| false);
        assert!(cache.frame(&store, at(3)).is_none());
    }

    #[test]
    fn frame_window_does_not_evict_a_replacement_or_invalidate_a_sender() {
        let mut cache = ChunkCache::default();
        let store = ChunkStore::flat();
        let pos = ChunkPos::new(0, 0);
        let sent = cache.insert_frame(&store, pos, vec![1]);
        cache.remove_pos(pos);
        let replacement = cache.insert_frame(&store, pos, vec![2]);
        for x in 1..FRAME_WINDOW as i32 {
            cache.insert_frame(&store, ChunkPos::new(x, 0), vec![3]);
        }
        assert!(Arc::ptr_eq(
            &cache.frame(&store, pos).unwrap(),
            &replacement
        ));
        assert_eq!(sent.raw(), &[1]);
        cache.insert_frame(&store, ChunkPos::new(-1, 0), vec![4]);
        assert!(cache.frame(&store, pos).is_none());
        assert_eq!(cache.frame_count(), FRAME_WINDOW);
        assert_eq!(replacement.raw(), &[2]);
    }

    #[test]
    fn frames_and_bodies_expire_after_a_while_unless_stored_again() {
        let mut cache = ChunkCache::default();
        let store = ChunkStore::flat();
        let [early, renewed, body] = [0, 1, 2].map(|x| ChunkPos::new(x, 0));
        cache.expire(100);
        cache.insert_frame(&store, early, vec![1]);
        cache.insert_frame(&store, renewed, vec![2]);
        cache
            .insert_body(body, store.revision(body), vec![3].into())
            .unwrap();
        cache.expire(200);
        cache.insert_frame(&store, renewed, vec![4]);
        cache.expire(100 + KEEP_TICKS);
        assert_eq!(cache.frame_count(), 2, "刚好到期限时还留着");
        assert!(cache.has_fresh_body(&store, body));
        cache.expire(101 + KEEP_TICKS);
        assert!(cache.frame(&store, early).is_none());
        assert_eq!(cache.frame(&store, renewed).unwrap().raw(), &[4]);
        assert!(!cache.has_fresh_body(&store, body));
        assert_eq!(cache.bytes, 0);
    }
}
