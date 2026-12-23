//! 区块跟踪：玩家应该有哪些区块，以及按什么速度发给它。
//!
//! 跟踪范围不是方形，也不是视距圈：沿坐标轴的半径是 `vd + 1`，四角是圆的。
//! 这样客户端渲染范围里的每个区块，8 个邻居都能到齐，否则它不编译这个区块。

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    ops::RangeInclusive,
    time::Instant,
};

use mc_bamboo_blocks::entity::parallel::{Executor, WorkerPool};
use mc_bamboo_core::{BlockPos, ChunkPos};
use mc_bamboo_protocol::{
    packet::play::{ChunkBatchFinished, ChunkBatchStart, ForgetLevelChunk, SetChunkCacheCenter},
    text::Component,
};
use mc_bamboo_world::{light::LightChanges, store::ChunkStore, ticket::ChunkHasherBuilder};
use tracing::warn;

use crate::{
    chunk_encoding::{
        ChunkCache, ChunkFrameError, chunk_frame, chunk_frame_with_body, encode_chunk,
    },
    inbound::PlayerId,
    light_updates::encode_light_update,
    links::{Links, PACKET_ERROR},
    player::Player,
    profiler::{Profiler, SubPhase},
    region::Region,
};

/// 视距的下限。客户端请求的值和服务端的配置都不能比它小。
pub(crate) const MIN_VIEW_DISTANCE: i32 = 2;
/// 服务端视距的上限。
pub(crate) const MAX_VIEW_DISTANCE: i32 = 32;

const MIN_CHUNKS_PER_TICK: f32 = 0.01;
const MAX_CHUNKS_PER_TICK: f32 = 64.0;
/// 已发状态日志最多记几个区块；一批最多发 [`MAX_CHUNKS_PER_TICK`] 个，再加上几个跳过后
/// 放回的，平时记得下。视图变化的那一刻会超，那时配对本来就要整个重判。
///
/// How many chunks the sent-state log holds; a batch is at most
/// [`MAX_CHUNKS_PER_TICK`] plus a few put back, so it normally fits. A view
/// change overflows it, and pairing re-judges everything then anyway.
const TRACKED_LOG_CAP: usize = 128;
/// 带着没算完的光照发出去的区块最多等这么多刻，之后不管算没算完都补发一次。
///
/// The longest a chunk sent with unfinished light waits for its light to follow.
const EARLY_LIGHT_TICKS: u8 = 40;
/// 第一次确认之前和闲下来以后，每刻发几个。官方是 9，正好是脚下 3×3；画得出脚下 3×3 要周围
/// 一圈也到，所以这里是 5×5。约 150 KB，慢到 2 Mbps 的链路也只占半秒多。
///
/// Chunks per tick before the first acknowledgement and after idling. Vanilla uses 9, the 3x3
/// around the player; drawing that 3x3 needs its neighbours too, hence 5x5. About 150 KB, a
/// good half second even at 2 Mbps.
const START_CHUNKS_PER_TICK: f32 = 25.0;
/// 5×5 的角离中心的距离平方。
const OPENING_REACH_SQUARED: i64 = 8;
/// 最多有多少批在路上。
const MAX_UNACKNOWLEDGED_BATCHES: i32 = 10;

/// 一名玩家的跟踪范围。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ChunkView {
    pub(crate) center: ChunkPos,
    pub(crate) view_distance: i32,
}

impl ChunkView {
    fn is_within(self, pos: ChunkPos, buffer: i64) -> bool {
        let axis = |center: i32, value: i32| {
            ((i64::from(value) - i64::from(center)).abs() - buffer).max(0)
        };
        let dx = axis(self.center.x, pos.x);
        let dz = axis(self.center.z, pos.z);
        let radius = i64::from(self.view_distance);
        dx * dx + dz * dz < radius * radius
    }

    /// 集合 `T(vd)`：服务端跟踪的范围，也就是要发给客户端的区块。
    pub(crate) fn contains(self, pos: ChunkPos) -> bool {
        self.is_within(pos, 2)
    }

    /// 集合 `R(vd)`：客户端的渲染范围。`T` 正好是 `R` 的每个区块加上它的 8 个邻居。
    /// 官方 `ChunkTrackingView.isInViewDistance`，定位栏读它。
    ///
    /// The set `R(vd)`, official `ChunkTrackingView.isInViewDistance`; the locator
    /// bar reads it.
    pub(crate) fn is_in_view_distance(self, pos: ChunkPos) -> bool {
        self.is_within(pos, 1)
    }

    fn x_range(self) -> RangeInclusive<i32> {
        let radius = self.view_distance + 1;
        self.center.x - radius..=self.center.x + radius
    }

    fn z_range(self) -> RangeInclusive<i32> {
        let radius = self.view_distance + 1;
        self.center.z - radius..=self.center.z + radius
    }

    fn square_intersects(self, other: Self) -> bool {
        let overlaps = |a: RangeInclusive<i32>, b: RangeInclusive<i32>| {
            a.start() <= b.end() && a.end() >= b.start()
        };
        overlaps(self.x_range(), other.x_range()) && overlaps(self.z_range(), other.z_range())
    }

    /// `T(vd)` 里的全部区块，x 在外层，都是升序。
    pub(crate) fn chunks(self) -> impl Iterator<Item = ChunkPos> {
        self.x_range()
            .flat_map(move |x| self.z_range().map(move |z| ChunkPos::new(x, z)))
            .filter(move |&pos| self.contains(pos))
    }
}

/// 视图变化时进入和离开的区块，顺序和官方一样是 x 在外层、都是升序。
fn view_difference(previous: Option<ChunkView>, next: ChunkView) -> (Vec<ChunkPos>, Vec<ChunkPos>) {
    let Some(previous) = previous else {
        return (next.chunks().collect(), Vec::new());
    };
    if previous == next {
        return (Vec::new(), Vec::new());
    }
    // 跳得很远时包围盒的并集可以大到几千万格，所以不能遍历它。
    if !previous.square_intersects(next) {
        return (next.chunks().collect(), previous.chunks().collect());
    }

    let x_range = (*previous.x_range().start()).min(*next.x_range().start())
        ..=(*previous.x_range().end()).max(*next.x_range().end());
    let z_range = (*previous.z_range().start()).min(*next.z_range().start())
        ..=(*previous.z_range().end()).max(*next.z_range().end());
    let mut entered = Vec::new();
    let mut left = Vec::new();
    for x in x_range {
        for z in z_range.clone() {
            let pos = ChunkPos::new(x, z);
            match (previous.contains(pos), next.contains(pos)) {
                (false, true) => entered.push(pos),
                (true, false) => left.push(pos),
                _ => {}
            }
        }
    }
    (entered, left)
}

/// 按客户端的接收速度发区块，和官方的 `PlayerChunkSender` 一致。
///
/// 这是背压：接收方反过来限制发送方。收不到确认时只是停发，区块留在 `pending` 里。
#[derive(Debug)]
pub(crate) struct PlayerChunkSender {
    /// 值为进入待发送集合的墙上时刻，用来算区块延迟。
    pending: BTreeMap<ChunkPos, Instant>,
    /// 中心和待发集合没变时复用距离顺序。交付状态每批重查。
    /// Reuse distance order until the center or pending membership changes.
    /// Readiness is checked again for each batch.
    ordered_for: Option<ChunkPos>,
    ordered: Vec<ChunkPos>,
    /// `pending` 每变一次加一。实体配对拿它判断「已发区块」变没变（见
    /// [`ChunkTracker::pairing_state`]）。
    ///
    /// Bumped on every change to `pending`; entity pairing uses it to tell
    /// whether the sent chunks changed (see [`ChunkTracker::pairing_state`]).
    changes: u64,
    /// 上次 [`ChunkTracker::drain_tracked_changes`] 以后进出过 `pending` 的区块，玩家之间的
    /// 配对靠它只重判这些区块里的目标。记满 [`TRACKED_LOG_CAP`] 个或者整个清空过时不再记，
    /// 只留 `tracked_log_full`。
    ///
    /// Chunks that entered or left `pending` since the last
    /// [`ChunkTracker::drain_tracked_changes`]; player pairing re-judges only
    /// the targets in them. Past [`TRACKED_LOG_CAP`] entries, or after a wholesale
    /// clear, only `tracked_log_full` is kept.
    tracked_log: Vec<ChunkPos>,
    tracked_log_full: bool,
    /// 发出时光照还没算完的区块：还要等几刻，和发出以后光照变了的段。
    /// 见 [`Self::take_settled_light`]。
    ///
    /// Chunks sent before their light was done: ticks left to wait and the
    /// sections whose light changed since. See [`Self::take_settled_light`].
    early_light: BTreeMap<ChunkPos, (u8, LightChanges)>,
    now: Instant,
    desired_chunks_per_tick: f32,
    batch_quota: f32,
    unacknowledged_batches: i32,
    /// 还没收到过确认，这时只发脚下 5×5 里的。官方在这之前只许一批，可是刚进世界时近处的
    /// 区块往往分几刻才交付，先读好的几个占掉这一批，后面的就得等一个往返；旁边有人时先
    /// 读好的还可能是远处的。
    ///
    /// No acknowledgement came yet; only the 5x5 around the player goes out until then.
    /// Vanilla allows a single batch, but right after joining the near chunks tend to be
    /// delivered over a few ticks: the first few would use up that batch and the rest wait a
    /// round trip. Next to other players the first ones ready may even be far ones.
    opening: bool,
}

impl Default for PlayerChunkSender {
    fn default() -> Self {
        Self {
            pending: BTreeMap::new(),
            ordered_for: None,
            ordered: Vec::new(),
            changes: 0,
            tracked_log: Vec::new(),
            tracked_log_full: false,
            early_light: BTreeMap::new(),
            now: Instant::now(),
            desired_chunks_per_tick: START_CHUNKS_PER_TICK,
            batch_quota: 0.0,
            unacknowledged_batches: 0,
            opening: true,
        }
    }
}

impl PlayerChunkSender {
    /// 世界线程在视图变化之前把当前时刻写进来，入队和发出都用墙上时间。
    pub(crate) fn set_now(&mut self, now: Instant) {
        self.now = now;
    }

    fn mark_pending(&mut self, pos: ChunkPos) {
        self.changes += 1;
        self.log_tracked(pos);
        self.ordered_for = None;
        self.pending.entry(pos).or_insert(self.now);
    }

    /// 这个区块离开了视图，返回客户端是否已经有它，有的话要发 `forget_level_chunk`。
    fn drop_chunk(&mut self, pos: ChunkPos) -> bool {
        self.changes += 1;
        self.log_tracked(pos);
        self.ordered_for = None;
        self.early_light.remove(&pos);
        self.pending.remove(&pos).is_none()
    }

    /// 发出一个区块时前面还有没算完的光照。包里已经是改过的方块，客户端不会为它们重算光照，
    /// 而里面的区块平时又不发 `light_update`，要记下来等算完补发一次。
    ///
    /// A chunk went out while light was still pending. It already carries the
    /// edited blocks, so the client never relights them, and inner chunks get
    /// no `light_update`; remember it so the result can follow.
    fn note_early_light(&mut self, pos: ChunkPos) {
        self.early_light
            .insert(pos, (EARLY_LIGHT_TICKS, LightChanges::default()));
    }

