//! 并行驱动：所有实体对着阶段开始时的快照算，命令进缓冲，之后按实体顺序落地。
//!
//! 见 `docs/world-model-design.md` 8.2 和第 13 节。结果和线程数无关：算的时候只读
//! 不变的公开快照和自己那一行，落地的顺序固定为（uid 升序，实体内序号）。
//!
//! 和精确模式的差异只有「看到的别的实体是这一阶段开始时的样子」这一类，见
//! 设计稿第 13 节第 5 条。
//!
//! 接口分两段：[`compute`] 要只读方块视图和实体表，不需要完整的 `World`；
//! [`commit`] 把算好的命令按序落地，需要完整的 `World`。游戏层在两段之间
//! 可以重新构造 `World`（区块表被 `RegionLevel` 独占借着，没法同时借出只读视图）。

mod ordered;
mod riding;

use std::cell::Cell;
use std::time::{Duration, Instant};

use mc_bamboo_core::{BlockPos, ChunkPos, Direction, LightLayer, Vec3};

use crate::{
    BlockGameRules, BlockHit, WorldBorder,
    entity::{
        Entity, EntityPublic, EntityState, EntityStore, EntityUid,
        ctx::{self, BlockView, Command, CommandBuffer, EntityCtx, PlayerView, ThrottlePlan},
        mob::{living, throttle},
        store::{KindState, section_range, visit_in_uid_order, with_query_scratch},
    },
    game_event::{GameEvent, dispatch::EventContext},
    random::LegacyRandom,
    shape::{Aabb, CollisionContext},
    state::{BlockState, FluidState, SupportType},
    world::World,
};

/// 一批不相交的任务。执行器跑完这一批才返回；任务之间没有先后要求。
///
/// 任务闭包带 `'a` 生命周期，调用方可以把 `&'a mut [..]` 的不相交切片直接搬进去，
/// 不需要锁、不需要 `unsafe`。实现必须是对象安全的，游戏层以后可以换成常驻线程池。
pub trait Executor: Sync {
    /// 希望分成几份。驱动自己按这个数切任务；分几份不影响结果。
    fn parallelism(&self) -> usize;
    /// 把这批任务跑完才返回。任务之间没有先后要求。
    fn run<'a>(&self, jobs: Vec<Box<dyn FnOnce() + Send + 'a>>);
}

/// 一个线程也不开，按数组顺序跑。
pub struct InlineExecutor;

impl Executor for InlineExecutor {
    fn parallelism(&self) -> usize {
        1
    }

    fn run<'a>(&self, jobs: Vec<Box<dyn FnOnce() + Send + 'a>>) {
        for job in jobs {
            job();
        }
    }
}

type BatchJob<'a> = Box<dyn FnOnce() + Send + 'a>;
type BatchSlot<'a> = std::cell::UnsafeCell<Option<BatchJob<'a>>>;
type PanicPayload = Box<dyn std::any::Any + Send + 'static>;

/// 共享任务批次：所有参与线程用原子游标动态认领任务，不预先分给哪一条线程，也不共用
/// 互斥锁。每跑完一份就把「还没跑完的份数」减一，减到 0 的那条线程叫醒派活线程。派活
/// 线程只等任务跑完，不等每条后台线程醒来：CPU 被占满时某条后台线程迟迟排不上，它那
/// 一份由已经在跑的线程领走；它醒来看到没有可领的就直接走。
///
/// Shared work batch: every participating thread claims jobs through an atomic cursor;
/// nothing is assigned to a particular thread up front and no mutex is shared. Each
/// finished job decrements the count of unfinished jobs and the thread bringing it to
/// zero wakes the dispatcher. The dispatcher waits for the jobs, not for every
/// background thread to wake up: when a background thread cannot get scheduled on
/// saturated CPUs, the threads already running take its share, and when it finally
/// wakes it finds nothing left to claim and leaves.
struct SharedBatch<'a> {
    jobs: Vec<BatchSlot<'a>>,
    next: std::sync::atomic::AtomicUsize,
    /// 还没跑完的份数。
    /// Jobs not finished yet.
    unfinished: std::sync::atomic::AtomicUsize,
    /// 第一个 panic 的载荷，全部跑完后由派活线程取走、交回调用方。
    /// The first panic's payload, taken by the dispatcher once everything finished.
    first_panic: std::sync::Mutex<Option<PanicPayload>>,
    /// 派活线程在这上面等 `unfinished` 归零。
    /// The dispatcher waits on this for `unfinished` to reach zero.
    finished: std::sync::Mutex<()>,
    all_done: std::sync::Condvar,
    /// 派活线程绑着的那个世界的标签和启动表：参与的后台线程跑这一批时绑同一份。
    ///
    /// The tags and startup registries of the world the dispatching thread is bound to:
    /// the background threads taking part bind the same for this batch.
    world: mc_bamboo_data::world_data::Carried,
}

// SAFETY: 每个槽位只会被 `next.fetch_add(1)` 分配给唯一一条线程，随后该线程独占
// 取出并执行对应任务；其余字段都是原子量或锁。
// SAFETY: each slot is claimed by at most one thread via `next.fetch_add(1)` and
// executed exclusively there; every other field is an atomic or a lock.
unsafe impl Sync for SharedBatch<'_> {}

fn lock_ignoring_poison<T>(mutex: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl<'a> SharedBatch<'a> {
    fn new(jobs: Vec<Box<dyn FnOnce() + Send + 'a>>) -> Self {
        Self {
            unfinished: std::sync::atomic::AtomicUsize::new(jobs.len()),
            jobs: jobs
                .into_iter()
                .map(|job| std::cell::UnsafeCell::new(Some(job)))
                .collect(),
            next: std::sync::atomic::AtomicUsize::new(0),
            first_panic: std::sync::Mutex::new(None),
            finished: std::sync::Mutex::new(()),
            all_done: std::sync::Condvar::new(),
            world: mc_bamboo_data::world_data::carry(),
        }
    }

    // 只剩一份时派活线程自己就能领。这里只决定要不要多叫醒一条线程，
    // 读到旧游标至多多叫醒一条，实际认领仍走同一个原子游标。
    // The dispatcher can take the last job itself. A stale hint can only wake
    // an extra worker. Claims still go through the same atomic cursor.
    fn has_parallel_work(&self) -> bool {
        let claimed = self.next.load(std::sync::atomic::Ordering::Relaxed);
        self.jobs.len().saturating_sub(claimed) > 1
    }

    /// 在当前线程上领任务跑，直到没有可领的。`background` 为真（后台线程）时这一批期间
    /// 绑上派活线程的那个世界，跑完就放；派活线程自己本来就绑着。醒得晚、已经没有可领的
    /// 后台线程连世界都不绑，直接返回。
    ///
    /// Claim and run jobs on the current thread until none is left. A `background`
    /// thread binds the dispatcher's world for this batch and lets go afterwards; the
    /// dispatching thread itself is bound already. A background thread waking after
    /// everything was claimed returns without even binding.
    fn drain_on_current_thread(&self, background: bool) {
        let len = self.jobs.len();
        if background && self.next.load(std::sync::atomic::Ordering::Relaxed) >= len {
            return;
        }
        let _bound = background.then(|| self.world.bind());
        loop {
            let index = self.next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if index >= len {
                break;
            }
            // SAFETY: 下标由 `next.fetch_add(1)` 唯一分配，没有两条线程会访问同一个槽位。
            // SAFETY: the index was uniquely claimed via `next.fetch_add(1)`; no two
            // threads access the same slot.
            let job = unsafe { (*self.jobs[index].get()).take() };
            if let Some(job) = job
                && let Err(payload) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job))
            {
                let mut first = lock_ignoring_poison(&self.first_panic);
                if first.is_none() {
                    *first = Some(payload);
                }
            }
            // 闭包（连同它借的东西）已经消费掉，才算跑完这一份。
            // A job counts as finished once its closure, with what it borrows, is consumed.
            if self
                .unfinished
                .fetch_sub(1, std::sync::atomic::Ordering::AcqRel)
                == 1
                && background
            {
                let _finished = lock_ignoring_poison(&self.finished);
                self.all_done.notify_all();
            }
        }
    }

    /// 等全部任务跑完（只等任务，不等后台线程），取走第一个 panic 的载荷。
    /// Wait until every job finished (jobs, not background threads) and take the first
    /// panic's payload.
    fn wait_finished(&self) -> Option<PanicPayload> {
        // 自己收尾时无需通知自己。后台线程已归零时也不必等它放下通知锁。
        // The dispatcher need not notify itself or wait for a worker that has
        // already published the last result to release the notification lock.
        if self.unfinished.load(std::sync::atomic::Ordering::Acquire) != 0 {
            let mut finished = lock_ignoring_poison(&self.finished);
            while self.unfinished.load(std::sync::atomic::Ordering::Acquire) != 0 {
                finished = self
                    .all_done
                    .wait(finished)
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
            }
        }
        lock_ignoring_poison(&self.first_panic).take()
    }
}

/// `std::thread::scope` 每刻起 `threads - 1` 个线程，主线程也一起抢任务。
///
/// 正式服务端已经换成长驻池；这里只留给压测做「每刻起线程」的 A/B 对照。
pub struct ScopedThreads {
    pub threads: usize,
}

impl Executor for ScopedThreads {
    fn parallelism(&self) -> usize {
        self.threads.max(1)
    }

    fn run<'a>(&self, jobs: Vec<Box<dyn FnOnce() + Send + 'a>>) {
        let count = jobs.len();
        let workers = self
            .threads
            .max(1)
            .saturating_sub(1)
            .min(count.saturating_sub(1));
        if count <= 1 || workers == 0 {
            for job in jobs {
                job();
            }
            return;
        }
        let batch = SharedBatch::new(jobs);
        let batch_ref = &batch;
        let panic = std::thread::scope(|scope| {
            for _ in 0..workers {
                scope.spawn(move || batch_ref.drain_on_current_thread(true));
            }
            batch_ref.drain_on_current_thread(false);
            batch_ref.wait_finished()
        });
        if let Some(payload) = panic {
            std::panic::resume_unwind(payload);
        }
    }
}

/// 服务端启动时建好、按刻派活的常驻线程池。`threads - 1` 条后台线程加当前线程
/// 通过共享原子游标动态抢任务，负载不均或者某条线程迟迟排不上时，在跑的线程自动接手
/// 剩下的。
///
/// 闭包借用算阶段或落地阶段的快照，派活线程在 `run` 返回前等全部任务跑完，借用不会
/// 越过这一刻。结果和线程数无关，执行器只决定谁抢到哪一份。
pub struct WorkerPool {
    // 仅在用双人屏障验证回调交接时，必须确保助手收到任务。
    // Only tests that rendezvous with a helper require guaranteed delivery.
    #[cfg(test)]
    require_helper: bool,
    workers: Vec<Worker>,
    /// 并行份数：后台线程各一份，当前线程最后一份。
    threads: usize,
    /// 同一时刻只能有一批任务在跑。多岛时别的岛同时进来就拿不到锁，
    /// 它那一批在自己的线程上跑完，不排队、也不会互相覆盖信箱。
    dispatch: std::sync::Mutex<()>,
}

/// 一条后台线程和它独占的信箱。
struct Worker {
    slot: std::sync::Arc<WorkerSlot>,
    handle: Option<std::thread::JoinHandle<()>>,
}

struct WorkerSlot {
    /// 等这条线程来领的那一批。上一批它醒得晚、没来得及取时，派下一批直接换掉
    /// （上一批早就全部跑完了）。
    ///
    /// The batch waiting for this thread. When it woke too late to take the last one,
    /// the next dispatch simply replaces it (that batch had long finished).
    state: std::sync::Mutex<Option<std::sync::Arc<SharedBatch<'static>>>>,
    ready: std::sync::Condvar,
    stop: std::sync::atomic::AtomicBool,
    /// 测试用：取到一批之后、开始领任务之前先拿一下这把锁。测试拿着它，就是让这条线程
    /// 「醒了但排不上」。
    ///
    /// Test only: taken once after the thread got a batch and before it claims jobs.
    /// A test holding it makes the thread "awake but not scheduled".
    #[cfg(test)]
    hold: std::sync::Mutex<()>,
}

impl WorkerSlot {
    fn stopped(&self) -> bool {
        self.stop.load(std::sync::atomic::Ordering::Acquire)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<std::sync::Arc<SharedBatch<'static>>>> {
        lock_ignoring_poison(&self.state)
    }
}

