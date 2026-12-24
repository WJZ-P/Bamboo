//! 把一份备份换成当前世界。先完整解到旁边的临时目录并核对，再和当前世界互换名字；当前世界
//! 只改名，从不删除，中途失败或断电时它一直都在。
//!
//! Put one snapshot in place of the current world. It is fully extracted and checked next to
//! the world first and only then trades names with it. The current world is renamed, never
//! deleted, and survives a failure or power loss at any point.

use super::*;
use mc_bamboo_storage::world_dir::{LevelSource, WorldDir, load_level_data};
use std::collections::BTreeSet;

/// 正在解压的目录，随时可以删。 / Being extracted; safe to delete at any time.
const STAGING: &str = ".bamboo-restore-part";
/// 已经完整、等着换上去的世界，后面接世界名。只有系统不能一步互换两个目录时才用到。
///
/// Complete and waiting to become the world named after it. Only used where the system cannot
/// swap two directories in one step.
const READY: &str = ".bamboo-restore-ready-";
/// 同一时间只许一个恢复。 / Allows one restore at a time.
const LOCK: &str = ".restore.lock";

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RestoreInfo {
    /// 换掉的世界（`level-name`），内容现在来自备份。 / The world now holding the snapshot.
    pub world: String,
    /// 备份的是哪个世界，可能和 `world` 不同。 / The world the snapshot was taken of.
    pub source: String,
    /// 原来的世界改成了服务器目录下的这个名字；本来就没有世界时为空。
    ///
    /// What the previous world is called now, inside the server directory; empty when there was
    /// no world.
    pub kept: Option<String>,
    pub files: usize,
    pub uncompressed_bytes: u64,
}

/// 恢复 `backups/` 里的一份备份。它总是放进配置里的 `level-name`，和备份的世界名无关，这样
/// 接着开服打开的就是它。`expected` 是界面上写给用户看的世界名，对不上就不动手。
///
/// Restore one archive of `backups/`. It always goes into the configured `level-name`,
/// whatever world it was taken of, so that the next start opens it. `expected` is the world
/// name the user was shown; a mismatch changes nothing.
pub fn restore(
    server_dir: &Path,
    name: &str,
    expected: Option<&str>,
    watch: &mut dyn Watch,
) -> io::Result<RestoreInfo> {
    let world = crate::config_files::read(server_dir)?.official.level_name;
    if expected.is_some_and(|name| name != world) {
        return Err(invalid(
            "世界名称已有更新，请到设置页重新读取后再恢复。",
            "The world name has changed. Reload the settings page before restoring.",
        ));
    }
    if !safe_name(&world) || excluded(&world) {
        return Err(bad_world_name());
    }
    let (backups, file, info) = listed(server_dir, name)?;
    let server = root(server_dir)?;
    let mut options = OpenOptions::new();
    options
        .write(true)
        .create(true)
        .truncate(false)
        .follow(FollowSymlinks::No);
    let only = backups.open_with(LOCK, &options)?.into_std();
    only.try_lock().map_err(|e| {
        Reason::before(
            "另一个恢复还没做完",
            "Another restore is still running",
            &e.into(),
        )
    })?;
    finish(server_dir, &world)?;

    let current = Current::open(&server, &world)?;
    let staged = Staging::new(&server)?;
    let files = staged.extract(server_dir, file, &info, watch)?;
    staged.check(server_dir)?;

    if let Some(current) = &current {
        current.unchanged(&server, &world)?;
    } else if exists(&server, &world)? {
        return Err(invalid(
            "恢复期间有别的程序建了这个世界，没有恢复。",
            "Another program created this world during the restore. Nothing was restored.",
        ));
    }
    // 换上去之后就不能反悔了。 / There is no going back once it is in place.
    if watch.cancelled() {
        return Err(cancelled());
    }
    let kept = current.is_some().then(|| kept_name(&server, &world));
    let kept = kept.transpose()?;
    // Windows 上里面有文件开着的目录改不了名，换之前放开。服务器要是抢在这时打开了世界，
    // 改名会失败，什么都不会变。
    // Windows cannot rename a directory with an open file inside, so let go first. If a server
    // opened the world at this moment the rename fails and nothing changes.
    #[cfg(windows)]
    drop(current);
    staged.replace(&world, kept.as_deref())?;
    #[cfg(not(windows))]
    drop(current);
    tracing::warn!(
        backup = name,
        world,
        kept = kept.as_deref().unwrap_or("-"),
        "restored a world backup; the previous world was renamed and kept"
    );
    Ok(RestoreInfo {
        world,
        source: info.world,
        kept,
        files: files.files,
        uncompressed_bytes: files.uncompressed_bytes,
    })
}

