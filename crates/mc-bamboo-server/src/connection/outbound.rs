//! 发给客户端的帧在进入 socket 之前排的队。
//!
//! 世界线程和连接任务都往这里写，写的一方永不等待，所以一个不读数据的客户端拖不住世界线程。
//! 队列本身不设条数上限，上限按字节算：一批区块就有几 MB，按条数限制会误踢刚进服的玩家。

use std::{
    collections::VecDeque,
    future::poll_fn,
    sync::{
        Arc, Mutex, MutexGuard, OnceLock, PoisonError,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    task::{Context, Poll, Waker},
};

use mc_bamboo_game::{Outgoing, PlayerSink, Waking};
use mc_bamboo_protocol::text::Component;
use tokio::{
    runtime::Handle,
    sync::{Notify, mpsc},
};
use tokio_util::sync::{CancellationToken, WaitForCancellationFuture};

use super::{ConnectionError, report::english};

/// 队列里还没写进 socket 的字节上限。未确认的区块批次最多约 35 MB，这里要容得下这个峰值。
pub(crate) const MAX_QUEUED_BYTES: usize = 64 * 1024 * 1024;

enum Item {
    Frames(Outgoing),
    /// 写完之前的帧就结束，排在它后面的帧不再写。
    Close,
}

/// 队列本身。帧、关闭都按放进来的先后排在同一个 `items` 里；叫醒连接任务和放东西分开，
/// 岛刻末刷出时可以只放东西、把叫醒攒起来一次交给派送任务（[`RuntimeWaking`]）。
///
/// The queue itself. Frames and the close are kept in `items` in the order
/// they were put in; waking the connection task is separate from putting
/// things in, so an island's end-of-tick flush can put things in and hand
/// the wakes to a waking task at once ([`RuntimeWaking`]).
struct Queue {
    state: Mutex<State>,
    /// 放进来、还没写进 socket 的未压缩字节数。
    queued_bytes: AtomicUsize,
    hidden_chat: AtomicBool,
    /// 世界线程踢人的原因。翻成日志里的英文留给连接任务做。
    ///
    /// Why the world thread kicked this player; the connection task puts it into English.
    kicked: OnceLock<Component>,
    /// 世界线程放他进了世界；是不是头一回来。
    /// The world thread let this player in, for the first time ever or not.
    joined: OnceLock<bool>,
    joining: Notify,
}

struct State {
    items: VecDeque<Item>,
    /// 连接任务等新帧时留下的叫醒办法。放东西进来的一方取走它去叫醒（或者攒到刻末）。
    ///
    /// The wake the connection task left while waiting for frames. Whoever
    /// puts something in takes it to wake (or gathers it till the tick ends).
    waiting: Option<Waker>,
    /// 还在的写入端个数；降到 0 并且读空之后队列结束。
    writers: usize,
    /// 读取端已经没了：之后放进来的都拒收。
    reader_gone: bool,
}

impl Queue {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// 排进一项。读取端已经没了时返回 `Err`；否则返回正在等的连接任务的叫醒办法。
    ///
    /// Queue one item. `Err` once the reader is gone; otherwise the wake of
    /// the connection task if it is waiting.
    fn enqueue(&self, item: Item) -> Result<Option<Waker>, ()> {
        let mut state = self.lock();
        if state.reader_gone {
            return Err(());
        }
        state.items.push_back(item);
        Ok(state.waiting.take())
    }
}

/// 队列的写入端。
pub(super) struct Outbound {
    queue: Arc<Queue>,
    limit: usize,
    overflow: CancellationToken,
    /// 建队列时所在的运行时，岛要刻末派送口时在它上面开派送任务。
    ///
    /// The runtime the queue was made on; an island's waking task is spawned
    /// on it.
    runtime: Option<Handle>,
}

/// 队列的读取端，由连接任务持有。
pub(super) struct OutboundQueue {
    queue: Arc<Queue>,
}

/// 创建一条队列。积压超过 `limit` 字节时 [`Outbound::overflowed`] 完成。
pub(super) fn channel(limit: usize) -> (Outbound, OutboundQueue) {
    let queue = Arc::new(Queue {
        state: Mutex::new(State {
            items: VecDeque::new(),
            waiting: None,
            writers: 1,
            reader_gone: false,
        }),
        queued_bytes: AtomicUsize::new(0),
        hidden_chat: AtomicBool::new(false),
        kicked: OnceLock::new(),
        joined: OnceLock::new(),
        joining: Notify::new(),
    });
    let outbound = Outbound {
        queue: Arc::clone(&queue),
        limit,
        overflow: CancellationToken::new(),
        runtime: Handle::try_current().ok(),
    };
    (outbound, OutboundQueue { queue })
}

impl Clone for Outbound {
    fn clone(&self) -> Self {
        self.queue.lock().writers += 1;
        Self {
            queue: Arc::clone(&self.queue),
            limit: self.limit,
            overflow: self.overflow.clone(),
            runtime: self.runtime.clone(),
        }
    }
}

impl Drop for Outbound {
    fn drop(&mut self) {
        let waiting = {
            let mut state = self.queue.lock();
            state.writers -= 1;
            if state.writers == 0 {
                state.waiting.take()
            } else {
                None
            }
        };
        if let Some(waker) = waiting {
            waker.wake();
        }
    }
}

impl Outbound {
    pub(super) fn set_hidden_chat(&self, hidden: bool) {
        self.queue.hidden_chat.store(hidden, Ordering::Relaxed);
    }

    /// 放进一批完整的帧。积压太多或者连接任务已经结束时返回 `false`。
    pub(super) fn push(&self, frames: Vec<u8>) -> bool {
        self.push_outgoing(Outgoing::from_raw(frames))
    }

    /// 放进世界线程分段组好的一批帧，按未压缩字节数记账。
    pub(super) fn push_outgoing(&self, outgoing: Outgoing) -> bool {
        let Some(waiting) = self.admit(outgoing) else {
            return false;
        };
        if let Some(waker) = waiting {
            waker.wake();
        }
        true
    }

    /// 同 [`Self::push_outgoing`]（同样记账、同样拒收、当场排进队列），只是不当场叫醒连接
    /// 任务：要叫醒时把叫醒办法放进 `wakes`。
    ///
    /// Like [`Self::push_outgoing`] (same accounting, same refusal, queued on
    /// the spot) without waking the connection task here: a due wake goes
    /// into `wakes`.
    pub(super) fn push_deferred(&self, outgoing: Outgoing, wakes: &mut Vec<Waker>) -> bool {
        let Some(waiting) = self.admit(outgoing) else {
            return false;
        };
        wakes.extend(waiting);
        true
    }

    /// 记账并排进一批帧。积压超过上限（这时报告溢出）或者连接任务已经结束时返回 `None`，
    /// 否则返回要叫醒的连接任务（它正在等的话）。
    ///
    /// Account for and queue a batch. `None` when the backlog passes the limit
    /// (overflow is reported then) or the connection task has ended; otherwise
    /// the connection task's wake if it is waiting.
    fn admit(&self, outgoing: Outgoing) -> Option<Option<Waker>> {
        let len = outgoing.len_bytes();
        let queued = self.queue.queued_bytes.fetch_add(len, Ordering::Relaxed) + len;
        if queued > self.limit {
            self.overflow.cancel();
            return None;
        }
        self.queue.enqueue(Item::Frames(outgoing)).ok()
    }

    /// 让连接任务写完已有的帧之后结束。
    pub(super) fn finish(&self) {
        // 连接任务已经结束时排不进去，这也正是调用方要的结果。
        if let Ok(Some(waker)) = self.queue.enqueue(Item::Close) {
            waker.wake();
        }
    }

    /// 世界线程踢了这名玩家时是 [`ConnectionError::Kicked`]。
    ///
    /// [`ConnectionError::Kicked`] when the world thread kicked this player.
    pub(super) fn kick_reason(&self) -> Option<ConnectionError> {
        let reason = self.kicked_with()?;
        Some(ConnectionError::Kicked(english(reason.into_tag())))
    }

    /// 踢他时给他看的那句话。 / What the player was shown when kicked.
    pub(super) fn kicked_with(&self) -> Option<Component> {
        self.queue.kicked.get().cloned()
    }

    /// 世界线程放他进世界时完成。 / Completes when the world thread lets the player in.
    pub(super) async fn joined(&self) -> bool {
        loop {
            if let Some(first) = self.has_joined() {
                return first;
            }
            self.queue.joining.notified().await;
        }
    }

    pub(super) fn has_joined(&self) -> Option<bool> {
        self.queue.joined.get().copied()
    }

    /// 积压超过上限时完成，这时要立刻中止连接。
    pub(super) fn overflowed(&self) -> WaitForCancellationFuture<'_> {
        self.overflow.cancelled()
    }
}