impl WorkerPool {
    /// 起 `threads.max(1) - 1` 条常驻线程；起不来时返回错误，调用方退回内联执行器。
    pub fn new(name: &str, threads: usize) -> std::io::Result<Self> {
        let threads = threads.max(1);
        let mut workers = Vec::with_capacity(threads - 1);
        for index in 0..threads - 1 {
            let slot = std::sync::Arc::new(WorkerSlot {
                state: std::sync::Mutex::new(None),
                ready: std::sync::Condvar::new(),
                stop: std::sync::atomic::AtomicBool::new(false),
                #[cfg(test)]
                hold: std::sync::Mutex::new(()),
            });
            let worker_slot = std::sync::Arc::clone(&slot);
            let builder = std::thread::Builder::new().name(format!("{name}-{index}"));
            match builder.spawn(move || worker_loop(&worker_slot)) {
                Ok(handle) => workers.push(Worker {
                    slot,
                    handle: Some(handle),
                }),
                Err(error) => {
                    // 已经起来的线程也要收干净，不能留下空转的常驻线程。
                    for worker in &mut workers {
                        worker.stop_and_join();
                    }
                    return Err(error);
                }
            }
        }
        Ok(Self {
            workers,
            threads,
            dispatch: std::sync::Mutex::new(()),
            #[cfg(test)]
            require_helper: false,
        })
    }

    /// 常驻线程数（不含当前线程）。
    #[cfg(test)]
    pub(crate) fn worker_count(&self) -> usize {
        self.workers.len()
    }
}

impl Executor for WorkerPool {
    fn parallelism(&self) -> usize {
        self.threads
    }

