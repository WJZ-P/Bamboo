//! 仅测量固定负载中按批有序的同步裁决。 / Ordered synchronous decisions for the fixed workload only.
use mc_bamboo_blocks::entity::{
    hooks::{BlockHooks, DEATH, EntityEvent, EntityHooks, HURT, Subject},
    mob::DamageSource,
    parallel::Executor,
};
use std::{
    cell::Cell,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicU8, AtomicU64, Ordering::Relaxed},
        mpsc::{SyncSender, sync_channel},
    },
    time::Instant,
};

/// 测量模式，0 时停用。 / Measurement mode, disabled at zero.
pub(crate) static MODE: AtomicU8 = AtomicU8::new(0);
/// 各岛只读任务的墙钟总和。 / Sum of per-island read job windows.
pub(crate) static READ_NS: AtomicU64 = AtomicU64::new(0);
/// 从助手转交的请求数。 / Requests from helpers.
pub(crate) static FORWARDED: AtomicU64 = AtomicU64::new(0);
thread_local! {
    static COMPUTING: Cell<bool> = const { Cell::new(false) };
    static LAST: Cell<u64> = const { Cell::new(0) };
}

/// 是否正在采样。 / Whether the sample is active.
pub(super) fn enabled() -> bool {
    MODE.load(Relaxed) != 0
}
/// 是否走有序裁决。 / Whether to use ordered decisions.
pub(super) fn ordered() -> bool {
    MODE.load(Relaxed) >= 3
}

/// 检查无骑乘场景的算阶段顺序。 / Check compute order without passengers.
pub(crate) fn check_order(uid: u64) -> bool {
    if COMPUTING.get() {
        assert!(uid >= LAST.replace(uid));
        true
    } else {
        false
    }
}

/// 测量算阶段的执行器。 / Measure the executor inside compute.
pub(super) fn compute_timed<T>(
    pool: &dyn Executor,
    hooks: EntityHooks,
    f: impl FnOnce(&dyn Executor) -> T,
) -> T {
    LAST.set(0);
    COMPUTING.set(true);
    let result = f(&Ordered { pool, hooks });
    COMPUTING.set(false);
    result
}

struct Request {
    subject: Subject,
    cause: DamageSource,
    amount: Option<f32>,
    reply: SyncSender<bool>,
}
struct Forward(SyncSender<Request>);
impl BlockHooks for Forward {
    fn entity_event(&self, subject: Subject, event: EntityEvent<'_>) -> bool {
        let (cause, amount) = match event {
            EntityEvent::Hurt(source, n) => (*source, Some(n)),
            EntityEvent::Death(source) => (*source, None),
            _ => unreachable!(),
        };
        let (reply, result) = sync_channel(1);
        self.0
            .send(Request {
                subject,
                cause,
                amount,
                reply,
            })
            .unwrap();
        result.recv().unwrap()
    }
}

struct Ordered<'a> {
    pool: &'a dyn Executor,
    hooks: EntityHooks,
}

impl Executor for Ordered<'_> {
    fn parallelism(&self) -> usize {
        self.pool.parallelism()
    }

    fn run<'a>(&self, jobs: Vec<Box<dyn FnOnce() + Send + 'a>>) {
        let start = Instant::now();
        if !ordered() || jobs.len() < 2 {
            self.pool.run(jobs);
        } else {
            self.decide(jobs);
        }
        READ_NS.fetch_add(start.elapsed().as_nanos() as u64, Relaxed);
    }
}

impl Ordered<'_> {
    fn decide(&self, jobs: Vec<Box<dyn FnOnce() + Send + '_>>) {
        // 每个连续批次一个通道。任务完成时关闭，岛线程可继续看下一批。
        // One channel per contiguous batch. Closing it releases the owner to the next batch.
        let (work, receive): (Vec<_>, Vec<_>) = jobs
            .into_iter()
            .map(|job| {
                let (tx, rx) = sync_channel(1);
                ((job, tx), rx)
            })
            .unzip();
        let pending = Mutex::new(work.into_iter().enumerate().peekable());
        let receive = Mutex::new(Some(receive));
        let owner = std::thread::current().id();
        let ready = OnceLock::new();
        let runner = || {
            if std::thread::current().id() != owner {
                // 常驻池有至多 P-1 个助手，调用者必能领到 P 个入口之一。
                // At most P-1 helpers can wait, leaving an entry for the calling thread.
                ready.wait();
                loop {
                    let next = pending.lock().unwrap().next();
                    let Some((_, (job, tx))) = next else { break };
                    EntityHooks::new(HURT | DEATH, Arc::new(Forward(tx))).scope(job);
                }
                return;
            }
            let Some(receivers) = receive.lock().unwrap().take() else {
                return;
            };
            ready.set(()).unwrap();
            for (i, rx) in receivers.into_iter().enumerate() {
                let mine = pending.lock().unwrap().next_if(|(n, _)| *n == i);
                if let Some((_, (job, _))) = mine {
                    job();
                } else {
                    for req in rx {
                        FORWARDED.fetch_add(1, Relaxed);
                        let event = match req.amount {
                            Some(n) => EntityEvent::Hurt(&req.cause, n),
                            None => EntityEvent::Death(&req.cause),
                        };
                        req.reply
                            .send(self.hooks.notify(req.subject, event))
                            .unwrap();
                    }
                }
            }
        };
        self.pool.run(
            (0..self.pool.parallelism())
                .map(|_| Box::new(runner) as Box<dyn FnOnce() + Send>)
                .collect(),
        );
    }
}