impl PlayerSink for Outbound {
    fn send(&mut self, frames: Outgoing) -> bool {
        self.push_outgoing(frames)
    }

    fn close(&mut self) {
        self.finish();
    }

    fn joined(&mut self, first: bool) {
        if self.queue.joined.set(first).is_ok() {
            self.queue.joining.notify_one();
        }
    }

    fn kicked(&mut self, reason: &Component) {
        let _ = self.queue.kicked.set(reason.clone());
    }

    /// 同一条队列的另一个写入端：`Close` 之后排进来的帧连接任务不再写。
    ///
    /// Another writer of the same queue; frames queued after `Close` are
    /// never written by the connection task.
    fn second_handle(&self) -> Option<Box<dyn PlayerSink>> {
        Some(Box::new(self.clone()))
    }

    fn send_deferred(&mut self, frames: Outgoing, wakes: &mut Vec<Waker>) -> bool {
        self.push_deferred(frames, wakes)
    }

    fn waking(&self) -> Option<Box<dyn Waking>> {
        let runtime = self.runtime.as_ref()?;
        Some(Box::new(RuntimeWaking::spawn(runtime)))
    }
}

/// 一个岛的叫醒派送任务的入口：岛的线程每刻交来一包叫醒办法（一次跨线程交接），派送任务
/// 在运行时自己的线程上逐个叫醒连接任务。
///
/// The entry of an island's waking task: the island thread hands over one
/// bundle of wakes per tick (a single cross-thread hand-over) and the task
/// wakes the connection tasks one by one on the runtime's own threads.
pub(super) struct RuntimeWaking {
    bundles: mpsc::UnboundedSender<Vec<Waker>>,
}