    fn run<'a>(&self, jobs: Vec<Box<dyn FnOnce() + Send + 'a>>) {
        let count = jobs.len();
        if count <= 1 || self.workers.is_empty() {
            for job in jobs {
                job();
            }
            return;
        }
        // 多岛时别的岛正占着池子：不排队等它，这一批直接在当前线程上跑完。
        // 结果和由谁来跑无关，这样一个岛的实体阶段再重也不会拖住别的岛。
        // Another island holds the pool (multi-island): do not queue behind it,
        // run this batch on the current thread. Results do not depend on who
        // runs the jobs, so one heavy island's entity phase never stalls others.
        let _dispatch = match self.dispatch.try_lock() {
            Ok(guard) => guard,
            Err(std::sync::TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => {
                for job in jobs {
                    job();
                }
                return;
            }
        };
        // `unsafe` 只用来把闭包的借用期擦成 `'static`：每份任务只在这一次 `run` 里被
        // 某条线程原子认领并执行一次，派活线程等到全部任务跑完（闭包连同借用都已经
        // 消费掉）才返回。之后还拿着这一批的后台线程（醒得晚的）只读到游标已经领完，
        // 碰不到任何槽位，最后放掉的只是一排空槽位。
        // `unsafe` only erases the closures' borrow lifetime to `'static`: each job is
        // claimed and run once by one thread during this `run`, and the dispatcher
        // returns only after every job finished (closures and their borrows consumed).
        // A background thread still holding this batch afterwards (one that woke late)
        // only sees the cursor exhausted and touches no slot; what it finally drops is
        // a row of empty slots.
        let erased: Vec<Box<dyn FnOnce() + Send + 'static>> = jobs
            .into_iter()
            .map(|job| unsafe {
                std::mem::transmute::<
                    Box<dyn FnOnce() + Send + 'a>,
                    Box<dyn FnOnce() + Send + 'static>,
                >(job)
            })
            .collect();
        let active = self.workers.len().min(count - 1);
        let batch = std::sync::Arc::new(SharedBatch::new(erased));
        for worker in &self.workers[..active] {
            if !batch.has_parallel_work() {
                break;
            }
            // 工作线程可能拿着信箱锁被抢占。派活线程可以自己领，不必等这把锁。
            // A worker can be preempted with its mailbox locked. The dispatcher
            // can claim jobs itself instead of waiting for this worker.
            let mut guard = match worker.slot.state.try_lock() {
                Ok(guard) => guard,
                Err(std::sync::TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
                #[cfg(test)]
                Err(std::sync::TryLockError::WouldBlock) if self.require_helper => {
                    worker.slot.lock()
                }
                Err(std::sync::TryLockError::WouldBlock) => continue,
            };
            let wake = guard.replace(std::sync::Arc::clone(&batch)).is_none();
            drop(guard);
            if wake {
                worker.slot.ready.notify_one();
            }
        }
        // 当前线程和后台线程一起抢任务，然后只等任务跑完。
        // The current thread claims jobs alongside, then waits for the jobs only.
        batch.drain_on_current_thread(false);
        let panic = batch.wait_finished();
        drop(batch);
        // 某一刻的实体逻辑 panic 了：不在池子里吞掉，交回派活线程。
        if let Some(payload) = panic {
            std::panic::resume_unwind(payload);
        }
    }
}

/// 后台线程：等自己信箱里出现一批，领到没有可领的为止，放掉这一批，然后等下一批。
fn worker_loop(slot: &WorkerSlot) {
    // 派活的岛线程要等这一批全部做完才往下走（见 `thread_priority`）。
    // The dispatching island thread waits for the whole batch (see `thread_priority`).
    mc_bamboo_core::thread_priority::raise_tick_thread();
    loop {
        let batch = {
            let mut guard = slot.lock();
            loop {
                if slot.stopped() {
                    return;
                }
                if let Some(batch) = guard.take() {
                    break batch;
                }
                guard = slot
                    .ready
                    .wait(guard)
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
            }
        };
        #[cfg(test)]
        drop(lock_ignoring_poison(&slot.hold));
        batch.drain_on_current_thread(true);
        drop(batch);
    }
}

impl Worker {
    /// 让后台线程退出并等它结束。停止标志必须在持有信箱锁时设置、唤醒：
    /// 后台线程是拿着锁检查 `stopped()` 再原子地放锁等待的，不拿锁设置的话，
    /// 唤醒可能落在「检查完、还没开始等」的空当里丢掉，`join` 就永远等不到。
    ///
    /// Stop the worker thread and wait for it. The stop flag must be set and signalled
    /// while holding the slot lock: the worker checks `stopped()` under the lock and
    /// then waits, releasing it atomically, so an unlocked notify can fall between the
    /// check and the wait, get lost, and leave `join` waiting forever.
    fn stop_and_join(&mut self) {
        {
            let _guard = self.slot.lock();
            self.slot
                .stop
                .store(true, std::sync::atomic::Ordering::Release);
            self.slot.ready.notify_all();
        }
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for WorkerPool {
    fn drop(&mut self) {
        for worker in &mut self.workers {
            worker.stop_and_join();
        }
    }
}

/// 一个实体的算阶段产出：新的完整实体、命令、是否在 tick 里被丢弃。
/// 保留完整 `Entity` 让发布阶段原地刷新槽位里已有的 `Box<MobPublic>`，不在算阶段重分配。
#[derive(Debug, Default)]
struct RowResult {
    entity: Option<Entity>,
    commands: CommandBuffer,
    removed: bool,
}

/// 算阶段的结果。`commit` 消费它；算阶段的只读借用不放在里面，所以两段之间
/// 调用方可以重新构造完整的 `World`。
#[derive(Debug)]
pub struct Computed {
    uids: Vec<EntityUid>,
    rows: Vec<usize>,
    results: Vec<RowResult>,
    deferred_paths: bool,
    times: PhaseTimes,
}

impl Computed {
    /// 这一刻参与算的实体 ID，按 uid 升序。给测试断言用。
    pub fn uids(&self) -> &[EntityUid] {
        &self.uids
    }

    /// 每个实体的命令条数，按 uid 升序。
    pub fn command_counts(&self) -> Vec<usize> {
        self.results
            .iter()
            .map(|result| result.commands.commands.len())
            .collect()
    }

    /// 这一刻被自己的 tick 丢弃的实体数。
    pub fn removed_count(&self) -> usize {
        self.results.iter().filter(|result| result.removed).count()
    }
}

/// 只读公开快照：算阶段共享实体表本身的 `public` 和空间索引，不复制一份。
///
/// 方块视图不放在这里：几条线程共享的那一份只在派活前后用，任务里读方块一律走
/// [`with_batch_blocks`] 给这一批开的视图，免得任务里顺手拿到共享的那份。
///
/// The block view is deliberately not here: jobs read blocks through the view
/// [`with_batch_blocks`] opens for their batch, never through the shared one.
struct Shared<'a> {
    uids: &'a [EntityUid],
    rows: &'a [usize],
    entities: &'a EntityStore,
    replayed: std::sync::atomic::AtomicBool,
    melee_replays: &'a [EntityUid],
    lone_player: Option<&'a PlayerView>,
}

/// 在这一批任务自己的读视图上跑 `run`：视图由 `shared` 在当前线程的栈上建
/// （[`BlockView::with_batch_view`]），`run` 返回就没了，所以它不会被下一批、别的线程接着用。
/// `shared` 不给视图（缺省）、或者没有调回调时，直接用共享的这一份，一批任务不会被漏掉。
///
/// Run `run` on this batch's own block view, built by `shared` on the current
/// thread's stack ([`BlockView::with_batch_view`]) and gone when `run`
/// returns, so no later batch and no other thread can reuse it. When `shared`
/// offers no view (the default) or never calls back, the shared view is used
/// and the batch still runs.
fn with_batch_blocks(shared: &(dyn BlockView + Sync), run: impl FnOnce(&dyn BlockView)) {
    let mut run = Some(run);
    shared.with_batch_view(&mut |batch| {
        if let Some(run) = run.take() {
            run(batch);
        }
    });
    if let Some(run) = run {
        run(shared);
    }
}

/// 在实体 `uid` 自己的那一层视图（[`ParallelBlockView`]）上跑 `run`：先请 `blocks` 按自己的
/// 具体类型套（[`BlockView::with_parallel_entity_view`]），读方块就少一次虚调用；`blocks` 不套
/// （缺省）、或者没有调回调时，这里按 `&dyn BlockView` 自己套，`run` 照样恰好跑一次。
///
/// Run `run` on entity `uid`'s own layer ([`ParallelBlockView`]): `blocks`
/// is first asked to wrap its own concrete type
/// ([`BlockView::with_parallel_entity_view`]), saving a virtual call per
/// block read; when it does not (the default) or never calls back, the
/// `&dyn BlockView` is wrapped here and `run` still runs exactly once.
fn with_entity_blocks<R>(
    blocks: &dyn BlockView,
    uid: EntityUid,
    run: impl FnOnce(&dyn BlockView) -> R,
) -> R {
    let mut run = Some(run);
    let mut out = None;
    blocks.with_parallel_entity_view(uid, &mut |view| {
        if let Some(run) = run.take() {
            out = Some(run(view));
        }
    });
    match (out, run) {
        (Some(out), _) => out,
        (None, Some(run)) => run(&ParallelBlockView::new(blocks, uid)),
        (None, None) => unreachable!("回调拿走了 run 就一定交回了结果"),
    }
}

impl Shared<'_> {
    /// uid 是升序的，二分查找行号；查到后直接引用表里的那一行。
    fn public_of(&self, uid: EntityUid) -> Option<&EntityPublic> {
        let index = self.uids.binary_search(&uid).ok()?;
        Some(&self.entities.row_at(self.rows[index])?.public)
    }

    /// 只访问范围覆盖到的那几个格子，不再遍历整张索引。`exclude` 是当前正在算的实体：
    /// 官方 `getEntities(this, ...)` 不返回自己，快照里还留着自己那一行是并行模型的
    /// 实现细节，不是可以让别的实体看到的东西。
    fn for_each_in(
        &self,
        area: Aabb,
        exclude: EntityUid,
        limit: usize,
        types: Option<&[i32]>,
        visit: &mut dyn FnMut(&EntityPublic) -> bool,
    ) {
        let (first, last) = section_range(&area);
        if first.0 > last.0 || first.1 > last.1 || first.2 > last.2 {
            return;
        }
        with_query_scratch(|scratch| {
            // 只按表里记着的碰撞箱、uid 和类型筛，不碰那一大行；行在不在到访问时再看
            // （见 `EntityStore::visit_matching_in`）。
            // Filter on the table's recorded box, uid and type alone without touching the
            // large row; presence is checked when visiting (see
            // `EntityStore::visit_matching_in`).
            let mut consider = |row: usize, key| {
                let recorded = self.entities.row_box(row);
                if recorded.uid != exclude
                    && recorded.passes(area, types)
                    && self.entities.first_hit(recorded, first, key)
                {
                    scratch.found.push((recorded.uid, row));
                }
            };
            if first == last {
                if let Some(rows) = self.entities.grid_section(first) {
                    for &row in rows {
                        consider(row, first);
                    }
                }
            } else {
                for x in first.0..=last.0 {
                    for y in first.1..=last.1 {
                        for z in first.2..=last.2 {
                            if let Some(rows) = self.entities.grid_section((x, y, z)) {
                                for &row in rows {
                                    consider(row, (x, y, z));
                                }
                            }
                        }
                    }
                }
            }
            visit_in_uid_order(&mut scratch.found, limit, |row| {
                self.entities
                    .row_at(row)
                    .is_some_and(|entry| visit(&entry.public))
            });
        });
    }
}

/// 并行模式下给 `(game_time, uid, serial)` 生成确定性的 64 位哈希（SplitMix64 混合），
/// 避免并行驱动的世界随机数永远退化成常量 0，且完全不依赖线程数或其它实体的取数次序。
///
/// Deterministic 64-bit SplitMix64 hash of `(game_time, uid, serial)` for parallel
/// world-random draws: varies per tick, entity and call serial without sharing any
/// mutable state across threads or depending on thread count.
pub(crate) fn parallel_random_bits(game_time: i64, uid: EntityUid, serial: u64) -> u64 {
    const GAMMA: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut z = (game_time as u64)
        .wrapping_mul(GAMMA)
        .wrapping_add((i64::from(uid) as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9))
        .wrapping_add(serial.wrapping_mul(0x94D0_49BB_1331_11EB))
        .wrapping_add(GAMMA);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// 并行算阶段里包在只读方块视图外层的每实体适配器：所有只读查询原样转发给
/// `inner`，唯独四条世界随机入口改为按 `(game_time, uid, serial)` 哈希派生
/// 确定性的 `LegacyRandom`，跨线程数逐位一致；精确驱动不经过这里。
///
/// `V` 是里面那份视图的类型。驱动手里只有 `&dyn BlockView`，所以先请视图按自己的具体类型
/// 套（[`BlockView::with_parallel_entity_view`]，[`SourceView`](super::view::SourceView)
/// 就这么做）：`V` 是具体类型时转发是静态调用，读方块从实体逻辑到区块只经过一次虚调用；
/// 视图不套时驱动用 `V = dyn BlockView` 自己套，答案一样，只是多一次虚调用。
///
/// Per-entity `BlockView` wrapper used during the parallel compute phase: forwards
/// every read-only query to `inner`, while deriving the four level-random methods
/// deterministically from `(game_time, uid, serial)` so results are bit-identical
/// across thread counts. The precise driver does not use this wrapper.
///
/// `V` is the inner view's type. The driver only holds a `&dyn BlockView`,
/// so it first asks the view to wrap its own concrete type
/// ([`BlockView::with_parallel_entity_view`], as `SourceView` does): with a
/// concrete `V` forwarding is static and a block read costs one virtual call
/// from entity logic to the chunk; otherwise the driver wraps with
/// `V = dyn BlockView`, answering the same with one more virtual call.
pub(crate) struct ParallelBlockView<'a, V: ?Sized> {
    inner: &'a V,
    game_time: i64,
    uid: EntityUid,
    serial: Cell<u64>,
}

impl<'a, V: BlockView + ?Sized> ParallelBlockView<'a, V> {
    pub(crate) fn new(inner: &'a V, uid: EntityUid) -> Self {
        Self {
            inner,
            game_time: inner.game_time(),
            uid,
            serial: Cell::new(0),
        }
    }

    fn next_random(&self) -> LegacyRandom {
        let serial = self.serial.get();
        self.serial.set(serial.wrapping_add(1));
        LegacyRandom::new(parallel_random_bits(self.game_time, self.uid, serial) as i64)
    }
}

impl<V: BlockView + ?Sized> BlockView for ParallelBlockView<'_, V> {
    fn debug_intersections(&self) -> bool {
        self.inner.debug_intersections()
    }

    fn debug_paths(&self) -> bool {
        self.inner.debug_paths()
    }

    fn block_state(&self, pos: BlockPos) -> BlockState {
        self.inner.block_state(pos)
    }

    fn with_block_reader(&self, run: &mut dyn FnMut(crate::level::BlockReader<'_>)) {
        self.inner.with_block_reader(run);
    }

    /// 这个适配器本身就架在一批任务的视图上，不再往下要一份：`inner` 给的视图没有
    /// 按实体派生的世界随机数，答案会和 `self` 不一样。不调 `run`，调用方就用 `self`。
    ///
    /// This adapter already sits on a batch's view and does not ask for
    /// another: a view from `inner` lacks the per-entity level random and
    /// would not answer like `self`. Not calling `run` makes callers use `self`.
    fn with_batch_view(&self, _run: &mut dyn FnMut(&dyn BlockView)) {}

    /// 自己就是每实体那一层，不再套一层（套了会按别的序号重新派生随机数）。
    ///
    /// Already the per-entity layer; wrapping again would restart the random
    /// serial.
    fn with_parallel_entity_view(&self, _uid: EntityUid, _run: &mut dyn FnMut(&dyn BlockView)) {}

    fn best_own_or_neighbour_signal(&self, pos: BlockPos) -> i32 {
        self.inner.best_own_or_neighbour_signal(pos)
    }

    fn block_change_stamp(&self) -> u64 {
        self.inner.block_change_stamp()
    }

    fn section_is_safe_path_neighbor(
        &self,
        section_x: i32,
        section_y: i32,
        section_z: i32,
    ) -> bool {
        self.inner
            .section_is_safe_path_neighbor(section_x, section_y, section_z)
    }

    fn moving_piston_shape(&self, pos: BlockPos) -> Option<Vec<Aabb>> {
        self.inner.moving_piston_shape(pos)
    }

    fn shulker_box_shape(&self, pos: BlockPos) -> Option<Aabb> {
        self.inner.shulker_box_shape(pos)
    }

    fn fluid_state(&self, pos: BlockPos) -> FluidState {
        self.inner.fluid_state(pos)
    }

    fn block_collisions(
        &self,
        box_: Aabb,
        context: CollisionContext,
    ) -> Vec<(BlockPos, Vec<Aabb>)> {
        self.inner.block_collisions(box_, context)
    }

    fn append_block_colliders(&self, bounds: Aabb, context: CollisionContext, out: &mut Vec<Aabb>) {
        self.inner.append_block_colliders(bounds, context, out);
    }

    fn find_supporting_block(
        &self,
        position: Vec3,
        box_: Aabb,
        context: CollisionContext,
    ) -> Option<BlockPos> {
        self.inner.find_supporting_block(position, box_, context)
    }

    fn clip_fall_damage_resetting(&self, from: Vec3, to: Vec3) -> bool {
        self.inner.clip_fall_damage_resetting(from, to)
    }

    fn clip_collider_source_water(
        &self,
        from: Vec3,
        to: Vec3,
        context: CollisionContext,
    ) -> Option<BlockHit> {
        self.inner.clip_collider_source_water(from, to, context)
    }

    fn clip_collider(&self, from: Vec3, to: Vec3, context: CollisionContext) -> Option<BlockHit> {
        self.inner.clip_collider(from, to, context)
    }

    fn clip_visual(&self, from: Vec3, to: Vec3) -> Option<BlockHit> {
        self.inner.clip_visual(from, to)
    }

    fn is_face_sturdy(&self, pos: BlockPos, face: Direction, support: SupportType) -> bool {
        self.inner.is_face_sturdy(pos, face, support)
    }

    fn has_chunk(&self, chunk: ChunkPos) -> bool {
        self.inner.has_chunk(chunk)
    }

    fn is_loaded(&self, pos: BlockPos) -> bool {
        self.inner.is_loaded(pos)
    }

    fn is_in_world_bounds(&self, pos: BlockPos) -> bool {
        self.inner.is_in_world_bounds(pos)
    }

    fn min_y(&self) -> i32 {
        self.inner.min_y()
    }

    fn max_y(&self) -> i32 {
        self.inner.max_y()
    }

    fn brightness(&self, layer: LightLayer, pos: BlockPos) -> i32 {
        self.inner.brightness(layer, pos)
    }

    fn block_game_rules(&self) -> BlockGameRules {
        self.inner.block_game_rules()
    }

    fn fluid_height(&self, fluid: FluidState, pos: BlockPos) -> f32 {
        self.inner.fluid_height(fluid, pos)
    }

    fn world_border(&self) -> WorldBorder {
        self.inner.world_border()
    }

    fn read_states(&self, min: BlockPos, max: BlockPos, out: &mut Vec<BlockState>) {
        self.inner.read_states(min, max, out)
    }

    fn any_hopper_in(&self, min: BlockPos, max: BlockPos) -> bool {
        self.inner.any_hopper_in(min, max)
    }

    fn chunk_ticks_entities(&self, chunk: ChunkPos) -> bool {
        self.inner.chunk_ticks_entities(chunk)
    }

    fn chunk_has_entity_ticking_status(&self, chunk: ChunkPos) -> bool {
        self.inner.chunk_has_entity_ticking_status(chunk)
    }

    fn beehive_full(&self, pos: BlockPos) -> bool {
        self.inner.beehive_full(pos)
    }

    fn has_block_entity(&self, pos: BlockPos) -> bool {
        self.inner.has_block_entity(pos)
    }

    fn creaking_protector(&self, pos: BlockPos) -> Option<[i32; 4]> {
        self.inner.creaking_protector(pos)
    }

    fn beehives_near(&self, center: BlockPos, radius: i32) -> Vec<BlockPos> {
        self.inner.beehives_near(center, radius)
    }

    fn container_open_count(&self, pos: BlockPos) -> i32 {
        self.inner.container_open_count(pos)
    }

    fn container_locked(&self, pos: BlockPos) -> bool {
        self.inner.container_locked(pos)
    }

    fn container_slots(&self, pos: BlockPos) -> Vec<mc_bamboo_protocol::item::ItemStack> {
        self.inner.container_slots(pos)
    }

    fn chest_positions_in(
        &self,
        center: BlockPos,
        horizontal: i32,
        vertical: i32,
    ) -> Vec<BlockPos> {
        self.inner.chest_positions_in(center, horizontal, vertical)
    }

    fn bees_stay_in_hive(&self, pos: BlockPos) -> bool {
        self.inner.bees_stay_in_hive(pos)
    }

    fn game_time(&self) -> i64 {
        self.game_time
    }

    fn player_on_climbable(&self, player: &PlayerView) -> bool {
        self.inner.player_on_climbable(player)
    }

    fn for_each_player(&self, visit: &mut dyn FnMut(&PlayerView)) {
        self.inner.for_each_player(visit)
    }

    fn player_by_uid(&self, uid: EntityUid) -> Option<PlayerView> {
        self.inner.player_by_uid(uid)
    }

    fn player_visibility_equipment(
        &self,
        uid: EntityUid,
    ) -> [Option<&mc_bamboo_protocol::item::ItemStack>; 8] {
        self.inner.player_visibility_equipment(uid)
    }

    fn player_sleep(&self, uid: EntityUid) -> super::ctx::PlayerSleep {
        self.inner.player_sleep(uid)
    }

    fn entity_team(&self, uuid: &[u8; 16]) -> Option<u32> {
        self.inner.entity_team(uuid)
    }

    fn team_collision_rule(&self, index: u32) -> i32 {
        self.inner.team_collision_rule(index)
    }

    fn team_collisions_restricted(&self) -> bool {
        self.inner.team_collisions_restricted()
    }

    fn players_can_harm(&self, attacker: Option<u32>, target: Option<u32>) -> bool {
        self.inner.players_can_harm(attacker, target)
    }

    fn teams_allow_damage(&self, attacker: Option<u32>, target: Option<u32>) -> bool {
        self.inner.teams_allow_damage(attacker, target)
    }

    fn sky_darken(&self) -> i32 {
        self.inner.sky_darken()
    }

    fn villager_activity(&self) -> crate::entity::mob::brain::Activity {
        self.inner.villager_activity()
    }

    fn baby_villager_activity(&self) -> crate::entity::mob::brain::Activity {
        self.inner.baby_villager_activity()
    }

    fn difficulty(&self) -> i32 {
        self.inner.difficulty()
    }

    fn sea_level(&self) -> i32 {
        self.inner.sea_level()
    }

    fn timelines(&self) -> crate::sky::Timelines {
        self.inner.timelines()
    }

    fn dimension(&self) -> &'static mc_bamboo_data::dimension::DimensionFacts {
        self.inner.dimension()
    }

    fn can_see_sky(&self, pos: BlockPos) -> bool {
        self.inner.can_see_sky(pos)
    }

    fn motion_blocking_y(&self, pos: BlockPos) -> i32 {
        self.inner.motion_blocking_y(pos)
    }

    fn max_local_raw_brightness(&self, pos: BlockPos, darken: i32) -> i32 {
        self.inner.max_local_raw_brightness(pos, darken)
    }

    fn is_raining(&self) -> bool {
        self.inner.is_raining()
    }

    fn is_raining_at(&self, pos: BlockPos) -> bool {
        self.inner.is_raining_at(pos)
    }

    fn raid_at(&self, pos: BlockPos) -> Option<crate::entity::raid::RaidView> {
        self.inner.raid_at(pos)
    }

    fn locates_structures(&self) -> bool {
        self.inner.locates_structures()
    }

    fn dragon_fight(&self) -> Option<crate::entity::mob::ender_dragon::FightView> {
        self.inner.dragon_fight()
    }

    fn motion_blocking_no_leaves_y(&self, pos: BlockPos) -> i32 {
        self.inner.motion_blocking_no_leaves_y(pos)
    }

    fn precipitates_at(&self, pos: BlockPos) -> bool {
        self.inner.precipitates_at(pos)
    }

    fn is_thundering(&self) -> bool {
        self.inner.is_thundering()
    }

    fn cloud_height(&self) -> f32 {
        self.inner.cloud_height()
    }

    fn is_in_clouds(&self, y: f64, height: f32) -> bool {
        self.inner.is_in_clouds(y, height)
    }

    fn snow_golem_melts(&self, pos: BlockPos) -> bool {
        self.inner.snow_golem_melts(pos)
    }

    fn snow_layer_can_survive(&self, pos: BlockPos) -> bool {
        self.inner.snow_layer_can_survive(pos)
    }

    fn is_bright_outside(&self) -> bool {
        self.inner.is_bright_outside()
    }

    fn monsters_burn(&self) -> bool {
        self.inner.monsters_burn()
    }

    fn poi_type_at(&self, pos: BlockPos) -> Option<u8> {
        self.inner.poi_type_at(pos)
    }

    fn poi_count_in_range(&self, center: BlockPos, radius: i32, kind: u8, occupancy: u8) -> usize {
        self.inner
            .poi_count_in_range(center, radius, kind, occupancy)
    }

    fn poi_find_closest(
        &self,
        center: BlockPos,
        radius: i32,
        kind: u8,
        occupancy: u8,
        position_filter: &dyn Fn(BlockPos) -> bool,
    ) -> Option<BlockPos> {
        self.inner
            .poi_find_closest(center, radius, kind, occupancy, position_filter)
    }

    fn poi_in_range(
        &self,
        center: BlockPos,
        radius: i32,
        type_mask: u32,
        occupancy: u8,
    ) -> Vec<(u8, BlockPos)> {
        self.inner
            .poi_in_range(center, radius, type_mask, occupancy)
    }

    fn poi_sections_to_village(&self, pos: BlockPos) -> i32 {
        self.inner.poi_sections_to_village(pos)
    }

    fn poi_is_close_to_village(&self, pos: BlockPos, sections: i32) -> bool {
        self.inner.poi_is_close_to_village(pos, sections)
    }

    fn clock_ticks(&self) -> i64 {
        self.inner.clock_ticks()
    }

    fn effective_difficulty(&self, pos: BlockPos) -> f32 {
        self.inner.effective_difficulty(pos)
    }

    fn level_random_float(&self) -> f32 {
        self.next_random().next_float()
    }

    fn compost_layers(
        &self,
        attempt: crate::level::CompostAttempt<'_>,
        _random: Option<&dyn Fn() -> crate::LegacyRandom>,
    ) -> Option<i32> {
        self.inner
            .compost_layers(attempt, Some(&|| self.next_random()))
    }

    fn level_random_int(&self, bound: i32) -> i32 {
        self.next_random().next_int(bound)
    }

    fn level_random_boolean(&self) -> bool {
        self.next_random().next_boolean()
    }

    fn level_random_double(&self) -> f64 {
        self.next_random().next_double()
    }

    fn hurt_mob_equipment(
        &self,
        stack: &mut mc_bamboo_protocol::item::ItemStack,
        amount: i32,
    ) -> bool {
        let random = self.next_random();
        crate::durability::hurt_equipment(stack, amount, &random)
    }
}

