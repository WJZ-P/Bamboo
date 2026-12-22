//! 常驻的后台计算池：一组线程跑纯计算任务，回执经信箱送回世界线程。
//!
//! 池子本身不认识区块：提交的是一个实现了 [`PoolJob`] 的任务和它的编号、
//! 优先级，收回的是 `(编号, 回执)`。区块的解析、生成阶段、序列化由
//! `director_host` 包成任务交进来（设计稿 5.3、第 12 节）。实体并行驱动现在
//! 每刻新起线程，以后也可以改成往这里交任务。
//!
//! - 队列：一个 `Mutex<BinaryHeap>` 加 `Condvar`，按 `(优先级, 编号, 提交方)` 从小到大出队，
//!   同优先级先提交的先跑。
//! - 共享：三个维度的宿主往同一组线程交任务（多维度设计稿 2.2）。每个提交方是一个
//!   [`ComputePool`] 句柄（[`ComputePool::share`] 再领一个），有自己的回执信箱、在途表和
//!   唤醒句柄；编号只在提交方内部唯一。只有一个提交方时出队顺序和以前相同。
//! - 取消：只对还在队列里的任务生效，出队时改调 [`PoolJob::cancelled`]；已经
//!   开始跑的照常跑完。每个提交过的任务**恰好回一次执**，调用方据此记账。
//! - 任务 panic 被 `catch_unwind` 接住，交给 [`PoolJob::finish`] 变成失败回执，
//!   线程不退出。
//! - 任务要等别的线程正在算的结果时套一层 [`while_waiting`]：这段时间不占名额，一条备用
//!   线程顶上来跑队列里的下一个任务，同时在算的仍是设定的线程数。
//! - 回执到达的先后取决于线程调度；调用方自己负责按编号排好再用。
//!
//! A resident background compute pool. It knows nothing about chunks: callers
//! submit a [`PoolJob`] with an id and a priority and receive `(id, reply)`.
//! Queued jobs can be cancelled; every submitted job replies exactly once. A
//! panicking job becomes a failure reply instead of killing the worker. Reply
//! order depends on scheduling, so callers must order replies themselves.
//! The three dimensions' hosts share one set of workers: each submitter is a
//! [`ComputePool`] handle with its own reply mailbox, in-flight set and wake
//! handle ([`ComputePool::share`] makes another); ids are unique per submitter.
//! A job waiting for a result another thread is computing wraps the wait in
//! [`while_waiting`]: it gives its slot up meanwhile and a spare thread runs the
//! next queued job, so the number of jobs computing stays at the configured size.

use std::{
    cell::Cell,
    cmp::Reverse,
    collections::{BinaryHeap, HashSet},
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc, Condvar, Mutex, MutexGuard, OnceLock,
        atomic::{AtomicUsize, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread::{self, JoinHandle, Thread},
    time::Duration,
};

/// 池子里跑的一个任务。
///
/// `run` 拿 `&mut self`，这样任务 panic 时它手里的数据（例如要存盘的区块束）
/// 还在，`finish` 能把它原样放进失败回执里交还，不会丢。
pub(crate) trait PoolJob: Send + 'static {
    /// 计算的结果。
    type Output: Send + 'static;
    /// 送回提交方的回执。
    type Reply: Send + 'static;

    /// 真正的计算。可能 panic。
    fn run(&mut self) -> Self::Output;
    /// 把计算结果（或 panic 的说明）连同任务里剩下的数据变成回执。
    fn finish(self, output: Result<Self::Output, String>) -> Self::Reply;
    /// 还没开始就被取消了。
    fn cancelled(self) -> Self::Reply;
}

/// 一个提交方（一个宿主）的回执信箱和唤醒句柄。工作线程跑完任务把回执寄到任务所属
/// 提交方的信箱，再唤醒它的 Director 线程（如果装了）。
///
/// One submitter's (one host's) reply mailbox and wake handle. A worker mails
/// each reply to the job's own submitter and wakes its Director thread, if any.
struct Client<R> {
    replies: Sender<(u64, R)>,
    /// 可选的唤醒句柄：Director 线程模式下，工作线程每寄出一条回执后 `unpark` 它。
    /// 没设（缺省）时工作线程的行为和以前完全相同。
    ///
    /// Optional wake handle: in Director-thread mode each worker `unpark`s it
    /// after sending one reply. Unset (default) leaves worker behaviour identical.
    wake: OnceLock<Thread>,
}

/// 队列里的一项。`BinaryHeap` 是大顶堆，键套 `Reverse` 变成小的先出。键是
/// `(优先级, 编号, 提交方)`：编号只在提交方内部唯一，同优先级同编号时按提交方排。
///
/// One queued job. The key is `(priority, id, submitter)`: ids are unique per
/// submitter only, so equal priorities and ids order by submitter.
struct Queued<J: PoolJob> {
    key: Reverse<(u64, u64, usize)>,
    job: J,
    client: Arc<Client<J::Reply>>,
}