impl RuntimeWaking {
    /// 在 `runtime` 上开一个派送任务。入口（这个值）丢掉之后任务结束。
    ///
    /// Spawn a waking task on `runtime`; it ends once this entry is dropped.
    pub(super) fn spawn(runtime: &Handle) -> Self {
        let (bundles, mut incoming) = mpsc::unbounded_channel::<Vec<Waker>>();
        runtime.spawn(async move {
            while let Some(wakes) = incoming.recv().await {
                for waker in wakes {
                    waker.wake();
                }
            }
        });
        Self { bundles }
    }
}

impl Waking for RuntimeWaking {
    fn wake_all(&mut self, wakes: Vec<Waker>) {
        if let Err(mpsc::error::SendError(wakes)) = self.bundles.send(wakes) {
            // 运行时已经停了（关服时）：当场叫醒，一个都不丢。
            // The runtime has stopped (shutdown): wake here, dropping none.
            for waker in wakes {
                waker.wake();
            }
        }
    }
}

impl OutboundQueue {
    pub(super) fn hidden_chat(&self) -> bool {
        self.queue.hidden_chat.load(Ordering::Relaxed)
    }

    /// 下一批要写的帧。队列结束时返回 `None`。
    pub(super) async fn next(&mut self) -> Option<Outgoing> {
        match poll_fn(|cx| self.poll_item(cx)).await? {
            Item::Frames(frames) => Some(frames),
            Item::Close => None,
        }
    }

    fn poll_item(&self, cx: &mut Context<'_>) -> Poll<Option<Item>> {
        let mut state = self.queue.lock();
        if let Some(item) = state.items.pop_front() {
            return Poll::Ready(Some(item));
        }
        if state.writers == 0 {
            return Poll::Ready(None);
        }
        match &mut state.waiting {
            Some(waker) if waker.will_wake(cx.waker()) => {}
            waiting => *waiting = Some(cx.waker().clone()),
        }
        Poll::Pending
    }

    /// 这些字节已经写进 socket 了。
    pub(super) fn mark_written(&self, len: usize) {
        self.queue.queued_bytes.fetch_sub(len, Ordering::Relaxed);
    }
}