/// 并行阶段的一个任务：只读公开快照、只写自己的公开和私有行、命令进自己的缓冲。
struct ParallelCtx<'a> {
    uid: EntityUid,
    shared: &'a Shared<'a>,
    /// 这个实体的 [`ParallelBlockView`]（由 [`with_entity_blocks`] 套好）。
    blocks: &'a dyn BlockView,
    commands: &'a mut CommandBuffer,
    plan: ThrottlePlan,
}

impl EntityCtx for ParallelCtx<'_> {
    fn uid(&self) -> EntityUid {
        self.uid
    }

    fn throttle_plan(&self) -> ThrottlePlan {
        self.plan
    }

    fn blocks(&self) -> &dyn BlockView {
        self.blocks
    }

    fn other(&self, uid: EntityUid) -> Option<EntityPublic> {
        // 精确驱动把当前实体从表里拿走了，`other(自己)` 本来就是 `None`。
        (uid != self.uid)
            .then(|| self.shared.public_of(uid).cloned())
            .flatten()
    }

    fn with_other(&self, uid: EntityUid, visit: &mut dyn FnMut(&EntityPublic)) -> bool {
        if uid == self.uid {
            return false;
        }
        match self.shared.public_of(uid) {
            Some(public) => {
                visit(public);
                true
            }
            None => false,
        }
    }

    fn registered_uid(&self, uuid: &[u8; 16]) -> Option<EntityUid> {
        self.shared.entities.registered_uid(uuid)
    }

    fn job_site_stamp(&self) -> Option<u64> {
        Some(self.shared.entities.job_site_stamp())
    }

    fn entity_uids(&self) -> Vec<EntityUid> {
        self.shared
            .uids
            .iter()
            .copied()
            .filter(|&uid| uid != self.uid)
            .collect()
    }

    fn for_each_other_in(&self, area: Aabb, visit: &mut dyn FnMut(&EntityPublic)) {
        self.shared
            .for_each_in(area, self.uid, usize::MAX, None, &mut |public| {
                visit(public);
                true
            });
    }

    fn for_each_other_of_types_in(
        &self,
        area: Aabb,
        types: &[i32],
        visit: &mut dyn FnMut(&EntityPublic),
    ) {
        self.shared
            .for_each_in(area, self.uid, usize::MAX, Some(types), &mut |public| {
                visit(public);
                true
            });
    }

    fn pushable_others(
        &self,
        area: Aabb,
        limit: usize,
        visit: &mut dyn FnMut(&EntityPublic) -> bool,
    ) {
        self.shared.for_each_in(area, self.uid, limit, None, visit);
    }

    fn for_each_other_uid_in(&self, area: Aabb, visit: &mut dyn FnMut(EntityUid)) {
        self.shared
            .for_each_in(area, self.uid, usize::MAX, None, &mut |public| {
                visit(public.uid);
                true
            });
    }

    fn any_hard_colliders(&self) -> bool {
        self.shared.entities.has_hard_colliders()
    }

    fn emit(&mut self, command: Command, _me: &mut Entity) {
        self.commands.push(command);
    }

    fn enter_end_gateway(&mut self, pos: BlockPos, delay: crate::portal_travel::DelayKind) -> bool {
        self.commands.push(Command::EnterEndGateway { pos, delay });
        false
    }
}

/// 算：只读方块、可写实体表。不需要 `World`。
///
/// 公开数据和空间索引只读表里的那一份，各行的私有状态移进任务再移回，不克隆
/// （`ItemStack` 在 `KindPublic` 里，`public` 仍然必须克隆一次给 tick 拼完整实体）。
pub fn compute(
    blocks: &(dyn BlockView + Sync),
    entities: &mut EntityStore,
    executor: &dyn Executor,
) -> Computed {
    compute_timed::<false>(blocks, entities, executor, executor).0
}

/// 按批次同步裁决，返回试算候选行数和实际重跑行数。
/// Order entity callbacks and return counts of melee candidates and confirmed replays.
pub fn compute_with_decisions(
    blocks: &(dyn BlockView + Sync),
    entities: &mut EntityStore,
    pool: &WorkerPool,
) -> (Computed, usize, usize) {
    let mut hooks = entities.hooks.clone();
    hooks.mask &= super::hooks::ORDERED_COMPUTE;
    let ordered = ordered::Decisions {
        pool,
        hooks: &hooks,
    };
    let (computed, _, candidates, replays) =
        hooks.scope(|| compute_timed::<true>(blocks, entities, pool, &ordered));
    (computed, candidates, replays)
}

/// 算阶段工作窃取的小块大小（32–64 个实体）。
///
/// Compute-phase work-stealing chunk size (32–64 entities per task).
fn compute_chunk_size(count: usize, parallelism: usize) -> usize {
    let parts = parallelism.max(1);
    if count <= parts * 32 {
        count.div_ceil(parts).max(1)
    } else if count >= 1024 {
        48
    } else {
        32
    }
}

// 固定场景下，掉落物约 0.8 微秒，稳定运行的生物约 3 微秒。不到约
// 40 微秒的活在本线程做。首刻可能有昂贵的 AI 初始化，未知类型也保留并行资格。
// In fixed scenes an item costs about 0.8 us and a settled mob about 3 us.
// Keep roughly 40 us of work local. First ticks can initialize expensive AI,
// and unmeasured kinds also stay eligible for parallel execution.
fn light_entity_batch(states: &[Option<EntityState>], plans: &[ThrottlePlan]) -> bool {
    const BUDGET: usize = 48;
    if states.len() > BUDGET {
        return false;
    }
    let mut work = 0;
    for (index, state) in states.iter().enumerate() {
        let Some(state) = state else { return false };
        work += match state.kind {
            KindState::Item(_) => 1,
            KindState::Mob(_) if plans.get(index).is_some_and(|plan| plan.tier.is_sleep()) => 1,
            KindState::Mob(_) if !state.first_tick => 4,
            _ => return false,
        };
        if work > BUDGET {
            return false;
        }
    }
    true
}

fn compute_timed<const ORDERED: bool>(
    blocks: &(dyn BlockView + Sync),
    entities: &mut EntityStore,
    executor: &dyn Executor,
    batches: &dyn Executor,
) -> (Computed, Duration, usize, usize) {
    let mut times = PhaseTimes::default();
    // 一刻开头清空寻路去重集合（测试构建的压测探针；正式构建是空操作）。
    #[cfg(test)]
    crate::entity::mob::timing::new_tick!();
    let clone_start = Instant::now();
    // 降频开着时按 uid 升序算好这一刻的计划；和精确驱动共用 `plans_for_tick`。
    // 算阶段只能读快照，所以这一步在取出私有状态之前改实体表。
    let rules = blocks.block_game_rules();
    let config = throttle::Config::of(&rules);
    let mut players = Vec::new();
    let plans = if config.enabled() {
        blocks.for_each_player(&mut |player| players.push(*player));
        throttle::plans_for_tick(entities, blocks.game_time(), config, &players)
    } else {
        Vec::new()
    };
    // 独立寻路阶段：上一刻算好的结果先挂回实体表里的导航，算阶段 tick 时统一处理。
    entities.begin_path_tick();
    let lone_player = (players.len() == 1).then(|| &players[0]);
    let mut replay = ordered::Replays::default();
    let (uids, rows) = entities.tick_rows();
    if ORDERED {
        let snapshot = Shared {
            replayed: Default::default(),
            melee_replays: &[],
            lone_player,
            uids: &uids,
            rows: &rows,
            entities,
        };
        replay = ordered::predict(blocks, &snapshot, &plans);
    }
    let replays = replay.uids.as_slice();
    // 按名单一次取出。骑乘树按行号拿走状态，普通任务直接借不相交的切片。
    // Gather once in tick order. Riding trees take indexed slots and independent
    // jobs borrow disjoint slices of the same buffer.
    let mut state_slots: Vec<_> = rows.iter().map(|&row| entities.take_state(row)).collect();
    times.clone = clone_start.elapsed();

    let shared = Shared {
        replayed: std::sync::atomic::AtomicBool::new(false),
        lone_player,
        melee_replays: replays,
        uids: &uids,
        rows: &rows,
        entities,
    };
    let count = uids.len();
    let compute_start = Instant::now();
    let chunk_target = compute_chunk_size(count, executor.parallelism());
    let mut results: Vec<RowResult> = (0..count).map(|_| RowResult::default()).collect();

    if count > 0 {
        // 只换执行线程，分块、批视图和后面的独立寻路阶段不变。
        // Only change who runs the jobs. Keep partitions, batch views and the
        // subsequent pathfinding phase unchanged.
        let batches: &dyn Executor =
            if count > chunk_target && light_entity_batch(&state_slots, &plans) {
                &InlineExecutor
            } else {
                batches
            };
        if let Some(groups) = riding::riding_groups(&uids, &rows, entities) {
            // 存在骑乘树：按树分组拼成约 32–48 个实体的小块，一棵树不拆开。
            let mut tree_batches: Vec<Vec<Vec<TreeRow>>> = Vec::new();
            let mut current_batch: Vec<Vec<TreeRow>> = Vec::new();
            let mut current_entities = 0usize;
            for tree in groups {
                let tree_len = tree.len();
                if !current_batch.is_empty() && current_entities + tree_len > chunk_target {
                    tree_batches.push(std::mem::take(&mut current_batch));
                    current_entities = 0;
                }
                current_batch.push(build_tree_rows(
                    &tree,
                    &uids,
                    &rows,
                    entities,
                    &mut state_slots,
                    &plans,
                ));
                current_entities += tree_len;
            }
            if !current_batch.is_empty() {
                tree_batches.push(current_batch);
            }
            let mut batch_outputs: Vec<Vec<(usize, RowResult)>> =
                (0..tree_batches.len()).map(|_| Vec::new()).collect();
            let shared_ref: &Shared<'_> = &shared;
            let jobs: Vec<Box<dyn FnOnce() + Send + '_>> = tree_batches
                .into_iter()
                .zip(batch_outputs.iter_mut())
                .map(|(mut batch, out)| {
                    Box::new(move || {
                        with_batch_blocks(blocks, |blocks| {
                            for tree in &mut batch {
                                run_tree::<ORDERED>(tree, shared_ref, blocks);
                            }
                        });
                        out.reserve(batch.iter().map(Vec::len).sum());
                        for tree in batch {
                            for row in tree {
                                out.push((row.index, row.result));
                            }
                        }
                        #[cfg(test)]
                        crate::entity::mob::timing::imp::flush_counters();
                    }) as Box<dyn FnOnce() + Send + '_>
                })
                .collect();
            batches.run(jobs);
            for mut done in batch_outputs {
                for (index, result) in done.drain(..) {
                    results[index] = result;
                }
            }
        } else {
            let shared_ref: &Shared<'_> = &shared;
            let plans_ref: &[ThrottlePlan] = &plans;
            let mut jobs: Vec<Box<dyn FnOnce() + Send + '_>> =
                Vec::with_capacity(count.div_ceil(chunk_target));
            for (batch, (states, result_chunk)) in state_slots
                .chunks_mut(chunk_target)
                .zip(results.chunks_mut(chunk_target))
                .enumerate()
            {
                let base = batch * chunk_target;
                jobs.push(Box::new(move || {
                    with_batch_blocks(blocks, |blocks| {
                        for (offset, (state, result)) in
                            states.iter_mut().zip(result_chunk).enumerate()
                        {
                            run_single_entity::<ORDERED>(
                                base + offset,
                                state.take().expect("indexed row is live"),
                                plans_ref
                                    .get(base + offset)
                                    .copied()
                                    .unwrap_or(ThrottlePlan::FULL),
                                shared_ref,
                                blocks,
                                result,
                            );
                        }
                    });
                    #[cfg(test)]
                    crate::entity::mob::timing::imp::flush_counters();
                }));
            }
            batches.run(jobs);
        }
    }
    #[cfg(test)]
    crate::entity::mob::timing::imp::flush_counters();
    times.compute = compute_start.elapsed();

    // 重跑可能产生不同的寻路请求；整批用最终的请求排一次优先级和节点预算。
    // A replay can request a different path. Rank the final requests under one node budget.
    let path_config = crate::entity::mob::pathfinding::Config::of(&rules);
    let deferred_paths =
        path_config.enabled && shared.replayed.load(std::sync::atomic::Ordering::Relaxed);
    if path_config.enabled && !deferred_paths {
        run_pathfinding_phase(blocks, entities, &mut results, path_config, executor);
    }

    (
        Computed {
            uids,
            rows,
            results,
            deferred_paths,
            times,
        },
        clone_start.elapsed(),
        replay.candidates,
        replays.len(),
    )
}