/// 上次恢复在两次改名之间断掉时，把已经解好的世界换上去。开服前也要调用，不然会当成没有
/// 世界，另建一个新的。
///
/// Finish a restore that was cut off between its two renames. Also called before a start,
/// which would otherwise find no world and create a new one.
pub(crate) fn finish(server_dir: &Path, world: &str) -> io::Result<()> {
    let ready = format!("{READY}{world}");
    // 平时没有这个目录，别为它多开句柄。 / Usually absent; avoid opening handles for it.
    if !server_dir.join(&ready).is_dir() {
        return Ok(());
    }
    let server = root(server_dir)?;
    if exists(&server, world)? {
        return Ok(());
    }
    server.rename(&ready, &server, world)?;
    sync(&server)?;
    tracing::warn!(world, "finished a world restore that was interrupted");
    Ok(())
}

fn exists(dir: &Dir, name: &str) -> io::Result<bool> {
    match dir.symlink_metadata(name) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

/// 目录项落盘。Windows 上打不开目录来刷。 / Persist directory entries; not possible on Windows.
fn sync(_dir: &Dir) -> io::Result<()> {
    #[cfg(unix)]
    _dir.open(".")?.sync_all()?;
    Ok(())
}

/// 当前世界和它的会话锁。从没开过服的世界没有锁文件，也就没有人开着它。
///
/// The current world and its session lock. A world that was never opened has no lock file,
/// and so nobody has it open.
struct Current {
    lock: Option<(std::fs::File, (u64, u64))>,
}

impl Current {
    fn open(server: &Dir, world: &str) -> io::Result<Option<Self>> {
        if !exists(server, world)? {
            return Ok(None);
        }
        let dir = child(server, world).map_err(|e| {
            Reason::before(
                "当前世界的目录不能恢复",
                "The folder of the current world cannot be restored",
                &e,
            )
        })?;
        let lock = match regular(&dir, "session.lock") {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Some(Self { lock: None })),
            Err(e) => return Err(e),
        };
        let id = identity(&lock.metadata()?);
        let lock = lock.into_std();
        lock.try_lock().map_err(|e| {
            Reason::before(
                "这个世界正被服务器或别的程序打开着，请先停服再恢复",
                "This world is open in a server or another program; stop the server first",
                &e.into(),
            )
        })?;
        Ok(Some(Self {
            lock: Some((lock, id)),
        }))
    }

    /// 解压期间世界没有被人打开过。 / Nobody opened the world during the extraction.
    fn unchanged(&self, server: &Dir, world: &str) -> io::Result<()> {
        let now = match regular(&child(server, world)?, "session.lock") {
            Ok(file) => Some(identity(&file.metadata()?)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        if now != self.lock.as_ref().map(|(_, id)| *id) {
            return Err(invalid(
                "恢复期间有别的程序打开过这个世界，没有恢复。",
                "Another program opened this world during the restore. Nothing was restored.",
            ));
        }
        Ok(())
    }
}

/// `world-before-restore-20261223-041530`，没有被占用的一个。 / A free name for the old world.
fn kept_name(server: &Dir, world: &str) -> io::Result<String> {
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let first = format!("{world}-before-restore-{stamp}");
    let mut name = first.clone();
    for number in 2.. {
        if !exists(server, &name)? {
            break;
        }
        name = format!("{first}-{number}");
    }
    Ok(name)
}

/// 旁边的临时目录；没换上去就删掉。 / The directory next to the world, removed unless used.
struct Staging<'a> {
    server: &'a Dir,
}

impl Drop for Staging<'_> {
    fn drop(&mut self) {
        match self.server.remove_dir_all(STAGING) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                tracing::warn!(%error, path = STAGING, "could not remove an unfinished restore");
            }
            _ => {}
        }
    }
}

