//! Offline, world-only ZIP snapshots. No world directory or lock file is ever created here.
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
    path::Path,
    time::SystemTime,
};
use uuid::Uuid;
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

mod verify;
pub use verify::{BackupCheck, verify};

const BACKUPS: &str = "backups";
const COMMENT: &str = "Bamboo world v1:";
const MAX_NAME: usize = 1024;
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
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

// A single portable component, including on Unix where a backslash or colon
// could otherwise turn into a different path on extraction under Windows.
fn safe_name(name: &str) -> bool {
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

fn check_link(meta: &Metadata) -> io::Result<()> {
    #[cfg(windows)]
    {
        use cap_fs_ext::OsMetadataExt;
        // Junctions and other reparse points need not look like symbolic links.
        if meta.file_attributes() & 0x400 != 0 {
            return Err(invalid("备份路径中不允许 Windows 重解析点"));
        }
    }
    if meta.file_type().is_symlink() {
        return Err(invalid("备份路径中不允许符号链接"));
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
            name.to_str()
                .ok_or_else(|| invalid("服务器目录需要 UTF-8 名称"))?,
        );
    }
    Dir::open_ambient_dir(path, ambient_authority())
}

// Reject pipes and devices before opening; always check the link count on the
// opened handle, not a path stat (Windows only supplies it for handles).
fn regular(dir: &Dir, name: &str) -> io::Result<File> {
    let meta = dir.symlink_metadata(name)?;
    check_link(&meta)?;
    if !meta.is_file() {
        return Err(invalid("备份仅支持普通文件"));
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
        return Err(invalid("备份仅支持无硬链接的普通文件"));
    }
    Ok(file)
}

fn identity(meta: &Metadata) -> (u64, u64) {
    (meta.dev(), meta.ino())
}

type Archive = ZipWriter<BufWriter<File>>;

fn append(zip: &mut Archive, path: &str, mut file: File) -> io::Result<()> {
    let before = file.metadata()?;
    let length = before.len();
    let options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .compression_level(Some(1))
        // Leave room below 4 GiB for possible deflate expansion.
        .large_file(length >= 4_000_000_000);
    zip.start_file(path, options)?;
    let copied = io::copy(&mut Read::by_ref(&mut file).take(length), zip)?;
    let after = file.metadata()?;
    if copied != length
        || after.len() != length
        || before.modified()? != after.modified()?
        || after.nlink() != 1
    {
        return Err(invalid("备份期间世界文件发生了变化"));
    }
    Ok(())
}

struct Walk {
    seen: HashSet<(u64, u64)>,
    skipped: usize,
}

impl Walk {
    fn enter(&mut self, dir: &Dir) -> io::Result<()> {
        if !self.seen.insert(identity(&dir.dir_metadata()?)) {
            return Err(invalid("世界目录与备份目录重叠，或目录存在循环"));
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
            return Err(invalid("世界目录层级过深或路径过长"));
        }
        self.enter(dir)?;
        for entry in dir.entries()? {
            let name = entry?
                .file_name()
                .into_string()
                .map_err(|_| invalid("世界文件名不是 UTF-8"))?;
            if depth == 0 && matches!(name.as_str(), "session.lock" | "level.dat") {
                continue;
            }
            if !safe_name(&name) {
                return Err(invalid("世界中有不适合写入 ZIP 的文件名"));
            }
            let meta = dir.symlink_metadata(&name)?;
            check_link(&meta)?;
            if excluded(&name)
                || depth == 0
                    && !(meta.is_dir() && SAVE_DIRS.contains(&name.as_str())
                        || meta.is_file() && save_file(&name))
            {
                self.skipped += 1;
                continue;
            }
            let path = format!("{prefix}/{name}");
            if path.len() >= u16::MAX as usize {
                return Err(invalid("世界文件的 ZIP 路径过长"));
            }
            if meta.is_dir() {
                let next = child(dir, &name)?;
                zip.add_directory(format!("{path}/"), SimpleFileOptions::default())?;
                self.visit(&next, &path, depth + 1, zip)?;
            } else {
                append(zip, &path, regular(dir, &name)?)?;
            }
        }
        Ok(())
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
        return Err(invalid("临时备份文件发生了变化"));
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
    create_if_current(server_dir, None)
}

/// A panel may have displayed a different world before another operator
/// edited the settings. Compare the hint, but never use it to select a path.
pub fn create_if_current(server_dir: &Path, expected: Option<&str>) -> io::Result<BackupInfo> {
    let server = root(server_dir)?;
    let world = crate::config_files::read(server_dir)?.official.level_name;
    if expected.is_some_and(|name| name != world) {
        return Err(invalid("世界名称已有更新，请到设置页重新读取后再备份。"));
    }
    if !safe_name(&world) || excluded(&world) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "level-name 必须是单个安全的世界目录名",
        ));
    }
    let source = child(&server, &world)?;
    let lock = regular(&source, "session.lock").map_err(|e| {
        io::Error::new(
            e.kind(),
            format!("需要可读取的现有 session.lock，请先正常开服并停服：{e}"),
        )
    })?;
    let lock_id = identity(&lock.metadata()?);
    let lock = lock.into_std();
    lock.try_lock().map_err(|e| {
        let cause = io::Error::from(e);
        io::Error::new(cause.kind(), format!("无法锁定世界，请先停服：{cause}"))
    })?;
    let level = regular(&source, "level.dat")
        .map_err(|e| io::Error::new(e.kind(), format!("需要现有世界的 level.dat：{e}")))?;
    if level.metadata()?.len() == 0 {
        return Err(invalid("世界的 level.dat 为空，请先检查存档。"));
    }
    if let Err(e) = server.create_dir(BACKUPS)
        && e.kind() != io::ErrorKind::AlreadyExists
    {
        return Err(e);
    }
    let backups = child(&server, BACKUPS)?;
    let mut walk = Walk {
        seen: HashSet::new(),
        skipped: 0,
    };
    walk.enter(&server)?;
    walk.enter(&backups)?;
    if walk.seen.contains(&identity(&source.dir_metadata()?)) {
        return Err(invalid("世界目录不能是服务器或备份目录"));
    }
    let created_at_ms = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_millis() as u64;
    let name = format!("bamboo-{created_at_ms}-{}.zip", Uuid::new_v4().simple());
    let size = publish(&backups, &name, |zip| {
        zip.set_comment(format!("{COMMENT}{world}"));
        append(zip, &format!("{world}/level.dat"), level)?;
        walk.visit(&source, &world, 0, zip)?;
        if lock_id != identity(&regular(&source, "session.lock")?.metadata()?) {
            return Err(invalid("备份期间世界锁发生了变化"));
        }
        Ok(())
    })?;
    if walk.skipped != 0 {
        tracing::info!(
            world,
            skipped = walk.skipped,
            "skipped non-world backup entries"
        );
    }
    Ok(BackupInfo {
        name,
        world,
        size,
        created_at_ms,
    })
}

fn timestamp(name: &str) -> Option<u64> {
    let (time, id) = name
        .strip_prefix("bamboo-")?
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
    let bad = || invalid("无效的 Bamboo 备份");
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
        name,
        world: world.to_owned(),
        size,
        created_at_ms,
    })
}

/// Most recent 50 completed Bamboo snapshots across all configured worlds.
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
            if result.len() == 50 {
                break;
            }
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests;