impl Drop for OutboundQueue {
    fn drop(&mut self) {
        let items = {
            let mut state = self.queue.lock();
            state.reader_gone = true;
            state.waiting = None;
            std::mem::take(&mut state.items)
        };
        drop(items);
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tokio::time::timeout;

    use super::*;

    const DEADLINE: Duration = Duration::from_secs(5);

    #[tokio::test]
    async fn frames_come_out_in_order_until_close() {
        let (outbound, mut queue) = channel(100);

        assert!(outbound.push(vec![1]));
        assert!(outbound.push(vec![2]));
        outbound.finish();
        // 关闭之后写入的帧不会出现在队列里。
        outbound.push(vec![3]);

        assert_eq!(queue.next().await.unwrap().to_raw_bytes(), [1]);
        assert_eq!(queue.next().await.unwrap().to_raw_bytes(), [2]);
        assert!(queue.next().await.is_none());
    }

    #[tokio::test]
    async fn dropping_every_writer_ends_the_queue() {
        let (outbound, mut queue) = channel(100);

        drop(outbound);

        assert!(queue.next().await.is_none());
    }

    #[tokio::test]
    async fn overflow_is_refused_and_reported_at_once() {
        let (outbound, _queue) = channel(10);

        assert!(outbound.push(vec![0; 10]));
        assert!(!outbound.push(vec![0; 1]));

        timeout(DEADLINE, outbound.overflowed())
            .await
            .expect("积压超过上限时要立刻通知连接任务");
        // 一旦溢出，之后的写入都被拒绝。
        assert!(!outbound.push(Vec::new()));
    }

    #[tokio::test]
    async fn written_bytes_free_room_in_the_queue() {
        let (outbound, mut queue) = channel(10);
        assert!(outbound.push(vec![0; 10]));

        let frames = queue.next().await.expect("队列里有一批帧");
        queue.mark_written(frames.len_bytes());

        assert!(outbound.push(vec![0; 10]));
    }

    #[test]
    fn sink_refuses_frames_once_the_connection_task_is_gone() {
        let (mut sink, queue) = channel(10);

        drop(queue);

        assert!(!sink.send(Outgoing::from_raw(vec![0])));
        // 连接任务已经结束时关闭也不算错误。
        sink.close();
    }

    #[tokio::test]
    async fn shared_segments_are_counted_as_uncompressed_bytes() {
        let (outbound, mut queue) = channel(100);
        let shared = Arc::new(mc_bamboo_game::SharedFrames::new(vec![0; 40]));
        let mut outgoing = Outgoing::default();
        outgoing.push_raw(&[1; 10]);
        outgoing.push_shared(Arc::clone(&shared));
        outgoing.push_raw(&[2; 20]);
        assert_eq!(outgoing.len_bytes(), 70);

        assert!(outbound.push_outgoing(outgoing));
        // 溢出会取消连接，之后的写入都被拒绝，所以先只检查记账再单独测回收。
        let batch = queue.next().await.expect("队列里有一批帧");
        assert_eq!(batch.len_bytes(), 70);
        queue.mark_written(batch.len_bytes());
        assert!(outbound.push(vec![0; 100]));
    }

    #[test]
    fn world_thread_can_write_without_a_runtime() {
        let (mut sink, mut queue) = channel(10);

        assert!(sink.send(Outgoing::from_raw(vec![7])));
        sink.close();

        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let batch = runtime.block_on(queue.next()).expect("一批帧");
        assert_eq!(batch.to_raw_bytes(), [7]);
        assert!(runtime.block_on(queue.next()).is_none());
    }

    #[test]
    fn a_deferred_push_is_counted_and_refused_like_an_immediate_one() {
        let (outbound, _queue) = channel(10);
        let mut wakes = Vec::new();

        assert!(outbound.push_deferred(Outgoing::from_raw(vec![0; 10]), &mut wakes));
        assert!(!outbound.push_deferred(Outgoing::from_raw(vec![0; 1]), &mut wakes));
        assert!(outbound.overflow.is_cancelled(), "延后叫醒的帧也要计进积压");
        assert!(!outbound.push(Vec::new()));
        assert!(wakes.is_empty(), "没有连接任务在等时没有要叫醒的");
    }

    #[test]
    fn a_deferred_push_is_refused_once_the_connection_task_is_gone() {
        let (outbound, queue) = channel(10);
        drop(queue);
        let mut wakes = Vec::new();

        assert!(!outbound.push_deferred(Outgoing::from_raw(vec![1]), &mut wakes));
        assert!(wakes.is_empty());
    }

    #[test]
    fn close_stays_behind_frames_put_in_before_it() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let (outbound, mut queue) = {
            let _inside = runtime.enter();
            channel(100)
        };
        let reader = runtime.spawn(async move {
            let mut seen = Vec::new();
            while let Some(batch) = queue.next().await {
                seen.push(batch.to_raw_bytes());
            }
            seen
        });
        let mut waking = outbound.waking().expect("运行时里开得出派送口");
        // 等连接任务先停下来等帧，这样延后的那一批确实带着一个要叫醒的办法。
        // Let the connection task wait first so the deferred batch carries a wake.
        let started = std::time::Instant::now();
        while outbound.queue.lock().waiting.is_none() {
            assert!(started.elapsed() < DEADLINE, "连接任务没有停下来等帧");
            std::thread::yield_now();
        }

        let mut wakes = Vec::new();
        assert!(outbound.push_deferred(Outgoing::from_raw(vec![1]), &mut wakes));
        assert!(outbound.push_deferred(Outgoing::from_raw(vec![2, 3]), &mut wakes));
        assert_eq!(wakes.len(), 1, "一条连接一刻只叫醒一次");
        // 关闭当场排进去，但排在两批帧后面；叫醒最后才交出去。
        outbound.finish();
        waking.wake_all(wakes);

        let seen = runtime
            .block_on(async { timeout(DEADLINE, reader).await })
            .expect("连接任务要被叫醒并读到关闭")
            .unwrap();
        assert_eq!(seen, [vec![1], vec![2, 3]]);
    }