/// 无骑乘关系单实体的算阶段执行：直接按只读公开引用 + 移入的私有状态拼出 `Entity`，
/// 省掉 `TreeRow` 包装与 `MobPublic` 克隆。
fn run_single_entity<const ORDERED: bool>(
    index: usize,
    state: EntityState,
    plan: ThrottlePlan,
    shared: &Shared<'_>,
    blocks: &dyn BlockView,
    result: &mut RowResult,
) {
    let public = &shared
        .entities
        .row_at(shared.rows[index])
        .expect("indexed row is live")
        .public;
    let me = Entity::from_public_ref_and_state(public, state);
    tick_root::<ORDERED>(me, shared.uids[index], plan, shared, blocks, result);
}

/// 根实体的一刻（[`run_single_entity`] 的主体）：也给在载具那棵树里自己下车、`forEach`
/// 还没走到的乘客补第二刻用。
///
/// One tick of a root entity (the body of [`run_single_entity`]); also the second tick of a
/// passenger that got off within its vehicle's tree before `forEach` reached it.
fn tick_root<const ORDERED: bool>(
    mut me: Entity,
    uid: EntityUid,
    plan: ThrottlePlan,
    shared: &Shared<'_>,
    blocks: &dyn BlockView,
    result: &mut RowResult,
) {
    let chunk = ChunkPos::containing(me.position.x, me.position.z);
    // 名单在刻初拍下，已经离场却还没离表的行也在里面。官方 `ServerLevel.tick` 交给
    // `entityTickList.forEach` 的回调第一句就是 `if (entity.isRemoved()) return;`：
    // 不再 tick，落地时按 `removed` 离表。和冻结区块的实体共用一条提前返回的路，
    // 常用路径不多一处整行搬动。
    // The list is taken at tick start and may hold a row that is already removed
    // but not yet out of the table. Vanilla's `entityTickList.forEach` callback
    // starts with `if (entity.isRemoved()) return;`: no tick, and commit drops it.
    // It shares the early return of a frozen chunk's entity, so the common path
    // gains no extra move of the whole row.
    if me.removed || !blocks.chunk_ticks_entities(chunk) {
        if !me.removed && blocks.chunk_has_entity_ticking_status(chunk) {
            with_entity_blocks(blocks, uid, |blocks| {
                let mut ctx = ParallelCtx {
                    uid,
                    shared,
                    blocks,
                    commands: &mut result.commands,
                    plan,
                };
                crate::entity::mob::living::check_despawn_entity(&mut me, &mut ctx);
            });
        }
        result.removed = me.removed;
        result.entity = Some(me);
        return;
    }
    let candidate = !ORDERED && player_melee_candidate(&me, blocks, plan, shared.lone_player);
    with_entity_blocks(blocks, uid, |parallel_blocks| {
        let mut ctx = ParallelCtx {
            uid,
            shared,
            blocks: parallel_blocks,
            commands: &mut result.commands,
            plan,
        };
        use super::EntityKind;
        // 穿透箭的首段和后续重查共用落地时的实体表，避免同一条射线上混用两刻的位置。
        // Use the same committed positions for the first and subsequent piercing segments.
        let piercing = matches!(&me.kind, EntityKind::Arrow(a) if a.pierce > 0 && !a.in_ground);
        // 珍珠可能改变随后投射物的命中目标，提交时再读玩家表。
        // A pearl can change a later shot's target. Read players at commit time in that case.
        let after_pearl = matches!(
            me.kind,
            EntityKind::Arrow(_)
                | EntityKind::Egg(_)
                | EntityKind::SplashPotion(_)
                | EntityKind::WindCharge(_)
                | EntityKind::SmallFireball(_)
                | EntityKind::LargeFireball(_)
                | EntityKind::WitherSkull(_)
                | EntityKind::DragonFireball(_)
                | EntityKind::ShulkerBullet(_)
                | EntityKind::LlamaSpit(_)
                | EntityKind::FishingHook(_)
                | EntityKind::FireworkRocket(_)
        ) && shared
            .entities
            .uids_of_type(mc_bamboo_data::registries::entity_type::ENDER_PEARL)
            .next()
            .is_some();
        if piercing || after_pearl {
            ctx.commands.push(Command::ProjectileTick(plan));
        } else if ORDERED && shared.melee_replays.binary_search(&uid).is_ok() {
            queue_player_melee(&mut ctx);
        } else if candidate {
            tick_player_melee_candidate(&mut me, &mut ctx);
        } else {
            me.tick(&mut ctx);
        }
    });
    result.removed = me.removed;
    result.entity = Some(me);
}

// 只让已接近玩家的候选者在栈上保留第二行。
// Keep the second row off the regular worker tick's stack.
#[inline(never)]
fn tick_player_melee_candidate(me: &mut Entity, ctx: &mut ParallelCtx) {
    let mut predicted = me.clone();
    predicted.tick(ctx);
    if ctx.commands.commands.iter().any(player_melee) {
        ctx.commands.commands.clear();
        queue_player_melee(ctx);
    } else {
        *me = predicted;
    }
}

fn queue_player_melee(ctx: &mut ParallelCtx) {
    ctx.commands.push(Command::PlayerMeleeTick(ctx.plan));
    ctx.shared
        .replayed
        .store(true, std::sync::atomic::Ordering::Relaxed);
}

fn melee_target(mob: &super::mob::Mob) -> Option<EntityUid> {
    use super::mob::brain::memory::MemoryType;
    mob.target.or_else(|| {
        mob.brain
            .as_deref()?
            .memories
            .entity(MemoryType::AttackTarget)
    })
}

fn player_melee_candidate(
    me: &Entity,
    blocks: &dyn BlockView,
    plan: ThrottlePlan,
    lone_player: Option<&PlayerView>,
) -> bool {
    use super::mob::{brain::memory::MemoryType, goals::Goal};
    let Some(mob) = me.kind.mob() else {
        return false;
    };
    if mob.no_ai || !plan.decisions_run || me.vehicle.is_some() || !me.passengers.is_empty() {
        return false;
    }
    let brain = mob.brain.as_deref();
    let target = melee_target(mob);
    let Some(target) = target else { return false };
    let fetched;
    let player = match lone_player {
        Some(player) if player.uid == target => player,
        Some(_) => return false,
        None => {
            let Some(player) = blocks.player_by_uid(target) else {
                return false;
            };
            fetched = player;
            &fetched
        }
    };
    if !player.alive
        || player.creative
        || player.spectator
        || me.position.distance_to_sqr(player.position) > 16.0
    {
        return false;
    }
    if brain.is_some_and(|b| b.memories.has(MemoryType::AttackCoolingDown)) {
        return false;
    }
    if brain.is_some_and(|b| b.memories.entity(MemoryType::AttackTarget).is_some()) {
        return true;
    }
    mob.goals.goals.iter().any(|g| match g.goal {
        Goal::MeleeAttack {
            ticks_until_next_attack,
            ..
        } => {
            let ready = !g.running || ticks_until_next_attack <= 1;
            // 普通近战在移动前检查攻击盒；一格余量涵盖标准攻击距离。
            // Ordinary melee checks its box before travel. One block covers the default reach.
            ready
                && me
                    .bounding_box()
                    .inflated(1.0)
                    .intersects(super::mob::goals::CombatTarget::player(*player, false).hitbox())
        }
        Goal::OcelotAttack { attack_time, .. } => attack_time <= 1,
        _ => false,
    })
}

fn player_melee(command: &Command) -> bool {
    match command {
        Command::MeleeHit(hit) => matches!(hit.victim, super::post_attack::Victim::Player(_)),
        Command::HoglinHit(hit) => hit.player,
        _ => false,
    }
}

fn apply_parallel_command(command: Command, me: &mut Entity, world: &mut World) {
    let players = (matches!(
        command,
        Command::PlayerMeleeTick(_)
            | Command::ProjectileTick(_)
            | Command::ContactPush { .. }
            | Command::ShulkerPush { .. }
    ) || player_melee(&command))
        && world.level_mut().set_parallel_melee_players(true);
    ctx::apply(command, me, world);
    if players {
        world.level_mut().set_parallel_melee_players(false);
    }
}

/// 一份活里的一行：`index` 是它在 uid 升序总名单里的位置，`vehicle_slot` 是它的
/// 载具在这棵树里的位置（根为 `None`），`passenger_index` 是它在载具乘客表里的序号。
///
/// One row of a job: `index` is its position in the uid-ascending list,
/// `vehicle_slot` the position of its vehicle in the same tree (`None` for the
/// root), and `passenger_index` its ordinal in the vehicle's passenger list.
struct TreeRow {
    index: usize,
    state: Option<EntityState>,
    plan: ThrottlePlan,
    vehicle_slot: Option<usize>,
    passenger_index: usize,
    skipped: bool,
    result: RowResult,
}

fn build_tree_rows(
    tree: &[usize],
    uids: &[EntityUid],
    store_rows: &[usize],
    entities: &EntityStore,
    states: &mut [Option<EntityState>],
    plans: &[ThrottlePlan],
) -> Vec<TreeRow> {
    let mut rows = Vec::with_capacity(tree.len());
    for (within, &index) in tree.iter().enumerate() {
        let (vehicle_slot, passenger_index) = if within == 0 {
            (None, 0)
        } else {
            let vehicle = entities
                .row_at(store_rows[index])
                .expect("indexed row is live")
                .public
                .vehicle;
            let slot = tree
                .iter()
                .take(within)
                .position(|&candidate| Some(uids[candidate]) == vehicle);
            let ordinal = slot
                .and_then(|slot| {
                    let list = &entities
                        .row_at(store_rows[tree[slot]])
                        .expect("indexed row is live")
                        .public
                        .passengers;
                    list.iter().position(|&uid| uid == uids[index])
                })
                .unwrap_or(0);
            (slot, ordinal)
        };
        rows.push(TreeRow {
            index,
            state: states[index].take(),
            plan: plans.get(index).copied().unwrap_or(ThrottlePlan::FULL),
            vehicle_slot,
            passenger_index,
            skipped: false,
            result: RowResult::default(),
        });
    }
    rows
}

