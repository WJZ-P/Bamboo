//! 插件后台任务与回到主控的队列。 / Background work and its return queue.

use super::{
    HookTable, Scheduled,
    abi::{self, Status},
    lanes::{Lane, Rules},
};
use std::{
    collections::VecDeque,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

/// `run_async` 的线程数。它的用途是等网络、等磁盘，几乎不占处理器。
/// Threads for `run_async`. They wait on networks and disks and hardly use a processor.
const WORKERS: usize = 16;
/// 同时最多查几个人能不能进服，多出来的由连接自己等着。
/// Logins checked at once; the connections of any more wait for their turn.
pub const LOGIN_CHECKS: usize = 32;
/// 同时最多有几次服务器列表请求在问插件。 / Server list requests asking plugins at once.
pub const LISTING_CHECKS: usize = 8;
/// 替插件打包、生成区块最多用几条线程。这是真在算，要给各岛留着处理器。
/// Threads packing and generating chunks for plugins. This is real computing, so most processors
/// stay with the islands.
fn chunk_threads() -> usize {
    std::thread::available_parallelism().map_or(1, |cores| (cores.get() / 4).clamp(1, 4))
}
const IDLE: Duration = Duration::from_secs(30);
/// 关服时等正在跑的后台任务和登录检查这么久。没有在跑的就不等；等不到的插件收不到
/// `on_disable`，正在写数据库的多半一两秒就写完。
/// How long shutdown waits for running background tasks and login checks; not at all when none
/// run. A plugin still busy afterwards gets no `on_disable`, and most database writes finish in
/// time.
const GRACE: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 5 });
/// 观察者跟不上的提醒最多这么久一条。 / Space between lines about observers falling behind.
const QUIET: Duration = Duration::from_secs(60);

pub(super) struct Executor {
    closed: AtomicBool,
    work: Lane,
    logins: Lane,
    observers: Lane,
    listings: Lane,
    chunks: Lane,
    returning: Mutex<VecDeque<Scheduled>>,
    /// 上一次说观察者跟不上是什么时候。 / When observers were last reported as falling behind.
    behind: Mutex<Option<Instant>>,
}

impl Default for Executor {
    fn default() -> Self {
        let lane = |name, threads, share, waiting| {
            Lane::new(Rules {
                name,
                threads,
                share,
                waiting,
                idle: IDLE,
            })
        };
        Self {
            closed: AtomicBool::new(false),
            // 一个插件占不满，别的插件总还有一条。 / One plugin always leaves a thread to others.
            work: lane("bamboo-plugin-async", WORKERS, WORKERS - 1, 256),
            logins: lane(
                "bamboo-plugin-login",
                LOGIN_CHECKS,
                LOGIN_CHECKS,
                LOGIN_CHECKS,
            ),
            observers: lane("bamboo-plugin-login-seen", WORKERS, WORKERS - 1, 256),
            listings: lane(
                "bamboo-plugin-list",
                LISTING_CHECKS,
                LISTING_CHECKS,
                LISTING_CHECKS,
            ),
            // 一个插件在读几块由宿主自己数着。 / The host counts how many chunks a plugin reads.
            chunks: lane(
                "bamboo-plugin-chunk",
                chunk_threads(),
                chunk_threads(),
                usize::MAX / 2,
            ),
            returning: Mutex::default(),
            behind: Mutex::default(),
        }
    }
}

impl Executor {
    /// 已经开始关服，不再接任务。 / Shutdown has begun and no task is admitted.
    pub(super) fn closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    /// 回答这种网络事件的线程。 / The threads answering this network event.
    fn network(&self, kind: u16) -> &Lane {
        match kind {
            abi::SERVER_LIST_PING => &self.listings,
            _ => &self.logins,
        }
    }
}

impl HookTable {
    /// 排一件后台任务；`plugin` 排得太多或关服时拒绝。
    /// Queue background work, refused when `plugin` has too much waiting or on shutdown.
    pub(super) fn submit_async(
        &self,
        plugin: usize,
        job: impl FnOnce() + Send + 'static,
    ) -> Result<(), Status> {
        self.frozen.executor.work.submit(plugin, job)
    }

    /// 在登录检查或服务器列表自己的线程上问插件。同时问的不要超过 [`LOGIN_CHECKS`] /
    /// [`LISTING_CHECKS`]，多的由调用方等。
    ///
    /// Ask plugins on the threads kept for login checks or for the server list. Callers hold
    /// back beyond [`LOGIN_CHECKS`] / [`LISTING_CHECKS`] at once.
    pub fn submit_network(
        &self,
        kind: u16,
        job: impl FnOnce() + Send + 'static,
    ) -> Result<(), Status> {
        self.frozen.executor.network(kind).submit(0, job)
    }

    /// 替插件读区块的活，在它们自己的线程上做。关服时没开始的连 `job` 一起丢掉。
    /// Work of reading a chunk for a plugin, on threads of its own. On shutdown whatever has not
    /// started is dropped, `job` included.
    pub fn submit_chunk_work(
        &self,
        plugin: usize,
        job: impl FnOnce() + Send + 'static,
    ) -> Result<(), Status> {
        self.frozen.executor.chunks.submit(plugin, job)
    }

    /// 还没做完的后台任务和登录观察，加上做完了等着回到世界的。测试用它等后台做完。
    /// Background tasks and login observers not finished, plus continuations waiting to return to
    /// the world. Tests use it to wait for background work.
    #[cfg(feature = "test-observer")]
    pub fn background(&self) -> usize {
        let executor = &self.frozen.executor;
        let lanes = [&executor.work, &executor.observers, &executor.chunks];
        let unfinished: usize = lanes.iter().map(|lane| lane.unfinished()).sum();
        unfinished + executor.returning.lock().unwrap().len()
    }

