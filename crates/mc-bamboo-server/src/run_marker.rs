//! 运行标记：开服时在服务器目录里写一个小文件，约 30 秒更新一次「还活着」，正常停下就删掉。
//! 被杀、断电、看门狗强制退出的进程来不及删，下次打开时它还在，就知道上次没有好好停下，最后
//! 活着是几点、当时谁在线。
//!
//! 自己出错停下、或者有东西没存下的，标记也留着，写明是哪一种：界面关掉再开还看得到，下次
//! 开服才清掉。
//!
//! The run marker: a small file in the server directory, written at the start, refreshed about
//! every thirty seconds and removed by a proper stop. A process that was killed, lost its power
//! or was ended by the watchdog leaves it behind, and the next one to open the directory learns
//! that the last run did not end properly, when it was last alive and who was online.
//!
//! A server that stopped because of a failure, or with something not saved, keeps the marker with
//! that written in it, so the UI still shows it after being closed. The next start clears it.

use std::{
    fs::{self, OpenOptions},
    io::{self, Read as _, Write as _},
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard, PoisonError},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use chrono::{Local, TimeZone as _};
use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::timeline::{CrashReason, now_ms};

const FILE: &str = "bamboo-running.json";
/// 名单最多记这么多个。 / The most names written down.
const MAX_NAMES: usize = 200;
/// 崩溃报告在最后一次更新的前后这么久之内，才算是这次没的原因。
/// A crash report belongs to the end of a run when it is this close to the last sign of life.
const NEAR_THE_END: Duration = Duration::from_secs(120);

/// 上一次运行没有好好停下：怎么没的，什么时候。界面据此提醒，下次开服才清掉。
/// How the last run ended badly and when. The UI shows it until the next start.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BadEnd {
    pub reason: CrashReason,
    pub at_ms: u64,
}