    /// 这个区块的光照变了而这名玩家不在它边上：是带着旧光照发出去的就记下来。
    ///
    /// Light changed in an inner chunk: keep it if the chunk went out early.
    pub(crate) fn add_early_light(&mut self, pos: ChunkPos, changes: LightChanges) {
        if let Some((_, missed)) = self.early_light.get_mut(&pos) {
            missed.sky |= changes.sky;
            missed.block |= changes.block;
        }
    }

    /// 取出该补发光照的区块：光照全部算完，或者等满了 [`EARLY_LIGHT_TICKS`]（一直有灯在闪的
    /// 地方光照没有算完的时候）。每刻调一次。
    ///
    /// Takes the chunks whose light can follow now: all light is done, or the
    /// wait is over where light never settles. Called once a tick.
    fn take_settled_light(&mut self, settled: bool) -> Vec<(ChunkPos, LightChanges)> {
        let mut ready = Vec::new();
        self.early_light.retain(|&pos, (ticks, missed)| {
            *ticks -= 1;
            let keep = !settled && *ticks > 0;
            if !keep && *missed != LightChanges::default() {
                ready.push((pos, *missed));
            }
            keep
        });
        ready
    }

    /// 清空待发区块。
    ///
    /// Clear the pending chunks.
    fn clear_pending(&mut self) {
        self.changes += 1;
        self.tracked_log_full = true;
        self.tracked_log.clear();
        self.pending.clear();
        self.early_light.clear();
        self.ordered_for = None;
        self.ordered = Vec::new();
    }

    /// 记下一个已发状态可能变了的区块。
    ///
    /// Note a chunk whose sent state may have changed.
    fn log_tracked(&mut self, pos: ChunkPos) {
        if self.tracked_log_full {
            return;
        }
        if self.tracked_log.len() >= TRACKED_LOG_CAP {
            self.tracked_log_full = true;
            self.tracked_log.clear();
            return;
        }
        self.tracked_log.push(pos);
    }

    fn is_pending(&self, pos: ChunkPos) -> bool {
        self.pending.contains_key(&pos)
    }

    /// 测试专用：待发区块是不是发完了。正式路径靠客户端确认推进配额。
    ///
    /// Test-only: whether every pending chunk has been sent. The real path is
    /// driven by client acknowledgements.
    #[cfg(test)]
    pub(crate) fn pending_is_empty_for_test(&self) -> bool {
        self.pending.is_empty()
    }

    /// 测试专用：假装客户端确认了一批，把发送配额推到上限。
    /// 正式路径由客户端的 `chunk_batch_received` 决定配额。
    ///
    /// Test-only: pretend a client acknowledged a batch so the full quota is
    /// available. The real path is paced by `chunk_batch_received`.
    #[cfg(test)]
    pub(crate) fn fill_quota_for_test(&mut self) {
        self.on_batch_received(f32::MAX);
        self.batch_quota = 64.0;
    }

    /// 测试专用：假装客户端确认了一批、要每刻 `desired` 个区块（正式路径的
    /// `chunk_batch_received`），这样一刻只发几个，`pending` 一点点变短。
    ///
    /// Test-only: pretend the client acknowledged a batch asking for `desired`
    /// chunks per tick (the real `chunk_batch_received`), so only a few go out
    /// each tick and `pending` shrinks bit by bit.
    #[cfg(test)]
    pub(crate) fn acknowledge_for_test(&mut self, desired: f32) {
        self.on_batch_received(desired);
    }

    /// 在区块离开 `pending` 之前，把这一刻写进出站缓冲的墙上延迟记进剖析器。
    fn record_batch(&self, batch: &[ChunkPos], profiler: &mut Profiler) {
        let sent = profiler.now();
        for pos in batch {
            if let Some(&entered) = self.pending.get(pos) {
                profiler.record_chunk_latency(entered, sent);
            }
        }
    }

    /// 处理客户端的 `chunk_batch_received`。
    fn on_batch_received(&mut self, desired_chunks_per_tick: f32) {
        self.unacknowledged_batches = (self.unacknowledged_batches - 1).max(0);
        self.desired_chunks_per_tick = if desired_chunks_per_tick.is_nan() {
            MIN_CHUNKS_PER_TICK
        } else {
            desired_chunks_per_tick.clamp(MIN_CHUNKS_PER_TICK, MAX_CHUNKS_PER_TICK)
        };
        if self.unacknowledged_batches == 0 {
            self.batch_quota = 1.0;
        }
        self.opening = false;
    }

    /// 取出这一 tick 要发的区块，近的在前。`center` 是玩家此刻所在的区块。
    ///
    /// 只取 `is_ready` 的候选：已加载模式下视野里有些区块还没交付，
    /// 近处没加载不能把远处已加载的卡住；近处一旦交付又会排在远处前面。
    fn next_batch(
        &mut self,
        center: ChunkPos,
        is_ready: impl Fn(ChunkPos) -> bool,
        profiler: &mut Profiler,
    ) -> Vec<ChunkPos> {
        if self.unacknowledged_batches >= MAX_UNACKNOWLEDGED_BATCHES {
            return Vec::new();
        }
        let max_batch_size = self.desired_chunks_per_tick.max(1.0);
        self.batch_quota = (self.batch_quota + self.desired_chunks_per_tick).min(max_batch_size);
        if self.pending.is_empty() {
            // 闲下来以后 TCP 的发送窗口会缩回去，上次量到的速度不再算数，下次从头试起。
            // An idle connection shrinks its TCP window, so what was measured no longer holds.
            self.desired_chunks_per_tick = self.desired_chunks_per_tick.min(START_CHUNKS_PER_TICK);
            return Vec::new();
        }

        let opening = self.opening;
        let chunks = self.take_nearest(
            center,
            self.batch_quota.floor() as usize,
            |pos| {
                (!opening || distance_squared(center, pos) <= OPENING_REACH_SQUARED)
                    && is_ready(pos)
            },
            profiler,
        );
        if chunks.is_empty() {
            // 只跳过了还没交付的区块：配额留着，交付了下一刻立刻补发，
            // 也不占一个「未确认批次」的名额。
            return Vec::new();
        }
        self.unacknowledged_batches += 1;
        self.batch_quota -= chunks.len() as f32;
        chunks
    }

    fn take_nearest(
        &mut self,
        center: ChunkPos,
        count: usize,
        is_ready: impl Fn(ChunkPos) -> bool,
        profiler: &mut Profiler,
    ) -> Vec<ChunkPos> {
        if count == 0
            || (self.ordered_for != Some(center) && !self.pending.keys().copied().any(&is_ready))
        {
            self.changes += 1;
            return Vec::new();
        }
        if self.ordered_for != Some(center) {
            self.ordered.clear();
            self.ordered.extend(self.pending.keys().copied());
            // 同距沿用待发表的坐标顺序。 / Preserve map order for equal distances.
            self.ordered
                .sort_by_key(|&pos| distance_squared(center, pos));
            self.ordered_for = Some(center);
        }
        let mut nearest = Vec::new();
        for pos in self
            .ordered
            .extract_if(.., |pos| is_ready(*pos))
            .take(count)
        {
            if nearest.is_empty() {
                nearest.reserve(count.min(self.pending.len()));
            }
            nearest.push(pos);
        }
        if self.ordered.is_empty() {
            self.ordered = Vec::new();
        }
        self.record_batch(&nearest, profiler);
        for &pos in &nearest {
            self.pending.remove(&pos);
            self.log_tracked(pos);
        }
        self.changes += 1;
        nearest
    }
}

fn distance_squared(a: ChunkPos, b: ChunkPos) -> i64 {
    let dx = i64::from(a.x) - i64::from(b.x);
    let dz = i64::from(a.z) - i64::from(b.z);
    dx * dx + dz * dz
}

/// 单个区块的观察者列表（按 `PlayerId` 升序）：最多 4 名玩家内联在栈上，超过 4 名退回
/// 堆上 `Vec`。多数区块只被 1–4 名玩家覆盖，内联避免成千上万个小 `Vec` 堆分配。
///
/// Per-chunk observer list (sorted by ascending `PlayerId`): up to 4 players
/// stored inline, spilling to a heap `Vec` beyond 4.
#[derive(Debug, Clone)]
enum ViewerList {
    Inline { ids: [PlayerId; 4], len: u8 },
    Heap(Vec<PlayerId>),
}

impl ViewerList {
    fn single(id: PlayerId) -> Self {
        Self::Inline {
            ids: [id, PlayerId(0), PlayerId(0), PlayerId(0)],
            len: 1,
        }
    }

    fn as_slice(&self) -> &[PlayerId] {
        match self {
            Self::Inline { ids, len } => &ids[..usize::from(*len)],
            Self::Heap(vec) => vec.as_slice(),
        }
    }

    fn insert(&mut self, id: PlayerId) {
        match self {
            Self::Inline { ids, len } => {
                let n = usize::from(*len);
                let Err(pos) = ids[..n].binary_search(&id) else {
                    return;
                };
                if n < 4 {
                    ids.copy_within(pos..n, pos + 1);
                    ids[pos] = id;
                    *len += 1;
                } else {
                    let mut vec = Vec::with_capacity(8);
                    vec.extend_from_slice(&ids[..pos]);
                    vec.push(id);
                    vec.extend_from_slice(&ids[pos..n]);
                    *self = Self::Heap(vec);
                }
            }
            Self::Heap(vec) => {
                if let Err(pos) = vec.binary_search(&id) {
                    vec.insert(pos, id);
                }
            }
        }
    }

    /// 移走 `id`，返回列表是否已变空。
    ///
    /// Remove `id` and return whether the list is now empty.
    fn remove(&mut self, id: PlayerId) -> bool {
        match self {
            Self::Inline { ids, len } => {
                let n = usize::from(*len);
                if let Ok(pos) = ids[..n].binary_search(&id) {
                    ids.copy_within(pos + 1..n, pos);
                    *len -= 1;
                }
                *len == 0
            }
            Self::Heap(vec) => {
                if let Ok(pos) = vec.binary_search(&id) {
                    vec.remove(pos);
                }
                vec.is_empty()
            }
        }
    }
}

/// 岛内「区块 → 观察者列表」增量索引。
///
/// 只要区块在某名玩家的跟踪范围 `T(vd)` 里（无论还在 `pending` 还是已经发完），该玩家就
/// 登记在这里，且每个区块的列表按 `PlayerId` 升序排列。方块广播、光照广播、玩家配对直接
/// 查表，最后一个观察者离开时立刻清理 `chunk_cache`，去掉多处 O(P) / O(P²) 的全岛扫描。
///
/// Per-island incremental `ChunkPos -> viewers` index. Every player whose
/// tracked view `T(vd)` covers a chunk is listed here in ascending `PlayerId`
/// order (whether pending or already sent). Block broadcasts, light broadcasts
/// and player pairing look up this table directly, and when the last observer
/// leaves a chunk its `chunk_cache` entry is evicted immediately.
#[derive(Debug, Default)]
pub(crate) struct ChunkObservers {
    chunks: HashMap<ChunkPos, ViewerList, ChunkHasherBuilder>,
}

impl ChunkObservers {
    pub(crate) fn add(&mut self, pos: ChunkPos, id: PlayerId) {
        match self.chunks.get_mut(&pos) {
            Some(list) => list.insert(id),
            None => {
                self.chunks.insert(pos, ViewerList::single(id));
            }
        }
    }