impl<J: PoolJob> PartialEq for Queued<J> {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key
    }
}

impl<J: PoolJob> Eq for Queued<J> {}

impl<J: PoolJob> PartialOrd for Queued<J> {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl<J: PoolJob> Ord for Queued<J> {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.key.cmp(&other.key)
    }
}

struct Queue<J: PoolJob> {
    heap: BinaryHeap<Queued<J>>,
    /// 堆里所有任务的 `(提交方, 编号)`，取消时 O(1) 判断任务还在不在队列里。
    queued_ids: HashSet<(usize, u64)>,
    /// 已经取消、但还在堆里的任务。
    cancelled: HashSet<(usize, u64)>,
    /// 手里有任务、又不在 [`while_waiting`] 里的线程数。等完的线程直接接着算，不等名额，
    /// 所以会短暂超过上限；超过时没有线程再取新任务。
    ///
    /// Threads holding a job outside [`while_waiting`]. A thread done waiting carries on
    /// without queueing for a slot, so this can briefly exceed the limit; no thread takes a new
    /// job while it does.
    running: usize,
    stopping: bool,
    #[cfg(feature = "pipeline-bench")]
    bench: crate::pipeline_bench::QueueMeter,
}

struct Shared<J: PoolJob> {
    queue: Mutex<Queue<J>>,
    ready: Condvar,
    /// 同时在算的任务数上限，即设定的线程数。
    /// How many jobs compute at once: the configured thread count.
    limit: usize,
    /// 还活着的工作线程数，含备用的。只有线程本身出了 `catch_unwind` 接不住的错才会少。
    alive: AtomicUsize,
    #[cfg(feature = "pipeline-bench")]
    job_ns: std::sync::atomic::AtomicU64,
}

impl<J: PoolJob> Shared<J> {
    /// 锁中毒只可能来自本模块里不会 panic 的几行；真中毒了也照样拿数据，
    /// 队列的不变量不依赖持锁期间完成的半截操作。
    fn lock(&self) -> MutexGuard<'_, Queue<J>> {
        self.queue
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

thread_local! {
    /// 这条线程正在跑哪个池子的任务。
    /// The pool whose job this thread is running.
    static SLOT: Cell<Option<Arc<dyn WaitSlot>>> = const { Cell::new(None) };
}

/// 任务开始等、等完时通知它的池子。
/// Tells a job's pool when it starts and stops waiting.
trait WaitSlot: Send + Sync {
    fn wait_begin(&self);
    fn wait_end(&self);
}

impl<J: PoolJob> WaitSlot for Shared<J> {
    fn wait_begin(&self) {
        let mut queue = self.lock();
        queue.running -= 1;
        if !queue.heap.is_empty() {
            drop(queue);
            self.ready.notify_one();
        }
    }