    /// 后台任务回到世界，等的件数已经在插件名下记过。
    /// Bring background work back to the world; its plugin already accounts for it.
    pub(super) fn return_to_world(&self, task: Scheduled) -> Status {
        let mut queue = self.frozen.executor.returning.lock().unwrap();
        if self.frozen.executor.closed() {
            return Status::NO_CONTEXT;
        }
        queue.push_back(task);
        Status::OK
    }

    /// 主控在冻结本刻的任务批次前接过异步续作。 / Deliver continuations before freezing the tick batch.
    pub fn drain_async_tasks(&self, accept: impl FnMut(Scheduled)) {
        std::mem::take(&mut *self.frozen.executor.returning.lock().unwrap())
            .into_iter()
            .for_each(accept);
    }

    /// 登录有了结论，再把它告诉只观察的监听器。每个插件排自己的一件，谁慢都不碍别人，也不碍登录。
    /// Tell observers about a decided login. Each plugin has its own job, so a slow one holds up
    /// neither the others nor the login.
    pub(super) fn submit_observer(
        &self,
        plugin: usize,
        job: impl FnOnce() + Send + 'static,
    ) -> Result<(), Status> {
        self.frozen.executor.observers.submit(plugin, job)
    }

    /// 这个插件的观察者积压太多，有登录没告诉它。
    /// This plugin's observers are too far behind and miss a login.
    pub(super) fn observers_behind(&self, plugin: usize, kind: u16) {
        let mut last = self.frozen.executor.behind.lock().unwrap();
        if last.is_none_or(|at| at.elapsed() >= QUIET) {
            *last = Some(Instant::now());
            tracing::warn!(
                plugin = self.plugins()[plugin].id(),
                event = super::runtime::NAMES[usize::from(kind)],
                "this plugin's login observer is too slow; it is not told about some logins"
            );
        }
    }

    /// 关服开始时关闭后台任务入口并限时等候，只等一次；停用插件时再调就直接返回。
    /// Close admission and bound the wait for running workers. It waits once: the call made
    /// again while disabling plugins returns at once.
    pub fn stop_async(&self) {
        let executor = &self.frozen.executor;
        if executor.closed.swap(true, Ordering::SeqCst) {
            return;
        }
        let lanes = [
            &executor.work,
            &executor.logins,
            &executor.observers,
            &executor.listings,
            &executor.chunks,
        ];
        lanes.iter().for_each(|lane| lane.close());
        executor.returning.lock().unwrap().clear();
        let until = Instant::now() + GRACE;
        if !lanes.iter().all(|lane| lane.settle(until)) {
            tracing::warn!(
                waited = ?GRACE,
                running = %super::describe(self.running()),
                "plugin workers are still running after the shutdown grace period; plugins with a callback in flight get no on_disable"
            );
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

    /// 登录检查、服务器列表和后台任务互不占线程，一个插件也占不满后台任务的线程。
    /// Login checks, the server list and background work keep out of each other's threads, and
    /// one plugin cannot hold every background thread.
    #[test]
    fn stuck_plugins_leave_threads_to_everything_else() {
        let executor = Executor::default();
        let (release, stuck) = std::sync::mpsc::channel::<()>();
        let stuck = std::sync::Arc::new(Mutex::new(stuck));
        let hold = |lane: &Lane, plugin| {
            let stuck = stuck.clone();
            lane.submit(plugin, move || {
                let _ = stuck.lock().unwrap().recv();
            })
            .unwrap();
        };
        let answers = |lane: &Lane, plugin| {
            let (sent, got) = std::sync::mpsc::channel();
            lane.submit(plugin, move || sent.send(()).unwrap()).unwrap();
            assert_eq!(got.recv_timeout(Duration::from_secs(10)), Ok(()));
        };
        (0..WORKERS * 2).for_each(|_| hold(&executor.work, 0));
        answers(&executor.work, 1);
        answers(executor.network(abi::PRE_LOGIN), 0);
        (0..LOGIN_CHECKS).for_each(|_| hold(executor.network(abi::PRE_LOGIN), 0));
        answers(executor.network(abi::SERVER_LIST_PING), 0);
        drop(release);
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
        assert_eq!(hooks.frozen.executor.work.threads(), 0);
        hooks.enable();
        let deadline = Instant::now() + Duration::from_secs(3);
        while COUNT.load(Ordering::Acquire) < 3 && Instant::now() < deadline {
            std::thread::yield_now();
        }
        let mut count = 0;
        hooks.drain_async_tasks(|_| count += 1);
        let start = Instant::now();
        // 关服就是这两步，总共只等一次。 / Shutdown is these two steps and waits once in all.
        hooks.stop_async();
        hooks.disable();
        let elapsed = start.elapsed();
        RELEASE.store(true, Ordering::Release);
        assert_eq!(count, 3);
        assert!(COUNT.load(Ordering::Acquire) >= 3);
        // 卡住的任务要到上面放行才结束，能返回就说明没有等它。
        // The stalled task only ends once released above, so returning at all means not waiting
        // for it.
        assert!(elapsed >= GRACE && elapsed < GRACE * 2, "{elapsed:?}");
        assert_eq!(hooks.submit_async(0, || {}), Err(Status::NO_CONTEXT));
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