    /// 小随机数（xorshift），脚本要确定。
    fn roll(state: &mut u64) -> u64 {
        *state ^= *state << 13;
        *state ^= *state >> 7;
        *state ^= *state << 17;
        *state
    }

    /// 每条连接读到的字节和每次放进去的结果。
    type Transcript = Vec<(Vec<u8>, Vec<bool>)>;

    /// 照链路的做法跑一段确定的脚本，返回（实际，按模型算的应有结果）。每刻每条还开着的
    /// 连接先当场放 0–2 批（刻中途的踢人之类），偶尔被踢（当场放断开包再关闭），否则刻末
    /// 放这一刻攒下的一批：`deferred` 时只攒叫醒、刻末一次交给派送口。拒收时照链路关闭。
    /// 不回收字节，所以溢出点是确定的。每刻结束后限时等所有连接任务把收下的都读完：漏了
    /// 叫醒的连接在这里超时。
    ///
    /// Run a fixed script the way the links do and return (actual, expected by
    /// the model). Each tick every open connection first gets 0-2 batches on
    /// the spot (mid-tick kicks and the like), is sometimes kicked (farewell
    /// then close), and otherwise gets the tick's batch at the end, with the
    /// wake gathered and handed to the outlet once when `deferred`. A refusal
    /// closes like a link does. Bytes are never released, so overflow points
    /// are fixed. After each tick every connection task must read all it
    /// accepted within a deadline; a missed wake times out here.
    fn run_script(
        runtime: &tokio::runtime::Runtime,
        seed: u64,
        deferred: bool,
    ) -> (Transcript, Transcript) {
        const CONNECTIONS: usize = 6;
        const TICKS: usize = 60;
        const LIMIT: usize = 6000;
        let (events, mut read) = mpsc::unbounded_channel::<usize>();
        let mut outbounds = Vec::new();
        let mut readers = Vec::new();
        for connection in 0..CONNECTIONS {
            let (outbound, mut queue) = {
                let _inside = runtime.enter();
                channel(LIMIT)
            };
            let events = events.clone();
            readers.push(runtime.spawn(async move {
                let mut bytes = Vec::new();
                while let Some(batch) = queue.next().await {
                    bytes.extend_from_slice(&batch.to_raw_bytes());
                    let _ = events.send(connection);
                }
                drop(queue);
                let _ = events.send(connection);
                bytes
            }));
            outbounds.push(Some(outbound));
        }
        drop(events);
        let mut waking = outbounds[0]
            .as_ref()
            .and_then(|outbound| outbound.waking())
            .expect("运行时里开得出派送口");
        let mut rng = seed;
        let mut results = vec![Vec::new(); CONNECTIONS];
        let mut expected: Transcript = vec![(Vec::new(), Vec::new()); CONNECTIONS];
        let mut queued = [0usize; CONNECTIONS];
        for tick in 0..TICKS {
            let mut wakes = Vec::new();
            // 这一刻要等到的读取：收下的每一批，加上每个结束的连接一次。
            let mut pending = 0;
            for connection in 0..CONNECTIONS {
                let Some(outbound) = outbounds[connection].as_ref() else {
                    continue;
                };
                let mut put = |rng: &mut u64, how: u8| -> bool {
                    let len = if how == 1 {
                        2
                    } else {
                        20 + (roll(rng) % 180) as usize
                    };
                    let batch: Vec<u8> = (0..len)
                        .map(|i| {
                            (i as u8).wrapping_mul(31) ^ (tick as u8) ^ ((connection as u8) << 5)
                        })
                        .collect();
                    queued[connection] += len;
                    let model = queued[connection] <= LIMIT;
                    if model {
                        expected[connection].0.extend_from_slice(&batch);
                    }
                    expected[connection].1.push(model);
                    let accepted = match how {
                        2 if deferred => {
                            outbound.push_deferred(Outgoing::from_raw(batch), &mut wakes)
                        }
                        _ => outbound.push(batch),
                    };
                    results[connection].push(accepted);
                    if accepted {
                        pending += 1;
                    }
                    accepted
                };
                let mut open = true;
                for _ in 0..roll(&mut rng) % 3 {
                    if !put(&mut rng, 0) {
                        open = false;
                        break;
                    }
                }
                if open && roll(&mut rng).is_multiple_of(29) {
                    put(&mut rng, 1);
                    open = false;
                }
                if open && !put(&mut rng, 2) {
                    open = false;
                }
                if !open {
                    outbound.finish();
                    pending += 1;
                    outbounds[connection] = None;
                }
            }
            if deferred {
                waking.wake_all(wakes);
            } else {
                assert!(wakes.is_empty());
            }
            runtime
                .block_on(async {
                    timeout(DEADLINE, async {
                        for _ in 0..pending {
                            read.recv().await.expect("连接任务还在");
                        }
                    })
                    .await
                })
                .unwrap_or_else(|_| panic!("种子 {seed} 第 {tick} 刻有连接没被叫醒"));
        }
        drop(outbounds);
        let actual = runtime.block_on(async {
            let mut actual = Vec::new();
            for (reader, results) in readers.into_iter().zip(results) {
                let bytes = timeout(DEADLINE, reader)
                    .await
                    .expect("写入端都没了之后连接任务要结束")
                    .unwrap();
                actual.push((bytes, results));
            }
            actual
        });
        (actual, expected)
    }