    fn wait_end(&self) {
        self.lock().running += 1;
    }
}

/// 跑 `wait`：它要停下来等别的线程正在算的结果。计算池的任务里调用时让出名额，备用线程
/// 去跑排队的任务；别处调用就是直接跑。
///
/// Run `wait`, which blocks on a result another thread is computing. Inside a pool job this gives
/// the slot up so a spare thread runs queued work; elsewhere it just runs.
pub(crate) fn while_waiting<T>(wait: impl FnOnce() -> T) -> T {
    /// 等完（或展开）时收回名额。 / Takes the slot back after the wait or on unwind.
    struct Resume(Arc<dyn WaitSlot>);
    impl Drop for Resume {
        fn drop(&mut self) {
            self.0.wait_end();
            SLOT.set(Some(Arc::clone(&self.0)));
        }
    }
    // 取走以后，`wait` 里再套一层就不会让出两次。
    // Taken out, so a nested call inside `wait` does not give the slot up twice.
    let _resume = SLOT.take().map(|slot| {
        slot.wait_begin();
        Resume(slot)
    });
    wait()
}

/// 线程组本身：全部提交方共用一份，最后一个提交方 drop 时通知线程退出并等它们结束。
///
/// The worker set itself, shared by every submitter; when the last submitter
/// drops it, the threads are told to stop and joined.
struct Workers<J: PoolJob> {
    shared: Arc<Shared<J>>,
    workers: Vec<JoinHandle<()>>,
    threads: usize,
    /// 下一个提交方的序号（第一个是 0）。
    next_client: AtomicUsize,
}

impl<J: PoolJob> Drop for Workers<J> {
    fn drop(&mut self) {
        {
            let mut queue = self.shared.lock();
            queue.stopping = true;
            queue.heap.clear();
            queue.queued_ids.clear();
            queue.cancelled.clear();
        }
        self.shared.ready.notify_all();
        for handle in self.workers.drain(..) {
            let _ = handle.join();
        }
    }
}

/// 计算池的一个提交方句柄。全部句柄都 drop 时线程退出；句柄 drop 时队列里它没跑的任务
/// 直接丢掉，所以要等任务做完的调用方先用 [`ComputePool::in_flight`] 排空。
///
/// One submitter's handle on the compute pool. The threads stop when every
/// handle is gone; a dropped handle's queued jobs are discarded, so callers
/// that need them finished drain with [`ComputePool::in_flight`] first.
pub(crate) struct ComputePool<J: PoolJob> {
    core: Arc<Workers<J>>,
    /// 这个提交方在队列键里的序号。
    index: usize,
    client: Arc<Client<J::Reply>>,
    replies: Receiver<(u64, J::Reply)>,
    /// 提交了、还没被 `try_recv` / `recv_timeout` 收走回执的任务编号。
    ///
    /// Ids of the jobs submitted whose reply has not been taken by `try_recv`
    /// / `recv_timeout` yet.
    in_flight: HashSet<u64>,
    /// 基准专用：累计收走的回执数。
    /// Benchmark-only: replies received so far.
    #[cfg(feature = "pipeline-bench")]
    received: u64,
}

impl<J: PoolJob> ComputePool<J> {
    /// 同时算 `threads` 个任务（至少 1 个），线程名是 `{name}-{序号}`。另起一半数量的备用
    /// 线程，只在有任务停在 [`while_waiting`] 里时顶上。每条线程跑每个任务之前把 `world`
    /// 里现在这一代的标签和启动表绑到自己身上，跑完就放。
    ///
    /// Compute `threads` jobs at once (at least one) on threads named `{name}-{index}`. Half as
    /// many spare threads step in only while jobs sit in [`while_waiting`]. Before each job a
    /// thread binds the current generation in `world` (tags and startup registries) and lets go
    /// of it afterwards.
    pub(crate) fn new(
        name: &str,
        threads: usize,
        world: Arc<mc_bamboo_data::world_data::Shared>,
    ) -> std::io::Result<Self> {
        let threads = threads.max(1);
        let shared: Arc<Shared<J>> = Arc::new(Shared {
            queue: Mutex::new(Queue {
                heap: BinaryHeap::new(),
                queued_ids: HashSet::new(),
                cancelled: HashSet::new(),
                running: 0,
                stopping: false,
                #[cfg(feature = "pipeline-bench")]
                bench: Default::default(),
            }),
            ready: Condvar::new(),
            limit: threads,
            alive: AtomicUsize::new(0),
            #[cfg(feature = "pipeline-bench")]
            job_ns: Default::default(),
        });
        let mut core = Workers {
            shared,
            workers: Vec::with_capacity(threads + threads / 2),
            threads,
            next_client: AtomicUsize::new(0),
        };
        for index in 0..threads + threads / 2 {
            let shared = Arc::clone(&core.shared);
            let world = Arc::clone(&world);
            core.shared.alive.fetch_add(1, Ordering::SeqCst);
            let spawned = thread::Builder::new()
                .name(format!("{name}-{index}"))
                .spawn(move || worker(&shared, &world));
            match spawned {
                Ok(handle) => core.workers.push(handle),
                Err(error) => {
                    core.shared.alive.fetch_sub(1, Ordering::SeqCst);
                    // 已经起来的线程由 drop 收拾。
                    return Err(error);
                }
            }
        }
        Ok(Self::client_of(Arc::new(core)))
    }

    /// 同一组线程再领一个提交方句柄：自己的回执信箱、在途表、唤醒句柄，任务和别的
    /// 提交方的排在同一个队列里（多维度设计稿 2.2：计算池三个维度共用）。
    ///
    /// Another submitter handle on the same threads: its own reply mailbox,
    /// in-flight set and wake handle, its jobs queued with everyone else's
    /// (dimension design 2.2: the three dimensions share the pool).
    pub(crate) fn share(&self) -> Self {
        Self::client_of(Arc::clone(&self.core))
    }

    fn client_of(core: Arc<Workers<J>>) -> Self {
        let index = core.next_client.fetch_add(1, Ordering::SeqCst);
        let (sender, replies) = mpsc::channel();
        Self {
            core,
            index,
            client: Arc::new(Client {
                replies: sender,
                wake: OnceLock::new(),
            }),
            replies,
            in_flight: HashSet::new(),
            #[cfg(feature = "pipeline-bench")]
            received: 0,
        }
    }

    fn shared(&self) -> &Shared<J> {
        &self.core.shared
    }

