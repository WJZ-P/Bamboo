//! Offline, world-only ZIP snapshots. No world directory or lock file is ever created here,
//! except by `restore`, which puts a complete snapshot back.
//! Only finished archives appear under their public names; the small ZIP comment lets the
//! listing read metadata without walking the central directories of large worlds.

use cap_fs_ext::{DirExt, FollowSymlinks, MetadataExt, OpenOptionsFollowExt};
use cap_std::{
    ambient_authority,
    fs::{Dir, File, Metadata, OpenOptions},
};
use serde::Serialize;
use std::{
    collections::HashSet,
    io::{self, BufWriter, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    time::SystemTime,
};
use uuid::Uuid;
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

pub(crate) mod online;
mod reason;
mod restore;
mod verify;
pub use online::{OnlineBackup, Plan};
pub use reason::Reason;
pub(crate) use restore::finish as finish_restore;
pub use restore::{RestoreInfo, restore};
pub use verify::{BackupCheck, verify};

const BACKUPS: &str = "backups";
const COMMENT: &str = "Bamboo world v1:";
const MAX_NAME: usize = 1024;
/// 备份、恢复之外至少留出的磁盘空间。 / Disk space kept free besides a backup or restore.
const RESERVE: u64 = 1 << 30;
const MAX_DEPTH: usize = 128;
const SAVE_DIRS: &[&str] = &[
    "data",
    "players",
    "dimensions",
    "datapacks",
    "generated",
    "region",
    "entities",
    "poi",
    "playerdata",
    "advancements",
    "stats",
    "DIM-1",
    "DIM1",
];

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupInfo {
    pub name: String,
    pub world: String,
    pub size: u64,
    pub created_at_ms: u64,
    /// 服务器自己定时做的，超过份数会自动清理。 / Made on schedule, and pruned in time.
    pub auto: bool,
}

/// 看着一件备份、恢复或检查的人：做到哪了告诉他，他可以叫停。不关心就给 `()`。
///
/// Whoever watches a backup, restore or check: told how far it is, and free to stop it. Pass `()`
/// when nobody does.
pub trait Watch {
    /// 换了一步，进度从头算。 / A new step, with progress from zero.
    fn step(&mut self, _step: Step) {}
    /// 做了 `_whole` 字节里的 `_done` 字节，`_whole` 是估的。 / Bytes done of about `_whole`.
    fn progress(&mut self, _done: u64, _whole: u64) {}
    fn cancelled(&self) -> bool {
        false
    }
}

impl Watch for () {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// 等世界落盘。 / Waiting for the world to reach the disk.
    Saving,
    /// 写压缩包。 / Writing the archive.
    Packing,
}

fn invalid(zh: &str, en: &str) -> io::Error {
    Reason::error(io::ErrorKind::InvalidData, zh, en)
}

/// 看着的人叫停了。 / Stopped by whoever watches.
fn cancelled() -> io::Error {
    Reason::error(io::ErrorKind::Interrupted, "已经取消", "Cancelled")
}

/// 这一个文件收不了，别的不受影响，见 [`is_unfit`]。
/// This one file cannot be stored; others can. See [`is_unfit`].
fn unfit(zh: &str, en: &str) -> io::Error {
    Reason::error(io::ErrorKind::Unsupported, zh, en)
}

fn is_unfit(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::Unsupported
        && error.get_ref().is_some_and(|inner| inner.is::<Reason>())
}

// A single portable component, including on Unix where a backslash or colon
// could otherwise turn into a different path on extraction under Windows.
pub(crate) fn safe_name(name: &str) -> bool {
    if name.is_empty()
        || name.len() > MAX_NAME
        || name.ends_with([' ', '.'])
        || name
            .chars()
            .any(|c| c.is_control() || r#"\/:*?"<>|"#.contains(c))
    {
        return false;
    }
    let stem = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    !matches!(
        stem.as_str(),
        "CON" | "NUL" | "PRN" | "AUX" | "CONIN$" | "CONOUT$"
    ) && !["COM", "LPT"].iter().any(|prefix| {
        stem.strip_prefix(prefix)
            .is_some_and(|digit| digit.chars().count() == 1 && "0123456789¹²³".contains(digit))
    })
}

/// 各插件跟着世界走的数据，下一层是插件 ID。里面全是存档，叫什么名字都得带上；下面的
/// [`excluded`] 防的是服务器目录里的配置、日志和证书混进来，这里没有那些。
///
/// Plugins' data in the world, one directory per plugin ID. All of it is save data, whatever the
/// names: [`excluded`] keeps the server directory's settings, logs and certificates out, and none
/// of those live here.
const PLUGIN_DATA: &str = "data/bamboo_plugins";

/// `path`（相对世界目录）在不在插件的数据里。 / Whether `path`, relative to the world, is plugin data.
fn plugin_data(path: &str) -> bool {
    path.strip_prefix(PLUGIN_DATA)
        .is_some_and(|rest| rest.starts_with('/'))
}

fn excluded(name: &str) -> bool {
    let key = name.to_ascii_lowercase();
    matches!(
        key.as_str(),
        "session.lock"
            | "logs"
            | "plugins"
            | "backups"
            | "crash-reports"
            | "server.properties"
            | "bamboo.toml"
            | "desktop-plugins.json"
            | ".env"
    ) || [".log", ".log.gz", ".pem", ".key", ".p12", ".pfx", ".jks"]
        .iter()
        .any(|suffix| key.ends_with(suffix))
}

fn bad_world_name() -> io::Error {
    Reason::error(
        io::ErrorKind::InvalidInput,
        "level-name 必须是单个安全的世界目录名",
        "level-name must be the name of a single folder",
    )
}

fn check_link(meta: &Metadata) -> io::Result<()> {
    #[cfg(windows)]
    {
        use cap_fs_ext::OsMetadataExt;
        // Junctions and other reparse points need not look like symbolic links.
        if meta.file_attributes() & 0x400 != 0 {
            return Err(unfit(
                "备份路径中不允许 Windows 重解析点",
                "Backups do not follow Windows reparse points",
            ));
        }
    }
    if meta.file_type().is_symlink() {
        return Err(unfit(
            "备份路径中不允许符号链接",
            "Backups do not follow symbolic links",
        ));
    }
    Ok(())
}

fn child(dir: &Dir, name: &str) -> io::Result<Dir> {
    check_link(&dir.symlink_metadata(name)?)?;
    let opened = dir.open_dir_nofollow(name)?;
    check_link(&opened.dir_metadata()?)?;
    Ok(opened)
}

fn root(path: &Path) -> io::Result<Dir> {
    if let Some(name) = path.file_name() {
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let dir = Dir::open_ambient_dir(parent, ambient_authority())?;
        return child(
            &dir,
            name.to_str().ok_or_else(|| {
                invalid(
                    "服务器目录需要 UTF-8 名称",
                    "The name of the server folder must be UTF-8",
                )
            })?,
        );
    }
    Dir::open_ambient_dir(path, ambient_authority())
}

// Reject pipes and devices before opening; always check the link count on the
// opened handle, not a path stat (Windows only supplies it for handles).
pub(crate) fn regular(dir: &Dir, name: &str) -> io::Result<File> {
    let meta = dir.symlink_metadata(name)?;
    check_link(&meta)?;
    if !meta.is_file() {
        return Err(unfit(
            "备份仅支持普通文件",
            "Only regular files can be backed up",
        ));
    }
    let mut options = OpenOptions::new();
    options.read(true).follow(FollowSymlinks::No);
    #[cfg(unix)]
    {
        use cap_fs_ext::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = dir.open_with(name, &options)?;
    let opened = file.metadata()?;
    check_link(&opened)?;
    if !opened.is_file() || opened.nlink() != 1 {
        return Err(unfit(
            "备份仅支持无硬链接的普通文件",
            "Only regular files without hard links can be backed up",
        ));
    }
    Ok(file)
}

fn identity(meta: &Metadata) -> (u64, u64) {
    (meta.dev(), meta.ino())
}

type Archive = ZipWriter<BufWriter<File>>;

/// 在线备份时，没有直接参与存盘栅栏的小文件（离开的玩家的数据）可能正被换掉。
/// 先整个读进内存再写进 ZIP，换掉了就重读；区域文件在栅栏期间不变，照样流式写。
///
/// During an online backup small files outside the save barrier (a leaving player's data)
/// may be replaced. Read them whole before writing the entry and retry when replaced;
/// region files hold still behind the barrier and are streamed as usual.
///
/// 插件的文件（`plugin`）没有栅栏，写得勤的会一直在变：试过几次以后读到多少收多少，不让一个
/// 插件弄得整个世界没有备份。
///
/// Plugins' files (`plugin`) are not behind the barrier and busy ones never hold still: after a few
/// tries whatever was read is kept, so that one plugin cannot leave the world without backups.
fn append_live(
    zip: &mut Archive,
    path: &str,
    dir: &Dir,
    name: &str,
    plugin: bool,
) -> io::Result<()> {
    let mut refused = None;
    for attempt in 1..=5 {
        let mut file = match regular(dir, name) {
            Ok(file) => file,
            // 换文件的一瞬间主文件不在、链接数是 0，等等再看；一直不在就是真没了。
            // While being replaced the file is missing or its link count is 0 for a moment. Look
            // again; one that stays missing is gone.
            Err(e) => {
                refused = Some(e);
                std::thread::sleep(std::time::Duration::from_millis(20));
                continue;
            }
        };
        refused = None;
        let before = file.metadata()?;
        let mut bytes = Vec::with_capacity(before.len() as usize);
        file.read_to_end(&mut bytes)?;
        let after = file.metadata()?;
        if bytes.len() as u64 != after.len() || before.modified()? != after.modified()? {
            if !plugin || attempt < 5 {
                continue;
            }
            tracing::warn!(
                path,
                "a plugin kept writing this file during the backup; it may be cut short in there"
            );
        }
        zip.start_file(path, entry_options(bytes.len() as u64))?;
        return zip.write_all(&bytes);
    }
    match refused {
        Some(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Some(e) => Err(e),
        None => Err(invalid(
            "备份期间世界文件一直在变化",
            "A world file kept changing during the backup",
        )),
    }
}

fn entry_options(length: u64) -> SimpleFileOptions {
    SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .compression_level(Some(1))
        // Leave room below 4 GiB for possible deflate expansion.
        .large_file(length >= 4_000_000_000)
}

/// 正在开着的服务器上备份时：读到一半，文件还作不作数。
/// For a backup of a running server: whether what is being read still holds.
type Standing<'a> = &'a dyn Fn() -> io::Result<()>;

struct Walk<'a> {
    /// 服务器开着。 / The server is running.
    live: bool,
    watch: &'a mut dyn Watch,
    standing: Standing<'a>,
    /// 读了多少，大约一共多少。 / Bytes read, and about how many there are.
    done: u64,
    whole: u64,
    seen: HashSet<(u64, u64)>,
    skipped: usize,
}

impl Walk<'_> {
    fn check(&self) -> io::Result<()> {
        if self.watch.cancelled() {
            return Err(cancelled());
        }
        (self.standing)()
    }

    fn passed(&mut self, bytes: u64) {
        self.done += bytes;
        self.watch.progress(self.done, self.whole);
    }

    fn append(
        &mut self,
        zip: &mut Archive,
        path: &str,
        mut file: File,
        moving: bool,
    ) -> io::Result<()> {
        let before = file.metadata()?;
        let length = before.len();
        zip.start_file(path, entry_options(length))?;
        let mut copied = 0;
        while copied < length {
            self.check()?;
            let chunk = (length - copied).min(4 << 20);
            let read = io::copy(&mut Read::by_ref(&mut file).take(chunk), zip)?;
            copied += read;
            self.passed(read);
            if read != chunk {
                break;
            }
        }
        // 插件正写着的大文件，收开头时那么长。
        // A large file a plugin is writing: its length at the start.
        if moving {
            return Ok(());
        }
        let after = file.metadata()?;
        if copied != length
            || after.len() != length
            || before.modified()? != after.modified()?
            || after.nlink() != 1
        {
            return Err(invalid(
                "备份期间世界文件发生了变化",
                "A world file changed during the backup",
            ));
        }
        Ok(())
    }

    fn enter(&mut self, dir: &Dir) -> io::Result<()> {
        if !self.seen.insert(identity(&dir.dir_metadata()?)) {
            return Err(invalid(
                "世界目录与备份目录重叠，或目录存在循环",
                "The world and backup folders overlap, or a folder contains itself",
            ));
        }
        Ok(())
    }

    fn visit(
        &mut self,
        dir: &Dir,
        prefix: &str,
        depth: usize,
        zip: &mut Archive,
    ) -> io::Result<()> {
        if depth > MAX_DEPTH || prefix.len() > u16::MAX as usize {
            return Err(invalid(
                "世界目录层级过深或路径过长",
                "The world folder is nested too deeply or a path is too long",
            ));
        }
        self.enter(dir)?;
        let inside = prefix.split_once('/').map_or("", |(_, inside)| inside);
        let plugin = inside == PLUGIN_DATA || plugin_data(inside);
        let mut names = Vec::new();
        for entry in dir.entries()? {
            names.push(entry?.file_name());
        }
        if depth == 0 {
            // 玩家的数据先读：开着服时有人离开会改它，读得越早越是和区块同一刻的。
            // Players come first: someone leaving a running server rewrites theirs, and the
            // sooner it is read the closer it is to the moment of the chunks.
            names.sort_unstable_by_key(|name| match name.to_str() {
                Some("players" | "playerdata") => 0,
                Some("stats" | "advancements" | "data") => 1,
                _ => 2,
            });
        }
        for name in names {
            self.check()?;
            let Err(error) = self.add(dir, prefix, depth, &name, plugin, zip) else {
                continue;
            };
            // 插件目录里一个收不了的文件（链接、管道、名字写不进 ZIP）只丢它自己，说清楚是哪个。
            // One entry that cannot be stored inside a plugin's directory, such as a link, a pipe or
            // a name ZIP cannot hold, costs only itself, by name.
            if plugin && is_unfit(&error) {
                self.skipped += 1;
                let path = format!("{prefix}/{}", name.to_string_lossy());
                tracing::warn!(path, %error, "a plugin's file is NOT in this backup");
                continue;
            }
            return Err(error);
        }
        Ok(())
    }

    fn add(
        &mut self,
        dir: &Dir,
        prefix: &str,
        depth: usize,
        name: &std::ffi::OsStr,
        plugin: bool,
        zip: &mut Archive,
    ) -> io::Result<()> {
        let name = name.to_str().ok_or_else(|| {
            unfit(
                "世界文件名不是 UTF-8",
                "A file name in the world is not UTF-8",
            )
        })?;
        if depth == 0 && matches!(name, "session.lock" | "level.dat") {
            return Ok(());
        }
        if !safe_name(name) {
            return Err(unfit(
                "世界中有不适合写入 ZIP 的文件名",
                "A file name in the world does not fit into a ZIP",
            ));
        }
        let meta = match dir.symlink_metadata(name) {
            Ok(meta) => meta,
            // 写到一半的临时文件，换名后就没了。 / A temporary file already renamed.
            Err(e) if self.live && e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        };
        check_link(&meta)?;
        if excluded(name) && !plugin
            || depth == 0
                && !(meta.is_dir() && SAVE_DIRS.contains(&name)
                    || meta.is_file() && save_file(name))
        {
            self.skipped += 1;
            return Ok(());
        }
        let path = format!("{prefix}/{name}");
        if path.len() >= u16::MAX as usize {
            return Err(invalid(
                "世界文件的 ZIP 路径过长",
                "The path of a world file is too long for a ZIP",
            ));
        }
        // 插件随时会删自己的东西。 / Plugins delete things of their own at any time.
        let gone = |e: &io::Error| self.live && plugin && e.kind() == io::ErrorKind::NotFound;
        if meta.is_dir() {
            let next = match child(dir, name) {
                Err(e) if gone(&e) => return Ok(()),
                next => next?,
            };
            zip.add_directory(format!("{path}/"), SimpleFileOptions::default())?;
            self.visit(&next, &path, depth + 1, zip)
        } else if self.live && (plugin || !name.ends_with(".mca")) && meta.len() < 64 << 20 {
            append_live(zip, &path, dir, name, plugin)?;
            self.passed(meta.len());
            Ok(())
        } else {
            let file = match regular(dir, name) {
                Err(e) if gone(&e) => return Ok(()),
                file => file?,
            };
            self.append(zip, &path, file, self.live && plugin)
        }
    }
}

fn save_file(name: &str) -> bool {
    matches!(name, "level.dat_old" | "icon.png" | "resources.zip")
}

struct Staged<'a> {
    dir: &'a Dir,
    name: String,
}

impl Drop for Staged<'_> {
    fn drop(&mut self) {
        if let Err(error) = self.dir.remove_file(&self.name) {
            tracing::warn!(%error, "could not remove temporary world backup");
        }
    }
}

