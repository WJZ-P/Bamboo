//! 插件后台任务与回到主控的队列。 / Background work and its return queue.

use super::{HookTable, Scheduled, abi::Status};
use crossbeam_channel::{Receiver, Sender, bounded};
use std::{
    collections::VecDeque,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

type Job = Box<dyn FnOnce() + Send>;
const CAPACITY: usize = 256;
const WORKERS: usize = 2;
/// 关服时等正在跑的后台任务这么久。没有任务在跑就不等；等不到的插件收不到 `on_disable`，
/// 正在写数据库的多半一两秒就写完。
/// How long shutdown waits for running background tasks; not at all when none run. A plugin
/// still busy afterwards gets no `on_disable`, and most database writes finish in time.
const GRACE: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 5 });

struct Pool {
    sender: Sender<Job>,
    queue: Receiver<Job>,
    finished: Receiver<()>,
}

impl Pool {
    fn start() -> std::io::Result<Self> {
        let (sender, queue) = bounded::<Job>(CAPACITY);
        let (done, finished) = bounded::<()>(0);
        for i in 0..WORKERS {
            let jobs = queue.clone();
            let done = done.clone();
            std::thread::Builder::new()
                .name(format!("bamboo-plugin-async-{i}"))
                .spawn(move || {
                    let _done = done;
                    for job in jobs {
                        job();
                    }
                })?;
        }
        Ok(Self {
            sender,
            queue,
            finished,
        })
    }
}

#[derive(Default)]
pub(super) struct Executor {
    closed: AtomicBool,
    workers: Mutex<Option<Pool>>,
    returning: Mutex<Returning>,
}

#[derive(Default)]
struct Returning {
    queue: VecDeque<Scheduled>,
    /// 其中后台任务排的，最多 [`CAPACITY`]。 / How many came from background tasks.
    background: usize,
}

impl HookTable {
    /// 首次提交才启动工作线程，积压满或关服时拒绝新任务。
    /// Start workers on demand and refuse work when saturated or stopping.
    pub fn submit_async(&self, job: impl FnOnce() + Send + 'static) -> Result<(), Status> {
        let mut workers = self.frozen.executor.workers.lock().unwrap();
        if self.frozen.executor.closed.load(Ordering::SeqCst) {
            return Err(Status::NO_CONTEXT);
        }
        if workers.is_none() {
            *workers = Some(Pool::start().map_err(|e| {
                tracing::warn!(%e, "could not start plugin workers");
                Status::UNAVAILABLE
            })?);
        }
        workers
            .as_ref()
            .unwrap()
            .sender
            .try_send(Box::new(job))
            .map_err(|_| Status::REFUSED)
    }

    pub(super) fn return_to_world(&self, task: Scheduled) -> Status {
        let mut queue = self.frozen.executor.returning.lock().unwrap();
        if self.frozen.executor.closed.load(Ordering::SeqCst) {
            return Status::NO_CONTEXT;
        }
        if queue.background >= CAPACITY {
            return Status::REFUSED;
        }
        queue.background += 1;
        queue.queue.push_back(task);
        Status::OK
    }

    /// 同上，件数由插件自己的上限管，不占后台任务那 256 个。
    /// As above, bounded by the plugin's own limit instead of the 256 shared with background work.
    pub(super) fn queue_return(&self, task: Scheduled) -> Status {
        let mut queue = self.frozen.executor.returning.lock().unwrap();
        if self.frozen.executor.closed.load(Ordering::SeqCst) {
            return Status::NO_CONTEXT;
        }
        queue.queue.push_back(task);
        Status::OK
    }

    /// 主控在冻结本刻的任务批次前接过异步续作。 / Deliver continuations before freezing the tick batch.
    pub fn drain_async_tasks(&self, accept: impl FnMut(Scheduled)) {
        std::mem::take(&mut *self.frozen.executor.returning.lock().unwrap())
            .queue
            .into_iter()
            .for_each(accept);
    }