impl<'a> Staging<'a> {
    fn new(server: &'a Dir) -> io::Result<Self> {
        // 上次断电留下的半份。 / Half a copy left behind by a power loss.
        if exists(server, STAGING)? {
            server.remove_dir_all(STAGING).map_err(|e| {
                Reason::before(
                    "清不掉上次没做完的恢复",
                    "Cannot clear away an earlier unfinished restore",
                    &e,
                )
            })?;
        }
        server.create_dir(STAGING)?;
        Ok(Self { server })
    }

    /// 解压并核对每个文件的长度和 CRC，写完就落盘。
    ///
    /// Extract, checking every length and CRC, with each file synced once written.
    fn extract(
        &self,
        server_dir: &Path,
        file: File,
        info: &BackupInfo,
        watch: &mut dyn Watch,
    ) -> io::Result<BackupCheck> {
        let dir = child(self.server, STAGING)?;
        let mut dirs = BTreeSet::new();
        let enough = |total: u64| require_space(server_dir, total);
        let mut create = |path: &str, directory: bool| {
            // `read` 已经查过每一段名字，不会有 `..`、绝对路径和盘符；cap-std 再保证不越出
            // 这个目录。备份里的符号链接在这之前就拒绝了。
            // Every component was checked by `read`, so there is no `..`, absolute path or
            // drive; cap-std keeps it inside this directory besides. Links were refused before.
            let parent = if directory {
                path
            } else {
                path.rsplit_once('/').map_or("", |(parent, _)| parent)
            };
            if !parent.is_empty() && !dirs.contains(parent) {
                dir.create_dir_all(parent)?;
                let mut known = parent;
                while dirs.insert(known.to_owned()) {
                    let Some((up, _)) = known.rsplit_once('/') else {
                        break;
                    };
                    known = up;
                }
            }
            if directory {
                return Ok(None);
            }
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            dir.open_with(path, &options).map(Some)
        };
        let (check, _) = verify::read(file, info, watch, enough, &mut create).map_err(|e| {
            if watch.cancelled() {
                return cancelled();
            }
            Reason::before(
                "这份备份没能解开，当前世界没有动",
                "This backup could not be unpacked; the current world is untouched",
                &e,
            )
        })?;
        for path in &dirs {
            sync(&dir.open_dir(path)?)?;
        }
        sync(&dir)?;
        Ok(check)
    }

    /// 备份里的存档这个版本真的能打开，才值得换。 / Only swap in a save this version can open.
    fn check(&self, server_dir: &Path) -> io::Result<()> {
        let path = server_dir.join(STAGING);
        if matches!(
            load_level_data(&WorldDir::new(&path)).source,
            LevelSource::Fresh | LevelSource::Damaged
        ) {
            return Err(invalid(
                "这份备份里的 level.dat 读不出来，没有恢复，当前世界没有动",
                "The level.dat in this backup cannot be read. Nothing was restored and the current world is untouched",
            ));
        }
        mc_bamboo_game::save_session::check_world(&path).map_err(|e| {
            let reason = e
                .to_string()
                .replace(&path.display().to_string(), "这份备份");
            invalid(
                &format!("Bamboo 打不开这份备份里的存档，没有恢复，当前世界没有动。原因：{reason}"),
                &format!("Bamboo cannot open the world in this backup. Nothing was restored and the current world is untouched. Reason: {reason}"),
            )
        })?;
        Ok(())
    }

