//! 开着服备份世界：定时的和现在就要的走同一条路，同一时刻只做一份。
//!
//! 先让世界线程把一切落盘并停住运行中的写盘，再把世界目录压成 ZIP，读完就恢复。
//! 期间游戏照常推进。强制保存会让这一份作废，马上重来；关服会让它停手，不留半个文件。
//!
//! Backs up the world of a running server. Scheduled backups and one wanted now take the same
//! path, one at a time.
//!
//! The world thread first puts everything on disk and pauses run-time writes; the world directory
//! is zipped and writes resume. The game keeps ticking. A forced save voids that copy and it
//! starts over at once; a shutdown stops it without leaving half a file.

use super::*;
use mc_bamboo_game::{
    Inbound, InboundSender,
    save_session::{BackupHold, BackupRequest},
};
use std::{
    sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc},
    thread,
    time::{Duration, Instant},
};
use tokio::sync::OwnedMutexGuard;
use tokio_util::sync::CancellationToken;
use tracing::{debug, info, warn};

use crate::timeline::Event;

/// 从来没有备份过的世界，有人玩够这么久才做第一份。
///
/// A world without any backup gets its first one after this much play.
const FIRST_DELAY: Duration = Duration::from_secs(30 * 60);
/// 失败之后隔多久再试。 / Delay before retrying a failure.
const RETRY: Duration = Duration::from_secs(10 * 60);
const POLL: Duration = Duration::from_secs(5);
/// 世界线程落盘的时限。 / Limit on the world thread's save.
const SAVE_LIMIT: Duration = Duration::from_secs(5 * 60);
/// 被强制保存打断的，最多这么多次。 / Attempts at a backup that forced saves keep voiding.
const ATTEMPTS: usize = 3;

pub(crate) struct Schedule {
    pub(crate) server_dir: PathBuf,
    pub(crate) world: String,
    /// 零是不定时做。 / Zero makes none on schedule.
    pub(crate) interval: Duration,
    pub(crate) keep: usize,
}

/// 一次运行的在线备份。 / The online backups of one run.
pub(crate) struct Online {
    schedule: Schedule,
    inbox: InboundSender,
    /// 要关服了，或者已经关了。 / The server is shutting down, or has.
    stop: CancellationToken,
    /// 正在做一份的人拿着它，关服等它放开。 / Held by whoever makes a backup; shutdown waits.
    busy: Arc<tokio::sync::Mutex<()>>,
    clock: Mutex<Clock>,
}

/// 定时用的。 / What the schedule goes by.
#[derive(Default)]
struct Clock {
    /// 这个世界最近一份是什么时候的，手动的也算。 / The world's latest backup of any kind.
    last: Option<u64>,
    played: Duration,
    /// 上一份之后有人玩过。 / Somebody played since the last one.
    active: bool,
    retry_at: Option<(Instant, SystemTime)>,
    /// 上次记进大事记的失败，同一个原因不反复记。
    /// The failure last recorded in the timeline; the same one is not repeated.
    failed: Option<String>,
}

/// 自动备份怎么安排的。 / How automatic backups are set up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Plan {
    pub interval: Duration,
    pub keep: usize,
    /// 最早什么时候，那之后有人玩过才真的做；不定时做时是空的。
    /// The earliest time of the next one, made only if somebody has played; empty when off.
    pub next_at_ms: Option<u64>,
}

/// 占住了，马上可以做的一份备份。 / A backup ready to be made, with nobody else making one.
pub struct OnlineBackup {
    online: Arc<Online>,
    _busy: OwnedMutexGuard<()>,
}

/// 放开写盘，不管备份怎么结束。 / Resume writes however the backup ends.
struct Release(Arc<BackupHold>);

impl Drop for Release {
    fn drop(&mut self) {
        self.0.release();
    }
}

impl Online {
    pub(crate) fn new(schedule: Schedule, inbox: InboundSender) -> Arc<Self> {
        Arc::new(Self {
            schedule,
            inbox,
            stop: CancellationToken::new(),
            busy: Arc::default(),
            clock: Mutex::default(),
        })
    }