    /// 关服开始时关闭后台任务入口并限时等候。 / Close admission and bound the wait for running workers.
    pub fn stop_async(&self) {
        self.frozen.executor.closed.store(true, Ordering::SeqCst);
        let workers = self.frozen.executor.workers.lock().unwrap().take();
        *self.frozen.executor.returning.lock().unwrap() = Returning::default();
        if let Some(Pool {
            sender,
            queue,
            finished,
        }) = workers
        {
            drop(sender);
            queue.try_iter().for_each(drop);
            if finished.recv_timeout(GRACE) == Err(crossbeam_channel::RecvTimeoutError::Timeout) {
                tracing::warn!(
                    waited = ?GRACE,
                    "plugin workers are still running after the shutdown grace period; plugins with a task in flight get no on_disable"
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Loader, abi, runtime};
    use std::{
        path::Path,
        sync::{
            OnceLock,
            atomic::{AtomicBool, AtomicUsize},
        },
        time::Instant,
    };

    static RUN: OnceLock<abi::RunAsyncFn> = OnceLock::new();
    static COUNT: AtomicUsize = AtomicUsize::new(0);
    static RELEASE: AtomicBool = AtomicBool::new(false);
    static FINISHED: AtomicBool = AtomicBool::new(false);

    fn task(user: u64) -> abi::Task {
        abi::Task {
            call: Some(work),
            retired: None,
            user,
        }
    }
    unsafe extern "C" fn load(h: *const abi::HostTable, _: *const abi::LoadInfo) -> Status {
        let _ = RUN.set(unsafe { (*h).run_async.unwrap() });
        Status::OK
    }
    extern "C" fn work(_: u64, user: u64) -> Status {
        if user == 1 {
            while !RELEASE.load(Ordering::Acquire) {
                std::thread::park_timeout(Duration::from_millis(1));
            }
            FINISHED.store(true, Ordering::Release);
            return Status::OK;
        }
        let mut tick = 99;
        if unsafe { runtime::game_tick(&mut tick) } != Status::NO_CONTEXT
            || runtime::run_exclusive(0, task(0)) != Status::NO_CONTEXT
        {
            return Status::INVALID;
        }
        if COUNT.load(Ordering::Acquire) == 0 {
            for status in [
                runtime::run_global(1, task(0)),
                runtime::run_at(0, 0, 0, 1, task(0)),
                runtime::run_on_player(abi::Uuid::default(), 1, task(0)),
            ] {
                if status != Status::OK {
                    return status;
                }
            }
        }
        COUNT.fetch_add(1, Ordering::Release);
        let _ = unsafe { RUN.get().unwrap()(task(0)) };
        Status::OK
    }
    extern "C" fn enable() -> Status {
        unsafe {
            RUN.get().unwrap()(task(1));
            RUN.get().unwrap()(task(0))
        }
    }
    extern "C" fn disable() -> Status {
        Status::OK
    }

    #[test]
    fn repeating_and_stalled_async_tasks_release_shutdown() {
        let mut loader = Loader::default();
        let desc = abi::PluginDescriptor {
            size: size_of::<abi::PluginDescriptor>() as u32,
            abi_major: abi::ABI_MAJOR,
            abi_minor: abi::ABI_MINOR,
            on_load: Some(load),
            on_enable: Some(enable),
            on_disable: Some(disable),
        };
        unsafe {
            loader
                .register("async_tasks", Path::new("."), &desc)
                .unwrap();
        }
        let hooks = loader.freeze().unwrap();
        assert!(hooks.frozen.executor.workers.lock().unwrap().is_none());
        hooks.enable();
        let deadline = Instant::now() + Duration::from_secs(3);
        while COUNT.load(Ordering::Acquire) < 3 && Instant::now() < deadline {
            std::thread::yield_now();
        }
        let mut count = 0;
        hooks.drain_async_tasks(|_| count += 1);
        let start = Instant::now();
        hooks.disable();
        let elapsed = start.elapsed();
        RELEASE.store(true, Ordering::Release);
        assert_eq!(count, 3);
        assert!(COUNT.load(Ordering::Acquire) >= 3);
        // 卡住的任务要到上面放行才结束，能返回就说明没有等它。
        // The stalled task only ends once released above, so returning at all means not waiting
        // for it.
        assert!(elapsed >= GRACE, "{elapsed:?}");
        assert_eq!(hooks.submit_async(|| {}), Err(Status::NO_CONTEXT));
        let deadline = Instant::now() + Duration::from_secs(2);
        while !FINISHED.load(Ordering::Acquire) && Instant::now() < deadline {
            std::thread::yield_now();
        }
        assert!(FINISHED.load(Ordering::Acquire));
        // 异步任务单独计数，不混进启用、停用这类回调。
        // Async tasks are counted apart from lifecycle and other callbacks.
        let plugin = &hooks.plugins()[0];
        assert_eq!(
            plugin.timing().1,
            1,
            "on_enable only: on_disable is skipped while a task still runs"
        );
        assert!(plugin.async_timing().1 >= 4, "{:?}", plugin.async_timing());
        assert!(plugin.async_timing().0 > 0, "the first task is sampled");
    }
}
