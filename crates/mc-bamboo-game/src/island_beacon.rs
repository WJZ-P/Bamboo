//! 岛的进度信标：tick 线程每跑完一段就记下「刚跑完哪一段、什么时候」，主控在岛跑得太久
//! 时读它，报出岛卡在哪一段。只在岛的 tick 线程上记；世界线程上没有信标，记录是空操作。
//!
//! An island's progress beacon: the tick thread records "which phase just
//! finished, and when" after every phase, and the master reads it when an
//! island runs too long to report where it is stuck. Only island tick threads
//! carry a beacon; on the world thread recording is a no-op.

use std::cell::RefCell;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

use crate::profiler::Phase;

/// 「这一刻刚开始，还没跑完任何一段」。
///
/// "This tick has just started; no phase has finished yet."
const TICK_STARTED: u8 = u8::MAX;

/// 一条 tick 线程的信标。两个原子量各自独立更新，读到的可能是相邻两次记录的混合，
/// 只用来写日志，够用。
///
/// One tick thread's beacon. The two atomics update independently, so a read
/// may mix two neighbouring records; it only feeds log lines, which is enough.
#[derive(Debug, Default)]
pub(crate) struct Beacon {
    phase: AtomicU8,
    at_nanos: AtomicU64,
    /// 正在跑的岛的编号加一，0 表示这条线程闲着。只给崩溃报告看。
    ///
    /// The running island's id plus one; 0 means the thread is idle. Only read
    /// by crash reports.
    island_plus_one: AtomicU64,
    /// 正在跑的派出号。
    ///
    /// The dispatch ticket being run.
    ticket: AtomicU64,
}

/// 读出来的进度：最后跑完的一段（`None` 表示这一刻还没跑完任何一段）和距离那次记录
/// 过了多久。
///
/// A progress reading: the last finished phase (`None` when this tick has not
/// finished any phase yet) and how long ago that was recorded.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Progress {
    pub(crate) last_phase: Option<&'static str>,
    pub(crate) since: Duration,
}

// 弱引用也会保留分配块，线程退出或替换信标时一并注销。
// A weak reference still retains the allocation. Unregister on thread exit or replacement.
struct Registration(Arc<Beacon>);

impl Drop for Registration {
    fn drop(&mut self) {
        if let Ok(mut list) = registry().lock()
            && let Some(index) = list
                .iter()
                .position(|item| item.as_ptr() == Arc::as_ptr(&self.0))
        {
            list.remove(index);
        }
    }
}

thread_local! {
    static CURRENT: RefCell<Option<Registration>> = const { RefCell::new(None) };
}

/// 全部 tick 线程的信标，供崩溃报告在 panic 钩子里无锁读取。只在装卸信标时写，
/// 读的时刻用 `try_lock`：拿不到就跳过，绝不为写报告去等锁。
///
/// Every tick thread's beacon, for the crash report's panic hook to read without
/// blocking. Written at registration and removal; reads use `try_lock` and skip on
/// contention rather than ever waiting on a lock for a report.
static REGISTRY: OnceLock<Mutex<Vec<Weak<Beacon>>>> = OnceLock::new();

fn registry() -> &'static Mutex<Vec<Weak<Beacon>>> {
    REGISTRY.get_or_init(|| Mutex::new(Vec::new()))
}

fn epoch() -> Instant {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    *EPOCH.get_or_init(Instant::now)
}

fn now_nanos() -> u64 {
    epoch().elapsed().as_nanos().min(u128::from(u64::MAX)) as u64
}

impl Beacon {
    fn store(&self, phase: u8) {
        self.phase.store(phase, Ordering::Relaxed);
        self.at_nanos.store(now_nanos(), Ordering::Relaxed);
    }

    /// 一刻开跑时调用：清掉上一刻的记录。
    ///
    /// Called when a tick starts: clears the previous tick's record.
    pub(crate) fn start_tick(&self) {
        self.store(TICK_STARTED);
    }

    /// 一刻开跑时调用：同 [`Self::start_tick`]，另外记下跑的是哪个岛、哪个派出号。
    ///
    /// Called when a tick starts: [`Self::start_tick`] plus which island and
    /// which dispatch ticket is running.
    pub(crate) fn start_tick_of(&self, island: u32, ticket: u64) {
        self.ticket.store(ticket, Ordering::Relaxed);
        self.island_plus_one
            .store(u64::from(island) + 1, Ordering::Relaxed);
        self.start_tick();
    }