/// 独立寻路阶段（并行驱动）：从算阶段的实体状态里收请求，去重、排优先级、
/// 按节点预算挑出后分给线程，结果按固定顺序汇总。开关关着时什么都不做。
///
/// The pathfinding phase in the parallel driver: collect requests from the
/// computed states, deduplicate and rank them, split the selected searches across
/// workers, and merge the results in fixed order. A no-op while the switch is off.
fn run_pathfinding_phase(
    blocks: &(dyn BlockView + Sync),
    entities: &mut EntityStore,
    results: &mut [RowResult],
    config: crate::entity::mob::pathfinding::Config,
    executor: &dyn Executor,
) {
    use crate::entity::mob::pathfinding;
    let now = blocks.game_time();
    let mut requests = Vec::new();
    for result in results.iter_mut() {
        let Some(entity) = result.entity.as_mut() else {
            continue;
        };
        let Some(mob) = entity.kind.mob_mut() else {
            continue;
        };
        let Some(request) = mob.navigation.pending_request.take() else {
            continue;
        };
        // 和精确驱动的 `take_path_requests` 一致：按导航 owner 记账。控制载具的骑手
        // 借载具导航，请求属于载具，key 用 `owner_uid`（载具）而不是本结果行的 uid。
        // Match the precise driver's `take_path_requests`: key by navigation owner.
        // A controlling rider borrows the vehicle's navigation, so the request
        // belongs to the vehicle and is keyed by `owner_uid`.
        let uid = request.nav.owner_uid;
        requests.push(pathfinding::Pending::new(
            uid,
            request,
            now,
            mob.target.is_some(),
            mob.target.unwrap_or(-1),
        ));
    }
    requests.sort_by_key(|pending| (pending.uid, pending.local_serial));
    solve_paths(blocks, entities, config, requests, executor);
}

/// 从已经提交的实体行收齐寻路请求，仍交给原先的工作线程池。
/// Collect paths from the committed rows and solve them with the same worker pool.
pub fn finish_replayed_paths(
    blocks: &(dyn BlockView + Sync),
    entities: &mut EntityStore,
    executor: &dyn Executor,
) {
    let requests = entities.take_path_requests(blocks.game_time());
    let config = crate::entity::mob::pathfinding::Config::of(&blocks.block_game_rules());
    solve_paths(blocks, entities, config, requests, executor);
}

fn solve_paths(
    blocks: &(dyn BlockView + Sync),
    entities: &mut EntityStore,
    config: crate::entity::mob::pathfinding::Config,
    requests: Vec<crate::entity::mob::pathfinding::Pending>,
    executor: &dyn Executor,
) {
    let now = blocks.game_time();
    let mut players = Vec::new();
    blocks.for_each_player(&mut |player| players.push(*player));
    let groups = entities
        .pathfinding_mut()
        .begin(now, config, &players, requests);
    let count = groups.len();
    let mut found: Vec<Option<(Option<crate::entity::mob::path::Path>, u64)>> =
        (0..count).map(|_| None).collect();
    if count > 0 {
        let parts = executor.parallelism().max(1).min(count);
        let chunk = count.div_ceil(parts);
        let mut left: &mut [Option<(Option<crate::entity::mob::path::Path>, u64)>] = &mut found;
        let mut start = 0;
        let mut jobs: Vec<Box<dyn FnOnce() + Send + '_>> = Vec::new();
        while start < count {
            let size = chunk.min(count - start);
            let (head, rest) = std::mem::take(&mut left).split_at_mut(size);
            left = rest;
            let selected: Vec<_> = groups[start..start + size]
                .iter()
                .map(|group| group[0].request)
                .collect();
            jobs.push(Box::new(move || {
                with_batch_blocks(blocks, |blocks| {
                    for (slot, request) in head.iter_mut().zip(selected) {
                        *slot = Some(crate::entity::mob::path::find_path_with_nodes(
                            blocks, &request,
                        ));
                    }
                });
            }));
            start += size;
        }
        executor.run(jobs);
    }
    let results: Vec<_> = found
        .into_iter()
        .map(|result| result.unwrap_or((None, 0)))
        .collect();
    entities
        .pathfinding_mut()
        .finish(now, config, groups, results);
}

/// 一棵骑乘树：`tree[0]` 是根，按 `ServerLevel.tickNonPassenger` 先 tick 根，再按
/// 乘客表顺序对实体乘客跑 `commonTick + rideTick + positionRider`。乘客看到的是
/// 本刻开头其它实体的只读快照，但定位用的是刚 tick 完的载具这一刻末的位置。
///
/// One riding tree: the root ticks first, then entity passengers run
/// `commonTick + rideTick + positionRider` in boarding order. Passengers read
/// the tick-start snapshot for other entities but are positioned against their
/// just-ticked vehicle.
fn run_tree<const ORDERED: bool>(
    tree: &mut [TreeRow],
    shared: &Shared<'_>,
    blocks: &dyn BlockView,
) {
    if let [row] = tree
        && let Some(state) = row.state.take()
    {
        run_single_entity::<ORDERED>(row.index, state, row.plan, shared, blocks, &mut row.result);
        return;
    }
    for within in 0..tree.len() {
        let Some(state) = tree[within].state.take() else {
            continue;
        };
        let index = tree[within].index;
        let public = &shared
            .entities
            .row_at(shared.rows[index])
            .expect("indexed row is live")
            .public;
        let mut me = Entity::from_public_ref_and_state(public, state);
        let is_root = within == 0;
        // 根实体看模拟距离，中间任一乘客不在名单上就停掉它下面的整支。
        // The root needs simulation range. An unlisted passenger stops its whole branch.
        let vehicle_slot = tree[within].vehicle_slot;
        let chunk = ChunkPos::containing(me.position.x, me.position.z);
        let simulated = blocks.chunk_ticks_entities(chunk);
        let listed = simulated || blocks.chunk_has_entity_ticking_status(chunk);
        let skip = if is_root {
            !simulated
        } else {
            !listed || vehicle_slot.is_some_and(|slot| tree[slot].skipped)
        };
        if skip || me.removed {
            tree[within].skipped = true;
            if listed && !me.removed {
                let uid = shared.uids[index];
                let plan = tree[within].plan;
                let result = &mut tree[within].result;
                with_entity_blocks(blocks, uid, |blocks| {
                    let mut ctx = ParallelCtx {
                        uid,
                        shared,
                        blocks,
                        commands: &mut result.commands,
                        plan,
                    };
                    crate::entity::mob::living::check_despawn_entity(&mut me, &mut ctx);
                });
            }
            tree[within].result.removed = me.removed;
            tree[within].result.entity = Some(me);
            continue;
        }
        if !is_root {
            // `Entity.rideTick` 先把速度清零，再跑自己的 tick。
            me.delta = mc_bamboo_core::Vec3::default();
        }
        let borrowing = if !is_root
            && let Some(slot) = vehicle_slot
            && let Some(vehicle) = tree[slot].result.entity.as_ref()
        {
            crate::entity::riding::begin_nav_borrow(&mut me, vehicle, blocks)
        } else {
            false
        };
        let uid = shared.uids[index];
        // 这个实体 tick 和之后作为乘客的消失检查用同一层视图：世界随机数的序号接着往下走。
        // The entity's tick and its later passenger despawn check share one
        // layer, so the level-random serial carries on.
        let keep = with_entity_blocks(blocks, uid, |parallel_blocks| {
            {
                let plan = tree[within].plan;
                let result = &mut tree[within].result;
                let mut ctx = ParallelCtx {
                    uid,
                    shared,
                    blocks: parallel_blocks,
                    commands: &mut result.commands,
                    plan,
                };
                me.tick(&mut ctx);
            }
            if borrowing
                && let Some((navigation, mover)) = crate::entity::riding::end_nav_borrow(&mut me)
                && let Some(slot) = vehicle_slot
                && let Some(vehicle) = tree[slot].result.entity.as_mut()
            {
                crate::entity::riding::put_borrowed_nav(vehicle, navigation, mover);
            }
            let vehicle_look = crate::entity::riding::take_vehicle_look(&mut me);
            if let (Some(target_eye), Some(slot)) = (vehicle_look, vehicle_slot)
                && let Some(vehicle) = tree[slot].result.entity.as_mut()
            {
                crate::entity::riding::apply_vehicle_look(vehicle, target_eye);
            }
            if !is_root {
                me.fall_distance = 0.0;
                // 乘客自己的 tick 里已经下来了（瞬移前的 `unRide`）：`rideTick` 末尾的
                // `isPassenger()` 为假，不再定位；和精确驱动一样也不补消失检查。
                // The passenger got off in its own tick (an `unRide` before a teleport):
                // `rideTick`'s trailing `isPassenger()` is false, so it is not positioned;
                // like the precise driver, no despawn check follows either.
                if me.vehicle.is_none() {
                    return true;
                }
                if let Some(vehicle_slot) = vehicle_slot {
                    let Some(vehicle_entity) = tree[vehicle_slot].result.entity.as_ref() else {
                        return false;
                    };
                    let vehicle_public = vehicle_entity.clone().split().public;
                    let passenger_public = me.clone().split().public;
                    let at = crate::entity::riding::rider_position(
                        &vehicle_public,
                        &passenger_public,
                        tree[within].passenger_index,
                        parallel_blocks.game_time(),
                    );
                    me.position = at;
                } else {
                    crate::entity::riding::dismount(&mut me, None);
                }
                if !me.removed {
                    let result = &mut tree[within].result;
                    let mut ctx = ParallelCtx {
                        uid,
                        shared,
                        blocks: parallel_blocks,
                        commands: &mut result.commands,
                        plan: tree[within].plan,
                    };
                    crate::entity::mob::living::check_despawn_entity(&mut me, &mut ctx);
                }
            }
            true
        });
        if !keep {
            continue;
        }
        if !is_root
            && me.vehicle.is_some()
            && let Some(slot) = vehicle_slot
            && let Some(vehicle) = tree[slot].result.entity.as_ref()
        {
            crate::entity::riding::sync_rider_body_rotation(&mut me, vehicle);
        }
        tree[within].result.removed = me.removed;
        tree[within].result.entity = Some(me);
    }
    // 官方 `entityTickList.forEach` 按名单顺序走：uid 排在根后面的乘客这时还没轮到，如果
    // 它在这棵树里已经下来了（瞬移前的 `unRide`），轮到它时不再是乘客，`tickNonPassenger`
    // 让它再作为根跑一刻。很少见，常用路径只多一次比较。
    // Vanilla's `entityTickList.forEach` goes in list order: a passenger listed after the
    // root has not been visited yet, and if it got off within this tree (an `unRide` before
    // a teleport), it is no passenger when visited, so `tickNonPassenger` ticks it again as a
    // root. Rare; the common path only gains a comparison.
    let Some(root_uid) = tree.first().map(|row| shared.uids[row.index]) else {
        return;
    };
    for row in tree.iter_mut().skip(1) {
        let uid = shared.uids[row.index];
        let detached = row
            .result
            .entity
            .as_ref()
            .is_some_and(|me| !me.removed && me.vehicle.is_none());
        // 这一遍没跑的行（冻结的树、不在名单上的支）不会在这一遍里下车。
        // Rows skipped in this pass (a frozen tree, an unlisted branch) cannot
        // have got off in it.
        if row.skipped || !detached || uid < root_uid {
            continue;
        }
        let Some(me) = row.result.entity.take() else {
            continue;
        };
        tick_root::<ORDERED>(me, uid, row.plan, shared, blocks, &mut row.result);
    }
}

/// 按 uid 查稠密下标：uid 范围紧凑时用 O(1) 扁平数组，稀疏时回落到有序切片二分。
///
/// Maps `EntityUid` to dense index: O(1) flat table when uids are compact,
/// binary search fallback when sparse.
enum UidLookup<'a> {
    Flat { base: i64, table: Vec<u32> },
    Sorted(&'a [EntityUid]),
}

impl<'a> UidLookup<'a> {
    fn build(uids: &'a [EntityUid]) -> Self {
        if let (Some(&first), Some(&last)) = (uids.first(), uids.last()) {
            let span = i64::from(last) - i64::from(first);
            let limit = ((uids.len() * 4).max(4096)) as i64;
            if span >= 0 && span <= limit {
                let mut table = vec![u32::MAX; span as usize + 1];
                for (dense, &uid) in uids.iter().enumerate() {
                    table[(i64::from(uid) - i64::from(first)) as usize] = dense as u32;
                }
                return Self::Flat {
                    base: i64::from(first),
                    table,
                };
            }
        }
        Self::Sorted(uids)
    }