/// 现在记着的上一次的问题。正在跑、好好停下的都是空的。
/// The problem of the last run on record; none while running or after a proper stop.
pub fn bad_end(server: &Path) -> Option<BadEnd> {
    read(&server.join(FILE))?.ended
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Marker {
    /// 只给人看：是哪个进程。 / For people to read: which process it was.
    pid: u32,
    /// 不知道时是 0。 / 0 when unknown.
    started_at_ms: u64,
    alive_at_ms: u64,
    online: Vec<String>,
    /// 空的是正在跑，或者跑着跑着没了。 / Empty while running, or when it vanished mid-run.
    ended: Option<BadEnd>,
}

/// 上一次运行是怎么没的，用来补记大事记。 / How the last run vanished, for the timeline.
#[derive(Debug, PartialEq)]
pub(crate) struct Lost {
    pub(crate) last_alive_ms: u64,
    pub(crate) reason: CrashReason,
    pub(crate) report: Option<String>,
    pub(crate) online: Vec<String>,
}

/// 看看上一次运行有没有留下没删的标记。只在确定没有别的进程在用这个目录时调用。`last_entry_ms`
/// 是大事记最后一条的时刻，那时也还活着。认出来之后标记改写成已经知道的样子，不会补记两次。
///
/// Look for a marker the last run did not remove. Call this only once no other process uses the
/// directory. `last_entry_ms` is the time of the last timeline entry, another sign of life. The
/// marker is rewritten as known, so it is not recorded twice.
pub(crate) fn recover(directory: &Path, last_entry_ms: u64) -> Option<Lost> {
    let path = directory.join(FILE);
    let mut marker = read(&path).filter(|marker| marker.ended.is_none())?;
    marker.alive_at_ms = marker.alive_at_ms.max(last_entry_ms);
    let near = Duration::from_millis(marker.alive_at_ms).saturating_sub(NEAR_THE_END);
    // 开服之前的报告是再上一次的：崩了马上重开、又被杀时，两次只隔几秒。
    // A report from before the start belongs to the run before: a crash, a quick restart and a
    // kill can be seconds apart.
    let since = near.max(Duration::from_millis(marker.started_at_ms));
    let report = latest_report(directory, UNIX_EPOCH + since);
    let reason = match &report {
        Some(report) if report.watchdog => CrashReason::Watchdog,
        Some(_) => CrashReason::Error,
        None => CrashReason::Killed,
    };
    let written = report.as_ref().map_or(0, |report| report.at_ms);
    let last_alive_ms = marker.alive_at_ms.max(written).min(now_ms());
    marker.ended = Some(BadEnd {
        reason,
        at_ms: last_alive_ms,
    });
    if let Err(error) = write(&path, &marker, false) {
        warn!(%error, path = %path.display(), "cannot update the run marker");
    }
    Some(Lost {
        last_alive_ms,
        reason,
        report: report.map(|report| report.name),
        online: marker.online,
    })
}

/// 正在跑的这一次的标记。 / The marker of the run going on.
pub(crate) struct RunMarker {
    path: PathBuf,
    /// 停下之后是空的，晚到的更新不会把它写回来。
    /// Empty once the run is over, so that a late refresh cannot bring it back.
    running: Mutex<Option<Marker>>,
    /// 上一次留下的问题；这次没开起来的话还给它。
    /// The problem the last run left, restored if this one does not get to start.
    before: Option<Marker>,
}

impl RunMarker {
    /// 开服了。这一次写到底，断电也留得住。
    /// The server is starting. This write goes all the way to the disk and survives a power cut.
    pub(crate) fn begin(directory: &Path) -> Self {
        let path = directory.join(FILE);
        let now = now_ms();
        let marker = Marker {
            pid: std::process::id(),
            started_at_ms: now,
            alive_at_ms: now,
            ..Marker::default()
        };
        let before = read(&path);
        if let Err(error) = write(&path, &marker, true) {
            warn!(%error, path = %path.display(), "cannot write the run marker; if this run is killed, the next one will not know");
        }
        Self {
            path,
            running: Mutex::new(Some(marker)),
            before,
        }
    }

    /// 还活着，在线的是这些人。写的时候可能等磁盘，不要在等不起的线程上调用。
    /// Still alive, with these players online. It may wait for the disk, so call it where that
    /// is fine.
    pub(crate) fn refresh(&self, mut online: Vec<String>) {
        online.truncate(MAX_NAMES);
        if let Some(marker) = &mut *self.lock() {
            marker.alive_at_ms = now_ms();
            marker.online = online;
            if let Err(error) = write(&self.path, marker, false) {
                tracing::debug!(%error, "cannot refresh the run marker");
            }
        }
    }

    /// 好好停下了。 / Stopped properly.
    pub(crate) fn clear(&self) {
        let mut running = self.lock();
        *running = None;
        self.remove();
    }

    /// 没开起来，和没开过一样。 / It never got to start: as if nobody had tried.
    pub(crate) fn abandon(&self) {
        let mut running = self.lock();
        *running = None;
        match &self.before {
            Some(before) => drop(write(&self.path, before, false)),
            None => self.remove(),
        }
    }

    /// 停得不正常，留着给界面看。 / Ended badly; keep it for the UI.
    pub(crate) fn keep(&self, reason: CrashReason) {
        let mut running = self.lock();
        let Some(mut marker) = running.take() else {
            return;
        };
        let at_ms = now_ms();
        marker.alive_at_ms = at_ms;
        marker.ended = Some(BadEnd { reason, at_ms });
        if let Err(error) = write(&self.path, &marker, true) {
            warn!(%error, path = %self.path.display(), "cannot keep the run marker");
        }
    }

    fn remove(&self) {
        // 删不掉（Windows 上可能正被扫描）就清空，空的等于没有。
        // If it cannot be removed (it may be being scanned on Windows), empty it: that counts as
        // gone.
        if let Err(error) = fs::remove_file(&self.path)
            && error.kind() != io::ErrorKind::NotFound
            && fs::write(&self.path, "").is_err()
        {
            warn!(%error, path = %self.path.display(), "cannot remove the run marker");
        }
    }

    fn lock(&self) -> MutexGuard<'_, Option<Marker>> {
        self.running.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// 从这次运行开始之后最新的崩溃报告。 / The newest crash report since a point in time.
pub(crate) struct Report {
    pub(crate) name: String,
    at_ms: u64,
    watchdog: bool,
}

/// `since` 以后写的崩溃报告里最新的一份。 / The newest crash report written after `since`.
pub(crate) fn latest_report(directory: &Path, since: SystemTime) -> Option<Report> {
    // Linux 的文件时刻按时钟中断走，比 `SystemTime::now` 晚几毫秒，刚写的看着会像更早。
    // File times on Linux follow the clock interrupt and trail `SystemTime::now` by a few
    // milliseconds, so a report just written can look older.
    let since = since - Duration::from_millis(20);
    let entries = fs::read_dir(directory.join("crash-reports")).ok()?;
    let (at, path) = entries
        .flatten()
        .filter(|entry| entry.file_name().to_string_lossy().starts_with("crash-"))
        .filter_map(|entry| Some((entry.metadata().ok()?.modified().ok()?, entry.path())))
        .filter(|(at, _)| *at >= since)
        .max()?;
    let mut head = [0; 64];
    let read = fs::File::open(&path).ok()?.read(&mut head).ok()?;
    Some(Report {
        name: path.file_name()?.to_str()?.to_owned(),
        at_ms: at.duration_since(UNIX_EPOCH).ok()?.as_millis() as u64,
        watchdog: String::from_utf8_lossy(&head[..read]).contains("Watchdog"),
    })
}

/// 日志里写给人看的本地时间。 / A local time for people reading the log.
pub(crate) fn local_time(ms: u64) -> String {
    let time = i64::try_from(ms).ok();
    time.and_then(|ms| Local.timestamp_millis_opt(ms).single())
        .map_or_else(
            || "unknown".to_owned(),
            |time| time.format("%Y-%m-%d %H:%M:%S").to_string(),
        )
}

/// 没有、或者是空的，返回 `None`。断电写坏了的也算没有好好停下，时刻用文件自己的。
/// `None` if missing or empty. One damaged by a power cut still tells of an unclean stop, at the
/// time of the file itself.
fn read(path: &Path) -> Option<Marker> {
    let bytes = fs::read(path).ok().filter(|bytes| !bytes.is_empty())?;
    serde_json::from_slice(&bytes).ok().or_else(|| {
        let modified = fs::metadata(path).ok()?.modified().ok()?;
        let at_ms = modified.duration_since(UNIX_EPOCH).ok()?.as_millis() as u64;
        Some(Marker {
            alive_at_ms: at_ms,
            ..Marker::default()
        })
    })
}

/// 就地改写，不先清空：中途被杀也不会留下半个文件。
/// Overwrite in place without emptying it first, so that a kill in between leaves no half file.
fn write(path: &Path, marker: &Marker, sync: bool) -> io::Result<()> {
    let text = serde_json::to_vec(marker)?;
    let mut file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)?;
    file.write_all(&text)?;
    file.set_len(text.len() as u64)?;
    if sync {
        file.sync_all()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    /// 刚写的一份。隔开几毫秒：有的系统文件时刻走得比钟慢一点。
    /// One written just now, a few milliseconds apart from everything else, because file times
    /// lag a little behind the clock on some systems.
    fn report(directory: &Path, name: &str, text: &str) {
        let pause = || std::thread::sleep(Duration::from_millis(20));
        pause();
        fs::create_dir_all(directory.join("crash-reports")).unwrap();
        fs::write(directory.join("crash-reports").join(name), text).unwrap();
        pause();
    }

    #[test]
    fn only_a_run_that_did_not_stop_properly_leaves_a_trace() {
        let directory = tempfile::tempdir().unwrap();
        let directory = directory.path();
        assert_eq!(recover(directory, 0), None);

        let marker = RunMarker::begin(directory);
        assert_eq!(bad_end(directory), None, "正在跑");
        marker.refresh(names(&["Steve"]));
        marker.clear();
        assert!(!directory.join(FILE).exists());
        // 迟到的更新不能把它写回来。 / A late refresh must not bring it back.
        marker.refresh(names(&["Steve"]));
        assert_eq!(recover(directory, 0), None);

        // 跑着跑着没了：没有人来删。 / Gone mid-run: nobody removed it.
        let marker = RunMarker::begin(directory);
        marker.refresh(names(&["Steve", "Alex"]));
        drop(marker);
        let recorded = now_ms();
        let lost = recover(directory, recorded).expect("标记还在");
        assert!(lost.last_alive_ms >= recorded, "记最后一件事时还活着");
        assert_eq!(lost.reason, CrashReason::Killed);
        assert_eq!(
            (lost.report, lost.online),
            (None, names(&["Steve", "Alex"]))
        );
        let known = bad_end(directory).expect("界面还要看");
        assert_eq!(known.reason, CrashReason::Killed);
        assert_eq!(known.at_ms, lost.last_alive_ms);
        assert_eq!(recover(directory, 0), None, "只补记一次");

        // 没开起来不算开过，之前的问题照旧。 / A failed start changes nothing.
        RunMarker::begin(directory).abandon();
        assert_eq!(bad_end(directory), Some(known));
        // 开起来又好好停下，才算过去了。 / A run that stops properly clears it.
        RunMarker::begin(directory).clear();
        assert_eq!(bad_end(directory), None);
        RunMarker::begin(directory).abandon();
        assert!(!directory.join(FILE).exists());
    }

    #[test]
    fn a_failure_stays_known_until_the_next_start() {
        let directory = tempfile::tempdir().unwrap();
        let directory = directory.path();
        let marker = RunMarker::begin(directory);
        marker.keep(CrashReason::Unsaved);
        marker.refresh(names(&["Late"]));
        assert_eq!(bad_end(directory).unwrap().reason, CrashReason::Unsaved);
        assert_eq!(recover(directory, 0), None, "当场已经记过了");
        let marker = RunMarker::begin(directory);
        assert_eq!(bad_end(directory), None);
        marker.clear();
    }

    #[test]
    fn a_report_written_at_the_end_says_why() {
        let directory = tempfile::tempdir().unwrap();
        let directory = directory.path();
        report(
            directory,
            "crash-old-server.txt",
            "---- Bamboo Crash Report ----",
        );
        let age = |name: &str, seconds| {
            let path = directory.join("crash-reports").join(name);
            let file = OpenOptions::new().write(true).open(path).unwrap();
            file.set_modified(SystemTime::now() - Duration::from_secs(seconds))
                .unwrap();
        };
        age("crash-old-server.txt", 3600);
        drop(RunMarker::begin(directory));
        assert_eq!(
            recover(directory, 0).unwrap().report,
            None,
            "一小时前的不算"
        );

        let marker = RunMarker::begin(directory);
        report(
            directory,
            "island-dead-1-server.txt",
            "---- Bamboo Island Death Report ----",
        );
        report(
            directory,
            "crash-1-server.txt",
            "---- Bamboo Server Watchdog ----\nTime: ",
        );
        drop(marker);
        let lost = recover(directory, 0).unwrap();
        assert_eq!(lost.reason, CrashReason::Watchdog);
        assert_eq!(lost.report.as_deref(), Some("crash-1-server.txt"));

        // 马上又开、又被杀：几秒前那份是上一次的。
        // Started again at once and killed: the report from seconds ago is the last run's.
        age("crash-1-server.txt", 3);
        drop(RunMarker::begin(directory));
        let killed = recover(directory, 0).unwrap();
        assert_eq!((killed.reason, killed.report), (CrashReason::Killed, None));

        let marker = RunMarker::begin(directory);
        report(
            directory,
            "crash-2-server.txt",
            "---- Bamboo Crash Report ----\n",
        );
        drop(marker);
        let lost = recover(directory, 0).unwrap();
        assert_eq!(lost.reason, CrashReason::Error);
        assert_eq!(lost.report.as_deref(), Some("crash-2-server.txt"));

        // 标记写坏了，不知道几点开的：前后两分钟里的照样算。
        // A damaged marker does not say when it started; a report close to it still counts.
        fs::write(directory.join(FILE), [0; 40]).unwrap();
        assert_eq!(recover(directory, 0).unwrap().reason, CrashReason::Error);
    }

    /// 断电可能留下一段零；文件短了、长了都要读得回来。
    /// A power cut may leave zeroes, and a shorter list must not leave the end of a longer one.
    #[test]
    fn a_damaged_marker_still_tells_and_an_empty_one_does_not() {
        let directory = tempfile::tempdir().unwrap();
        let directory = directory.path();
        fs::write(directory.join(FILE), [0; 40]).unwrap();
        let lost = recover(directory, 0).expect("写坏了也算没停好");
        assert!(lost.last_alive_ms > 0 && lost.online.is_empty());
        fs::write(directory.join(FILE), "").unwrap();
        assert_eq!(recover(directory, 0), None);

        let marker = RunMarker::begin(directory);
        marker.refresh((0..300).map(|n| format!("Player{n}")).collect());
        assert_eq!(read(&directory.join(FILE)).unwrap().online.len(), MAX_NAMES);
        marker.refresh(names(&["Solo"]));
        assert_eq!(
            read(&directory.join(FILE)).unwrap().online,
            names(&["Solo"])
        );
    }
}