    /// 装上唤醒句柄（Director 线程模式）。工作线程每寄出一条回执后 `unpark` 它，
    /// 让 Director 线程不必靠超时轮询就能在回执到达时醒来。没装过就是空操作。
    ///
    /// Install a wake handle (Director-thread mode). After each reply a worker
    /// `unpark`s it so the Director thread wakes on arrival without timeout
    /// polling. A no-op when never installed.
    pub(crate) fn set_wake(&self, thread: Thread) {
        let _ = self.client.wake.set(thread);
    }

    /// 提交一个任务。`priority` 小的先跑，同优先级按 `id` 从小到大（再按提交方）。
    /// `id` 由调用方保证在这个提交方里不重复。
    pub(crate) fn submit(&mut self, id: u64, priority: u64, job: J) {
        let mut queue = self.shared().lock();
        #[cfg(feature = "pipeline-bench")]
        queue.bench.set_empty(false);
        queue.queued_ids.insert((self.index, id));
        queue.heap.push(Queued {
            key: Reverse((priority, id, self.index)),
            job,
            client: Arc::clone(&self.client),
        });
        drop(queue);
        self.in_flight.insert(id);
        self.shared().ready.notify_one();
    }

    /// 取消一个还没开始的任务。已经在跑或已经跑完的不受影响。
    /// 被取消的任务仍然会回一次执（[`PoolJob::cancelled`]）。
    /// 返回这个任务是不是在池子手里（提交过、回执还没被收走）：是的话调用方一定还会
    /// 收到它的一次回执。
    ///
    /// Returns whether the pool has this job (submitted, reply not taken
    /// yet): if so the caller will still receive exactly one reply for it.
    pub(crate) fn cancel(&mut self, id: u64) -> bool {
        if !self.in_flight.contains(&id) {
            return false;
        }
        let key = (self.index, id);
        let mut queue = self.shared().lock();
        if queue.queued_ids.contains(&key) {
            queue.cancelled.insert(key);
        }
        true
    }

    /// 同时算几个任务（全部提交方共用），不含备用线程。
    /// How many jobs compute at once across all submitters, spare threads excluded.
    pub(crate) fn threads(&self) -> usize {
        self.core.threads
    }

    #[cfg(feature = "pipeline-bench")]
    pub(crate) fn bench_stats(&self) -> (Duration, Duration) {
        (
            self.shared().lock().bench.empty_wait(),
            Duration::from_nanos(self.shared().job_ns.load(Ordering::Relaxed)),
        )
    }

    /// 基准专用：有回执还没被宿主收走时的空队列等活。
    /// Benchmark-only: empty-queue wait while a reply is not collected yet.
    #[cfg(feature = "pipeline-bench")]
    pub(crate) fn bench_unprocessed_wait(&self) -> Duration {
        self.shared().lock().bench.unprocessed_wait()
    }

    /// 基准专用：宿主已把收到的回执全部取走。
    /// Benchmark-only: the host took every received reply.
    #[cfg(feature = "pipeline-bench")]
    pub(crate) fn bench_replies_collected(&self) {
        self.shared().lock().bench.replies_collected(self.received);
    }

    /// 还没收回回执的任务数。
    pub(crate) fn in_flight(&self) -> usize {
        self.in_flight.len()
    }

    /// 队列里还没开始的任务数（全部提交方的）。
    #[cfg(test)]
    pub(crate) fn queued(&self) -> usize {
        self.shared().lock().heap.len()
    }

    /// 有没有线程意外退出。任务的 panic 被接住，不算在这里。
    pub(crate) fn worker_died(&self) -> bool {
        self.shared().alive.load(Ordering::SeqCst) < self.core.workers.len()
    }

    /// 不阻塞地收一个回执。
    pub(crate) fn try_recv(&mut self) -> Option<(u64, J::Reply)> {
        let reply = self.replies.try_recv().ok()?;
        self.in_flight.remove(&reply.0);
        #[cfg(feature = "pipeline-bench")]
        {
            self.received += 1;
        }
        Some(reply)
    }