    /// 移走 `(pos, id)`；返回 `true` 表示 `pos` 已经没有任何观察者。
    ///
    /// Remove `(pos, id)`; returns `true` when `pos` has no observers left.
    pub(crate) fn remove(&mut self, pos: ChunkPos, id: PlayerId) -> bool {
        let Some(list) = self.chunks.get_mut(&pos) else {
            return false;
        };
        if list.remove(id) {
            self.chunks.remove(&pos);
            true
        } else {
            false
        }
    }

    pub(crate) fn add_view(&mut self, id: PlayerId, view: ChunkView) {
        for pos in view.chunks() {
            self.add(pos, id);
        }
    }

    pub(crate) fn remove_view(&mut self, id: PlayerId, view: ChunkView, cache: &mut ChunkCache) {
        for pos in view.chunks() {
            if self.remove(pos, id) {
                cache.remove_pos(pos);
            }
        }
    }

    /// 视野覆盖 `pos` 的玩家切片，按 `PlayerId` 升序。
    ///
    /// Players whose view covers `pos`, in ascending `PlayerId` order.
    pub(crate) fn viewers(&self, pos: ChunkPos) -> &[PlayerId] {
        self.chunks.get(&pos).map_or(&[], ViewerList::as_slice)
    }

    /// 是否有至少一名玩家的视野覆盖 `pos`。
    ///
    /// Whether at least one player's view covers `pos`.
    #[cfg(any(test, debug_assertions))]
    pub(crate) fn has_any(&self, pos: ChunkPos) -> bool {
        self.chunks.contains_key(&pos)
    }

    /// 核对用：索引和「照 `players` 的跟踪范围从头建一份」是不是一模一样。不一样时返回
    /// 第一处差异的说明。只在调试构建的不变量检查和测试里调。
    ///
    /// For checks: whether the index equals one rebuilt from the tracked
    /// views of `players`. Returns a description of the first difference.
    /// Only called by debug-build invariant checks and tests.
    pub(crate) fn mismatch_with(&self, players: &crate::player::PlayerMap) -> Option<String> {
        // 每名玩家范围里的每个区块都登记着他；登记总数又和范围总数相等，就没有多出来的。
        // Every chunk of every view lists its player, and the totals agree, so
        // nothing extra is listed either.
        let mut expected = 0usize;
        for (&id, player) in players {
            let Some(view) = player.chunks.view() else {
                continue;
            };
            for pos in view.chunks() {
                if !self.viewers(pos).contains(&id) {
                    return Some(format!(
                        "{pos:?} does not list {id:?}, whose view covers it"
                    ));
                }
                expected += 1;
            }
        }
        let indexed: usize = self.chunks.values().map(|list| list.as_slice().len()).sum();
        (indexed != expected)
            .then(|| format!("{indexed} entries indexed, the views of the players give {expected}"))
    }

    /// 岛拆分：把 `moved` 里这些玩家的视野从原索引搬进新索引，原岛上失去最后观察者的区块
    /// 同步从 `cache` 丢弃。
    ///
    /// Island split: move the views of `moved` players into a new index,
    /// evicting chunks that lose their last observer from `cache`.
    pub(crate) fn split_off_players(
        &mut self,
        moved: &crate::player::PlayerMap,
        mut cache: Option<&mut ChunkCache>,
    ) -> Self {
        let mut out = Self::default();
        for (&id, player) in moved {
            if let Some(view) = player.chunks.view() {
                for pos in view.chunks() {
                    if self.remove(pos, id)
                        && let Some(cache) = cache.as_deref_mut()
                    {
                        cache.remove_pos(pos);
                    }
                }
                out.add_view(id, view);
            }
        }
        out
    }

    /// 岛合并：把另一份索引并进来。
    ///
    /// Island merge: fold another observer index into this one.
    pub(crate) fn absorb(&mut self, other: Self) {
        for (pos, list) in other.chunks {
            match self.chunks.get_mut(&pos) {
                Some(existing) => {
                    for &id in list.as_slice() {
                        existing.insert(id);
                    }
                }
                None => {
                    self.chunks.insert(pos, list);
                }
            }
        }
    }
}

/// 一名玩家的区块跟踪状态。
#[derive(Debug, Default)]
pub(crate) struct ChunkTracker {
    view: Option<ChunkView>,
    /// 这名玩家在 [`ChunkObservers`] 里的登记被动过几次（换视图、丢视图、整个重新登记）。
    /// 借玩家时用它判断「借出去期间登记有没有变」，见 [`Self::observer_state`]。
    ///
    /// How many times this player's entries in [`ChunkObservers`] were touched
    /// (a view change, a dropped view, a fresh registration). Borrowing uses it
    /// to tell whether the entries changed while on loan; see
    /// [`Self::observer_state`].
    observer_changes: u32,
    pub(crate) sender: PlayerChunkSender,
}

impl ChunkTracker {
    /// 换到新的视图：先发中心，再发 forget，最后把新区块放进 `pending`，同时增量维护
    /// `observers` 和 `chunk_cache`。
    ///
    /// 中心必须最先到：超出客户端范围的区块会被丢弃，也不会被重新请求。
    fn apply_view(
        &mut self,
        id: PlayerId,
        next: ChunkView,
        links: &mut Links,
        observers: &mut ChunkObservers,
        chunk_cache: &mut ChunkCache,
    ) {
        if self.view == Some(next) {
            return;
        }
        if self.view.map(|view| view.center) != Some(next.center) {
            let ChunkPos { x, z } = next.center;
            links.send(id, &SetChunkCacheCenter { x, z });
        }

        let (entered, left) = view_difference(self.view, next);
        for pos in left {
            if self.sender.drop_chunk(pos) {
                let ChunkPos { x, z } = pos;
                links.send(id, &ForgetLevelChunk { x, z });
            }
            if observers.remove(pos, id) {
                chunk_cache.remove_pos(pos);
            }
        }
        for pos in entered {
            self.sender.mark_pending(pos);
            observers.add(pos, id);
        }
        self.view = Some(next);
        self.note_observer_change();
    }

    /// 这名玩家在观察者索引里的登记刚被动过。
    ///
    /// This player's entries in the observer index were just touched.
    pub(crate) fn note_observer_change(&mut self) {
        self.observer_changes = self.observer_changes.wrapping_add(1);
    }

    /// 跟踪范围和登记的变动计数。两次读到的一样，这名玩家在观察者索引里的登记期间就没
    /// 被动过（范围变过又变回来也算动过）。
    ///
    /// The tracked view and the change count of the registrations. Two equal
    /// readings mean the player's observer entries were not touched in between
    /// (a view that changed and changed back counts as touched).
    pub(crate) fn observer_state(&self) -> (Option<ChunkView>, u32) {
        (self.view, self.observer_changes)
    }

    /// 换维度：旧维度的视图整个丢掉，不发 forget（客户端收到重生包时已经丢了全部区块）。
    /// 返回原来的视图，调用方据此从 `ChunkObservers` 和 `ChunkCache` 注销。
    /// 发送节奏（客户端要的每刻区块数、没确认的批次）是连接的状态，留着。
    ///
    /// Changing dimension: drop the old dimension's view without forgets (the
    /// client discarded every chunk on the respawn packet) and return the old
    /// view so callers can remove it from `ChunkObservers` and `ChunkCache`.
    /// The sending pace belongs to the connection and stays.
    pub(crate) fn forget_level(&mut self) -> Option<ChunkView> {
        self.sender.clear_pending();
        self.note_observer_change();
        self.view.take()
    }

    /// [`Self::is_chunk_tracked`] 的全部输入：视图和 `pending` 的变动计数。两刻之间它没变，
    /// 这名玩家对任何区块的判定就都没变。
    ///
    /// Every input of [`Self::is_chunk_tracked`]: the view and the change count
    /// of `pending`. When it is unchanged between two ticks, the answer for
    /// every chunk is too.
    pub(crate) fn pairing_state(&self) -> (Option<ChunkView>, u64) {
        (self.view, self.sender.changes)
    }

    /// 取走上次取走以后 [`Self::is_chunk_tracked`] 可能变了的区块（视图不变时只有进出过
    /// `pending` 的那些），逐个交给 `each`。记不全时返回 `false`：调用方要当成任何区块都
    /// 可能变了。视图本身的变化不在这里，调用方另看 [`Self::view`]。
    ///
    /// Take the chunks whose [`Self::is_chunk_tracked`] may have changed since
    /// the last call (with the view unchanged, the ones that entered or left
    /// `pending`), handing each to `each`. Returns `false` when the log is
    /// incomplete: the caller must assume any chunk may have changed. Changes
    /// of the view itself are not logged; callers watch [`Self::view`].
    pub(crate) fn drain_tracked_changes(&mut self, mut each: impl FnMut(ChunkPos)) -> bool {
        let complete = !std::mem::take(&mut self.sender.tracked_log_full);
        for pos in self.sender.tracked_log.drain(..) {
            each(pos);
        }
        complete
    }

    /// 当前跟踪范围；还没有视图时是 `None`。
    ///
    /// Current tracked view, or `None` before the first view.
    pub(crate) fn view(&self) -> Option<ChunkView> {
        self.view
    }

    /// 现在的视图中心；还没有视图时是 `None`。
    pub(crate) fn view_center(&self) -> Option<ChunkPos> {
        self.view.map(|view| view.center)
    }

    /// 测试专用：把跟踪范围钉在给定的中心和视距（不改客户端的发包，只给不变量核对用）。
    ///
    /// Test only: pin the tracked range to the given centre and view distance
    /// (no packets, for invariant checks).
    pub(crate) fn set_view_for_test(&mut self, center: ChunkPos, view_distance: i32) {
        self.view = Some(ChunkView {
            center,
            view_distance,
        });
        self.note_observer_change();
    }

    /// 跟踪范围的中心和切比雪夫半径（`T(vd)` 每个区块离中心都不超过 vd + 1）；还没有视图时
    /// 是 `None`。
    ///
    /// The centre and Chebyshev radius of the tracked range (every chunk of
    /// `T(vd)` is within vd + 1 of the centre); `None` before the first view.
    pub(crate) fn tracked_bounds(&self) -> Option<(ChunkPos, i32)> {
        self.view
            .map(|view| (view.center, view.view_distance.saturating_add(1)))
    }

    /// 这个区块是否还在 `pending` 里等着发送。
    ///
    /// Whether this chunk is still queued in `pending`.
    pub(crate) fn is_pending(&self, pos: ChunkPos) -> bool {
        self.sender.is_pending(pos)
    }

    /// 这个区块在跟踪范围里，而且已经发给客户端了。
    ///
    /// 方块更新和实体都只发给满足这个条件的玩家。还在 `pending` 的区块发送时就是最新内容。
    pub(crate) fn is_chunk_tracked(&self, pos: ChunkPos) -> bool {
        self.view.is_some_and(|view| view.contains(pos)) && !self.sender.is_pending(pos)
    }

    /// `ChunkMap.isChunkOnTrackedBorder`：这个区块已经发给客户端了，8 个邻居里却有没发的。
    ///
    /// `light_update` 只发给满足这个条件的玩家，客户端缺邻居时自己算不准这个区块的光照。
    pub(crate) fn is_chunk_on_tracked_border(&self, pos: ChunkPos) -> bool {
        self.is_chunk_tracked(pos)
            && (-1..=1).any(|dx| {
                (-1..=1).any(|dz| {
                    (dx, dz) != (0, 0)
                        && !self.is_chunk_tracked(ChunkPos::new(pos.x + dx, pos.z + dz))
                })
            })
    }
}

