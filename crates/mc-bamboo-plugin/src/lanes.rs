//! 插件用的后台线程。要用才起，闲够了就收，满了排队。登录检查、服务器列表和 `run_async` 各走
//! 一条道，谁也占不到别人的线程。
//!
//! Background threads for plugins, started on demand, dropped once idle and queued past the
//! limit. Login checks, the server list and `run_async` each have a lane of their own, so none
//! can take another's threads.
use crate::abi::Status;
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

type Job = Box<dyn FnOnce() + Send>;

/// 一条道的规矩。 / The rules of one lane.
pub(crate) struct Rules {
    /// 线程名的前半截。 / Prefix of thread names.
    pub name: &'static str,
    /// 最多几条线程。 / Most threads at once.
    pub threads: usize,
    /// 一个插件最多同时占几条。 / Most threads one plugin may hold.
    pub share: usize,
    /// 线程占满以后，一个插件最多再排几件。
    /// Most jobs one plugin may have waiting once its threads are all taken.
    pub waiting: usize,
    /// 线程闲多久就收掉。 / How long a thread idles before it ends.
    pub idle: Duration,
}

#[derive(Default)]
struct Load {
    waiting: usize,
    running: usize,
}

#[derive(Default)]
struct State {
    queue: VecDeque<(usize, Job)>,
    /// 有活在等或在跑的插件。 / Plugins with work waiting or running.
    loads: BTreeMap<usize, Load>,
    threads: usize,
    serial: usize,
    closed: bool,
}

impl State {
    /// 线程够的话现在就能开工的件数。 / Jobs that could start now given a thread.
    fn runnable(&self, share: usize) -> usize {
        self.loads
            .values()
            .map(|load| load.waiting.min(share.saturating_sub(load.running)))
            .sum()
    }

    fn take(&mut self, share: usize) -> Option<(usize, Job)> {
        let at = self
            .queue
            .iter()
            .position(|(plugin, _)| self.loads[plugin].running < share)?;
        let (plugin, job) = self.queue.remove(at)?;
        let load = self.loads.get_mut(&plugin)?;
        load.waiting -= 1;
        load.running += 1;
        Some((plugin, job))
    }

    fn done(&mut self, plugin: usize) {
        if let Some(load) = self.loads.get_mut(&plugin) {
            load.running -= 1;
            if load.running == 0 && load.waiting == 0 {
                self.loads.remove(&plugin);
            }
        }
    }

    fn running(&self) -> usize {
        self.loads.values().map(|load| load.running).sum()
    }
}

struct Shared {
    rules: Rules,
    state: Mutex<State>,
    work: Condvar,
    quiet: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn serve(&self) {
        let mut state = self.lock();
        loop {
            if let Some((plugin, job)) = state.take(self.rules.share) {
                drop(state);
                // 插件的 panic 出不了它自己的边界；真从这里冒出来的是宿主的错，线程照样留着用。
                // Plugin panics stop at their own boundary; one surfacing here is the host's,
                // and the thread stays usable.
                if std::panic::catch_unwind(std::panic::AssertUnwindSafe(job)).is_err() {
                    tracing::error!(lane = self.rules.name, "a background job panicked");
                }
                state = self.lock();
                state.done(plugin);
                self.quiet.notify_all();
                continue;
            }
            if state.closed {
                break;
            }
            let (next, wait) = self
                .work
                .wait_timeout(state, self.rules.idle)
                .unwrap_or_else(PoisonError::into_inner);
            state = next;
            if wait.timed_out() && state.runnable(self.rules.share) == 0 {
                break;
            }
        }
        state.threads -= 1;
    }
}

/// 一条道，没人用时一条线程都没有。 / One lane, with no thread at all until it is used.
pub(crate) struct Lane(Arc<Shared>);

impl Lane {
    pub(crate) fn new(rules: Rules) -> Self {
        Self(Arc::new(Shared {
            rules,
            state: Mutex::default(),
            work: Condvar::new(),
            quiet: Condvar::new(),
        }))
    }

    pub(crate) fn submit(
        &self,
        plugin: usize,
        job: impl FnOnce() + Send + 'static,
    ) -> Result<(), Status> {
        let shared = &self.0;
        let mut state = shared.lock();
        if state.closed {
            return Err(Status::NO_CONTEXT);
        }
        let load = state.loads.entry(plugin).or_default();
        // 连在跑的一起算：刚交来的件线程还没来得及取，单看等着的会误拒。
        // Running jobs count too: threads may not have picked up what just arrived, and looking
        // only at waiting jobs would refuse some of it.
        if load.waiting + load.running >= shared.rules.share + shared.rules.waiting {
            return Err(Status::REFUSED);
        }
        load.waiting += 1;
        state.queue.push_back((plugin, Box::new(job)));
        // 没在干活的线程不够分才加一条；加不出来时，已有的线程迟早会轮到它。
        // Add a thread only when those without a job do not go round. If none can be started, the
        // existing ones get to it in time.
        let free = state.threads - state.running();
        if state.threads < shared.rules.threads && state.runnable(shared.rules.share) > free {
            let worker = Arc::clone(shared);
            state.serial += 1;
            let started = std::thread::Builder::new()
                .name(format!("{}-{}", shared.rules.name, state.serial))
                .spawn(move || worker.serve());
            match started {
                Ok(_) => state.threads += 1,
                Err(error) if state.threads == 0 => {
                    tracing::warn!(%error, lane = shared.rules.name, "could not start a plugin worker");
                    state.queue.pop_back();
                    state.loads.remove(&plugin);
                    return Err(Status::UNAVAILABLE);
                }
                Err(error) => {
                    tracing::warn!(%error, lane = shared.rules.name, "could not add a plugin worker");
                }
            }
        }
        drop(state);
        shared.work.notify_one();
        Ok(())
    }