    /// 最多等 `timeout` 收一个回执。只给关服和测试排空用。
    pub(crate) fn recv_timeout(&mut self, timeout: Duration) -> Option<(u64, J::Reply)> {
        match self.replies.recv_timeout(timeout) {
            Ok(reply) => {
                self.in_flight.remove(&reply.0);
                #[cfg(feature = "pipeline-bench")]
                {
                    self.received += 1;
                }
                Some(reply)
            }
            Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => None,
        }
    }
}

impl<J: PoolJob> Drop for ComputePool<J> {
    fn drop(&mut self) {
        // 这个提交方没跑的任务没人收回执了，从队列里拿掉；线程组由最后一个句柄的
        // `Workers::drop` 停掉。
        // This submitter's queued jobs have no one to reply to any more and
        // leave the queue; the last handle's `Workers::drop` stops the threads.
        if Arc::strong_count(&self.core) > 1 {
            let mut queue = self.shared().lock();
            let index = self.index;
            let heap = std::mem::take(&mut queue.heap);
            queue.heap = heap
                .into_iter()
                .filter(|queued| queued.key.0.2 != index)
                .collect();
            queue.queued_ids.retain(|&(client, _)| client != index);
            queue.cancelled.retain(|&(client, _)| client != index);
        }
    }
}

/// 工作线程的主循环：取一个任务，跑完把回执寄给它的提交方；收到停止信号就退出。
fn worker<J: PoolJob>(shared: &Arc<Shared<J>>, world: &mc_bamboo_data::world_data::Shared) {
    // 没有哪一刻等着这里的结果（只有关服等它排空），CPU 不够时让每刻要等的线程和网络线程先跑。
    // No tick waits for results from here (only shutdown drains it), so when the CPU is short
    // the threads ticks wait on and the network threads go first.
    mc_bamboo_core::thread_priority::lower_background_thread();
    loop {
        let (id, job, cancelled, client) = {
            let mut queue = shared.lock();
            loop {
                if queue.stopping {
                    shared.alive.fetch_sub(1, Ordering::SeqCst);
                    return;
                }
                if queue.running < shared.limit
                    && let Some(queued) = queue.heap.pop()
                {
                    queue.running += 1;
                    #[cfg(feature = "pipeline-bench")]
                    if queue.heap.is_empty() {
                        queue.bench.set_empty(true);
                    }
                    let (_, id, index) = queued.key.0;
                    queue.queued_ids.remove(&(index, id));
                    let cancelled = queue.cancelled.remove(&(index, id));
                    break (id, queued.job, cancelled, queued.client);
                }
                // 名额满了的备用线程不算在等活。
                // A spare thread idling because all slots are taken is not waiting for work.
                #[cfg(feature = "pipeline-bench")]
                let starved = queue.running < shared.limit;
                #[cfg(feature = "pipeline-bench")]
                if starved {
                    queue.bench.begin_wait();
                }
                queue = shared
                    .ready
                    .wait(queue)
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                #[cfg(feature = "pipeline-bench")]
                if starved {
                    queue.bench.end_wait();
                }
            }
        };
        #[cfg(feature = "pipeline-bench")]
        crate::pipeline_bench::jitter(id, 0);
        #[cfg(feature = "pipeline-bench")]
        let started = std::time::Instant::now();
        let reply = if cancelled {
            job.cancelled()
        } else {
            let mut job = job;
            // 乱序压力：开关开着时按 TaskId + 种子睡 0–3 ms，让回执以不同顺序到达；
            // 缺省不生效，不睡、不改任何字节。
            // Out-of-order stress: when the switch is on, sleep 0–3 ms by
            // TaskId + seed so replies arrive in a different order; inert by
            // default (no sleep, no byte change).
            let delay = injected_delay(id);
            if !delay.is_zero() {
                std::thread::sleep(delay);
            }
            // 每个任务绑一次这个世界现在这一代，跑完（连同 `finish`）就放：空着等活的线程
            // 不拿着哪一代，换代以后旧的一代能释放。
            // Bind the world's current generation once per job and let go after it (and its
            // `finish`): an idle thread holds no generation, so an old one can be freed after
            // a swap.
            let _bound = world.bind();
            SLOT.set(Some(Arc::clone(shared) as Arc<dyn WaitSlot>));
            let output = catch_unwind(AssertUnwindSafe(|| job.run())).map_err(panic_message);
            SLOT.set(None);
            job.finish(output)
        };
        #[cfg(feature = "pipeline-bench")]
        shared
            .job_ns
            .fetch_add(started.elapsed().as_nanos() as u64, Ordering::Relaxed);
        #[cfg(feature = "pipeline-bench")]
        crate::pipeline_bench::jitter(id, 1);
        #[cfg(feature = "pipeline-bench")]
        shared.lock().bench.reply_sent();
        shared.lock().running -= 1;
        // 接收端没了说明这个提交方正在 drop，回执没人要了。
        let _ = client.replies.send((id, reply));
        // 回执到了就唤醒这个提交方的 Director 线程；没装句柄时 `get()` 为空，什么都不做。
        // Wake the submitter's Director thread once the reply is in; with no
        // handle this is a no-op.
        if let Some(thread) = client.wake.get() {
            thread.unpark();
        }
    }
}

fn panic_message(payload: Box<dyn std::any::Any + Send>) -> String {
    if let Some(message) = payload.downcast_ref::<&str>() {
        format!("compute job panicked: {message}")
    } else if let Some(message) = payload.downcast_ref::<String>() {
        format!("compute job panicked: {message}")
    } else {
        "compute job panicked".to_owned()
    }
}

/// 乱序压力用的调试开关（`BAMBOO_POOL_DELAY_SEED`），照 `chunk_generator.rs` 里
/// `BAMBOO_FAKE_GEN_DELAY_US` 的做法：只在设了环境变量的测试 / 基准里生效，
/// 缺省（没设）不生效，工作线程的行为和以前完全相同。
///
/// Debug switch for out-of-order stress (`BAMBOO_POOL_DELAY_SEED`), following
/// `BAMBOO_FAKE_GEN_DELAY_US` in `chunk_generator.rs`: active only in
/// tests / benchmarks that set the env var; unset (default) leaves worker
/// behaviour identical to before.
const POOL_DELAY_ENV: &str = "BAMBOO_POOL_DELAY_SEED";
static POOL_DELAY_SEED: OnceLock<Option<u64>> = OnceLock::new();

/// 按 `(TaskId, seed)` 确定性地算一个 0–2999 µs 的延迟。不同种子给不同任务
/// 不同延迟，打乱计算池回执到达的顺序；同一个 `(id, seed)` 永远同一个值。
///
/// Deterministically derive a 0–2999 µs delay from `(TaskId, seed)`. Different
/// seeds give different tasks different delays, scrambling reply order; the
/// same `(id, seed)` always yields the same value.
fn delay_micros(id: u64, seed: u64) -> u64 {
    let mixed = id
        .wrapping_mul(0x9E37_79B9_7F4A_7C15)
        .wrapping_add(seed)
        .wrapping_mul(0xBF58_476D_1CE4_E5B9);
    (mixed >> 32) % 3000
}

/// 这条任务要注入的延迟；开关没设时恒为 0（缺省不生效）。
/// Injected delay for this job; zero when the switch is unset (default).
fn injected_delay(id: u64) -> Duration {
    let seed = POOL_DELAY_SEED.get_or_init(|| {
        std::env::var(POOL_DELAY_ENV)
            .ok()
            .and_then(|value| value.trim().parse::<u64>().ok())
    });
    match seed {
        Some(seed) => Duration::from_micros(delay_micros(id, *seed)),
        None => Duration::ZERO,
    }
}

#[cfg(test)]
mod tests {
    use std::{
        sync::{Arc, Barrier},
        time::{Duration, Instant},
    };