    /// 一刻跑完（或者 panic 被接住）之后调用：这条线程回到闲着。
    ///
    /// Called after a tick ends (or its panic was caught): the thread is idle
    /// again.
    pub(crate) fn finish_tick(&self) {
        self.island_plus_one.store(0, Ordering::Relaxed);
    }

    /// 给崩溃报告用的一行。
    ///
    /// One line for a crash report.
    fn describe(&self) -> String {
        let progress = self.progress();
        let phase = progress
            .last_phase
            .unwrap_or("none (before the first phase)");
        let since = progress.since.as_secs_f64();
        match self.island_plus_one.load(Ordering::Relaxed) {
            0 => format!("idle (last tick: last finished phase = {phase}, {since:.3}s ago)"),
            island => format!(
                "running island {} (dispatch {}): last finished phase = {phase}, {since:.3}s ago",
                island - 1,
                self.ticket.load(Ordering::Relaxed)
            ),
        }
    }

    /// 读当前进度。
    ///
    /// Read the current progress.
    pub(crate) fn progress(&self) -> Progress {
        let phase = self.phase.load(Ordering::Relaxed);
        let at = self.at_nanos.load(Ordering::Relaxed);
        let since = Duration::from_nanos(now_nanos().saturating_sub(at));
        let last_phase = (phase != TICK_STARTED)
            .then(|| Phase::from_index(phase).map(Phase::name))
            .flatten();
        Progress { last_phase, since }
    }
}

/// 把 `beacon` 装成当前线程的信标（tick 线程开工时调用一次），并登记到全局表。
///
/// Install `beacon` as this thread's beacon (once, when a tick thread starts)
/// and register it in the global table.
pub(crate) fn install(beacon: Arc<Beacon>) {
    if let Ok(mut list) = registry().lock() {
        list.push(Arc::downgrade(&beacon));
    }
    CURRENT.with(|current| *current.borrow_mut() = Some(Registration(beacon)));
}

/// 全部信标的进度，一行一个，给崩溃报告用。读不到表时返回一行说明，不阻塞。
///
/// Every beacon's progress, one line each, for a crash report. Returns a note
/// line when the table cannot be read; never blocks.
pub(crate) fn snapshot_lines() -> Vec<String> {
    let Ok(list) = registry().try_lock() else {
        return vec!["(beacon registry busy; snapshot unavailable)".to_owned()];
    };
    let mut out = Vec::new();
    for (index, weak) in list.iter().enumerate() {
        let Some(beacon) = weak.upgrade() else {
            continue;
        };
        out.push(format!("tick thread {index}: {}", beacon.describe()));
    }
    if out.is_empty() {
        out.push(
            "(no island beacons registered: exact/lockstep mode, or no tick threads yet)"
                .to_owned(),
        );
    }
    out
}

/// 当前线程刚跑完 `phase`。没装信标的线程上什么也不做。
///
/// This thread has just finished `phase`. Does nothing on a thread without a
/// beacon.
pub(crate) fn mark(phase: Phase) {
    CURRENT.with(|current| {
        if let Some(Registration(beacon)) = current.borrow().as_ref() {
            beacon.store(phase as u8);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exiting_thread_unregisters_its_beacon() {
        let beacon = Arc::new(Beacon::default());
        let local = beacon.clone();
        std::thread::spawn(move || {
            install(local.clone());
            assert_eq!(Arc::weak_count(&local), 1);
        })
        .join()
        .unwrap();
        assert_eq!(Arc::weak_count(&beacon), 0);
    }

    #[test]
    fn a_beacon_reports_the_last_finished_phase() {
        let beacon = Arc::new(Beacon::default());
        beacon.start_tick();
        assert_eq!(beacon.progress().last_phase, None);
        install(Arc::clone(&beacon));
        mark(Phase::RandomTicks);
        assert_eq!(beacon.progress().last_phase, Some("random_ticks"));
        CURRENT.with(|current| *current.borrow_mut() = None);
        mark(Phase::Flush);
        assert_eq!(
            beacon.progress().last_phase,
            Some("random_ticks"),
            "a thread without a beacon records nothing"
        );
    }
}