    /// 不再接活，丢掉还没开始的。 / Admit no more work and drop what has not started.
    pub(crate) fn close(&self) {
        let dropped = {
            let mut state = self.0.lock();
            state.closed = true;
            let dropped = std::mem::take(&mut state.queue);
            state.loads.retain(|_, load| {
                load.waiting = 0;
                load.running != 0
            });
            dropped
        };
        self.0.work.notify_all();
        drop(dropped);
    }

    /// 等在跑的都回来，最晚等到 `until`。 / Wait for running jobs, at the latest until `until`.
    pub(crate) fn settle(&self, until: Instant) -> bool {
        let mut state = self.0.lock();
        while state.running() != 0 {
            let Some(left) = until
                .checked_duration_since(Instant::now())
                .filter(|left| !left.is_zero())
            else {
                return false;
            };
            state = self
                .0
                .quiet
                .wait_timeout(state, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        true
    }

    /// 等着的和在跑的件数。 / Jobs waiting and running.
    #[cfg(feature = "test-observer")]
    pub(crate) fn unfinished(&self) -> usize {
        let state = self.0.lock();
        state.queue.len() + state.running()
    }

    #[cfg(test)]
    pub(crate) fn threads(&self) -> usize {
        self.0.lock().threads
    }
}

impl Drop for Lane {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    fn lane(threads: usize, share: usize, waiting: usize, idle: Duration) -> Lane {
        Lane::new(Rules {
            name: "bamboo-test-lane",
            threads,
            share,
            waiting,
            idle,
        })
    }

    const LONG: Duration = Duration::from_secs(20);

    /// 占住一条线程，直到发送端放手。 / Hold a thread until the sender lets go.
    fn hold(lane: &Lane, plugin: usize) -> mpsc::Sender<()> {
        let (release, wait) = mpsc::channel::<()>();
        lane.submit(plugin, move || {
            let _ = wait.recv();
        })
        .unwrap();
        release
    }

    #[test]
    fn one_plugin_cannot_take_every_thread() {
        let lane = lane(4, 3, 8, LONG);
        assert_eq!(lane.threads(), 0, "nothing runs before the first job");
        let held: Vec<_> = (0..11).map(|_| hold(&lane, 1)).collect();
        assert_eq!(lane.submit(1, || {}), Err(Status::REFUSED));
        assert_eq!(lane.threads(), 3);
        // 别的插件照样马上轮到，排在前面的那一堆拦不住它。
        // Another plugin still goes at once, past the pile queued before it.
        let (sent, got) = mpsc::channel();
        lane.submit(2, move || sent.send(()).unwrap()).unwrap();
        got.recv_timeout(LONG).unwrap();
        assert_eq!(lane.threads(), 4);
        drop(held);
        assert!(lane.settle(Instant::now() + LONG));
    }

    #[test]
    fn a_burst_gets_a_thread_per_job_and_idle_threads_end() {
        let lane = lane(8, 8, 64, Duration::from_millis(50));
        let gate = Arc::new(std::sync::Barrier::new(9));
        for _ in 0..8 {
            let gate = gate.clone();
            lane.submit(0, move || {
                gate.wait();
            })
            .unwrap();
        }
        // 八件同时在跑才过得去这道门。 / Only all eight running together pass this gate.
        gate.wait();
        let until = Instant::now() + LONG;
        while lane.threads() != 0 && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(lane.threads(), 0);
        let (sent, got) = mpsc::channel();
        lane.submit(0, move || sent.send(()).unwrap()).unwrap();
        got.recv_timeout(LONG).unwrap();
    }

    #[test]
    fn closing_drops_waiting_jobs_and_waits_for_running_ones() {
        let lane = lane(1, 1, 8, LONG);
        let (began, begun) = mpsc::channel();
        let (release, wait) = mpsc::channel::<()>();
        lane.submit(0, move || {
            began.send(()).unwrap();
            let _ = wait.recv();
        })
        .unwrap();
        begun.recv_timeout(LONG).unwrap();
        let (sent, got) = mpsc::channel::<()>();
        lane.submit(0, move || sent.send(()).unwrap()).unwrap();
        lane.close();
        assert!(got.recv_timeout(LONG).is_err(), "dropped, never run");
        assert_eq!(lane.submit(0, || {}), Err(Status::NO_CONTEXT));
        assert!(!lane.settle(Instant::now() + Duration::from_millis(20)));
        drop(release);
        assert!(lane.settle(Instant::now() + LONG));
    }

    #[test]
    fn a_panicking_job_leaves_the_lane_working() {
        let lane = lane(1, 1, 8, LONG);
        lane.submit(0, || panic!("expected by this test")).unwrap();
        let (sent, got) = mpsc::channel();
        lane.submit(0, move || sent.send(()).unwrap()).unwrap();
        got.recv_timeout(LONG).unwrap();
        assert_eq!(lane.threads(), 1);
    }
}