    use super::*;

    /// 一个把数字平方的任务；`gate` 非空时先等在栅栏上，用来卡住线程。
    struct Square {
        value: u64,
        gate: Option<Arc<Barrier>>,
        boom: bool,
    }

    #[derive(Debug, PartialEq, Eq)]
    enum Reply {
        Done(u64),
        Failed(u64, String),
        Cancelled(u64),
    }

    impl PoolJob for Square {
        type Output = u64;
        type Reply = Reply;

        fn run(&mut self) -> u64 {
            if let Some(gate) = &self.gate {
                gate.wait();
            }
            assert!(!self.boom, "boom");
            self.value * self.value
        }

        fn finish(self, output: Result<u64, String>) -> Reply {
            match output {
                Ok(value) => Reply::Done(value),
                Err(message) => Reply::Failed(self.value, message),
            }
        }

        fn cancelled(self) -> Reply {
            Reply::Cancelled(self.value)
        }
    }

    fn square(value: u64) -> Square {
        Square {
            value,
            gate: None,
            boom: false,
        }
    }

    fn collect(pool: &mut ComputePool<Square>) -> Vec<(u64, Reply)> {
        let deadline = Instant::now() + Duration::from_secs(60);
        let mut out = Vec::new();
        while pool.in_flight() > 0 && Instant::now() < deadline {
            if let Some(reply) = pool.recv_timeout(Duration::from_millis(50)) {
                out.push(reply);
            }
        }
        out.sort_by_key(|(id, _)| *id);
        out
    }

    #[test]
    fn every_job_replies_exactly_once() {
        let mut pool = ComputePool::new("test-pool", 4, Arc::default()).unwrap();
        for id in 0..100 {
            pool.submit(id, id % 7, square(id));
        }
        let replies = collect(&mut pool);
        assert_eq!(replies.len(), 100);
        for (id, reply) in replies {
            assert_eq!(reply, Reply::Done(id * id));
        }
        assert_eq!(pool.in_flight(), 0);
        assert!(!pool.worker_died());
    }

