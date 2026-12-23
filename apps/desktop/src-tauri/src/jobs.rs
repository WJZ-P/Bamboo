//! 要做一阵的事：备份、恢复、检查、装插件。请求马上返回，做到哪了推给每个窗口，页面关掉
//! 也照样做完。
//!
//! Work that takes a while: backups, restores, checks and plugin installs. The request returns
//! at once and progress goes to every window; closing the page does not stop the work.

use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use mc_bamboo_server::backup::{Step, Watch};
use serde::Serialize;

use crate::{
    controller::now_ms,
    host::{AppHandle, emit},
    text::{Answer, Text},
};

const JOB_EVENT: &str = "bamboo://job";
/// 做完的留这么多个，给刚打开的页面看。 / Finished jobs kept for a page that opens late.
const KEPT: usize = 8;
/// 进度最多这么久推一次。 / The least time between two progress events.
const PROGRESS_EVERY: Duration = Duration::from_millis(200);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum JobKind {
    Backup,
    Restore,
    Verify,
    #[expect(dead_code, reason = "装插件还没接上")]
    Plugin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum JobStep {
    Saving,
    Packing,
    Unpacking,
    Checking,
    #[expect(dead_code, reason = "装插件还没接上")]
    Installing,
}

/// 界面上的 `Job` 和它一一对应。 / Matches `Job` in the UI.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Job {
    id: String,
    kind: JobKind,
    started_at_ms: u64,
    /// 0–1；还不知道多大时是空的。 / Empty until the total is known.
    progress: Option<f32>,
    step: JobStep,
    done: Option<Outcome>,
}

#[derive(Debug, Clone, Serialize)]
struct Outcome {
    ok: bool,
    error: Option<Text>,
}

/// 正在做的和刚做完的。 / Jobs going on and just finished.
#[derive(Default)]
pub struct Jobs {
    next: AtomicU64,
    list: Mutex<VecDeque<Entry>>,
}

struct Entry {
    job: Job,
    cancelled: Arc<AtomicBool>,
}

impl Jobs {
    /// 开一件事。干活的线程拿着返回的 [`JobHandle`]，丢掉它没说结果就算中断。
    /// Begin a job. The worker holds the [`JobHandle`]; dropping it without a result counts as
    /// interrupted.
    pub fn begin(self: &Arc<Self>, host: &AppHandle, kind: JobKind, step: JobStep) -> JobHandle {
        let job = Job {
            id: self.next.fetch_add(1, Ordering::Relaxed).to_string(),
            kind,
            started_at_ms: now_ms(),
            progress: None,
            step,
            done: None,
        };
        let cancelled = Arc::<AtomicBool>::default();
        let mut list = self.lock();
        while list.len() >= KEPT
            && let Some(oldest) = list.iter().position(|entry| entry.job.done.is_some())
        {
            list.remove(oldest);
        }
        list.push_back(Entry {
            job: job.clone(),
            cancelled: Arc::clone(&cancelled),
        });
        drop(list);
        let _ = emit(host, JOB_EVENT, job.clone());
        JobHandle {
            jobs: Arc::clone(self),
            host: host.clone(),
            id: job.id,
            cancelled,
            sent: Instant::now(),
            finished: false,
        }
    }

    pub fn list(&self) -> Vec<Job> {
        self.lock().iter().map(|entry| entry.job.clone()).collect()
    }

    /// 让一件事停下。能停的步骤自己会看 [`JobHandle::cancelled`]。
    /// Ask a job to stop; steps that can be stopped check [`JobHandle::cancelled`].
    pub fn cancel(&self, id: &str) -> Answer<()> {
        let list = self.lock();
        let entry = list
            .iter()
            .find(|entry| entry.job.id == id && entry.job.done.is_none())
            .ok_or_else(|| Text::new("这件事已经做完了", "This is already finished"))?;
        entry.cancelled.store(true, Ordering::Relaxed);
        Ok(())
    }

    /// 面板要退出了：检查备份只是读，不值得等，几十 GB 的要读好几分钟，这期间目录还占着，重新
    /// 打开的面板会以为有别人在用。备份和恢复照旧等它做完。
    ///
    /// The panel is closing. A check only reads and is not worth waiting for: a large backup takes
    /// minutes, with the directory still claimed and a new panel turned away. Backups and restores
    /// are waited for as ever.
    #[cfg_attr(not(feature = "panel"), allow(dead_code))]
    pub fn stop_checks(&self) {
        for entry in self.lock().iter() {
            if entry.job.kind == JobKind::Verify {
                entry.cancelled.store(true, Ordering::Relaxed);
            }
        }
    }

    fn lock(&self) -> MutexGuard<'_, VecDeque<Entry>> {
        self.list.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// 一件正在做的事，由干活的线程拿着。 / A job in progress, held by its worker.
pub struct JobHandle {
    jobs: Arc<Jobs>,
    host: AppHandle,
    id: String,
    cancelled: Arc<AtomicBool>,
    sent: Instant,
    finished: bool,
}

impl JobHandle {
    /// 现在的样子，用来回答开头的请求。 / The job as it is now, to answer the request.
    pub fn job(&self) -> Option<Job> {
        let list = self.jobs.lock();
        list.iter()
            .find(|entry| entry.job.id == self.id)
            .map(|entry| entry.job.clone())
    }

    pub fn step(&mut self, step: JobStep) {
        self.change(true, |job| {
            job.step = step;
            job.progress = None;
        });
    }

    pub fn progress(&mut self, part: u64, whole: u64) {
        let due = self.sent.elapsed() >= PROGRESS_EVERY;
        self.change(due, |job| {
            job.progress = Some((part as f64 / whole.max(1) as f64).min(1.0) as f32);
        });
    }

    pub fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }

    pub fn finish(mut self, result: Result<(), Text>) {
        self.settle(result);
    }

    fn settle(&mut self, result: Result<(), Text>) {
        self.finished = true;
        self.change(true, |job| {
            job.done = Some(Outcome {
                ok: result.is_ok(),
                error: result.err(),
            });
        });
    }

    fn change(&mut self, send: bool, change: impl FnOnce(&mut Job)) {
        let mut list = self.jobs.lock();
        let Some(entry) = list.iter_mut().find(|entry| entry.job.id == self.id) else {
            return;
        };
        change(&mut entry.job);
        if send {
            self.sent = Instant::now();
            let _ = emit(&self.host, JOB_EVENT, entry.job.clone());
        }
    }
}

impl Watch for JobHandle {
    fn step(&mut self, step: Step) {
        self.step(match step {
            Step::Saving => JobStep::Saving,
            Step::Packing => JobStep::Packing,
        });
    }

    fn progress(&mut self, done: u64, whole: u64) {
        self.progress(done, whole);
    }

    fn cancelled(&self) -> bool {
        self.cancelled()
    }
}

impl Drop for JobHandle {
    fn drop(&mut self) {
        if !self.finished {
            self.settle(Err(Text::new(
                "做到一半中断了，原因在日志里",
                "Interrupted; the log says why",
            )));
        }
    }
}