    /// 起定时的那条线程；不定时做就不起。`online` 报告此刻有没有玩家在线，`report` 收下要记进
    /// 大事记的成败。
    ///
    /// Start the schedule thread, unless nothing is scheduled. `online` tells whether anybody is
    /// playing; `report` takes the outcomes that belong in the timeline.
    pub(crate) fn start(
        self: &Arc<Self>,
        online: impl Fn() -> bool + Send + 'static,
        report: impl Fn(&Event) + Send + 'static,
    ) -> io::Result<Option<thread::JoinHandle<()>>> {
        if self.schedule.interval.is_zero() {
            return Ok(None);
        }
        let backups = Arc::clone(self);
        thread::Builder::new()
            .name("bamboo-backup".to_owned())
            .spawn(move || backups.keep_schedule(online, report))
            .map(Some)
    }

    /// 让正在做的停手，等它收拾干净；之后不再接新的。
    /// Stop a backup in progress and wait until it has cleaned up; no new one starts afterwards.
    pub(crate) async fn finish(&self, schedule: Option<thread::JoinHandle<()>>) {
        self.stop.cancel();
        if let Some(schedule) = schedule {
            // 它可能正在两次检查之间等着。 / It may be waiting between two checks.
            schedule.thread().unpark();
            let _ = tokio::task::spawn_blocking(move || schedule.join()).await;
        }
        drop(self.busy.lock().await);
    }

    /// 准备做一份。已经在做、正在关服、世界名对不上时说清楚。`expected` 是写给用户看的世界名。
    /// Get ready to make one, or say why not: one is being made, the server is stopping, or the
    /// world is not the `expected` one the user was shown.
    pub(crate) fn claim(self: &Arc<Self>, expected: Option<&str>) -> io::Result<OnlineBackup> {
        let world = &self.schedule.world;
        if let Some(name) = expected.filter(|name| name != world) {
            return Err(invalid(
                &format!("正在跑的世界是「{world}」，不是「{name}」。刷新一下再备份。"),
                &format!(
                    "The running world is \"{world}\", not \"{name}\". Refresh and try again."
                ),
            ));
        }
        let busy = Arc::clone(&self.busy).try_lock_owned().map_err(|_| {
            Reason::error(
                io::ErrorKind::ResourceBusy,
                "已经在备份了，等它做完。",
                "A backup is already being made. Wait for it to finish.",
            )
        })?;
        if self.stop.is_cancelled() {
            return Err(stopping());
        }
        Ok(OnlineBackup {
            online: Arc::clone(self),
            _busy: busy,
        })
    }

    pub(crate) fn plan(&self) -> Plan {
        let Schedule { interval, keep, .. } = self.schedule;
        let clock = self.clock();
        let next = (!interval.is_zero()).then(|| {
            let now = SystemTime::now();
            let due = match clock.last {
                None => now + FIRST_DELAY.min(interval).saturating_sub(clock.played),
                Some(ms) => SystemTime::UNIX_EPOCH + Duration::from_millis(ms) + interval,
            };
            let retry = clock.retry_at.map_or(now, |(_, at)| at);
            due.max(retry).max(now)
        });
        Plan {
            interval,
            keep,
            next_at_ms: next.map(millis),
        }
    }

    fn clock(&self) -> MutexGuard<'_, Clock> {
        self.clock.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn keep_schedule(self: Arc<Self>, online: impl Fn() -> bool, report: impl Fn(&Event)) {
        let schedule = &self.schedule;
        remove_leftovers(&schedule.server_dir);
        self.clock().last = newest(schedule);
        while wait(POLL, &self.stop) {
            {
                let mut clock = self.clock();
                if online() {
                    clock.active = true;
                    clock.played += POLL;
                }
                let interval = schedule.interval;
                if !due(
                    clock.last,
                    clock.played,
                    clock.active,
                    interval,
                    SystemTime::now(),
                ) || clock.retry_at.is_some_and(|(at, _)| Instant::now() < at)
                {
                    continue;
                }
            }
            // 有人正好在手动备份：做完就算有了。 / Someone is making one by hand, which counts.
            let Ok(backup) = self.claim(None) else {
                continue;
            };
            let began = Instant::now();
            let made = backup.make(true, &mut ());
            if made.is_err() && self.stop.is_cancelled() {
                return;
            }
            if let Some(event) = self.settle(&made) {
                report(&event);
            }
            match made {
                Ok(file) => {
                    info!(file = %file.name, bytes = file.size, seconds = began.elapsed().as_secs_f32(), "automatic world backup finished");
                    if let Err(error) = prune(schedule) {
                        warn!(%error, "could not remove old automatic backups");
                    }
                }
                Err(error) => {
                    warn!(%error, retry_minutes = RETRY.as_secs() / 60, "automatic world backup failed");
                }
            }
        }
    }