    /// 两个名额都卡在等后面任务的结果上：备用线程顶上去跑，不会卡死；没有任务在等时，
    /// 同时在算的不超过名额。
    ///
    /// Both slots block on a later job's result: a spare thread runs it instead of the pool
    /// deadlocking. With nothing waiting, no more jobs run at once than there are slots.
    #[test]
    fn waiting_jobs_give_their_slot_to_a_queued_one() {
        struct Step {
            gate: Arc<(Mutex<bool>, Condvar)>,
            waits: bool,
            running: Arc<AtomicUsize>,
            peak: Arc<AtomicUsize>,
        }
        impl PoolJob for Step {
            type Output = ();
            type Reply = bool;
            fn run(&mut self) {
                if self.waits {
                    while_waiting(|| {
                        let open = self.gate.0.lock().unwrap();
                        drop(self.gate.1.wait_while(open, |open| !*open).unwrap());
                    });
                    return;
                }
                let now = self.running.fetch_add(1, Ordering::SeqCst) + 1;
                self.peak.fetch_max(now, Ordering::SeqCst);
                thread::sleep(Duration::from_millis(5));
                self.running.fetch_sub(1, Ordering::SeqCst);
                *self.gate.0.lock().unwrap() = true;
                self.gate.1.notify_all();
            }
            fn finish(self, output: Result<(), String>) -> bool {
                output.is_ok()
            }
            fn cancelled(self) -> bool {
                false
            }
        }
        let mut pool = ComputePool::new("test-pool", 2, Arc::default()).unwrap();
        let gate = Arc::default();
        let (running, peak) = (Arc::default(), Arc::default());
        for id in 0..12 {
            let step = Step {
                gate: Arc::clone(&gate),
                waits: id < 2,
                running: Arc::clone(&running),
                peak: Arc::clone(&peak),
            };
            pool.submit(id, id, step);
        }
        for _ in 0..12 {
            assert!(pool.recv_timeout(Duration::from_secs(10)).unwrap().1);
        }
        assert!(peak.load(Ordering::SeqCst) <= 2);
        assert!(!pool.worker_died());
    }

    #[test]
    fn a_panicking_job_becomes_a_failure_and_the_worker_survives() {
        let mut pool = ComputePool::new("test-pool", 1, Arc::default()).unwrap();
        pool.submit(
            1,
            0,
            Square {
                value: 3,
                gate: None,
                boom: true,
            },
        );
        pool.submit(2, 0, square(4));
        let replies = collect(&mut pool);
        assert!(matches!(&replies[0], (1, Reply::Failed(3, message)) if message.contains("boom")));
        assert_eq!(replies[1], (2, Reply::Done(16)));
        assert!(!pool.worker_died(), "任务 panic 不带走线程");
    }

    #[test]
    fn queued_jobs_run_by_priority_and_can_be_cancelled() {
        let mut pool = ComputePool::new("test-pool", 1, Arc::default()).unwrap();
        // 先用一个卡在栅栏上的任务占住唯一的线程，后面的都留在队列里。
        let gate = Arc::new(Barrier::new(2));
        pool.submit(
            0,
            0,
            Square {
                value: 0,
                gate: Some(Arc::clone(&gate)),
                boom: false,
            },
        );
        // 等它真的开始跑。
        while pool.queued() > 0 {
            std::thread::yield_now();
        }
        pool.submit(1, 30, square(1));
        pool.submit(2, 10, square(2));
        pool.submit(3, 20, square(3));
        pool.cancel(3);
        pool.cancel(99);
        gate.wait();
        let mut order = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(60);
        while pool.in_flight() > 0 && Instant::now() < deadline {
            if let Some((id, reply)) = pool.recv_timeout(Duration::from_millis(50)) {
                order.push((id, reply));
            }
        }
        assert_eq!(
            order,
            vec![
                (0, Reply::Done(0)),
                (2, Reply::Done(4)),
                (3, Reply::Cancelled(3)),
                (1, Reply::Done(1)),
            ],
            "单线程时按优先级出队，取消的也回一次执"
        );
    }

