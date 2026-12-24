//! 世界在自己的线程上跑，测试线程等着。插件卡在回调里时这里等得到头，测试失败，不会一直挂着。
//!
//! The world runs on a thread of its own while the test waits. When a plugin never leaves a
//! callback the wait ends and the test fails instead of hanging.

use std::{
    any::Any,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, RecvTimeoutError, Sender},
    },
    time::{Duration, Instant},
};

type Job = Box<dyn FnOnce() + Send>;

/// 每推进一刻加一，等的人据此知道它还活着。 / Counts ticks, so waiters know it is alive.
#[derive(Clone, Default)]
pub(crate) struct Progress(Arc<AtomicU64>);

impl Progress {
    pub(crate) fn step(&self) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }

    fn read(&self) -> u64 {
        self.0.load(Ordering::Relaxed)
    }
}

/// 交给世界线程的一件事怎么没做成。 / Why a job on the world thread did not finish.
pub(crate) enum Failure {
    /// 这么久没有动静。 / No progress for this long.
    Stuck,
    Panicked(Box<dyn Any + Send>),
}

/// 一个世界的线程。 / The thread of one world.
pub(crate) struct Engine {
    jobs: Sender<Job>,
    progress: Progress,
}

impl Engine {
    pub(crate) fn start() -> Self {
        let (jobs, inbox) = mpsc::channel::<Job>();
        std::thread::Builder::new()
            .name("bamboo-world".into())
            .spawn(move || inbox.into_iter().for_each(|job| job()))
            .expect("a thread for the test world");
        Self {
            jobs,
            progress: Progress::default(),
        }
    }

    /// 在世界线程上做一件事。`limit` 这么久没推进一刻、又有插件的回调没回来（`inside`）就算卡死，
    /// 那件事连同它拿着的世界就留在那条线程上。没有回调在跑时多半只是机器忙，等得久得多。
    ///
    /// Run a job on the world thread. Without a tick for `limit` while a plugin callback is still
    /// out (`inside`) it counts as stuck, and stays on that thread with the world it holds. With
    /// no callback running the machine is probably just busy, so the wait is much longer.
    pub(crate) fn run<R: Send + 'static>(
        &self,
        limit: Duration,
        inside: impl Fn() -> bool,
        job: impl FnOnce(&Progress) -> R + Send + 'static,
    ) -> Result<R, Failure> {
        let (answer, wait) = mpsc::channel();
        let progress = self.progress.clone();
        let job = Box::new(move || {
            let result = catch_unwind(AssertUnwindSafe(|| job(&progress)));
            // 等的人已经走了就没人要了，世界不能在这里析构：插件还卡着。
            // Nobody wants it once the waiter left; the world must not be dropped here.
            if let Err(unwanted) = answer.send(result) {
                std::mem::forget(unwanted);
            }
        });
        self.jobs.send(job).expect("the world thread is alive");
        const PATIENCE: Duration = Duration::from_secs(120);
        let mut seen = self.progress.read();
        let mut since = Instant::now();
        loop {
            match wait.recv_timeout(limit) {
                Ok(Ok(result)) => return Ok(result),
                Ok(Err(panic)) => return Err(Failure::Panicked(panic)),
                Err(RecvTimeoutError::Disconnected) => unreachable!("the job always answers"),
                Err(RecvTimeoutError::Timeout) => {
                    let now = self.progress.read();
                    if now != seen {
                        (seen, since) = (now, Instant::now());
                    } else if inside() || since.elapsed() > PATIENCE.max(limit) {
                        return Err(Failure::Stuck);
                    }
                }
            }
        }
    }
}