/// 让这名玩家的视图跟上它现在的位置和视距。位置和视距都没变时什么也不做。
pub(crate) fn update_player_view(
    player: &mut Player,
    links: &mut Links,
    observers: &mut ChunkObservers,
    chunk_cache: &mut ChunkCache,
    server_view_distance: i32,
) {
    let next = ChunkView {
        center: player.chunk_pos(),
        view_distance: player.view_distance(server_view_distance),
    };
    player
        .chunks
        .apply_view(player.id, next, links, observers, chunk_cache);
}

/// tick 第 4 阶段：每名玩家比较一次 `(center, vd)`。
pub(crate) fn update_views(region: &mut Region) {
    let now = region.profiler.now();
    for player in region.players.values_mut() {
        player.chunks.sender.set_now(now);
        update_player_view(
            player,
            &mut region.links,
            &mut region.chunk_observers,
            &mut region.chunk_cache,
            region.view_distance,
        );
    }
}

/// 这一刻待发缓存未命中的唯一区块数达到该阈值时，改用工作池并行编码。
///
/// Minimum number of unique uncached chunks in a tick's send pass before
/// encoding their bodies in parallel on a worker pool.
const PARALLEL_ENCODE_THRESHOLD: usize = 8;

/// tick 第 10 阶段：每名玩家最多发一批，发完把没人跟踪的区块从编码缓存里丢掉（测试快捷入口）。
#[cfg(test)]
pub(crate) fn send_chunks(region: &mut Region) {
    send_chunks_with_pool(region, None, 0);
}

/// 带工作池的 [`send_chunks`]：缓存未命中且本刻唯一待编区块达到
/// [`PARALLEL_ENCODE_THRESHOLD`] 时并行编码包体，字节和发包顺序与串行路径完全一致。
///
/// [`send_chunks`] with a worker pool: when a tick has at least
/// [`PARALLEL_ENCODE_THRESHOLD`] unique uncached chunks to send, encode their
/// bodies in parallel while keeping bytes and packet order identical.
pub(crate) fn send_chunks_with_pool(
    region: &mut Region,
    entity_pool: Option<&WorkerPool>,
    entity_threads: usize,
) {
    let now = region.profiler.now();
    region
        .chunk_cache
        .expire(region.tick.game_time().unsigned_abs());
    let light_settled = !region.chunks.has_pending_light_updates();
    let mut batches: Vec<(PlayerId, Vec<ChunkPos>)> = Vec::new();
    for (&id, player) in &mut region.players {
        if !region.links.is_open(id) {
            continue;
        }
        for (pos, changes) in player.chunks.sender.take_settled_light(light_settled) {
            let frames = encode_light_update(&region.chunks, pos, changes);
            region.links.send_frames(id, &frames);
        }
        player.chunks.sender.set_now(now);
        let chunks = &region.chunks;
        let batch = player.chunks.sender.next_batch(
            player.chunk_pos(),
            |pos| chunks.is_loaded(pos) && region.tick_levels.ready_to_send(pos),
            &mut region.profiler,
        );
        if !batch.is_empty() {
            batches.push((id, batch));
        }
    }

    let encoded = encode_missing_bodies(region, &batches, entity_pool, entity_threads);

    for (id, batch) in batches {
        if !region.links.is_open(id) {
            continue;
        }
        let Some(player) = region.players.get_mut(&id) else {
            continue;
        };
        region.links.send(id, &ChunkBatchStart);
        let mut skipped = 0usize;
        for &pos in &batch {
            if !region.chunks.is_loaded(pos) {
                // 区块还没交付是暂时的：这一块跳过，留在待发送集合里下一刻再发。
                player.chunks.sender.mark_pending(pos);
                skipped += 1;
                continue;
            }
            let frame_result = if let Some(body) = encoded.get(&pos) {
                chunk_frame_with_body(
                    &mut region.chunk_cache,
                    &region.chunks,
                    pos,
                    body,
                    &mut region.profiler,
                )
            } else {
                chunk_frame(
                    &mut region.chunk_cache,
                    &region.chunks,
                    &region.template_body,
                    pos,
                    &mut region.profiler,
                )
            };
            let frames = match frame_result {
                Ok(frames) => frames,
                Err(ChunkFrameError::NotLoaded { .. }) => {
                    // 编码期间刚好注销了：同样跳过、下一刻再发。
                    player.chunks.sender.mark_pending(pos);
                    skipped += 1;
                    continue;
                }
                Err(error) => {
                    // 包体超过帧长上限：和 `Links::send` 一样踢掉正在请求它的玩家，
                    // 空帧不缓存也不发，别的玩家照样收自己的批次。
                    warn!(%error, player = id.0, ?pos, "kicking a player whose chunk cannot be encoded");
                    region
                        .links
                        .kick(id, &Component::translate(PACKET_ERROR, []));
                    break;
                }
            };
            region.links.send_shared(id, frames);
            crate::plugin::ghosts::again(player, &mut region.links, region.dim, pos, |_| true);
            if !light_settled {
                player.chunks.sender.note_early_light(pos);
            }
        }
        if region.links.is_open(id) {
            let batch_size = (batch.len() - skipped) as i32;
            region.links.send(id, &ChunkBatchFinished { batch_size });
        }
    }
    if region.chunk_cache.has_spare_frames() {
        // 一起加载的玩家进度有先后：还有人没收到的帧留着，不为后来的人重新编码、压缩。
        // Players loading together are not in step; keep what someone has yet to receive.
        let waiting: Vec<_> = region
            .players
            .values()
            .map(|player| &player.chunks.sender)
            .filter(|sender| !sender.pending.is_empty())
            .collect();
        region
            .chunk_cache
            .release_frames(|pos| waiting.iter().any(|sender| sender.is_pending(pos)));
    }
    region.profiler.finish_chunk_sending();
    #[cfg(debug_assertions)]
    assert!(
        region.chunk_cache.all_match(
            |pos| region.chunk_observers.has_any(pos),
            |pos| region.chunks.is_loaded(pos),
        ),
        "chunk_cache 不应留有没人观察的帧，也不应留有没加载的区块的包体"
    );
}

/// 把本刻所有待发批次里既没有帧、也没有预编码包体的区块去重；达到阈值时并行编码，
/// 结果放在返回的表里供本刻组帧用。帧做好以后包体不再需要，所以不进 `chunk_cache`。
///
/// Deduplicate the chunks in this tick's batches that have neither a frame nor
/// a pre-encoded body; when at or above the threshold, encode them in parallel
/// into the returned map for framing this tick. A body is not needed once its
/// frame exists, so these never enter `chunk_cache`.
fn encode_missing_bodies(
    region: &mut Region,
    batches: &[(PlayerId, Vec<ChunkPos>)],
    entity_pool: Option<&WorkerPool>,
    entity_threads: usize,
) -> HashMap<ChunkPos, Vec<u8>> {
    let mut missing = Vec::new();
    let mut seen = HashSet::new();
    for (_, batch) in batches {
        for &pos in batch {
            if !region.chunks.is_loaded(pos) {
                continue;
            }
            refresh_gateway_tags(region, pos);
            if region.chunk_cache.frame(&region.chunks, pos).is_none()
                && !region.chunks.is_template(pos)
                && !region.chunk_cache.has_fresh_body(&region.chunks, pos)
                && seen.insert(pos)
            {
                missing.push(pos);
            }
        }
    }
    if missing.len() < PARALLEL_ENCODE_THRESHOLD {
        return HashMap::new();
    }

    region.profiler.start_sub(SubPhase::EncodeBody);
    let encoded = if let Some(pool) = entity_pool {
        parallel_encode_with_pool(pool, &region.chunks, &missing)
    } else if entity_threads > 1 {
        crate::interaction::with_local_entity_pool(entity_threads, |pool| {
            parallel_encode_with_pool(pool, &region.chunks, &missing)
        })
    } else {
        parallel_encode_scoped(&region.chunks, &missing)
    };
    let encoded = encoded.into_iter().collect();
    region.profiler.end_sub();
    encoded
}

fn refresh_gateway_tags(region: &mut Region, pos: ChunkPos) {
    // 年龄每刻推进，只有要发区块包时才刷新折跃门的标签。
    // Age advances every tick; refresh the tag only when sending the chunk.
    let gateways: Vec<_> = region
        .chunks
        .chunk(pos)
        .block_entities()
        .filter(|entity| entity.kind == mc_bamboo_data::registries::block_entity_type::END_GATEWAY)
        .map(|entity| {
            BlockPos::new(
                pos.x * 16 + entity.x as i32,
                entity.y,
                pos.z * 16 + entity.z as i32,
            )
        })
        .collect();
    for gateway in gateways {
        let tag = crate::block_items::gateway_update_tag(&region.block_entities, gateway);
        region.chunks.set_update_tag(gateway, Some(tag));
    }
}

fn parallel_encode_with_pool(
    pool: &WorkerPool,
    store: &ChunkStore,
    positions: &[ChunkPos],
) -> Vec<(ChunkPos, Vec<u8>)> {
    let mut results: Vec<Option<Vec<u8>>> = vec![None; positions.len()];
    let workers = pool.parallelism().min(positions.len()).max(1);
    let chunk_size = positions.len().div_ceil(workers);
    let jobs: Vec<Box<dyn FnOnce() + Send + '_>> = positions
        .chunks(chunk_size)
        .zip(results.chunks_mut(chunk_size))
        .map(|(pos_slice, out_slice)| {
            let job: Box<dyn FnOnce() + Send + '_> = Box::new(move || {
                for (&pos, slot) in pos_slice.iter().zip(out_slice.iter_mut()) {
                    *slot = Some(encode_chunk(store, pos));
                }
            });
            job
        })
        .collect();
    pool.run(jobs);
    positions
        .iter()
        .copied()
        .zip(results)
        .map(|(pos, body)| (pos, body.expect("encoded chunk body")))
        .collect()
}

fn parallel_encode_scoped(store: &ChunkStore, positions: &[ChunkPos]) -> Vec<(ChunkPos, Vec<u8>)> {
    let workers = (positions.len() / 4)
        .clamp(2, crate::world::recommended_entity_threads().max(2))
        .min(positions.len());
    let chunk_size = positions.len().div_ceil(workers);
    let mut results: Vec<Option<Vec<u8>>> = vec![None; positions.len()];
    // 临时线程替同一个世界编码：带上当前线程的标签和启动表绑定。
    // The scoped threads encode for the same world: carry this thread's binding of tags and
    // startup registries.
    let world = mc_bamboo_data::world_data::carry();
    let world = &world;
    std::thread::scope(|scope| {
        let mut iter = positions
            .chunks(chunk_size)
            .zip(results.chunks_mut(chunk_size));
        let first = iter.next();
        for (pos_slice, out_slice) in iter {
            scope.spawn(move || {
                let _bound = world.bind();
                for (&pos, slot) in pos_slice.iter().zip(out_slice.iter_mut()) {
                    *slot = Some(encode_chunk(store, pos));
                }
            });
        }
        if let Some((pos_slice, out_slice)) = first {
            for (&pos, slot) in pos_slice.iter().zip(out_slice.iter_mut()) {
                *slot = Some(encode_chunk(store, pos));
            }
        }
    });
    positions
        .iter()
        .copied()
        .zip(results)
        .map(|(pos, body)| (pos, body.expect("encoded chunk body")))
        .collect()
}