    #[inline]
    fn get(&self, uid: EntityUid) -> Option<usize> {
        match self {
            Self::Flat { base, table } => {
                let offset = i64::from(uid) - *base;
                if offset < 0 || offset as usize >= table.len() {
                    return None;
                }
                let index = table[offset as usize];
                (index != u32::MAX).then_some(index as usize)
            }
            Self::Sorted(uids) => uids.binary_search(&uid).ok(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PushKind {
    /// 已离表或睡着的狐狸/村民：推挤直接忽略。
    Skip,
    /// 可被推开的活生物（非潜影贝）或空船。
    Pushable,
    /// 推挤不会改对方，但若 `self_pushable` 仍会把发出者推回。
    NonPushable,
    /// 矿车：`push_minecart` 有额外逻辑，退回串行落地。
    Minecart,
}

#[derive(Clone, Copy)]
struct EntityCommitMeta {
    row: usize,
    position: Vec3,
    kind: Option<PushKind>,
}

impl EntityCommitMeta {
    const ABSENT: Self = Self {
        row: usize::MAX,
        position: Vec3::new(0.0, 0.0, 0.0),
        kind: Some(PushKind::Skip),
    };

    fn of(uid: EntityUid, world: &World) -> Self {
        let store = world.level().entities_table();
        let Some((row, entry)) = store
            .row_of(uid)
            .and_then(|row| store.row_at(row).map(|entry| (row, entry)))
        else {
            return Self::ABSENT;
        };
        let kind = match &entry.state.kind {
            KindState::Minecart(_) => Some(PushKind::Minecart),
            KindState::Mob(mob) if living::is_sleeping_for_push(mob) => Some(PushKind::Skip),
            KindState::Mob(mob)
                if !entry.public.removed
                    && entry.public.passengers.is_empty()
                    && mob.mob_type != crate::entity::mob::MobType::Shulker =>
            {
                None
            }
            KindState::Boat(_) if !entry.public.removed && entry.public.passengers.is_empty() => {
                Some(PushKind::Pushable)
            }
            _ => Some(PushKind::NonPushable),
        };
        Self {
            row,
            position: entry.public.position,
            kind,
        }
    }
}

/// 8 字节紧凑单目标操作：同目标桶内天然按（来源 uid，命令序号）升序。
///
/// Compact 8-byte single-target op; within each target bucket entries are
/// naturally ordered by `(source_uid, command_serial)`.
#[derive(Clone, Copy)]
struct CompactOp {
    /// 高 2 位为种类：0 = Push(self 侧 +dx/+dz)，1 = Push(other 侧 -dx/-dz)，
    /// 2 = Lift，3 = AddDelta/SetDelta（低位 0 = Add，1 = Set）。
    a: u32,
    b: u32,
}

impl CompactOp {
    const TAG_SHIFT: u32 = 30;
    const PAYLOAD_MASK: u32 = (1 << 30) - 1;
    const TAG_PUSH_SELF: u32 = 0;
    const TAG_PUSH_OTHER: u32 = 1;
    const TAG_LIFT: u32 = 2;
    const TAG_DELTA: u32 = 3;

    #[inline]
    fn push_self(other_dense: usize, self_dense: usize) -> Self {
        Self {
            a: (Self::TAG_PUSH_SELF << Self::TAG_SHIFT) | (other_dense as u32),
            b: self_dense as u32,
        }
    }

    #[inline]
    fn push_other(other_dense: usize, self_dense: usize) -> Self {
        Self {
            a: (Self::TAG_PUSH_OTHER << Self::TAG_SHIFT) | (other_dense as u32),
            b: self_dense as u32,
        }
    }

    #[inline]
    fn lift(aux_index: usize) -> Self {
        Self {
            a: Self::TAG_LIFT << Self::TAG_SHIFT,
            b: aux_index as u32,
        }
    }

    #[inline]
    fn add_delta(aux_index: usize) -> Self {
        Self {
            a: Self::TAG_DELTA << Self::TAG_SHIFT,
            b: aux_index as u32,
        }
    }

    #[inline]
    fn set_delta(aux_index: usize) -> Self {
        Self {
            a: (Self::TAG_DELTA << Self::TAG_SHIFT) | 1,
            b: aux_index as u32,
        }
    }
}

/// 按目标分桶的纯单实体命令批：批内只读位置与初始速度，按目标桶并行算出最终速度
/// 与同步标志后再写回实体表，同目标内的浮点加法顺序与串行落地逐位一致。
///
/// Target-bucketed batch of entity-local commands: computes each target's final
/// velocity and sync flags in parallel across buckets in exact `(source_uid,
/// serial)` order, then writes back to the store.
struct TargetBatch {
    /// 用到哪一行才查哪一行；`epochs` 里的号和 `epoch` 相同的才有效。
    /// Filled one row at a time; an entry counts only while its number in
    /// `epochs` equals `epoch`.
    meta: Vec<EntityCommitMeta>,
    epochs: Vec<u32>,
    epoch: u32,
    buckets: Vec<Vec<CompactOp>>,
    touched: Vec<usize>,
    aux_deltas: Vec<Vec3>,
    total_ops: usize,
}

impl TargetBatch {
    fn new(count: usize) -> Self {
        Self {
            meta: vec![EntityCommitMeta::ABSENT; count],
            epochs: vec![0; count],
            epoch: 1,
            buckets: (0..count).map(|_| Vec::new()).collect(),
            touched: Vec::new(),
            aux_deltas: Vec::new(),
            total_ops: 0,
        }
    }

    /// 栅栏命令改过世界，之前查到的行都作废。每刻的栅栏命令能有上百条（音效、吃草、
    /// 下蛋……），所以作废只换一个号，下一条推挤只重查它自己用到的两行，不重建整张表。
    ///
    /// A barrier command changed the world: every looked-up row is stale. A
    /// tick can hold hundreds of barriers (sounds, grazing, laying eggs), so
    /// this only bumps a number and the next push looks up just the two rows
    /// it uses instead of rebuilding the whole table.
    fn invalidate(&mut self) {
        self.epoch += 1;
    }

    /// 这一行现在的样子。两次 [`Self::invalidate`] 之间实体表不变，所以晚查和
    /// 一次查完整张表看到的相同。
    ///
    /// The row as it is now. The store does not change between two
    /// [`Self::invalidate`] calls, so looking it up late sees what one pass
    /// over the whole table would have.
    #[inline]
    fn meta(&mut self, dense: usize, uids: &[EntityUid], world: &World) -> &mut EntityCommitMeta {
        if self.epochs[dense] != self.epoch {
            self.epochs[dense] = self.epoch;
            self.meta[dense] = EntityCommitMeta::of(uids[dense], world);
        }
        &mut self.meta[dense]
    }

    #[inline]
    fn push_op(&mut self, target_dense: usize, op: CompactOp) {
        let bucket = &mut self.buckets[target_dense];
        if bucket.is_empty() {
            self.touched.push(target_dense);
        }
        bucket.push(op);
        self.total_ops += 1;
    }

    fn is_empty(&self) -> bool {
        self.total_ops == 0
    }

    fn flush(&mut self, world: &mut World<'_>, executor: &dyn Executor) {
        if self.total_ops == 0 {
            return;
        }
        let store = world.entities_mut().entities_table();
        let meta = &self.meta;
        let buckets = &self.buckets;
        let aux = &self.aux_deltas;
        let touched = &self.touched;

        let eval_target = |target_dense: usize| -> Option<(usize, Vec3, bool, bool)> {
            let row = meta[target_dense].row;
            if row == usize::MAX {
                return None;
            }
            let mut delta = store.row_at(row)?.public.delta;
            let mut needs_sync = false;
            let mut hurt_marked = false;
            let mut changed = false;
            for &op in &buckets[target_dense] {
                let tag = op.a >> CompactOp::TAG_SHIFT;
                let payload = (op.a & CompactOp::PAYLOAD_MASK) as usize;
                match tag {
                    CompactOp::TAG_PUSH_SELF => {
                        let from = meta[payload].position;
                        let to = meta[op.b as usize].position;
                        if let Some((dx, dz)) = living::push_amount(from, to) {
                            delta = delta.add(Vec3::new(dx, 0.0, dz));
                            needs_sync = true;
                            changed = true;
                        }
                    }
                    CompactOp::TAG_PUSH_OTHER => {
                        let from = meta[payload].position;
                        let to = meta[op.b as usize].position;
                        if let Some((dx, dz)) = living::push_amount(from, to) {
                            delta = delta.add(Vec3::new(-dx, 0.0, -dz));
                            needs_sync = true;
                            changed = true;
                        }
                    }
                    CompactOp::TAG_LIFT => {
                        let lift = aux[op.b as usize].y;
                        delta = delta.add(Vec3::new(0.0, lift, 0.0));
                        hurt_marked = true;
                        changed = true;
                    }
                    CompactOp::TAG_DELTA => {
                        let value = aux[op.b as usize];
                        if payload == 0 {
                            delta = delta.add(value);
                        } else {
                            delta = value;
                        }
                        changed = true;
                    }
                    _ => unreachable!(),
                }
            }
            changed.then_some((row, delta, needs_sync, hurt_marked))
        };

        let mut results: Vec<Option<(usize, Vec3, bool, bool)>> = vec![None; touched.len()];
        let parallelism = executor.parallelism().max(1);
        if parallelism <= 1 || self.total_ops < 256 || touched.len() < 4 {
            for (slot, &target_dense) in results.iter_mut().zip(touched.iter()) {
                *slot = eval_target(target_dense);
            }
        } else {
            // 按操作量切成小块让线程抢：密集目标不会被塞进同一份静态任务。
            // Slice by op budget for work-stealing so hot targets spread across threads.
            let ops_per_chunk = (self.total_ops / (parallelism * 4)).max(128);
            let mut ranges: Vec<(usize, usize)> = Vec::new();
            let mut start = 0usize;
            let mut acc = 0usize;
            for (idx, &target_dense) in touched.iter().enumerate() {
                let len = buckets[target_dense].len();
                if idx > start && acc + len > ops_per_chunk {
                    ranges.push((start, idx));
                    start = idx;
                    acc = 0;
                }
                acc += len;
            }
            if start < touched.len() {
                ranges.push((start, touched.len()));
            }
            let mut rest = results.as_mut_slice();
            let mut jobs: Vec<Box<dyn FnOnce() + Send + '_>> = Vec::with_capacity(ranges.len());
            for (from, to) in ranges {
                let len = to - from;
                let (head, tail) = rest.split_at_mut(len);
                rest = tail;
                let target_slice = &touched[from..to];
                jobs.push(Box::new(move || {
                    for (slot, &target_dense) in head.iter_mut().zip(target_slice.iter()) {
                        *slot = eval_target(target_dense);
                    }
                }));
            }
            executor.run(jobs);
        }

        let store_mut = world.entities_mut().entities_table_mut();
        for (row, delta, needs_sync, hurt_marked) in results.into_iter().flatten() {
            store_mut.apply_target_delta(row, delta, needs_sync, hurt_marked);
        }
        for &target_dense in &self.touched {
            self.buckets[target_dense].clear();
        }
        self.touched.clear();
        self.aux_deltas.clear();
        self.total_ops = 0;
    }
}

fn flush_game_events(pending: &mut Vec<(GameEvent, Vec3, EventContext)>, world: &mut World<'_>) {
    for (event, position, context) in pending.drain(..) {
        world.game_event(event, position, context);
    }
}

/// 落地：发布新的实体状态，按（uid 升序，实体内序号）应用命令（内联执行器）。
///
/// 需要一个完整的 `World`：命令处理函数会写方块、生成实体、发效果。
pub fn commit(computed: Computed, world: &mut World<'_>) {
    commit_with_executor(computed, world, &InlineExecutor);
}

/// 同 [`commit`]，同时使用 `executor` 并行执行按目标分桶的纯单实体命令（如推挤）。
///
/// Like [`commit`], using `executor` to run target-bucketed entity-local commands
/// (such as pushes) in parallel while preserving exact serial order per target.
pub fn commit_with_executor(computed: Computed, world: &mut World<'_>, executor: &dyn Executor) {
    let _ = commit_timed(computed, world, executor);
}

/// 发布、落地实体刻。若重跑的实体可能产生新寻路请求，由调用方借出只读视图并行求解。
/// Publish and commit the entity ticks. A replay can leave pathfinding for the caller's read-only view.
pub fn commit_before_pathfinding(
    mut computed: Computed,
    world: &mut World,
    executor: &dyn Executor,
) -> bool {
    let deferred = std::mem::take(&mut computed.deferred_paths);
    commit_with_executor(computed, world, executor);
    deferred
}

fn is_conversion(command: &Command) -> bool {
    matches!(
        command,
        Command::ConvertMob { .. } | Command::TadpoleGrowUp { .. } | Command::SplitCubeMob { .. }
    )
}

#[cold]
fn commit_departed(mut me: Entity, buffer: &mut CommandBuffer, world: &mut World<'_>) {
    if world.level().logs_writes() {
        world.blame_entity(&me);
    }
    let converting = buffer.commands.iter().any(is_conversion);
    for command in buffer.commands.drain(..) {
        apply_parallel_command(command, &mut me, world);
    }
    if converting {
        if me.removed {
            world.depart_taken_entity(&me);
        } else {
            // 替身被拒，原行的槽、身份和关系仍保留。
            // A refused replacement leaves the original slot, identity and links reserved.
            world.entities_mut().put_entity(me);
        }
    } else if me.removed {
        world.entities_mut().keep_final_entity_events(&me);
        world.end_tracking(me.id);
    }
}

/// 没有末次命令的离场行，只在有人监听离场时才收。28 按 UID 顺序补报，排在 UID 更小的
/// 实体的命令之后，和精确驱动一致。
/// Command-free departures, kept only for removal listeners. Their reports follow the
/// commands of lower UIDs, as the precise drive orders them.
struct UnreportedDepartures {
    /// 在 `removed_entities` 里的位置，升序。 / Ascending positions in `removed_entities`.
    rows: Vec<usize>,
    reported: usize,
    /// 下一条待报行的下标，报完是 `usize::MAX`。
    /// Dense index of the next row to report, or `usize::MAX` when none is left.
    next: usize,
}

impl UnreportedDepartures {
    /// 补报下标小于 `before` 的行。 / Report the rows below dense index `before`.
    #[cold]
    #[inline(never)]
    fn report_before(
        &mut self,
        before: usize,
        removed: &[(usize, Option<Entity>)],
        world: &World<'_>,
    ) {
        self.next = usize::MAX;
        while let Some(&at) = self.rows.get(self.reported) {
            let (index, entity) = &removed[at];
            if *index >= before {
                self.next = *index;
                break;
            }
            if let Some(entity) = entity {
                world.level().entities_table().notify_removed(entity);
            }
            self.reported += 1;
        }
    }
}

fn commit_timed(computed: Computed, world: &mut World<'_>, executor: &dyn Executor) -> PhaseTimes {
    let Computed {
        uids,
        rows,
        mut results,
        deferred_paths,
        mut times,
    } = computed;
    let publish_start = Instant::now();
    // 算阶段就 `discard` 的实体不发布进表里，和精确模式「tick 过就不 put 回去」一致。
    // 但它这一刻发出的命令仍要落地（闪电最后一刻的引火 / `thunderHit`、命中的鸡蛋等）。
    // 这种实体很少，按（下标，实体）升序单独收着；其余的边取边发布，不再攒一份。
    // Entities discarded during compute are rare: keep them as ascending (index, entity)
    // pairs; publish the rest as they are taken, without another staging copy.
    let mut removed_entities: Vec<(usize, Option<Entity>)> = Vec::new();
    let mut any_commands = false;
    {
        let removed = &mut removed_entities;
        let any = &mut any_commands;
        let mut publish = rows.iter().zip(results.iter_mut()).enumerate().filter_map(
            |(index, (&row, result))| {
                *any |= !result.commands.commands.is_empty();
                let entity = result.entity.take().expect("compute wrote every row");
                if result.removed {
                    removed.push((index, Some(entity)));
                    None
                } else {
                    Some((row, entity))
                }
            },
        );
        world.entities_mut().publish_entities(&mut publish);
    }
    world.mark_idle_decor_chunks();
    // 上面是「发布」，还差算阶段自己 `discard` 的那几行：按下标升序逐个拿掉。`setRemoved`
    // 当场的两段下车事件和精确驱动（`depart_taken_entity` / `eject_passengers_of`）一样：
    // 还骑着载具的从自己发 `ENTITY_DISMOUNT`（载具已经发布，坐标是它这一刻的位置），身上的
    // 乘客各从自己发一条，坐标是它的。
    // Then drop the rows discarded during compute, in ascending index order, with the two
    // dismount parts of `setRemoved` as the precise drive posts them (`depart_taken_entity`
    // / `eject_passengers_of`): one still riding posts `ENTITY_DISMOUNT` from itself (the
    // vehicle is published, so at its position this tick), and each of its own passengers
    // posts one at its position.
    let mut unreported = UnreportedDepartures {
        rows: Vec::new(),
        reported: 0,
        next: usize::MAX,
    };
    for (at, (index, entity)) in removed_entities.iter().enumerate() {
        if results[*index].commands.commands.iter().any(is_conversion) {
            let level = world.entities_mut();
            if let Some(chunk) = level
                .entities_table_mut()
                .take_computed_conversion(uids[*index])
            {
                level.mark_entity_chunk_dirty(chunk);
            }
            continue;
        }
        if let Some(entity) = entity {
            world.entities_mut().remove_computed_entity(entity);
            // 离表和取号不等末次命令。只等命令产生的生成裁决和事件，再按最终行通知一次。
            // 没有命令的行当场留包并解除跟踪；离场通知和精确驱动一样，排在 UID 更小的
            // 实体的命令之后。
            // Free the slot now. Report the final row once after the last commands and their
            // spawns. A command-free row keeps its packets and ends tracking here, while its
            // removal report waits for the commands of lower UIDs, as the precise drive orders it.
            if results[*index].commands.commands.is_empty() {
                let level = world.entities_mut().entities_table_mut();
                level.keep_departed_packets(entity);
                if level.hooks.mask & super::hooks::REMOVE != 0 {
                    unreported.next = unreported.next.min(*index);
                    unreported.rows.push(at);
                }
                world.end_tracking(entity.id);
            }
            world.removed_rider_dismount(entity);
            if !entity.passengers.is_empty() {
                let passengers = entity.passengers.to_vec();
                world.dismount_events(&passengers, entity.position, true);
            }
        }
    }
    times.publish = publish_start.elapsed();

    let apply_start = Instant::now();
    if any_commands {
        let uid_lookup = UidLookup::build(&uids);
        let mut batch = TargetBatch::new(uids.len());
        let mut pending_game_events: Vec<(GameEvent, Vec3, EventContext)> = Vec::new();
        let has_listeners = world.level().game_event_listeners().is_some();
        let logs = world.level().logs_writes();

        for (source_dense, result) in results.iter_mut().enumerate() {
            if result.commands.commands.is_empty() {
                continue;
            }
            let uid = uids[source_dense];
            if unreported.next < source_dense {
                batch.flush(world, executor);
                flush_game_events(&mut pending_game_events, world);
                unreported.report_before(source_dense, &removed_entities, world);
                batch.invalidate();
            }
            if result.removed {
                batch.flush(world, executor);
                flush_game_events(&mut pending_game_events, world);
                if let Ok(at) =
                    removed_entities.binary_search_by_key(&source_dense, |&(index, _)| index)
                    && let Some(me) = removed_entities[at].1.take()
                {
                    commit_departed(me, &mut result.commands, world);
                }
                batch.invalidate();
                continue;
            }
            let mut commands = std::mem::take(&mut result.commands.commands).into_iter();
            while let Some(command) = commands.next() {
                let barrier = match command {
                    Command::PushMob {
                        other,
                        from,
                        self_pushable,
                    } => {
                        if batch.meta(source_dense, &uids, world).row == usize::MAX {
                            // 已被前面命令移除：与串行 `take_entity` 返回 `None` 整批跳过一致。
                            break;
                        }
                        if other == uid {
                            None
                        } else if let Some(other_dense) = uid_lookup.get(other) {
                            // 只在该行第一次收到推动时查询环境，别的命令也会建这张表。
                            // Resolve the environment on the first push to this row; other commands build metadata too.
                            let target = batch.meta(other_dense, &uids, world);
                            let kind = *target.kind.get_or_insert_with(|| {
                                if world
                                    .level()
                                    .entities_table()
                                    .row_at(target.row)
                                    .is_some_and(|entry| {
                                        super::minecart::is_pushable(&entry.public, world)
                                    })
                                {
                                    PushKind::Pushable
                                } else {
                                    PushKind::NonPushable
                                }
                            });
                            match kind {
                                PushKind::Skip => None,
                                PushKind::Minecart => Some(Command::PushMob {
                                    other,
                                    from,
                                    self_pushable,
                                }),
                                PushKind::Pushable => {
                                    batch.push_op(
                                        other_dense,
                                        CompactOp::push_other(other_dense, source_dense),
                                    );
                                    if self_pushable {
                                        batch.push_op(
                                            source_dense,
                                            CompactOp::push_self(other_dense, source_dense),
                                        );
                                    }
                                    None
                                }
                                PushKind::NonPushable => {
                                    if self_pushable {
                                        batch.push_op(
                                            source_dense,
                                            CompactOp::push_self(other_dense, source_dense),
                                        );
                                    }
                                    None
                                }
                            }
                        } else {
                            None
                        }
                    }
                    Command::LiftMob { target, lift } => {
                        if batch.meta(source_dense, &uids, world).row == usize::MAX {
                            break;
                        }
                        if target != uid
                            && let Some(target_dense) = uid_lookup.get(target)
                            && batch.meta(target_dense, &uids, world).row != usize::MAX
                        {
                            let aux_index = batch.aux_deltas.len();
                            batch.aux_deltas.push(Vec3::new(0.0, lift, 0.0));
                            batch.push_op(target_dense, CompactOp::lift(aux_index));
                        }
                        None
                    }
                    Command::AddMobDelta { target, delta } => {
                        if batch.meta(source_dense, &uids, world).row == usize::MAX {
                            break;
                        }
                        if target != uid
                            && let Some(target_dense) = uid_lookup.get(target)
                            && batch.meta(target_dense, &uids, world).row != usize::MAX
                        {
                            let aux_index = batch.aux_deltas.len();
                            batch.aux_deltas.push(delta);
                            batch.push_op(target_dense, CompactOp::add_delta(aux_index));
                        }
                        None
                    }
                    Command::SetMobDelta { target, delta } => {
                        if batch.meta(source_dense, &uids, world).row == usize::MAX {
                            break;
                        }
                        if target != uid
                            && let Some(target_dense) = uid_lookup.get(target)
                            && batch.meta(target_dense, &uids, world).row != usize::MAX
                        {
                            let aux_index = batch.aux_deltas.len();
                            batch.aux_deltas.push(delta);
                            batch.push_op(target_dense, CompactOp::set_delta(aux_index));
                        }
                        None
                    }
                    Command::GameEvent {
                        event,
                        position,
                        context,
                    } => {
                        if has_listeners {
                            if batch.meta(source_dense, &uids, world).row == usize::MAX {
                                break;
                            }
                            pending_game_events.push((event, position, context));
                        }
                        None
                    }
                    other => Some(other),
                };
                if let Some(first_barrier) = barrier {
                    if !batch.is_empty() {
                        batch.flush(world, executor);
                    }
                    if !pending_game_events.is_empty() {
                        flush_game_events(&mut pending_game_events, world);
                    }
                    if let Some(mut me) = world.entities_mut().take_entity(uid) {
                        if logs {
                            world.blame_entity(&me);
                        }
                        apply_parallel_command(first_barrier, &mut me, world);
                        for rest in commands {
                            apply_parallel_command(rest, &mut me, world);
                        }
                        if me.removed {
                            world.removed_rider_dismount(&me);
                            world.entities_mut().keep_departed_mob_events(&me);
                            world.end_tracking(uid);
                        } else {
                            world.entities_mut().put_entity(me);
                        }
                    }
                    batch.invalidate();
                    break;
                }
            }
        }
        batch.flush(world, executor);
        flush_game_events(&mut pending_game_events, world);
    }
    if unreported.next != usize::MAX {
        unreported.report_before(usize::MAX, &removed_entities, world);
    }
    times.apply = apply_start.elapsed();
    world.entities_mut().end_entity_tick();
    // 和精确驱动同样在落地后按 uid 升序同步实体监听者，逐位一致。
    // Sync entity listeners after apply in the same uid order as the precise drive.
    world.sync_entity_listeners();
    if deferred_paths {
        world.run_pathfinding_phase();
    }
    times
}

/// 把「算」和「落地」的耗时分开报，给压力基准用。
#[derive(Debug, Clone, Copy, Default)]
pub struct PhaseTimes {
    pub clone: Duration,
    pub compute: Duration,
    pub publish: Duration,
    pub apply: Duration,
}

/// 「先 compute 再 commit」的便捷包装，给测试和基准用。
///
/// 调用方同时拿得出只读方块视图和 `&mut World` 时才用得上；游戏层要走两段式，
/// 因为 `RegionLevel` 独占借着区块表，没法同时再借一个只读视图。
pub fn tick_entities_parallel(
    blocks: &(dyn BlockView + Sync),
    world: &mut World<'_>,
    executor: &dyn Executor,
) {
    let _ = tick_entities_parallel_timed(blocks, world, executor);
}

/// 同 [`tick_entities_parallel`]，另外报出「复制」「算」「发布」「落地」各段的耗时。
pub fn tick_entities_parallel_timed(
    blocks: &(dyn BlockView + Sync),
    world: &mut World<'_>,
    executor: &dyn Executor,
) -> PhaseTimes {
    let snapshot_start = Instant::now();
    world.begin_entity_tick();
    // 一体包装里同时有 `&mut World`，可以直接把实体表可变借给算阶段。
    let (computed, ..) = compute_timed::<false>(
        blocks,
        world.entities_mut().entities_table_mut(),
        executor,
        executor,
    );
    let mut times = commit_timed(computed, world, executor);
    // `begin_entity_tick` 和构造只读名单的开销算进发布这一段。
    times.publish += snapshot_start
        .elapsed()
        .saturating_sub(times.publish + times.clone + times.compute + times.apply);
    times
}

#[cfg(test)]
pub(crate) fn shared_rows_in(
    uids: &[EntityUid],
    rows: &[usize],
    entities: &EntityStore,
    area: Aabb,
) -> Vec<Vec<EntityUid>> {
    let shared = Shared {
        replayed: std::sync::atomic::AtomicBool::new(false),
        lone_player: None,
        melee_replays: &[],
        uids,
        rows,
        entities,
    };
    uids.iter()
        .map(|&uid| {
            let mut seen = Vec::new();
            shared.for_each_in(area, uid, usize::MAX, None, &mut |public| {
                seen.push(public.uid);
                true
            });
            seen
        })
        .collect()
}

#[cfg(test)]
mod tests;