    /// 多维度：几个宿主共用一组线程。编号在提交方之间可以重复，回执回到各自的信箱，
    /// 出队按优先级跨提交方排；一个提交方 drop 不影响别的。
    ///
    /// Several hosts share one worker set: ids may repeat across submitters,
    /// replies reach each submitter's own mailbox, dequeueing orders by
    /// priority across submitters, and dropping one submitter leaves the
    /// others running.
    #[test]
    fn shared_submitters_get_their_own_replies_in_one_priority_order() {
        let mut overworld = ComputePool::new("test-pool", 1, Arc::default()).unwrap();
        let mut nether = overworld.share();
        let gate = Arc::new(Barrier::new(2));
        overworld.submit(
            0,
            0,
            Square {
                value: 0,
                gate: Some(Arc::clone(&gate)),
                boom: false,
            },
        );
        while overworld.queued() > 0 {
            std::thread::yield_now();
        }
        // 同一个编号 1 在两个提交方各交一次；下界那个优先级更高，先跑。
        // Id 1 is used by both submitters; the nether one has the higher
        // priority and runs first.
        overworld.submit(1, 20, square(3));
        nether.submit(1, 10, square(5));
        nether.submit(2, 30, square(7));
        overworld.cancel(1);
        // 先放开占着线程的任务再断言：断言失败时线程不会卡在栅栏上、drop 等不回来。
        // Release the gated job before asserting, so a failing assertion
        // does not leave the worker stuck on the barrier and the drop hanging.
        let queued = overworld.queued();
        gate.wait();
        assert_eq!(queued, 3, "两个提交方的任务在同一个队列里");
        let mut order = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(60);
        while (overworld.in_flight() > 0 || nether.in_flight() > 0) && Instant::now() < deadline {
            if let Some(reply) = overworld.recv_timeout(Duration::from_millis(5)) {
                order.push(("overworld", reply));
            }
            if let Some(reply) = nether.recv_timeout(Duration::from_millis(5)) {
                order.push(("nether", reply));
            }
        }
        order.sort_by_key(|(who, (id, _))| (*who, *id));
        assert_eq!(
            order,
            vec![
                ("nether", (1, Reply::Done(25))),
                ("nether", (2, Reply::Done(49))),
                ("overworld", (0, Reply::Done(0))),
                ("overworld", (1, Reply::Cancelled(3))),
            ],
            "取消只取消自己那个编号 1，回执回到各自的信箱"
        );
        // 主世界的句柄 drop 以后，下界照样能用这组线程。
        // With the overworld handle gone the nether still uses the threads.
        drop(overworld);
        nether.submit(3, 0, square(9));
        let reply = nether.recv_timeout(Duration::from_secs(60));
        assert_eq!(reply, Some((3, Reply::Done(81))));
        assert!(!nether.worker_died());
    }

    /// 一个提交方 drop 时它还在队列里的任务被拿掉，不会占着线程跑给没人收的信箱。
    ///
    /// A dropped submitter's queued jobs leave the queue instead of running
    /// for a mailbox nobody reads.
    #[test]
    fn a_dropped_submitter_leaves_no_queued_jobs() {
        let mut overworld = ComputePool::new("test-pool", 1, Arc::default()).unwrap();
        let mut end = overworld.share();
        let gate = Arc::new(Barrier::new(2));
        overworld.submit(
            0,
            0,
            Square {
                value: 0,
                gate: Some(Arc::clone(&gate)),
                boom: false,
            },
        );
        while overworld.queued() > 0 {
            std::thread::yield_now();
        }
        end.submit(0, 0, square(2));
        end.submit(1, 0, square(3));
        overworld.submit(1, 5, square(4));
        let before = overworld.queued();
        drop(end);
        let after = overworld.queued();
        // 先放开占着线程的任务再断言（同上）。
        // Release the gated job before asserting (as above).
        gate.wait();
        assert_eq!(before, 3);
        assert_eq!(after, 1, "末地的两个任务跟着句柄走了");
        let mut replies = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(60);
        while overworld.in_flight() > 0 && Instant::now() < deadline {
            if let Some(reply) = overworld.recv_timeout(Duration::from_millis(50)) {
                replies.push(reply);
            }
        }
        replies.sort_by_key(|(id, _)| *id);
        assert_eq!(replies, vec![(0, Reply::Done(0)), (1, Reply::Done(16))]);
    }

    #[test]
    fn dropping_the_pool_joins_its_threads() {
        let mut pool = ComputePool::new("test-pool", 3, Arc::default()).unwrap();
        for id in 0..10 {
            pool.submit(id, 0, square(id));
        }
        drop(pool);
    }

    /// 乱序压力的延迟是确定性纯函数：同一个 `(id, seed)` 永远相同、落在
    /// 0–3 ms 内；不同种子会改变一批任务的延迟（否则打乱不了回执顺序）。
    ///
    /// The stress delay is a deterministic pure function: the same
    /// `(id, seed)` always matches and stays within 0–3 ms; different seeds
    /// change some tasks' delays (otherwise reply order would not shuffle).
    #[test]
    fn injected_delay_is_deterministic_and_varies_by_task_and_seed() {
        for seed in [0_u64, 1, 2, 3, 42] {
            for id in 0..128_u64 {
                assert_eq!(delay_micros(id, seed), delay_micros(id, seed));
                assert!(delay_micros(id, seed) < 3000, "延迟在 0–3 ms 内");
            }
        }
        let changed = (0..128_u64).any(|id| delay_micros(id, 1) != delay_micros(id, 2));
        assert!(changed, "不同种子要改变延迟");
        assert!(
            (0..128_u64).any(|id| delay_micros(id, 1) != delay_micros(id + 1, 1)),
            "不同任务也要有不同的延迟"
        );
    }
}