    /// 换上去。能一步互换两个目录时（Linux、macOS）世界一刻都不会缺；做不到时分两步。
    ///
    /// Put it in place. Where two directories can be swapped in one step (Linux, macOS) the
    /// world is never missing; otherwise it takes two.
    fn replace(&self, world: &str, kept: Option<&str>) -> io::Result<()> {
        let server = self.server;
        let untouched = |e| untouched(&e);
        let Some(kept) = kept else {
            rename(server, STAGING, world).map_err(untouched)?;
            return sync(server);
        };
        // 先用留存的名字，互换之后旧世界正好叫这个名字。
        // Take the name to keep first, so the swap leaves the old world under it.
        rename(server, STAGING, kept).map_err(untouched)?;
        let swapped = exchange(server, kept, world);
        if matches!(swapped, Ok(true)) {
            return sync(server);
        }
        rename(server, kept, STAGING).map_err(untouched)?;
        swapped.map_err(untouched)?;
        self.replace_in_two_steps(world, kept, &|from, to| rename(server, from, to))
    }

    /// 先挪开当前世界再换上去。第二步失败就挪回来；两步之间断电由 [`finish`] 接着做完。
    ///
    /// Move the current world away, then the new one in. A failed second step moves the world
    /// back, and [`finish`] completes a restore cut off in between by a power loss.
    fn replace_in_two_steps(
        &self,
        world: &str,
        kept: &str,
        rename: &dyn Fn(&str, &str) -> io::Result<()>,
    ) -> io::Result<()> {
        let server = self.server;
        let ready = format!("{READY}{world}");
        let untouched = |e| untouched(&e);
        if exists(server, &ready)? {
            server.remove_dir_all(&ready).map_err(untouched)?;
        }
        rename(STAGING, &ready).map_err(untouched)?;
        sync(server)?;
        // 名字改回来，由 Drop 删掉。 / Back under its old name for Drop to delete.
        let discard = || {
            if let Err(error) = server.rename(&ready, server, STAGING) {
                tracing::warn!(%error, path = ready, "could not remove an unfinished restore");
            }
        };
        if let Err(e) = rename(world, kept) {
            discard();
            return Err(untouched(e));
        }
        sync(server)?;
        if let Err(e) = rename(&ready, world) {
            if rename(kept, world).is_err() {
                // 解好的留着，下次开服前 `finish` 会再试。 / `finish` retries before a start.
                return Err(Reason::before(
                    &format!(
                        "备份已经解好，但没能换上。原来的世界完好，现在叫「{kept}」；\
                         想接着用它，把它改名成「{world}」"
                    ),
                    &format!(
                        "The backup was unpacked but could not be put in place. The previous \
                         world is intact and now called \"{kept}\"; to go on with it, rename it \
                         to \"{world}\""
                    ),
                    &e,
                ));
            }
            discard();
            return Err(untouched(e));
        }
        sync(server)
    }
}

fn untouched(error: &io::Error) -> io::Error {
    Reason::before(
        "没能换上备份，当前世界没有动",
        "The backup could not be put in place; the current world is untouched",
        error,
    )
}

/// Windows 上刚写完的目录常被杀毒软件占着一小会儿，等等再试。
///
/// On Windows a scanner often holds a freshly written directory for a moment; try again.
fn rename(dir: &Dir, from: &str, to: &str) -> io::Result<()> {
    let mut tries = if cfg!(windows) { 15 } else { 0 };
    loop {
        match dir.rename(from, dir, to) {
            Err(e) if tries > 0 && e.kind() == io::ErrorKind::PermissionDenied => {
                tries -= 1;
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
            result => return result,
        }
    }
}

/// 一步互换两个目录；系统或文件系统不支持时返回假。
///
/// Swap two directories in one step; false when the system or file system cannot.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn exchange(dir: &Dir, a: &str, b: &str) -> io::Result<bool> {
    use rustix::{fs::RenameFlags, io::Errno};
    match rustix::fs::renameat_with(dir, a, dir, b, RenameFlags::EXCHANGE) {
        Ok(()) => Ok(true),
        Err(Errno::NOSYS | Errno::INVAL | Errno::NOTSUP) => Ok(false),
        Err(e) => Err(e.into()),
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn exchange(_: &Dir, _: &str, _: &str) -> io::Result<bool> {
    Ok(false)
}

#[cfg(test)]
#[path = "restore_tests.rs"]
mod tests;