/// 处理客户端的 `chunk_batch_received`。
pub(crate) fn on_chunk_batch_received(region: &mut Region, id: PlayerId, desired: f32) {
    if let Some(player) = region.players.get_mut(&id) {
        player.chunks.sender.on_batch_received(desired);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use mc_bamboo_data::packets::play::clientbound;
    use mc_bamboo_protocol::{
        codec::Reader,
        frame::{MAX_FRAME_LEN, find_frame},
        packet::ClientboundPacket,
    };

    use super::*;
    use crate::{
        chunk_encoding::{ChunkCache, encode_template},
        inbound::PlayerSink,
        outgoing::Outgoing,
        profiler::{Metric, Series},
        world::tests::{Harness, SPAWN_X, SPAWN_Z},
    };
    use std::sync::Arc;

    use mc_bamboo_core::BlockPos;
    use mc_bamboo_data::blocks;
    use mc_bamboo_protocol::{frame::append_frame, packet::play::LevelChunkWithLight};
    use mc_bamboo_world::store::ChunkStore;

    const ORIGIN: ChunkPos = ChunkPos::new(0, 0);
    const PLAYER: PlayerId = PlayerId(1);

    fn view(x: i32, z: i32, view_distance: i32) -> ChunkView {
        ChunkView {
            center: ChunkPos::new(x, z),
            view_distance,
        }
    }

    fn chunk(x: i32, z: i32) -> ChunkPos {
        ChunkPos::new(x, z)
    }

    /// 包围盒之外再多看两圈，确认集合真的没有漏到外面。
    fn all_near(view_distance: i32) -> impl Iterator<Item = ChunkPos> {
        let radius = view_distance + 3;
        (-radius..=radius).flat_map(move |x| (-radius..=radius).map(move |z| chunk(x, z)))
    }

    fn sorted(mut positions: Vec<ChunkPos>) -> Vec<ChunkPos> {
        positions.sort_unstable();
        positions
    }

    #[test]
    fn tracking_set_boundary_vectors() {
        let tracked = view(0, 0, 8);
        for (x, z) in [(9, 0), (9, 2), (9, 3), (9, 5), (8, 7), (7, 7)] {
            assert!(tracked.contains(chunk(x, z)), "({x}, {z})");
        }
        for (x, z) in [(9, 6), (8, 8), (10, 0), (9, 9)] {
            assert!(!tracked.contains(chunk(x, z)), "({x}, {z})");
        }
    }

    #[test]
    fn render_set_boundary_vectors() {
        let rendered = view(0, 0, 8);
        for (x, z) in [(8, 0), (8, 1), (8, 4), (7, 6)] {
            assert!(rendered.is_in_view_distance(chunk(x, z)), "({x}, {z})");
        }
        for (x, z) in [(8, 5), (7, 7), (9, 0)] {
            assert!(!rendered.is_in_view_distance(chunk(x, z)), "({x}, {z})");
        }
    }

    #[test]
    fn set_sizes_match_the_table() {
        let sizes = [
            (2, 49, 25),
            (3, 81, 49),
            (4, 117, 77),
            (6, 213, 157),
            (8, 329, 257),
            (10, 473, 385),
            (12, 637, 533),
            (16, 1057, 921),
            (32, 3725, 3461),
        ];
        for (view_distance, tracked, rendered) in sizes {
            let current = view(0, 0, view_distance);
            let t = all_near(view_distance)
                .filter(|&pos| current.contains(pos))
                .count();
            let r = all_near(view_distance)
                .filter(|&pos| current.is_in_view_distance(pos))
                .count();
            assert_eq!((t, r), (tracked, rendered), "vd {view_distance}");
            assert_eq!(current.chunks().count(), tracked, "vd {view_distance}");
        }
    }

    #[test]
    fn stepping_changes_as_many_chunks_as_the_table_says() {
        let steps = [
            (2, 7, 13),
            (3, 9, 17),
            (4, 11, 19),
            (6, 15, 25),
            (8, 19, 31),
            (10, 23, 37),
            (12, 27, 41),
            (16, 35, 53),
            (32, 67, 99),
        ];
        for (view_distance, along_axis, diagonal) in steps {
            let start = view(0, 0, view_distance);
            for (target, expected) in [
                (view(1, 0, view_distance), along_axis),
                (view(1, 1, view_distance), diagonal),
            ] {
                let (entered, left) = view_difference(Some(start), target);
                assert_eq!(entered.len(), expected, "vd {view_distance}");
                assert_eq!(left.len(), expected, "vd {view_distance}");
            }
        }
    }

    #[test]
    fn tracking_set_is_the_render_set_plus_its_neighbours() {
        for view_distance in 2..=32 {
            let current = view(0, 0, view_distance);
            let mut expected = BTreeSet::new();
            for pos in all_near(view_distance).filter(|&pos| current.is_in_view_distance(pos)) {
                for dx in -1..=1 {
                    for dz in -1..=1 {
                        expected.insert(chunk(pos.x + dx, pos.z + dz));
                    }
                }
            }
            let tracked: BTreeSet<ChunkPos> = current.chunks().collect();
            assert_eq!(tracked, expected, "vd {view_distance}");
        }
    }

    #[test]
    fn square_view_of_m1_misses_chunks_of_the_tracking_set() {
        let current = view(0, 0, 8);
        let square: BTreeSet<ChunkPos> = (-8..=8)
            .flat_map(|x| (-8..=8).map(move |z| chunk(x, z)))
            .collect();
        let tracked: BTreeSet<ChunkPos> = current.chunks().collect();

        assert_eq!(square.len(), 289);
        assert_eq!(tracked.difference(&square).count(), 44);
        assert_eq!(square.difference(&tracked).count(), 4);

        let missing_neighbours = all_near(8)
            .filter(|&pos| current.is_in_view_distance(pos))
            .filter(|pos| {
                (-1..=1)
                    .any(|dx| (-1..=1).any(|dz| !square.contains(&chunk(pos.x + dx, pos.z + dz))))
            })
            .count();
        assert_eq!(missing_neighbours, 36);
    }

    #[test]
    fn walking_one_chunk_at_view_distance_2() {
        let (entered, left) = view_difference(Some(view(0, 0, 2)), view(1, 0, 2));

        let column = |x| (-3..=3).map(move |z| chunk(x, z)).collect::<Vec<_>>();
        assert_eq!(entered, column(4));
        assert_eq!(left, column(-3));
    }

    #[test]
    fn walking_one_chunk_at_view_distance_8_is_rounded() {
        let (entered, left) = view_difference(Some(view(0, 0, 8)), view(1, 0, 8));

        let mut expected = vec![
            chunk(6, -9),
            chunk(6, 9),
            chunk(8, -8),
            chunk(8, 8),
            chunk(9, -7),
            chunk(9, 7),
            chunk(9, -6),
            chunk(9, 6),
        ];
        expected.extend((-5..=5).map(|z| chunk(10, z)));
        assert_eq!(sorted(entered), sorted(expected));
        assert_eq!(left.len(), 19);
    }

    #[test]
    fn first_view_enters_everything_and_leaves_nothing() {
        let (entered, left) = view_difference(None, view(0, 0, 2));
        assert_eq!(entered.len(), 49);
        assert!(left.is_empty());
    }

    #[test]
    fn same_view_changes_nothing() {
        let (entered, left) = view_difference(Some(view(5, 5, 4)), view(5, 5, 4));
        assert!(entered.is_empty() && left.is_empty());
    }

    #[test]
    fn view_distance_change_keeps_the_center_and_grows_outward() {
        let (entered, left) = view_difference(Some(view(0, 0, 2)), view(0, 0, 3));
        assert_eq!(entered.len(), 81 - 49);
        assert!(left.is_empty());
    }

    #[test]
    fn disjoint_views_swap_every_chunk_without_scanning_the_gap() {
        let far = 1_900_000;
        let (entered, left) = view_difference(Some(view(-far, -far, 2)), view(far, far, 2));

        assert_eq!(entered.len(), 49);
        assert_eq!(left.len(), 49);
        assert!(entered.iter().all(|pos| pos.x > 0));
        assert!(left.iter().all(|pos| pos.x < 0));
    }

    /// 让 `pending` 里有足够多的区块，都离原点很远不会被取完。
    fn sender_with_many_chunks() -> PlayerChunkSender {
        let mut sender = PlayerChunkSender::default();
        for x in -40..=40 {
            for z in -40..=40 {
                sender.mark_pending(chunk(x, z));
            }
        }
        sender
    }

    #[test]
    fn pending_order_matches_a_fresh_sort_after_moves_and_late_delivery() {
        let mut sender = PlayerChunkSender::default();
        let mut pending = BTreeSet::new();
        let mut profiler = Profiler::default();
        for step in 0..80 {
            let center = chunk(step / 10, 0);
            if step % 10 == 0 {
                let next = view(center.x, 0, 8);
                pending.retain(|&pos| {
                    if next.contains(pos) {
                        true
                    } else {
                        assert!(!sender.drop_chunk(pos));
                        false
                    }
                });
                for pos in next.chunks() {
                    if pending.insert(pos) {
                        sender.mark_pending(pos);
                    }
                }
            }
            if step % 10 == 6 {
                sender.mark_pending(center);
                pending.insert(center);
            }
            let ready = |p: ChunkPos| (p.x + p.z * 5 + step).rem_euclid(4) == 1;
            let count = (step % 9) as usize;
            let mut expected: Vec<_> = pending.iter().copied().filter(|&p| ready(p)).collect();
            expected.sort_by_key(|&p| distance_squared(center, p));
            expected.truncate(count);
            assert_eq!(
                sender.take_nearest(center, count, ready, &mut profiler),
                expected
            );
            for pos in expected {
                pending.remove(&pos);
            }
            assert!(sender.pending.keys().copied().eq(pending.iter().copied()));
            if step == 38 {
                sender.clear_pending();
                pending.clear();
            }
        }
    }

    /// `chunks-movement.md` 7.4 的推演表。
    #[test]
    fn sender_follows_the_worked_example() {
        let mut sender = sender_with_many_chunks();
        let state =
            |sender: &PlayerChunkSender| (sender.batch_quota, sender.unacknowledged_batches);

        assert_eq!(
            sender
                .next_batch(ORIGIN, |_| true, &mut Profiler::default())
                .len(),
            25
        );
        assert_eq!(state(&sender), (0.0, 1));

        assert!(
            sender
                .next_batch(ORIGIN, |_| true, &mut Profiler::default())
                .is_empty()
        );
        assert_eq!(state(&sender), (START_CHUNKS_PER_TICK, 1));

        sender.on_batch_received(3.5);
        assert_eq!(state(&sender), (1.0, 0));
        assert_eq!(
            sender
                .next_batch(ORIGIN, |_| true, &mut Profiler::default())
                .len(),
            3
        );
        assert_eq!(state(&sender), (0.5, 1));

        for unacknowledged in 2..=10 {
            assert_eq!(
                sender
                    .next_batch(ORIGIN, |_| true, &mut Profiler::default())
                    .len(),
                3
            );
            assert_eq!(state(&sender), (0.5, unacknowledged));
        }

        assert!(
            sender
                .next_batch(ORIGIN, |_| true, &mut Profiler::default())
                .is_empty()
        );
        assert_eq!(state(&sender), (0.5, 10));
    }

    #[test]
    fn first_batch_is_the_five_by_five_nearest_first() {
        let mut sender = sender_with_many_chunks();

        let batch = sender.next_batch(ORIGIN, |_| true, &mut Profiler::default());

        let distances: Vec<i64> = batch
            .iter()
            .map(|&pos| distance_squared(ORIGIN, pos))
            .collect();
        assert_eq!(
            distances,
            [
                0, 1, 1, 1, 1, 2, 2, 2, 2, 4, 4, 4, 4, 5, 5, 5, 5, 5, 5, 5, 5, 8, 8, 8, 8
            ]
        );
    }

    /// 第一次确认之前只发 5×5 里的，分几刻读好就分几批发；远处先读好的等着。
    ///
    /// Until the first acknowledgement only the 5x5 goes out, in as many batches as the ticks
    /// it takes to be delivered; far chunks that are ready earlier wait.
    #[test]
    fn the_opening_sends_the_near_chunks_as_they_come() {
        let mut sender = sender_with_many_chunks();
        let send = |sender: &mut PlayerChunkSender, ready: &dyn Fn(i64) -> bool| {
            sender
                .next_batch(
                    ORIGIN,
                    |pos| ready(distance_squared(ORIGIN, pos)),
                    &mut Profiler::default(),
                )
                .len()
        };

        assert_eq!(send(&mut sender, &|distance| distance > 8), 0);
        assert_eq!(send(&mut sender, &|distance| distance == 0), 1);
        assert_eq!(send(&mut sender, &|distance| distance != 1), 20);
        assert_eq!(send(&mut sender, &|_| true), 4);
        assert_eq!(send(&mut sender, &|_| true), 0);
        assert_eq!(sender.unacknowledged_batches, 3);

        sender.on_batch_received(20.0);
        assert_eq!(send(&mut sender, &|_| true), 20);
    }

    /// 全部发完、闲下来一刻以后，速度收回到起始值；本来就更慢的不变。
    ///
    /// Once everything is out and a tick passed idle, the pace falls back to the start; a
    /// slower one stays.
    #[test]
    fn idling_forgets_a_fast_pace() {
        for (pace, after) in [(64.0, START_CHUNKS_PER_TICK), (2.5, 2.5)] {
            let mut sender = PlayerChunkSender::default();
            sender.on_batch_received(pace);
            sender.next_batch(ORIGIN, |_| true, &mut Profiler::default());
            assert_eq!(sender.desired_chunks_per_tick, after);
        }
    }

    /// 已加载模式下近处的区块还没交付：“排序是在整个视野上做的”会让远处
    /// 已交付的区块也卡住不发。这里要求只在已加载的候选里排序。
    #[test]
    fn a_near_chunk_thats_not_ready_does_not_block_ready_far_chunks() {
        let mut sender = PlayerChunkSender::default();
        for x in -4..=4 {
            for z in -4..=4 {
                sender.mark_pending(chunk(x, z));
            }
        }
        sender.on_batch_received(64.0);
        let ready = |pos: ChunkPos| distance_squared(ORIGIN, pos) > 2;
        let batch = sender.next_batch(ORIGIN, ready, &mut Profiler::default());
        assert!(!batch.is_empty(), "远处已加载的区块照发");
        assert!(
            batch.iter().all(|&pos| ready(pos)),
            "批次里没有没交付的近处区块: {batch:?}"
        );
        assert!(
            batch.iter().all(|&pos| !sender.is_pending(pos)),
            "发出去的从 pending 里摘掉"
        );
        assert!(sender.is_pending(ORIGIN), "没交付的脚下区块还在 pending");
        assert!(
            sender.is_pending(chunk(1, 0)),
            "没交付的近处区块还在 pending"
        );
        assert_eq!(sender.unacknowledged_batches, 1, "只占一批在途");

        // 近处一旦交付，下一批里它排在更远的区块前面。
        sender.on_batch_received(64.0);
        let next = sender.next_batch(ORIGIN, |_| true, &mut Profiler::default());
        assert!(next.contains(&ORIGIN), "近处补发: {next:?}");
        assert_eq!(next[0], ORIGIN, "最近的排在最前");
    }

    #[test]
    fn distance_uses_the_position_at_send_time() {
        let mut sender = sender_with_many_chunks();

        let batch = sender.next_batch(chunk(30, 30), |_| true, &mut Profiler::default());

        assert_eq!(batch[0], chunk(30, 30));
    }

    #[test]
    fn slow_clients_get_a_chunk_every_few_ticks() {
        let mut sender = sender_with_many_chunks();
        sender.next_batch(ORIGIN, |_| true, &mut Profiler::default());
        sender.on_batch_received(0.5);
        sender.batch_quota = 0.0;

        assert!(
            sender
                .next_batch(ORIGIN, |_| true, &mut Profiler::default())
                .is_empty()
        );
        assert_eq!(sender.batch_quota, 0.5);
        assert_eq!(
            sender
                .next_batch(ORIGIN, |_| true, &mut Profiler::default())
                .len(),
            1
        );
        assert_eq!(sender.batch_quota, 0.0);
    }

    #[test]
    fn fractions_of_the_desired_rate_do_not_accumulate() {
        let mut sender = sender_with_many_chunks();
        sender.next_batch(ORIGIN, |_| true, &mut Profiler::default());
        sender.on_batch_received(3.5);

        for _ in 0..5 {
            assert_eq!(
                sender
                    .next_batch(ORIGIN, |_| true, &mut Profiler::default())
                    .len(),
                3
            );
        }
    }

    #[test]
    fn acknowledgement_values_are_clamped() {
        let desired_after = |value: f32| {
            let mut sender = PlayerChunkSender::default();
            sender.on_batch_received(value);
            sender.desired_chunks_per_tick
        };

        assert_eq!(desired_after(f32::NAN), 0.01);
        assert_eq!(desired_after(1000.0), 64.0);
        assert_eq!(desired_after(f32::INFINITY), 64.0);
        assert_eq!(desired_after(0.001), 0.01);
        assert_eq!(desired_after(f32::NEG_INFINITY), 0.01);
        assert_eq!(desired_after(5.0), 5.0);
    }

    #[test]
    fn acknowledgement_without_a_batch_keeps_the_count_at_zero() {
        let mut sender = PlayerChunkSender::default();
        sender.on_batch_received(1.0);
        assert_eq!(sender.unacknowledged_batches, 0);
    }

    #[test]
    fn quota_grows_even_when_nothing_is_pending() {
        let mut sender = PlayerChunkSender::default();

        assert!(
            sender
                .next_batch(ORIGIN, |_| true, &mut Profiler::default())
                .is_empty()
        );

        assert_eq!(sender.batch_quota, START_CHUNKS_PER_TICK);
        assert_eq!(sender.unacknowledged_batches, 0);
    }

    #[derive(Clone, Default)]
    struct Recorder(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

    impl PlayerSink for Recorder {
        fn send(&mut self, frames: Outgoing) -> bool {
            self.0.lock().unwrap().extend(frames.to_raw_bytes());
            true
        }

        fn close(&mut self) {}
    }

    impl Recorder {
        fn take_ids(&self) -> Vec<i32> {
            let bytes = std::mem::take(&mut *self.0.lock().unwrap());
            let mut rest = bytes.as_slice();
            let mut ids = Vec::new();
            while let Some(bounds) = find_frame(rest, MAX_FRAME_LEN).unwrap() {
                let end = bounds.header_len + bounds.payload_len;
                ids.push(Reader::new(&rest[bounds.header_len..end]).varint().unwrap());
                rest = &rest[end..];
            }
            ids
        }
    }

    fn tracker_with_links() -> (ChunkTracker, Links, Recorder) {
        let recorder = Recorder::default();
        let mut links = Links::default();
        links.add(PLAYER, Box::new(recorder.clone()));
        (ChunkTracker::default(), links, recorder)
    }

    fn apply_view_only(
        tracker: &mut ChunkTracker,
        id: PlayerId,
        next: ChunkView,
        links: &mut Links,
    ) {
        let mut observers = ChunkObservers::default();
        let mut cache = ChunkCache::default();
        tracker.apply_view(id, next, links, &mut observers, &mut cache);
    }

    #[test]
    fn pending_chunks_leave_the_view_silently() {
        let (mut tracker, mut links, recorder) = tracker_with_links();

        apply_view_only(&mut tracker, PLAYER, view(0, 0, 2), &mut links);
        apply_view_only(&mut tracker, PLAYER, view(1, 0, 2), &mut links);
        links.flush();

        // 什么都还没发，所以没有 forget。
        assert_eq!(
            recorder.take_ids(),
            [SetChunkCacheCenter::ID, SetChunkCacheCenter::ID]
        );
        assert_eq!(tracker.sender.pending.len(), 49);
        assert!(!tracker.sender.is_pending(chunk(-3, 0)));
        assert!(tracker.sender.is_pending(chunk(4, 0)));
    }

    #[test]
    fn sent_chunks_are_forgotten_after_the_center_moved() {
        let (mut tracker, mut links, recorder) = tracker_with_links();
        apply_view_only(&mut tracker, PLAYER, view(0, 0, 2), &mut links);
        tracker.sender.clear_pending();
        links.flush();
        recorder.take_ids();

        apply_view_only(&mut tracker, PLAYER, view(1, 0, 2), &mut links);
        links.flush();

        let mut expected = vec![clientbound::SET_CHUNK_CACHE_CENTER];
        expected.extend([clientbound::FORGET_LEVEL_CHUNK; 7]);
        assert_eq!(recorder.take_ids(), expected);
        assert_eq!(tracker.sender.pending.len(), 7);
    }

    #[test]
    fn unchanged_view_sends_nothing() {
        let (mut tracker, mut links, recorder) = tracker_with_links();
        apply_view_only(&mut tracker, PLAYER, view(0, 0, 2), &mut links);
        links.flush();
        recorder.take_ids();

        apply_view_only(&mut tracker, PLAYER, view(0, 0, 2), &mut links);
        links.flush();

        assert!(recorder.take_ids().is_empty());
    }

    #[test]
    fn view_distance_change_does_not_resend_the_center() {
        let (mut tracker, mut links, recorder) = tracker_with_links();
        apply_view_only(&mut tracker, PLAYER, view(0, 0, 2), &mut links);
        links.flush();
        recorder.take_ids();

        apply_view_only(&mut tracker, PLAYER, view(0, 0, 3), &mut links);
        links.flush();

        assert!(recorder.take_ids().is_empty());
        assert_eq!(tracker.sender.pending.len(), 81);
    }

    #[test]
    fn chunk_is_tracked_once_it_left_pending_and_stays_in_view() {
        let (mut tracker, mut links, _recorder) = tracker_with_links();

        assert!(!tracker.is_chunk_tracked(ORIGIN));
        apply_view_only(&mut tracker, PLAYER, view(0, 0, 2), &mut links);
        assert!(!tracker.is_chunk_tracked(ORIGIN));

        tracker
            .sender
            .next_batch(ORIGIN, |_| true, &mut Profiler::default());
        assert!(tracker.is_chunk_tracked(ORIGIN));
        assert!(!tracker.is_chunk_tracked(chunk(3, 0)));
        assert!(!tracker.is_chunk_tracked(chunk(4, 0)));
    }

    #[test]
    fn frames_made_for_a_fast_player_wait_for_the_slow_one() {
        let mut server = Harness::new(10);
        let fast = server.join_with("Kitten", crate::world::tests::client_requesting(10));
        let slow = server.join_with("Mochi", crate::world::tests::client_requesting(10));
        let pending = |server: &mut Harness, id: PlayerId| -> Vec<ChunkPos> {
            let sender = &server.region().players[&id].chunks.sender;
            sender.pending.keys().copied().collect()
        };
        for _ in 0..60 {
            server.tick();
            server.deliver_posted();
            server.acknowledge_batch(&fast, 64.0);
        }
        assert!(pending(&mut server, fast.id).is_empty());
        let waiting = pending(&mut server, slow.id);
        assert!(waiting.len() > 200, "慢的没确认，还差 {}", waiting.len());
        let made: Vec<_> = waiting
            .iter()
            .map(|&pos| server.shared_chunk_frame(pos).expect("还有人没收到"))
            .collect();

        server.acknowledge_batch(&slow, 64.0);
        server.tick();
        for (&pos, frame) in waiting.iter().zip(&made) {
            if pending(&mut server, slow.id).contains(&pos) {
                let kept = server.shared_chunk_frame(pos).expect("还有人没收到");
                assert!(Arc::ptr_eq(frame, &kept), "不用重做");
            }
        }

        for _ in 0..60 {
            server.acknowledge_batch(&slow, 64.0);
            server.tick();
        }
        assert!(pending(&mut server, slow.id).is_empty());
        assert!(server.cached_frame_count() <= 128, "没人等了，只留最近两批");
    }

    #[test]
    fn two_players_watching_one_chunk_get_the_same_shared_frame() {
        let mut server = Harness::new(2);
        let edited = ChunkPos::new(0, 0);
        let pos = BlockPos::new(1, -60, 1);
        server.region().chunks.set_block(pos, blocks::CHEST);
        let alice = server.join("Kitten");
        let bob = server.join("Mochi");
        server.tick();
        // 分离驱动下区块晚一刻交付（岛的实施计划第 6 节第 6 步）。
        // Under the detached drive chunks arrive one tick late (island plan step 6).
        server.deliver_posted();

        let first = server.shared_chunk_frame(edited).expect("区块帧已经做好");
        let other = server
            .shared_chunk_frame(ChunkPos::new(1, 0))
            .expect("邻居的帧也做好了");
        assert!(!Arc::ptr_eq(&first, &other));
        assert!(server.cached_frame_count() > 1, "模板区块按坐标各自缓存");

        // 两名玩家收到的线上字节包含同一个区块的同一份帧。
        let a = alice.take_frames();
        let b = bob.take_frames();
        let body_of = |frames: &[crate::world::tests::Frame]| {
            frames
                .iter()
                .find(|frame| frame.id == clientbound::LEVEL_CHUNK_WITH_LIGHT)
                .map(|frame| frame.body.clone())
        };
        assert!(body_of(&a).is_some());
        assert_eq!(body_of(&a), body_of(&b));

        server.move_to(&alice, SPAWN_X, SPAWN_Z);
        server.move_to(&bob, SPAWN_X, SPAWN_Z);
        server.acknowledge_batch(&alice, 64.0);
        server.acknowledge_batch(&bob, 64.0);
        server.tick();
        let same = server
            .shared_chunk_frame(edited)
            .expect("版本号没变，帧还在");
        assert!(Arc::ptr_eq(&first, &same), "两名玩家共用同一份 Arc");

        server.region().chunks.set_block(pos, blocks::STONE);
        // 区块改了，但玩家没有重新请求它，缓存里还是旧帧；把坐标重新排进 pending 再发一批。
        server
            .region()
            .players
            .get_mut(&alice.id)
            .expect("玩家在")
            .chunks
            .sender
            .mark_pending(edited);
        server.acknowledge_batch(&alice, 64.0);
        server.tick();
        let changed = server
            .shared_chunk_frame(edited)
            .expect("区块改过以后重做了帧");
        assert!(!Arc::ptr_eq(&first, &changed), "内容变了就换新的帧");
    }

    /// 让一个区块的包体超过帧长上限，走真实 `chunk_frame` 的失败分支。
    /// 区块里一个方块实体的 `update_tag` 就能带任意长度的字节，不需要改世界层。
    fn oversized_chunk(store: &mut ChunkStore, pos: ChunkPos) {
        let block = BlockPos::new(pos.x * 16 + 1, -60, pos.z * 16 + 1);
        store.set_block(block, blocks::CHEST);
        assert!(store.set_update_tag(
            block,
            Some(vec![0; mc_bamboo_protocol::frame::MAX_PACKET_LEN + 1])
        ));
    }

    #[test]
    fn an_oversized_chunk_kicks_its_requester_without_caching_an_empty_frame() {
        let mut server = Harness::new(2);
        // 两名玩家都在出生点，但坏区块只排进 Alice 的 pending；Bob 的视图
        // 故意落在别处，这一刻只发自己范围内的正常区块。
        let alice = server.join("Kitten");
        let bob = server.join("Mochi");
        server.tick();
        // 分离驱动下区块晚一刻交付（岛的实施计划第 6 节第 6 步）。
        // Under the detached drive chunks arrive one tick late (island plan step 6).
        server.deliver_posted();
        alice.take_frames();
        bob.take_frames();

        let bad = ChunkPos::new(0, 0);
        oversized_chunk(&mut server.region().chunks, bad);
        server
            .region()
            .players
            .get_mut(&bob.id)
            .expect("玩家在")
            .chunks
            .sender
            .pending
            .clear();
        server
            .region()
            .players
            .get_mut(&alice.id)
            .expect("玩家在")
            .chunks
            .sender
            .mark_pending(bad);
        server.acknowledge_batch(&alice, 64.0);
        server.tick();

        let reason = Component::translate(crate::links::PACKET_ERROR, []);
        let mut expected = Vec::new();
        append_frame(
            &mut expected,
            &mc_bamboo_protocol::packet::play::Disconnect { reason: &reason },
        )
        .unwrap();
        let alice_frames = alice.take_frames();
        assert_eq!(
            alice_frames.last().map(|frame| frame.id),
            Some(clientbound::DISCONNECT),
            "请求者收到 packetError 断开包"
        );
        assert!(alice.is_closed());
        assert!(!server.region().links.is_open(alice.id));
        assert!(server.shared_chunk_frame(bad).is_none(), "失败的帧不进缓存");
        assert!(!server.has_empty_cached_frame(), "缓存里没有空帧");

        let bob_frames = bob.take_frames();
        assert!(!bob.is_closed(), "别的玩家不受影响");
        assert!(
            !bob_frames
                .iter()
                .any(|frame| frame.id == clientbound::DISCONNECT)
        );
        assert!(server.region().links.is_open(bob.id));
    }

    /// 包体超过线上帧的 21 位、但不到官方 8 MiB 上限的区块（比如放满写满字的告示牌）
    /// 照常交给连接任务，不踢人：压缩后它发得出去。
    ///
    /// A chunk whose packet is past the 21-bit wire frame but under vanilla's
    /// 8 MiB cap (full of written signs, say) is handed to the connection task as
    /// usual and nobody is kicked: compressed, it can be sent.
    #[test]
    fn a_chunk_past_the_wire_frame_limit_is_still_sent() {
        let mut server = Harness::new(2);
        let alice = server.join("Kitten");
        server.tick();
        server.deliver_posted();
        alice.take_frames();

        let big = ChunkPos::new(0, 0);
        let block = BlockPos::new(1, -60, 1);
        server.region().chunks.set_block(block, blocks::CHEST);
        assert!(
            server
                .region()
                .chunks
                .set_update_tag(block, Some(vec![0; 3 << 20]))
        );
        server
            .region()
            .players
            .get_mut(&alice.id)
            .expect("玩家在")
            .chunks
            .sender
            .mark_pending(big);
        server.acknowledge_batch(&alice, 64.0);
        server.tick();

        assert!(!alice.is_closed(), "请求者没有被踢");
        assert!(server.region().links.is_open(alice.id));
        let frame = server.shared_chunk_frame(big).expect("帧做出来了");
        let bounds = mc_bamboo_protocol::frame::find_packet_frame(frame.raw())
            .unwrap()
            .unwrap();
        assert!(bounds.payload_len > MAX_FRAME_LEN);
        assert_eq!(frame.raw().len(), bounds.header_len + bounds.payload_len);
    }

    /// 区块还没交付时这一个跳过、留在待发送集合里，下一刻再发；不踢玩家。
    /// 包体超长仍然踢人（另一个测试覆盖）。
    #[test]
    fn a_not_loaded_chunk_is_skipped_and_stays_pending() {
        use mc_bamboo_world::column::ChunkColumn;

        let mut server = Harness::new(2);
        let client = server.join("Kitten");
        server.tick();
        client.take_frames();
        // 把世界切成已加载模式：先让 Director 交付一批，再手工注销其中一个位置。
        // 这里用无限模式的 Harness，直接把 store 换成已加载的，避免整局重放。
        let region = server.region();
        let mut loaded = ChunkStore::loaded();
        loaded.load(ORIGIN, Box::new(ChunkColumn::from_template()));
        loaded.load(chunk(1, 0), Box::new(ChunkColumn::from_template()));
        region.chunks = loaded;
        region.template_body = encode_template(&region.chunks);
        // 已加载模式下只发做完完工后处理的区块；两个都先标成已就绪，
        // 这样 (1, 0) 被跳过只因为它没加载。
        // In loaded mode only post-processed chunks go out; mark both ready so
        // (1, 0) is skipped only because it is not loaded.
        region.tick_levels.mark_ready_for_test(ORIGIN);
        region.tick_levels.mark_ready_for_test(chunk(1, 0));
        let player = region.players.get_mut(&client.id).expect("玩家在");
        player.chunks.sender.clear_pending();
        player.chunks.sender.batch_quota = 64.0;
        player.chunks.sender.unacknowledged_batches = 0;
        player.chunks.sender.mark_pending(ORIGIN);
        player.chunks.sender.mark_pending(chunk(1, 0));
        // 注销 (1, 0)，只留 ORIGIN 可发。
        region.chunks.unload(chunk(1, 0)).expect("光照已经算完");
        send_chunks(region);

        assert!(region.links.is_open(client.id), "区块没加载不该踢人");
        let sender = &region.players[&client.id].chunks.sender;
        assert!(
            sender.is_pending(chunk(1, 0)),
            "没加载的区块要留在待发送集合里"
        );
        assert!(!sender.is_pending(ORIGIN), "已加载的区块照常发出");
        let frames = client.take_frames();
        assert!(
            !frames
                .iter()
                .any(|frame| frame.id == clientbound::DISCONNECT),
            "不该发断开包"
        );
    }

    #[test]
    fn chunk_frames_keep_the_official_packet_layout() {
        let store = ChunkStore::flat();
        let template_body = encode_template(&store);
        let mut cache = ChunkCache::default();
        let mut profiler = crate::profiler::Profiler::default();
        let pos = ChunkPos::new(5, -3);
        let frames = chunk_frame(&mut cache, &store, &template_body, pos, &mut profiler).unwrap();

        let mut expected = Vec::new();
        append_frame(
            &mut expected,
            &LevelChunkWithLight {
                x: pos.x,
                z: pos.z,
                body: &template_body,
            },
        )
        .unwrap();
        assert_eq!(frames.raw(), expected);

        // 没改过的区块在不同坐标各有一份帧，包头里的坐标跟着变。
        let neighbour = chunk_frame(
            &mut cache,
            &store,
            &template_body,
            ChunkPos::new(6, -3),
            &mut profiler,
        )
        .unwrap();
        assert_ne!(frames.raw(), neighbour.raw());
        assert_eq!(cache.frame_count(), 2);
        cache.retain(|p| p == pos);
        assert_eq!(cache.frame_count(), 1);
        assert!(Arc::ptr_eq(
            &frames,
            &cache.frame(&store, pos).expect("保留下来的帧")
        ));
    }

    #[test]
    fn pending_chunks_record_the_wall_time_they_waited() {
        let mut profiler = Profiler::with_manual_clock();
        let mut sender = PlayerChunkSender::default();
        sender.set_now(profiler.now());
        sender.mark_pending(chunk(0, 0));
        // 三刻之后才发，钉死的时钟只走了 150ms，和真实时钟跑多快无关。
        profiler.advance_clock(std::time::Duration::from_millis(150));
        sender.set_now(profiler.now());
        let batch = sender.next_batch(ORIGIN, |_| true, &mut profiler);
        assert_eq!(batch, [chunk(0, 0)]);

        let latencies = profiler.histogram(Series::Metric(Metric::ChunkLatencyUs));
        assert_eq!(latencies.count(), 1);
        assert_eq!(latencies.sum(), 150_000);
        profiler.finish_chunk_sending();
        assert_eq!(
            profiler.histogram(Series::Metric(Metric::ChunksSent)).sum(),
            1
        );
    }

    #[test]
    fn border_chunks_have_an_untracked_neighbour() {
        let (mut tracker, mut links, _recorder) = tracker_with_links();
        apply_view_only(&mut tracker, PLAYER, view(0, 0, 2), &mut links);
        tracker.sender.clear_pending();

        assert!(!tracker.is_chunk_on_tracked_border(ORIGIN));
        assert!(tracker.is_chunk_on_tracked_border(chunk(3, 0)));
        assert!(tracker.is_chunk_on_tracked_border(chunk(3, 3)));
        assert!(!tracker.is_chunk_on_tracked_border(chunk(2, 2)));
        assert!(!tracker.is_chunk_on_tracked_border(chunk(4, 0)));

        // 中间的区块旁边还有没发出去的区块时，它也算在边上。
        tracker.sender.mark_pending(chunk(1, 0));
        assert!(tracker.is_chunk_on_tracked_border(ORIGIN));
    }

    #[test]
    fn preencoded_column_populates_cache_and_rebind_invalidates_when_needed() {
        let mut server = Harness::new(2);
        let pos = chunk(0, 0);
        let neighbor = chunk(1, 0);
        server.ensure_loaded(&[pos, neighbor]);

        // 无人观察时，预编码包体也留在缓存里，等第一次发送。
        // With nobody watching the pre-encoded body is kept for the first send.
        let mut boxes = server
            .region()
            .take_columns(&[pos].into_iter().collect())
            .expect("可取出");
        let mut col = boxes.remove(&pos).expect("取出中心柱");
        col.preencode_body();
        server
            .region()
            .insert_column(pos, col)
            .unwrap_or_else(|_| panic!("可插回"));
        let region = server.region();
        assert!(
            region.chunk_cache.has_fresh_body(&region.chunks, pos),
            "无观察者时预编码包体留到第一次发送"
        );
        // 区块收回（卸载）时跟着丢掉。
        // Reclaiming (unloading) the chunk drops it.
        let mut boxes = server
            .region()
            .take_columns(&[pos].into_iter().collect())
            .expect("可取出");
        assert!(
            server.region().chunk_cache.positions().is_empty(),
            "取出区块后缓存里不留它的包体"
        );
        let col = boxes.remove(&pos).expect("取出中心柱");
        server
            .region()
            .insert_column(pos, col)
            .unwrap_or_else(|_| panic!("可插回"));

        // 登记观察者后：取出 (0, 0)、预编码后再插回（rebind 不补建光照段），缓存应直接命中。
        server.region().chunk_observers.add(pos, PLAYER);
        let mut boxes = server
            .region()
            .take_columns(&[pos].into_iter().collect())
            .expect("可取出");
        let mut col = boxes.remove(&pos).expect("取出中心柱");
        col.preencode_body();
        server
            .region()
            .insert_column(pos, col)
            .unwrap_or_else(|_| panic!("可插回"));
        let region = server.region();
        assert!(
            region.chunk_cache.has_fresh_body(&region.chunks, pos),
            "rebind 未改版本号且有观察者时预编码包体直接进缓存"
        );

        // 取出 (0, 0)，在邻居高处 (16, 200, 0) 放石头并算完光照，再把旧的预编码柱插回：
        // rebind_area 会给 (0, 0) 的高段补建光照数据层并换版本号，旧的预编码包体绝不能进缓存。
        let mut boxes = server
            .region()
            .take_columns(&[pos].into_iter().collect())
            .expect("可取出");
        let mut stale = boxes.remove(&pos).expect("取出中心柱");
        stale.preencode_body();
        server
            .region()
            .chunks
            .set_block(BlockPos::new(16, 200, 0), blocks::STONE);
        server.region().chunks.finish_light_updates();
        server
            .region()
            .insert_column(pos, stale)
            .unwrap_or_else(|_| panic!("可插回"));
        let region = server.region();
        assert!(
            !region.chunk_cache.has_fresh_body(&region.chunks, pos),
            "rebind 补建了光照段时旧的预编码包体不得入缓存"
        );
    }

    /// 没人看的时候交付的区块，玩家进来后第一次发送用的就是那份预编码包体，
    /// 字节和现场编码一样；区块在这之间改过就现场重编。
    ///
    /// A chunk delivered while nobody watched is first sent from its
    /// pre-encoded body, byte-identical to encoding on the spot; a chunk
    /// changed in between is encoded afresh.
    #[test]
    fn a_body_pre_encoded_before_anyone_watched_is_the_one_first_sent() {
        let mut server = Harness::new(2);
        let kept = chunk(0, 0);
        let marked = chunk(1, 0);
        let edited = chunk(0, 1);
        server.ensure_loaded(&[kept, marked, edited]);
        for pos in [kept, marked, edited] {
            let mut boxes = server
                .region()
                .take_columns(&[pos].into_iter().collect())
                .expect("可取出");
            let mut col = boxes.remove(&pos).expect("取出这一柱");
            col.preencode_body();
            server
                .region()
                .insert_column(pos, col)
                .unwrap_or_else(|_| panic!("可插回"));
        }
        let region = server.region();
        for pos in [kept, marked, edited] {
            assert!(region.chunk_cache.has_fresh_body(&region.chunks, pos));
        }
        // 给 `marked` 的包体做个记号：发出去的帧带着记号，说明没有重新编码。
        // Mark the body of `marked`: the mark in the sent frame proves nothing
        // was encoded again.
        let revision = region.chunks.revision(marked);
        let mut body = encode_chunk(&region.chunks, marked).into_boxed_slice();
        body[0] ^= 0xff;
        assert!(
            region
                .chunk_cache
                .insert_body(marked, revision, body.clone())
                .is_ok()
        );
        // `edited` 在交付之后、发送之前改了一格。
        // `edited` changes between its delivery and its first send.
        region
            .chunks
            .set_block(BlockPos::new(1, -60, 17), blocks::STONE);
        assert!(!region.chunk_cache.has_fresh_body(&region.chunks, edited));

        let client = server.join("Kitten");
        server.tick();
        server.deliver_posted();
        let frames = client.take_frames();
        let sent = |pos: ChunkPos| {
            frames
                .iter()
                .filter(|frame| frame.id == clientbound::LEVEL_CHUNK_WITH_LIGHT)
                .find(|frame| crate::world::tests::chunk_position(frame) == pos)
                .map(|frame| crate::world::tests::chunk_body(frame).to_vec())
                .unwrap_or_else(|| panic!("{pos:?} 发出去了"))
        };
        let region = server.region();
        assert_eq!(sent(kept), encode_chunk(&region.chunks, kept));
        assert_eq!(sent(marked), body.to_vec());
        assert_eq!(sent(edited), encode_chunk(&region.chunks, edited));
        for pos in [kept, marked, edited] {
            assert!(
                !region.chunk_cache.has_fresh_body(&region.chunks, pos),
                "帧做好以后包体不再留着"
            );
        }
    }

    #[test]
    fn chunk_observers_keeps_sorted_order_across_inline_and_heap_spill() {
        let mut observers = ChunkObservers::default();
        let pos = chunk(3, -5);
        // 逆序插入 6 名玩家，触发内联(<=4)到堆(>4)的切换，结果严格升序且去重。
        for raw in [9, 2, 7, 1, 5, 2, 11] {
            observers.add(pos, PlayerId(raw));
        }
        assert_eq!(
            observers.viewers(pos),
            &[
                PlayerId(1),
                PlayerId(2),
                PlayerId(5),
                PlayerId(7),
                PlayerId(9),
                PlayerId(11),
            ]
        );
        for raw in [1, 5, 11, 2, 9] {
            assert!(!observers.remove(pos, PlayerId(raw)));
        }
        assert_eq!(observers.viewers(pos), &[PlayerId(7)]);
        assert!(observers.remove(pos, PlayerId(7)));
        assert!(!observers.has_any(pos));
        assert!(observers.viewers(pos).is_empty());
    }

    #[test]
    fn parallel_send_chunks_matches_sequential_bytes() {
        // 16 个改过的区块 >= PARALLEL_ENCODE_THRESHOLD，分别走线程池、scoped 兜底和单块编码对比。
        let mut server = Harness::new(4);
        let positions: Vec<ChunkPos> = (-1..=2)
            .flat_map(|x| (-1..=2).map(move |z| chunk(x, z)))
            .collect();
        server.ensure_loaded(&positions);
        for &pos in &positions {
            let block = BlockPos::new(pos.x * 16 + 3, -60, pos.z * 16 + 3);
            server.region().chunks.set_block(block, blocks::STONE);
            server.region().chunks.set_block(
                BlockPos::new(pos.x * 16 + 5, -60, pos.z * 16 + 5),
                blocks::GLOWSTONE,
            );
        }
        server.region().chunks.finish_light_updates();

        let expected: Vec<Vec<u8>> = positions
            .iter()
            .map(|&pos| encode_chunk(&server.region().chunks, pos))
            .collect();

        let pool = WorkerPool::new("test-chunk-enc", 4).expect("起池");
        let from_pool = parallel_encode_with_pool(&pool, &server.region().chunks, &positions);
        let from_scoped = parallel_encode_scoped(&server.region().chunks, &positions);
        for (i, &pos) in positions.iter().enumerate() {
            assert_eq!(from_pool[i].0, pos);
            assert_eq!(from_pool[i].1, expected[i]);
            assert_eq!(from_scoped[i].0, pos);
            assert_eq!(from_scoped[i].1, expected[i]);
        }
    }
}