    /// 做成了一份，手动的也算：下一份从它重新算，之后再坏要重新记。
    /// One was made, by hand or not: the next counts from it, and a failure after it is news again.
    fn succeeded(&self, created_at_ms: u64) {
        let mut clock = self.clock();
        clock.last = Some(created_at_ms);
        clock.active = false;
        clock.retry_at = None;
        clock.failed = None;
    }

    /// 定下次什么时候，返回要记的事：成了都记，同一个原因一直不成只记头一次。
    /// Set the time of the next one and return what to record: every success, but a failure that
    /// repeats for the same reason only once.
    fn settle(&self, made: &io::Result<BackupInfo>) -> Option<Event> {
        let Err(error) = made else {
            return Some(Event::backup(true, made));
        };
        let mut clock = self.clock();
        clock.retry_at = Some((Instant::now() + RETRY, SystemTime::now() + RETRY));
        // 还剩多少空间每次都不一样，不算另一个原因。
        // The free space differs every time and does not make another reason.
        let reason = Reason::of(error)
            .en
            .replace(|c: char| c.is_ascii_digit(), "");
        let told = clock
            .failed
            .replace(reason.clone())
            .is_some_and(|last| last == reason);
        (!told).then(|| Event::backup(true, made))
    }
}

impl OnlineBackup {
    /// 做一份手动的，不会被自动清理。 / Make one by hand, which is never pruned.
    pub fn run(self, watch: &mut dyn Watch) -> io::Result<BackupInfo> {
        let made = self.make(false, watch);
        if let Ok(file) = &made {
            info!(file = %file.name, bytes = file.size, "world backup finished");
        }
        made
    }

    fn make(&self, auto: bool, watch: &mut dyn Watch) -> io::Result<BackupInfo> {
        let Online { schedule, stop, .. } = &*self.online;
        remove_leftovers(&schedule.server_dir);
        let mut attempt = 1;
        loop {
            match self.attempt(auto, watch) {
                Ok(file) => {
                    self.online.succeeded(file.created_at_ms);
                    return Ok(file);
                }
                Err(_) if stop.is_cancelled() => return Err(stopping()),
                Err(error)
                    if error.kind() == io::ErrorKind::Interrupted
                        && !watch.cancelled()
                        && attempt < ATTEMPTS =>
                {
                    info!(
                        attempt,
                        "the world was saved during the backup, starting over"
                    );
                    attempt += 1;
                }
                Err(error) => return Err(error),
            }
        }
    }

    fn attempt(&self, auto: bool, watch: &mut dyn Watch) -> io::Result<BackupInfo> {
        let Online {
            schedule,
            inbox,
            stop,
            ..
        } = &*self.online;
        let Schedule {
            server_dir, world, ..
        } = schedule;
        watch.step(Step::Saving);
        if !safe_name(world) || excluded(world) {
            return Err(bad_world_name());
        }
        let whole = directory_size(&server_dir.join(world));
        require_space(server_dir, whole)?;
        let hold = Arc::new(BackupHold::default());
        let _release = Release(Arc::clone(&hold));
        let (ready, saved) = mpsc::channel();
        inbox
            .send(Inbound::Backup(BackupRequest {
                hold: Arc::clone(&hold),
                ready: Box::new(move |ok| {
                    let _ = ready.send(ok);
                }),
            }))
            .map_err(|_| stopping())?;
        // 被打断了没有。世界线程先说作废、再动文件，所以读完之后看一眼就作数。
        // Whether it was cut short. The world thread voids the copy before it touches a file, so
        // one look after the last read settles it.
        let standing = || {
            if stop.is_cancelled() {
                Err(stopping())
            } else if hold.broken() {
                Err(Reason::error(
                    io::ErrorKind::Interrupted,
                    "备份时世界一直被强制保存打断，过一会儿再试",
                    "Forced saves of the world kept interrupting the backup; try again later",
                ))
            } else {
                Ok(())
            }
        };
        let deadline = Instant::now() + SAVE_LIMIT;
        loop {
            match saved.recv_timeout(Duration::from_millis(200)) {
                Ok(true) => break,
                Ok(false) => {
                    return Err(Reason::error(
                        io::ErrorKind::Other,
                        "世界没能完整存盘，日志里写着原因",
                        "The world could not be saved completely; the log says why",
                    ));
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => return Err(stopping()),
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if watch.cancelled() {
                        return Err(cancelled());
                    }
                    standing()?;
                    if Instant::now() >= deadline {
                        return Err(Reason::error(
                            io::ErrorKind::TimedOut,
                            "等了五分钟世界还没存完",
                            "The world was not saved within five minutes",
                        ));
                    }
                }
            }
        }
        debug!(world, "the world is on disk, writing the backup");
        let server = root(server_dir)?;
        let source = child(&server, world)?;
        let level = regular(&source, "level.dat")?;
        if let Err(e) = server.create_dir(BACKUPS)
            && e.kind() != io::ErrorKind::AlreadyExists
        {
            return Err(e);
        }
        let backups = child(&server, BACKUPS)?;
        let prefix = if auto { AUTO_PREFIX } else { "bamboo-" };
        let name = format!("{prefix}{}-{}.zip", now_ms()?, Uuid::new_v4().simple());
        archive(
            &server,
            &source,
            &backups,
            world,
            name,
            level,
            whole,
            watch,
            Some(&standing),
        )
    }
}

