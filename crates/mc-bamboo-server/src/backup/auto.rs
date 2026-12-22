//! 开服时的定时世界备份。
//!
//! 先让世界线程把一切落盘并停住运行中的写盘，再把世界目录压成 ZIP，读完就恢复。
//! 期间游戏照常推进。强制保存或关服会让这一份作废，过几分钟重来。
//!
//! Scheduled world backups while the server runs. The world thread first puts everything
//! on disk and pauses run-time writes; the world directory is zipped and writes resume.
//! The game keeps ticking. A forced save or shutdown voids that copy and it is retried.

use super::*;
use mc_bamboo_game::{
    Inbound, InboundSender,
    save_session::{BackupHold, BackupRequest},
};
use std::{
    path::PathBuf,
    sync::{Arc, mpsc},
    thread,
    time::{Duration, Instant},
};
use tokio_util::sync::CancellationToken;
use tracing::{debug, info, warn};

/// 从来没有备份过的世界，有人玩够这么久才做第一份。
///
/// A world without any backup gets its first one after this much play.
const FIRST_DELAY: Duration = Duration::from_secs(30 * 60);
/// 失败之后隔多久再试。 / Delay before retrying a failure.
const RETRY: Duration = Duration::from_secs(10 * 60);
const POLL: Duration = Duration::from_secs(5);
/// 世界线程落盘的时限。 / Limit on the world thread's save.
const SAVE_LIMIT: Duration = Duration::from_secs(5 * 60);
/// 备份之外至少留出的磁盘空间。 / Disk space kept free besides the backup.
pub(super) const RESERVE: u64 = 1 << 30;

pub(crate) struct Schedule {
    pub(crate) server_dir: PathBuf,
    pub(crate) world: String,
    pub(crate) interval: Duration,
    pub(crate) keep: usize,
}

/// 放开写盘，不管备份怎么结束。 / Resume writes however the backup ends.
struct Release(Arc<BackupHold>);

impl Drop for Release {
    fn drop(&mut self) {
        self.0.release();
    }
}

/// 定时线程。`online` 报告此刻有没有玩家在线。停它要先取消 `stop`，再 `unpark` 这条线程，
/// 它才会马上从两次检查之间的等待里醒来。
///
/// The schedule thread; `online` tells whether anybody is playing. To stop it, cancel `stop`
/// and then unpark the thread, which wakes it from the wait between two checks.
pub(crate) fn start(
    schedule: Schedule,
    inbox: InboundSender,
    online: impl Fn() -> bool + Send + 'static,
    stop: CancellationToken,
) -> io::Result<thread::JoinHandle<()>> {
    thread::Builder::new()
        .name("bamboo-backup".to_owned())
        .spawn(move || run(&schedule, &inbox, online, &stop))
}

fn run(
    schedule: &Schedule,
    inbox: &InboundSender,
    online: impl Fn() -> bool,
    stop: &CancellationToken,
) {
    remove_leftovers(&schedule.server_dir);
    let mut last = newest(schedule);
    let mut played = Duration::ZERO;
    let mut active = false;
    let mut retry_at: Option<Instant> = None;
    while wait(POLL, stop) {
        if online() {
            active = true;
            played += POLL;
        }
        if !due(last, played, active, schedule.interval, SystemTime::now())
            || retry_at.is_some_and(|at| Instant::now() < at)
        {
            continue;
        }
        let began = Instant::now();
        match back_up(schedule, inbox, stop) {
            Ok(file) => {
                info!(file = %file.name, bytes = file.size, seconds = began.elapsed().as_secs_f32(), "automatic world backup finished");
                last = Some(file.created_at_ms);
                active = false;
                retry_at = None;
                if let Err(error) = prune(schedule) {
                    warn!(%error, "could not remove old automatic backups");
                }
            }
            Err(_) if stop.is_cancelled() => return,
            Err(error) => {
                warn!(%error, retry_minutes = RETRY.as_secs() / 60, "automatic world backup failed");
                retry_at = Some(Instant::now() + RETRY);
            }
        }
    }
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

fn back_up(
    schedule: &Schedule,
    inbox: &InboundSender,
    stop: &CancellationToken,
) -> io::Result<BackupInfo> {
    let Schedule {
        server_dir, world, ..
    } = schedule;
    if !safe_name(world) || excluded(world) {
        return Err(invalid("level-name 必须是单个安全的世界目录名"));
    }
    let needed = directory_size(&server_dir.join(world)).saturating_add(RESERVE);
    if let Some(free) = free_space(server_dir)
        && free < needed
    {
        return Err(io::Error::new(
            io::ErrorKind::StorageFull,
            format!(
                "磁盘空间不够：需要约 {} MiB，剩余 {} MiB",
                needed >> 20,
                free >> 20
            ),
        ));
    }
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
        .map_err(|_| interrupted())?;
    let deadline = Instant::now() + SAVE_LIMIT;
    loop {
        match saved.recv_timeout(Duration::from_millis(200)) {
            Ok(true) => break,
            Ok(false) => return Err(io::Error::other("世界没能完整落盘")),
            Err(mpsc::RecvTimeoutError::Disconnected) => return Err(interrupted()),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if stop.is_cancelled() || hold.broken() {
                    return Err(interrupted());
                }
                if Instant::now() >= deadline {
                    return Err(io::Error::new(io::ErrorKind::TimedOut, "等世界落盘超时"));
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
    let name = format!("{AUTO_PREFIX}{}-{}.zip", now_ms()?, Uuid::new_v4().simple());
    archive(
        &server,
        &source,
        &backups,
        world,
        name,
        level,
        true,
        &|| stop.is_cancelled() || hold.broken(),
    )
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

/// 上次被强行结束时留下的半份备份。开着服时只有这条线程写备份，删它是安全的。
///
/// Half-written archives from a killed run. Only this thread writes backups while the
/// server holds the world, so removing them is safe.
fn remove_leftovers(server_dir: &Path) {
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

fn directory_size(path: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(path) else {
        return 0;
    };
    entries
        .flatten()
        .map(|entry| match entry.metadata() {
            Ok(meta) if meta.is_dir() => directory_size(&entry.path()),
            Ok(meta) => meta.len(),
            Err(_) => 0,
        })
        .sum()
}

/// 服务器目录所在磁盘的剩余空间；查不到时不拦。
///
/// Free space on the server directory's disk; unknown never blocks a backup.
pub(super) fn free_space(path: &Path) -> Option<u64> {
    let path = path.canonicalize().ok()?;
    #[cfg(unix)]
    {
        let stat = rustix::fs::statvfs(&path).ok()?;
        Some(stat.f_bavail.saturating_mul(stat.f_frsize))
    }
    #[cfg(not(unix))]
    {
        let text = path.to_string_lossy();
        let plain = Path::new(text.strip_prefix(r"\\?\").unwrap_or(&text)).to_path_buf();
        let disks = sysinfo::Disks::new_with_refreshed_list().ok()?;
        disks
            .iter()
            .filter(|disk| plain.starts_with(disk.mount_point()))
            .max_by_key(|disk| disk.mount_point().as_os_str().len())
            .map(sysinfo::Disk::available_space)
    }
}

#[cfg(test)]
#[path = "auto_tests.rs"]
mod tests;