    #[test]
    fn deferred_wakes_deliver_every_connection_its_bytes_in_order() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(3)
            .enable_all()
            .build()
            .unwrap();
        let mut refusals = 0;
        for seed in [1, 7, 42, 1234, 99_991] {
            for deferred in [false, true] {
                let (actual, expected) = run_script(&runtime, seed, deferred);
                refusals += expected
                    .iter()
                    .filter(|(_, results)| results.contains(&false))
                    .count();
                for (connection, (actual, expected)) in actual.iter().zip(&expected).enumerate() {
                    assert_eq!(
                        actual, expected,
                        "种子 {seed} 延后 {deferred} 连接 {connection}"
                    );
                }
            }
        }
        assert!(refusals > 0, "脚本里要有溢出拒收");
    }

    /// 交替计时：`BENCH_CONNECTIONS` 条连接（缺省 80），每条一个连接任务在多线程运行时上
    /// 读队列、读完回收字节（像写 socket 那样）；一条不在运行时里的线程（像岛的 tick 线程）
    /// 每刻给每条连接放一批 `BENCH_BYTES` 字节（缺省 900），当场叫醒和延后叫醒交替跑，只计
    /// 放进去和交接叫醒的时间。每刻之后等连接任务都读完再歇 2 毫秒，让工作线程停下来——
    /// 真服务器每刻 50 毫秒里连接任务大多停着等帧。`BENCH_ROUNDS` 轮（缺省 4）×
    /// `BENCH_TICKS` 刻（缺省 300）。`BENCH_ISLANDS`（缺省 1）个岛同时刷出时，各岛的时间相加。
    ///
    /// Alternating timing: `BENCH_CONNECTIONS` connections (80), each with a
    /// connection task on a multi-thread runtime reading its queue and
    /// releasing the bytes (as writing the socket does); a thread outside the
    /// runtime (like an island's tick thread) puts one `BENCH_BYTES` batch (900)
    /// into every connection per tick, waking on the spot and deferred in
    /// turn, timing only the puts and the hand-over. After each tick it waits
    /// for every task to read and rests 2 ms so the workers park, as the
    /// connection tasks mostly wait in a real server's 50 ms tick.
    #[test]
    #[ignore = "基准，用 release 手动跑"]
    fn wake_bench() {
        let number = |name: &str, default: usize| {
            std::env::var(name)
                .ok()
                .and_then(|value| value.parse().ok())
                .unwrap_or(default)
        };
        let connections = number("BENCH_CONNECTIONS", 80);
        let bytes = number("BENCH_BYTES", 900);
        let rounds = number("BENCH_ROUNDS", 4);
        let ticks = number("BENCH_TICKS", 300);
        let client_us = number("BENCH_CLIENT_US", 0);
        let islands = number("BENCH_ISLANDS", 1).max(1);
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        let (events, mut read) = mpsc::unbounded_channel::<()>();
        let mut outbounds = Vec::new();
        for _ in 0..connections {
            let (outbound, mut queue) = {
                let _inside = runtime.enter();
                channel(MAX_QUEUED_BYTES)
            };
            let events = events.clone();
            runtime.spawn(async move {
                // 客户端每隔一会儿发来一个包（`BENCH_CLIENT_US` 微秒，0 是不发）：连接任务
                // 经常正被工作线程跑着，叫醒它的原子操作要和工作线程抢。
                // The client sends a packet every so often (`BENCH_CLIENT_US`, 0 for
                // never): the task is often being run by a worker, so waking it
                // contends with that worker.
                let mut client = (client_us > 0).then(|| {
                    tokio::time::interval(Duration::from_micros(client_us as u64))
                });
                loop {
                    tokio::select! {
                        batch = queue.next() => {
                            let Some(batch) = batch else { break };
                            queue.mark_written(batch.len_bytes());
                            let _ = events.send(());
                        }
                        _ = async { client.as_mut().unwrap().tick().await }, if client.is_some() => {
                            std::hint::black_box(&mut queue);
                        }
                    }
                }
            });
            outbounds.push(outbound);
        }
        // 连接按岛平分，每个岛一条线程、一个派送口，各岛同时刷出（像 islands-8 那样）。
        // Connections split evenly over islands, one thread and one outlet each,
        // all islands flushing at the same moment (as in islands-8).
        let per_island = connections.div_ceil(islands);
        let barrier = std::sync::Barrier::new(islands + 1);
        for round in 0..rounds {
            let mut line = format!(
                "WAKE-BENCH round={round} connections={connections} islands={islands} \
                 bytes={bytes} client_us={client_us}"
            );
            let modes = if round % 2 == 0 {
                [false, true]
            } else {
                [true, false]
            };
            for deferred in modes {
                let spent: Vec<Duration> = std::thread::scope(|scope| {
                    let threads: Vec<_> = outbounds
                        .chunks(per_island)
                        .map(|island| {
                            let barrier = &barrier;
                            scope.spawn(move || {
                                let mut waking = island[0].waking().expect("运行时里开得出派送口");
                                let mut spent = Duration::ZERO;
                                for tick in 0..ticks {
                                    let batches: Vec<Outgoing> = (0..island.len())
                                        .map(|_| Outgoing::from_raw(vec![tick as u8; bytes]))
                                        .collect();
                                    barrier.wait();
                                    let started = std::time::Instant::now();
                                    let mut wakes = Vec::new();
                                    for (outbound, batch) in island.iter().zip(batches) {
                                        let accepted = if deferred {
                                            outbound.push_deferred(batch, &mut wakes)
                                        } else {
                                            outbound.push_outgoing(batch)
                                        };
                                        assert!(accepted);
                                    }
                                    if deferred {
                                        waking.wake_all(wakes);
                                    }
                                    spent += started.elapsed();
                                    barrier.wait();
                                }
                                spent
                            })
                        })
                        .collect();
                    for _ in 0..ticks {
                        barrier.wait();
                        barrier.wait();
                        runtime.block_on(async {
                            for _ in 0..connections {
                                read.recv().await.expect("连接任务还在");
                            }
                        });
                        std::thread::sleep(Duration::from_millis(2));
                    }
                    threads
                        .into_iter()
                        .map(|thread| thread.join().unwrap())
                        .collect()
                });
                let per_tick = spent.iter().sum::<Duration>().as_secs_f64() * 1e6 / ticks as f64;
                let name = if deferred { "deferred" } else { "immediate" };
                line.push_str(&format!(" {name}={per_tick:.3}us"));
            }
            println!("{line}");
        }
    }
}