fn stopping() -> io::Error {
    Reason::error(
        io::ErrorKind::ConnectionAborted,
        "服务器停了，备份没有做完",
        "The server stopped before the backup was done",
    )
}

fn millis(time: SystemTime) -> u64 {
    time.duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |passed| passed.as_millis() as u64)
}

/// 等 `time` 那么久；中途要停就马上返回假。
/// Wait for `time`; false at once when asked to stop.
fn wait(time: Duration, stop: &CancellationToken) -> bool {
    let until = Instant::now() + time;
    loop {
        if stop.is_cancelled() {
            return false;
        }
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return true;
        }
        thread::park_timeout(left);
    }
}

/// 上次备份之后有人玩过、而且过了间隔才备份。关服期间的时间也算，经常短时间开服的
/// 服主同样能按天备份。
///
/// Due once somebody played since the last backup and the interval passed. Time while
/// stopped counts, so servers that run in short sessions still get daily backups.
fn due(
    last: Option<u64>,
    played: Duration,
    active: bool,
    interval: Duration,
    now: SystemTime,
) -> bool {
    if !active {
        return false;
    }
    match last {
        None => played >= FIRST_DELAY.min(interval),
        Some(ms) => {
            now.duration_since(SystemTime::UNIX_EPOCH + Duration::from_millis(ms))
                // 系统时间往回拨过：当作到期，不然会一直不备份。
                // The clock went back: treat as due rather than never backing up.
                .map_or(true, |passed| passed >= interval)
        }
    }
}

fn newest(schedule: &Schedule) -> Option<u64> {
    list(&schedule.server_dir)
        .ok()?
        .into_iter()
        .filter(|file| file.world == schedule.world)
        .map(|file| file.created_at_ms)
        .max()
}

/// 只删这个世界多出来的自动备份，从最旧的删起。
///
/// Delete only this world's surplus automatic backups, oldest first.
fn prune(schedule: &Schedule) -> io::Result<()> {
    let backups = child(&root(&schedule.server_dir)?, BACKUPS)?;
    let mut files = Vec::new();
    for entry in backups.entries()? {
        let Ok(name) = entry?.file_name().into_string() else {
            continue;
        };
        if !name.starts_with(AUTO_PREFIX) {
            continue;
        }
        if let Some(ms) = timestamp(&name)
            && let Ok(info) =
                regular(&backups, &name).and_then(|mut file| inspect(&mut file, name, ms))
            && info.world == schedule.world
        {
            files.push((ms, info.name));
        }
    }
    files.sort_unstable_by(|a, b| b.cmp(a));
    for (_, name) in files.into_iter().skip(schedule.keep) {
        backups.remove_file(&name)?;
        info!(file = %name, "removed an old automatic backup");
    }
    Ok(())
}

/// 上次被强行结束时留下的半份备份。这个目录同一时刻只做一份，动手之前删它是安全的。
///
/// Half-written archives from a killed run. A directory has one backup made at a time, so removing
/// them before one begins is safe.
pub(super) fn remove_leftovers(server_dir: &Path) {
    let Ok(backups) = root(server_dir).and_then(|dir| child(&dir, BACKUPS)) else {
        return;
    };
    let Ok(entries) = backups.entries() else {
        return;
    };
    for name in entries
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
    {
        let ours = name
            .strip_prefix('.')
            .and_then(|name| name.strip_suffix(".part"))
            .is_some_and(|id| id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()));
        if ours && let Err(error) = backups.remove_file(&name) {
            warn!(%error, file = %name, "could not remove an unfinished backup");
        }
    }
}

#[cfg(test)]
#[path = "online_tests.rs"]
mod tests;