fn publish(
    dir: &Dir,
    name: &str,
    write: impl FnOnce(&mut Archive) -> io::Result<()>,
) -> io::Result<u64> {
    let temporary = format!(".{}.part", Uuid::new_v4().simple());
    let mut options = OpenOptions::new();
    options
        .write(true)
        .create_new(true)
        .follow(FollowSymlinks::No);
    #[cfg(unix)]
    {
        use cap_fs_ext::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = dir.open_with(&temporary, &options)?;
    let staged = Staged {
        dir,
        name: temporary,
    };
    let mut zip = ZipWriter::new(BufWriter::with_capacity(128 * 1024, file));
    write(&mut zip)?;
    let mut out = zip.finish()?;
    out.flush()?;
    out.get_ref().sync_all()?;
    let meta = out.get_ref().metadata()?;
    let ready = regular(dir, &staged.name)?;
    if identity(&ready.metadata()?) != identity(&meta) {
        return Err(invalid(
            "临时备份文件发生了变化",
            "The temporary backup file changed",
        ));
    }
    drop(ready);
    drop(out);
    // Linking a complete file in the same directory is atomic and, unlike a
    // normal rename, can never overwrite an existing snapshot.
    dir.hard_link(&staged.name, dir, name)?;
    drop(staged);
    #[cfg(unix)]
    dir.open(".")?.sync_all()?;
    Ok(meta.len())
}

/// Save the configured world while holding the same exclusive file lock as
/// storage::world_dir::SessionLock, without creating or rewriting its marker.
pub fn create(server_dir: &Path) -> io::Result<BackupInfo> {
    create_if_current(server_dir, None, &mut ())
}

/// A panel may have displayed a different world before another operator
/// edited the settings. Compare the hint, but never use it to select a path.
pub fn create_if_current(
    server_dir: &Path,
    expected: Option<&str>,
    watch: &mut dyn Watch,
) -> io::Result<BackupInfo> {
    let server = root(server_dir)?;
    let world = crate::config_files::read(server_dir)?.official.level_name;
    if expected.is_some_and(|name| name != world) {
        return Err(invalid(
            "世界名称已有更新，请到设置页重新读取后再备份。",
            "The world name has changed. Reload the settings page before backing up.",
        ));
    }
    if !safe_name(&world) || excluded(&world) {
        return Err(bad_world_name());
    }
    let source = child(&server, &world)?;
    let lock = regular(&source, "session.lock").map_err(|e| {
        Reason::before(
            "需要可读取的现有 session.lock，请先正常开服并停服",
            "The world has no readable session.lock; start and stop the server once",
            &e,
        )
    })?;
    let lock_id = identity(&lock.metadata()?);
    let lock = lock.into_std();
    lock.try_lock().map_err(|e| {
        Reason::before(
            "无法锁定世界，请先停服",
            "The world is in use; stop the server first",
            &e.into(),
        )
    })?;
    let level = regular(&source, "level.dat").map_err(|e| {
        Reason::before(
            "需要现有世界的 level.dat",
            "The world has no usable level.dat",
            &e,
        )
    })?;
    if level.metadata()?.len() == 0 {
        return Err(invalid(
            "世界的 level.dat 为空，请先检查存档。",
            "The level.dat of the world is empty. Check the save first.",
        ));
    }
    if let Err(e) = server.create_dir(BACKUPS)
        && e.kind() != io::ErrorKind::AlreadyExists
    {
        return Err(e);
    }
    let backups = child(&server, BACKUPS)?;
    // 占着世界，没有别人在写它的备份。别的进程开着这个目录时，它可能正在备份另一个世界（世界名
    // 改了还没重启），半份的留给它自己收拾。
    // With the world locked nobody else is backing it up. Another process that has the directory
    // open may be backing up a different world, after a new name that waits for a restart; its
    // unfinished file is its own to clear.
    if !crate::claim::held_elsewhere(server_dir) {
        online::remove_leftovers(server_dir);
    }
    let name = format!("bamboo-{}-{}.zip", now_ms()?, Uuid::new_v4().simple());
    let info = archive(
        &server,
        &source,
        &backups,
        &world,
        name,
        level,
        directory_size(&server_dir.join(&world)),
        watch,
        None,
    )?;
    // 锁一直拿到写完。 / Hold the lock until the archive is complete.
    if lock_id != identity(&regular(&source, "session.lock")?.metadata()?) {
        backups.remove_file(&info.name)?;
        return Err(invalid(
            "备份期间世界锁发生了变化",
            "The world lock changed during the backup",
        ));
    }
    drop(lock);
    Ok(info)
}

fn now_ms() -> io::Result<u64> {
    Ok(SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_millis() as u64)
}

#[expect(clippy::too_many_arguments, reason = "两个调用方，拆结构体更绕")]
fn archive(
    server: &Dir,
    source: &Dir,
    backups: &Dir,
    world: &str,
    name: String,
    level: File,
    whole: u64,
    watch: &mut dyn Watch,
    live: Option<Standing<'_>>,
) -> io::Result<BackupInfo> {
    watch.step(Step::Packing);
    let mut walk = Walk {
        live: live.is_some(),
        watch,
        standing: live.unwrap_or(&|| Ok(())),
        done: 0,
        whole,
        seen: HashSet::new(),
        skipped: 0,
    };
    walk.enter(server)?;
    walk.enter(backups)?;
    if walk.seen.contains(&identity(&source.dir_metadata()?)) {
        return Err(invalid(
            "世界目录不能是服务器或备份目录",
            "The world folder cannot be the server or backup folder",
        ));
    }
    let created_at_ms =
        timestamp(&name).ok_or_else(|| invalid("无效的备份文件名", "Not a valid backup name"))?;
    let size = publish(backups, &name, |zip| {
        zip.set_comment(format!("{COMMENT}{world}"));
        walk.append(zip, &format!("{world}/level.dat"), level, false)?;
        walk.visit(source, world, 0, zip)?;
        walk.check()
    })?;
    if walk.skipped != 0 {
        tracing::info!(
            world,
            skipped = walk.skipped,
            "skipped non-world backup entries"
        );
    }
    Ok(BackupInfo {
        auto: name.starts_with(AUTO_PREFIX),
        name,
        world: world.to_owned(),
        size,
        created_at_ms,
    })
}

/// 自动备份的文件名前缀；清理旧备份只看它。
///
/// Name prefix of automatic backups, the only ones pruning ever touches.
const AUTO_PREFIX: &str = "bamboo-auto-";

fn timestamp(name: &str) -> Option<u64> {
    let (time, id) = name
        .strip_prefix(AUTO_PREFIX)
        .or_else(|| name.strip_prefix("bamboo-"))?
        .strip_suffix(".zip")?
        .split_once('-')?;
    if id.len() != 32
        || !id.bytes().all(|b| b.is_ascii_hexdigit())
        || !time.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    // Never emit a timestamp outside the range of JavaScript Date.
    time.parse().ok().filter(|&ms| ms <= 8_640_000_000_000_000)
}

// Only inspect the standard end-of-central-directory record and our own UTF-8
// comment. ZIP64 also has this footer. Do not load the whole central directory.
fn inspect(file: &mut File, name: String, created_at_ms: u64) -> io::Result<BackupInfo> {
    const HEADER: usize = 22;
    let size = file.metadata()?.len();
    let mut tail = [0u8; HEADER + COMMENT.len() + MAX_NAME];
    let n = size.min(tail.len() as u64) as usize;
    file.seek(SeekFrom::End(-(n as i64)))?;
    file.read_exact(&mut tail[..n])?;
    let bad = || invalid("无效的 Bamboo 备份", "Not a valid Bamboo backup");
    let start = tail[..n]
        .windows(4)
        .rposition(|w| w == b"PK\x05\x06")
        .ok_or_else(bad)?;
    let footer = &tail[start..n];
    let comment = footer.get(HEADER..).ok_or_else(bad)?;
    if comment.len() != usize::from(u16::from_le_bytes([footer[20], footer[21]])) {
        return Err(bad());
    }
    let world = std::str::from_utf8(comment)
        .ok()
        .and_then(|s| s.strip_prefix(COMMENT))
        .filter(|s| safe_name(s) && !excluded(s))
        .ok_or_else(bad)?;
    Ok(BackupInfo {
        auto: name.starts_with(AUTO_PREFIX),
        name,
        world: world.to_owned(),
        size,
        created_at_ms,
    })
}

/// 最近的这么多份。 / How many of the most recent are listed.
const LISTED: usize = 500;

/// The most recent completed Bamboo snapshots across all configured worlds.
/// Does not create a directory or acquire a session lock.
pub fn list(server_dir: &Path) -> io::Result<Vec<BackupInfo>> {
    let server = root(server_dir)?;
    let backups = match child(&server, BACKUPS) {
        Ok(dir) => dir,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut files = Vec::new();
    for entry in backups.entries()? {
        if let Ok(name) = entry?.file_name().into_string()
            && let Some(ms) = timestamp(&name)
        {
            files.push((ms, name));
        }
    }
    files.sort_unstable_by(|a, b| b.cmp(a));
    let mut result = Vec::new();
    for (ms, name) in files {
        if let Ok(info) = regular(&backups, &name).and_then(|mut file| inspect(&mut file, name, ms))
        {
            result.push(info);
            if result.len() == LISTED {
                break;
            }
        }
    }
    Ok(result)
}

/// 列表里的一份备份：名字和目录里的一字不差才算，不分大小写的盘上换个写法也不行，更不认路径。
///
/// One backup of the list. The name must match an entry of the folder exactly, even on a disk that
/// ignores case, and a path never does.
fn listed(server_dir: &Path, name: &str) -> io::Result<(Dir, File, BackupInfo)> {
    let ms = timestamp(name).ok_or_else(|| {
        invalid(
            "请指定 Bamboo 备份文件名，不含路径",
            "Give the file name of a Bamboo backup, without a path",
        )
    })?;
    let missing = || {
        Reason::error(
            io::ErrorKind::NotFound,
            "没有这份备份，可能已经删掉了",
            "There is no such backup; it may have been deleted",
        )
    };
    let backups = child(&root(server_dir)?, BACKUPS).map_err(|e| {
        if e.kind() == io::ErrorKind::NotFound {
            missing()
        } else {
            e
        }
    })?;
    let mut found = false;
    for entry in backups.entries()? {
        found |= entry?.file_name() == name;
    }
    if !found {
        return Err(missing());
    }
    let mut file = regular(&backups, name)?;
    let info = inspect(&mut file, name.to_owned(), ms)?;
    Ok((backups, file, info))
}

/// 删掉一份备份。 / Delete one backup.
pub fn delete(server_dir: &Path, name: &str) -> io::Result<()> {
    let (backups, file, _) = listed(server_dir, name)?;
    // Windows 上开着的文件删不干净。 / Windows cannot fully remove an open file.
    drop(file);
    backups.remove_file(name)?;
    #[cfg(unix)]
    backups.open(".")?.sync_all()?;
    Ok(())
}

/// 打开一份备份来下载。 / Open a backup for a download.
pub fn open(server_dir: &Path, name: &str) -> io::Result<(std::fs::File, BackupInfo)> {
    let (_, mut file, info) = listed(server_dir, name)?;
    file.rewind()?;
    Ok((file.into_std(), info))
}

/// 一份备份在哪。 / Where a backup is.
pub fn path(server_dir: &Path, name: &str) -> io::Result<PathBuf> {
    listed(server_dir, name)?;
    Ok(server_dir.join(BACKUPS).join(name))
}

pub fn directory_size(path: &Path) -> u64 {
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

/// 服务器目录所在磁盘的剩余空间；查不到时是空的。
/// Free space on the disk of the server directory, if it can be told.
pub fn free_space(path: &Path) -> Option<u64> {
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

/// 磁盘上要有这么多，再加 [`RESERVE`]；查不到剩多少时不拦。
/// Require this much on the disk besides [`RESERVE`]; an unknown amount never refuses.
fn require_space(server_dir: &Path, bytes: u64) -> io::Result<()> {
    let needed = bytes.saturating_add(RESERVE);
    let Some(free) = free_space(server_dir).filter(|&free| free < needed) else {
        return Ok(());
    };
    let (needed, free) = (needed >> 20, free >> 20);
    Err(Reason::error(
        io::ErrorKind::StorageFull,
        &format!("磁盘空间不够：需要约 {needed} MiB，剩余 {free} MiB"),
        &format!("Not enough disk space: about {needed} MiB needed, {free} MiB free"),
    ))
}

#[cfg(test)]
mod tests;
