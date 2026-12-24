//! 世界目录的文件系统层：26.3 布局、`session.lock`、`level.dat`、`data/`。
//!
//! 这一层只碰文件和目录，不接游戏、不起线程。编解码已经在
//! [`crate::level_dat`] / [`crate::player_data`] / [`crate::chunk_nbt`] 完成，这里把它们
//! 写进官方 26.3 的目录，并照 `Util.safeReplaceFile` 做备份轮换。
//!
//! 关服的保存顺序（照官方 `MinecraftServer.stopServer` / `saveAllChunks`）由调用方编排：
//! 先存所有在线玩家，再存所有区块，最后写 `level.dat` 与 `data/`，等 IO 落盘、
//! `sync_all`，最后释放 `session.lock`。本模块提供每一步的原语；负责编排的是
//! `mc-bamboo-game` 的存档会话。
//!
//! The filesystem layer for a world directory: the 26.3 layout, `session.lock`,
//! `level.dat`, and `data/`. This layer only touches files and directories: no game
//! state and no threads. Codecs live in the sibling modules; this one writes them into
//! the official 26.3 layout and rotates backups like `Util.safeReplaceFile`.
//!
//! The shutdown save order (official `MinecraftServer.stopServer` / `saveAllChunks`) is
//! orchestrated by the caller: save all online players, then all chunks, then write
//! `level.dat` and `data/`, wait for IO to land and `sync_all`, and finally release
//! `session.lock`. This module provides the primitives for each step.

use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use mc_bamboo_core::DimId;
use mc_bamboo_data::version;
use mc_bamboo_nbt::{Accounter, Compression, Tag, read_compressed, write_compressed};

use crate::{level_dat::LevelData, player_data::PlayerData};

/// `DirectoryLock` 写进 `session.lock` 的内容，官方是 UTF-8 的 "☃"。
const SNOWMAN: &[u8] = &[0xe2, 0x98, 0x83];

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// 官方 `Player.getStringUUID()`（`UUID.toString()`）：带连字符的小写 UUID
/// `xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx`。进服读档和离服写档都用它做文件名，
/// 免得两处格式不一致。
///
/// Official `Player.getStringUUID()` (`UUID.toString()`): the hyphenated lowercase
/// UUID. Both the join read and the leave write use this as the file stem so the
/// two paths cannot disagree.
pub fn player_uuid_string(bytes: &[u8; 16]) -> String {
    let h = |b: u8| format!("{b:02x}");
    format!(
        "{}{}{}{}-{}{}-{}{}-{}{}-{}{}{}{}{}{}",
        h(bytes[0]),
        h(bytes[1]),
        h(bytes[2]),
        h(bytes[3]),
        h(bytes[4]),
        h(bytes[5]),
        h(bytes[6]),
        h(bytes[7]),
        h(bytes[8]),
        h(bytes[9]),
        h(bytes[10]),
        h(bytes[11]),
        h(bytes[12]),
        h(bytes[13]),
        h(bytes[14]),
        h(bytes[15]),
    )
}

/// 坏玩家文件和坏区域文件的备份名按保存时的服务器本地时间生成。
/// Use server local time for the backup names of corrupted player and region files.
fn file_name_stamp(time: chrono::DateTime<chrono::Local>) -> String {
    time.format("%Y-%m-%d_%H-%M-%S").to_string()
}

/// 读不出来的文件要被新内容盖掉之前，副本放在旁边：`<名字>_corrupted_<日期>.<后缀>`。
/// Where the copy of an unreadable file goes before something new replaces it: next to it, as
/// `<name>_corrupted_<date>.<extension>`.
pub(crate) fn corrupted_copy_path(path: &Path) -> PathBuf {
    let part = |name: Option<&std::ffi::OsStr>| {
        name.map_or_else(String::new, |name| name.to_string_lossy().into_owned())
    };
    path.with_file_name(format!(
        "{}_corrupted_{}.{}",
        part(path.file_stem()),
        file_name_stamp(chrono::Local::now()),
        part(path.extension())
    ))
}

/// 一个世界目录。所有路径都从根派生，不在这里创建任何文件。
#[derive(Debug, Clone)]
pub struct WorldDir {
    root: PathBuf,
    /// 区域文件新写的区块用哪种压缩（`region-file-compression`），默认 zlib。
    ///
    /// The compression newly written chunks use (`region-file-compression`), zlib by
    /// default.
    compression: crate::anvil::RegionCompression,
}

impl WorldDir {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            compression: crate::anvil::RegionCompression::Zlib,
        }
    }

    /// 改成用 `compression` 写区域文件（官方 `RegionFileVersion.configure`）。
    ///
    /// Write region files with `compression` (vanilla `RegionFileVersion.configure`).
    pub fn set_region_compression(&mut self, compression: crate::anvil::RegionCompression) {
        self.compression = compression;
    }

    /// 区域文件新写的区块用的压缩。
    ///
    /// The compression newly written chunks use.
    pub fn region_compression(&self) -> crate::anvil::RegionCompression {
        self.compression
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn level_dat(&self) -> PathBuf {
        self.root.join("level.dat")
    }

    pub fn level_dat_old(&self) -> PathBuf {
        self.root.join("level.dat_old")
    }

    pub fn session_lock(&self) -> PathBuf {
        self.root.join("session.lock")
    }

    pub fn players_data_dir(&self) -> PathBuf {
        self.root.join("players/data")
    }

    pub fn player_dat(&self, uuid: &str) -> PathBuf {
        self.players_data_dir().join(format!("{uuid}.dat"))
    }

    pub fn player_dat_old(&self, uuid: &str) -> PathBuf {
        self.players_data_dir().join(format!("{uuid}.dat_old"))
    }

    /// 官方 26.3 `LevelResource.PLAYER_ADVANCEMENTS_DIR`：进度档案是
    /// `<世界>/players/advancements/<uuid>.json`，和玩家 NBT 不是同一个目录。
    pub fn player_advancements_dir(&self) -> PathBuf {
        self.root.join("players/advancements")
    }

    pub fn player_advancements(&self, uuid: &str) -> PathBuf {
        self.player_advancements_dir().join(format!("{uuid}.json"))
    }

    /// 官方 26.3 `LevelResource.PLAYER_STATS_DIR`：统计档案是
    /// `<世界>/players/stats/<uuid>.json`。
    ///
    /// Official 26.3 `LevelResource.PLAYER_STATS_DIR`: the statistics file is
    /// `<world>/players/stats/<uuid>.json`.
    pub fn player_stats_dir(&self) -> PathBuf {
        self.root.join("players/stats")
    }

    pub fn player_stats(&self, uuid: &str) -> PathBuf {
        self.player_stats_dir().join(format!("{uuid}.json"))
    }

    /// `id` 形如 `minecraft:game_rules` → `data/minecraft/game_rules.dat`。
    pub fn saved_data(&self, id: &str) -> PathBuf {
        let (ns, name) = id.split_once(':').unwrap_or(("minecraft", id));
        self.root.join("data").join(ns).join(format!("{name}.dat"))
    }

    /// 维度目录，照官方 `DimensionType.getStorageFolder(key, 世界根)`
    /// （`LevelStorageAccess.getDimensionPath` 转给它）：`dimensions/<命名空间>/<路径>`。
    ///
    /// The dimension folder, as vanilla `DimensionType.getStorageFolder(key, root)`
    /// (which `LevelStorageAccess.getDimensionPath` delegates to).
    pub fn dimension_dir(&self, dim: DimId) -> PathBuf {
        self.root
            .join("dimensions")
            .join(dim.namespace())
            .join(dim.path())
    }

    pub fn region_dir(&self, dim: DimId) -> PathBuf {
        self.dimension_dir(dim).join("region")
    }

    pub fn entities_dir(&self, dim: DimId) -> PathBuf {
        self.dimension_dir(dim).join("entities")
    }

    pub fn poi_dir(&self, dim: DimId) -> PathBuf {
        self.dimension_dir(dim).join("poi")
    }

    /// 维度自己的 `data/minecraft/`，`chunk_tickets.dat` 和 `world_border.dat` 放这里。
    /// 官方 `ServerChunkCache` 的 `dataFolder` 是维度目录下的 `data/`，
    /// `WorldBorder.TYPE` 的 id 是 `minecraft:world_border`。
    pub fn dimension_data_dir(&self, dim: DimId) -> PathBuf {
        self.dimension_dir(dim).join("data/minecraft")
    }

    /// 维度的 `world_border.dat`：官方 `ServerLevel.getWorldBorder()` 从本维度的
    /// `SavedDataStorage` 取 `WorldBorder.TYPE`，每个维度一份。
    /// The dimension's `world_border.dat`: vanilla takes `WorldBorder.TYPE` from the
    /// dimension's own `SavedDataStorage`, one per dimension.
    pub fn world_border_dat(&self, dim: DimId) -> PathBuf {
        self.dimension_data_dir(dim).join("world_border.dat")
    }

    /// 维度的 `chunk_tickets.dat`（`TicketStorage.TYPE`）。
    pub fn chunk_tickets(&self, dim: DimId) -> PathBuf {
        self.dimension_data_dir(dim).join("chunk_tickets.dat")
    }

    /// 维度的 `raids.dat`。官方 `ServerLevel` 构造器从本维度的
    /// `getDataStorage()`（`ServerChunkCache` 的 `dataFolder`）取 `Raids.TYPE`，
    /// 所以袭击按维度存，不在全局 `data/` 下。
    /// The dimension's `raids.dat`. The official `ServerLevel` constructor takes
    /// `Raids.TYPE` from its own `getDataStorage()` (the `ServerChunkCache`
    /// `dataFolder`), so raids are stored per dimension, not under global `data/`.
    pub fn raids_dat(&self, dim: DimId) -> PathBuf {
        self.dimension_data_dir(dim).join("raids.dat")
    }

    /// 旧版 Bamboo 误写在全局 `data/minecraft/raids.dat` 的位置（那时只有主世界）；
    /// 只在主世界的新位置没有文件时读。
    /// Where older Bamboo builds wrote `raids.dat` by mistake (global `data/`, back
    /// when only the overworld existed); read only when the overworld file is absent.
    pub fn legacy_raids_dat(&self) -> PathBuf {
        self.saved_data("minecraft:raids")
    }

    /// 按 26.3 布局建好全服的目录和主世界的维度目录。可重复调用。
    ///
    /// 官方每建一个 `ServerLevel` 就建它的维度目录（`ServerChunkCache` 构造器建 `data/`，
    /// 区块存储写盘时建 `region/` 等）；别的维度等有了宿主再用
    /// [`Self::create_dimension_layout`] 建。
    ///
    /// Create the global folders and the overworld's dimension folders. Vanilla
    /// creates a dimension's folders as it builds that `ServerLevel`; the other
    /// dimensions get theirs from [`Self::create_dimension_layout`] once hosted.
    pub fn create_layout(&self) -> io::Result<()> {
        for dir in [
            self.root.clone(),
            self.root.join("data"),
            self.root.join("data/minecraft"),
            self.players_data_dir(),
            self.player_advancements_dir(),
        ] {
            fs::create_dir_all(dir)?;
        }
        self.create_dimension_layout(DimId::Overworld)
    }

    /// 建一个维度的 `data/minecraft/`、`region/`、`entities/`、`poi/`。可重复调用。
    ///
    /// Create one dimension's `data/minecraft/`, `region/`, `entities/` and `poi/`.
    pub fn create_dimension_layout(&self, dim: DimId) -> io::Result<()> {
        for dir in [
            self.dimension_data_dir(dim),
            self.region_dir(dim),
            self.entities_dir(dim),
            self.poi_dir(dim),
        ] {
            fs::create_dir_all(dir)?;
        }
        Ok(())
    }

    /// 识别老布局，供启动流程在写入世界前拒绝打开。
    /// 判据只看根目录：26.3 的 `create_layout` 从不在世界根建这些目录。
    /// The 26.3 layout never creates these under the root.
    pub fn has_legacy_layout(&self) -> bool {
        self.root.join("region").is_dir()
            || self.root.join("DIM-1").is_dir()
            || self.root.join("DIM1").is_dir()
    }
}

/// 独占锁，照官方 `DirectoryLock`：创建目录、写 "☃"、刷盘、`tryLock()`。
/// 锁随 `File` 的存活而持有，drop 时释放；拿不到就返回错误，让调用方拒绝启动。
#[derive(Debug)]
pub struct SessionLock {
    _file: File,
}

impl SessionLock {
    pub fn acquire(dir: &WorldDir) -> io::Result<Self> {
        Self::acquire_validated(dir, || Ok(())).map(|(lock, ())| lock)
    }

    /// 持锁校验后才写会话标记。旧档缺锁文件时先校验，再排他创建；
    /// 若另一个打开者已创建文件，则拿它的锁重新校验。
    /// Validate before writing the marker. If absent, validate before creating it
    /// exclusively and revalidate under the existing lock if another opener won the race.
    pub fn acquire_validated<T>(
        dir: &WorldDir,
        mut validate: impl FnMut() -> io::Result<T>,
    ) -> io::Result<(Self, T)> {
        fs::create_dir_all(dir.root())?;
        let path = dir.session_lock();
        let mut options = OpenOptions::new();
        options.read(true).write(true);
        let (mut file, checked) = match options.open(&path) {
            Ok(file) => (file, None),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let checked = validate()?;
                match options.create_new(true).open(&path) {
                    Ok(file) => (file, Some(checked)),
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                        (options.create_new(false).open(&path)?, None)
                    }
                    Err(error) => return Err(error),
                }
            }
            Err(error) => return Err(error),
        };
        match file.try_lock() {
            Ok(()) => {}
            Err(error) => {
                return Err(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    format!(
                        "另一个程序正开着这个世界，多半是另一个 Bamboo 或 Minecraft 服务端。\
                         先把它关掉再启动（{error}）"
                    ),
                ));
            }
        }
        let checked = match checked {
            // 新文件创建到拿锁之间也可能被另一会话用过；成功打开者会先写入标记。
            // A session can claim a new file before its creator locks it and will write its marker first.
            Some(checked) if file.metadata()?.len() == 0 => checked,
            _ => validate()?,
        };
        file.write_all(SNOWMAN)?;
        file.sync_all()?;
        Ok((Self { _file: file }, checked))
    }
}

/// 在 `dir` 里建一个唯一的临时文件，返回路径和句柄。
fn temp_file(dir: &Path, tag: &str) -> io::Result<(PathBuf, File)> {
    for _ in 0..128 {
        let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = dir.join(format!(".{tag}.{}.{seq}.tmp", std::process::id()));
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => return Ok((path, file)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not allocate a temporary save file",
    ))
}

/// 官方 `Util.runWithRetries(10, ...)`：一步最多重试 10 次。
/// 闭包内部按官方顺序执行若干操作 + 最终检查，全成功才算这一步成功。
/// Official `Util.runWithRetries(10, ...)`: retry a step at most 10 times.
/// The closure runs the operations in sequence plus the final check.
const SAFE_REPLACE_RETRIES: usize = 10;

fn run_with_retries(mut step: impl FnMut() -> bool) -> bool {
    for _ in 0..SAFE_REPLACE_RETRIES {
        if step() {
            return true;
        }
    }
    false
}

/// 原子替换 `target`：写临时文件并刷盘，再换上去。
///
/// 有 `backup`（`level.dat`、玩家数据）时照官方 `Util.safeReplaceOrMoveFile`：旧文件挪到
/// `backup` → 删旧 `target` → 临时文件改名成 `target`，每一步最多重试 10 次；`replace`
/// 失败时把备份挪回 `target` 再返回错误（官方 `safeReplaceFile` 传的 `noRollback=false`）。
/// 中途被杀时读盘会退回 `backup`。没有 `backup` 时一次改名直接盖上去，主文件不会消失。
///
/// Atomic replace: write and sync a temporary file, then swap it in. With a
/// `backup` (`level.dat`, player data) this follows official
/// `Util.safeReplaceOrMoveFile`, each step retried up to 10 times, restoring the
/// backup when the replace fails; a kill in between is covered by the reader
/// falling back to `backup`. Without one, a single rename goes straight over
/// the target so it is never missing.
pub fn safe_replace(target: &Path, bytes: &[u8], backup: Option<&Path>) -> io::Result<()> {
    let dir = target.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(dir)?;
    let (tmp, mut file) = temp_file(dir, "save")?;
    if let Err(error) = file.write_all(bytes).and_then(|_| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(&tmp);
        return Err(error);
    }
    drop(file);

    // 没有 `_old` 备份的文件（`data/` 下的 saved data）直接把临时文件改名盖上去：
    // 一次改名是原子的，主文件一刻都不会消失。先把主文件挪开再改名的话，进程在
    // 两步之间被杀，重启后读不到文件，游戏规则、世界时钟、边界、袭击和
    // `world_gen_settings.dat` 里的种子就全部退回默认值。改名失败时主文件原封不动。
    // Files without an `_old` backup (saved data under `data/`) are replaced
    // by renaming the temporary file straight over the target: one rename is
    // atomic, so the target is never missing. Moving the target away first
    // leaves a gap where a killed process restarts with game rules, clocks,
    // the border, raids and the seed in `world_gen_settings.dat` all reset.
    // A failed rename leaves the target untouched.
    let Some(bk) = backup else {
        let mut last_error = None;
        let replaced = run_with_retries(|| match fs::rename(&tmp, target) {
            Ok(()) => true,
            Err(error) => {
                last_error = Some(error);
                false
            }
        });
        if replaced {
            return Ok(());
        }
        let _ = fs::remove_file(&tmp);
        let reason = last_error
            .map(|error| error.to_string())
            .unwrap_or_default();
        return Err(io::Error::other(format!(
            "could not replace {}: {reason}",
            target.display()
        )));
    };

    // 1. create backup：官方只在 target 已经存在时做这一步。
    if target.exists() {
        let ok = run_with_retries(|| {
            let _ = fs::remove_file(bk); // createDeleter(backup)
            let _ = fs::rename(target, bk); // createRenamer(target, backup)
            bk.is_file() // createFileCreatedCheck(backup)
        });
        if !ok {
            let _ = fs::remove_file(&tmp);
            return Err(io::Error::other(format!(
                "could not back up {} to {}",
                target.display(),
                bk.display()
            )));
        }
    }

    // 2. remove old target：官方无条件执行（上一步已把 target 挪走时是空操作）。
    let removed = run_with_retries(|| {
        let _ = fs::remove_file(target); // createDeleter(target)
        !target.exists() // createFileDeletedCheck(target)
    });
    if !removed {
        let _ = restore_backup(bk, target);
        let _ = fs::remove_file(&tmp);
        return Err(io::Error::other(format!(
            "could not remove old {}",
            target.display()
        )));
    }

    // 3. replace：临时文件改名成 target。
    let replaced = run_with_retries(|| {
        let _ = fs::rename(&tmp, target); // createRenamer(newPath, target)
        target.is_file() // createFileCreatedCheck(target)
    });
    if !replaced {
        // 回滚照官方 `safeReplaceFile`（noRollback=false）：从备份恢复，再报错。
        // Official rollback on a failed replace: restore the backup, then
        // report the failure (noRollback is always false here).
        let _ = restore_backup(bk, target);
        let _ = fs::remove_file(&tmp);
        return Err(io::Error::other(format!(
            "could not replace {}",
            target.display()
        )));
    }
    Ok(())
}

/// 换掉服主自己也会改的文件（配置、名单）：写临时文件并刷盘，再一次改名盖上去，中途断电
/// 留下的不是旧的一份就是新的一份。内容没变就不碰。
///
/// `path` 是符号链接时换链接指向的文件，链接留着；原文件的权限和属主跟着新文件走（里面有
/// 密钥，600 不能变成 644）。目录里建不了文件、属主留不住、或者改不了名（容器里单独挂进来的
/// 一个文件）时原地覆盖，那几种情况只有这一个办法。磁盘写满、文件设成了只读时报错，原文件
/// 不动。
///
/// Replace a file the server owner also edits (settings, admin lists): write and sync a
/// temporary file, then rename it over the target, so a power cut leaves either the old or the
/// new content. Unchanged content is not written.
///
/// A symbolic link stays and the file it points to is replaced; the new file takes the old
/// one's permissions and owner (these files hold secrets, so 600 must not become 644). When the
/// folder takes no new files, the owner cannot be kept, or the rename is refused (a single file
/// mounted into a container) the file is overwritten in place, the only way left there. A full
/// disk or a read-only file is an error and leaves the original alone.
pub fn replace_user_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let target = fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    if fs::read(&target).is_ok_and(|old| old == bytes) {
        return Ok(());
    }
    let existing = fs::metadata(&target).ok();
    // 改名会绕过只读，直接写才会照规矩被拒。
    // A rename would get around read-only; a plain write is refused as it should be.
    if existing
        .as_ref()
        .is_some_and(|existing| existing.permissions().readonly())
    {
        return fs::write(&target, bytes);
    }
    let dir = match target.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    let (tmp, mut file) = match temp_file(dir, "config") {
        Ok(created) => created,
        Err(error)
            if existing.is_some()
                && matches!(
                    error.kind(),
                    io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem
                ) =>
        {
            return fs::write(&target, bytes);
        }
        Err(error) => return Err(error),
    };
    // 先定权限再写内容：临时文件里也有密钥。
    // Permissions before content: the temporary file holds the secrets too.
    if let Some(existing) = existing
        && keep_owner_and_mode(&file, &existing).is_err()
    {
        drop(file);
        let _ = fs::remove_file(&tmp);
        return fs::write(&target, bytes);
    }
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    if let Err(error) = written {
        let _ = fs::remove_file(&tmp);
        return Err(error);
    }
    if run_with_retries(|| fs::rename(&tmp, &target).is_ok()) {
        return Ok(());
    }
    let overwritten = fs::write(&target, bytes);
    let _ = fs::remove_file(&tmp);
    overwritten
}

/// 让 `file` 的属主、属组和权限位与 `existing` 相同。Windows 上新文件跟目录的权限走。
///
/// Give `file` the owner, group and mode of `existing`. On Windows a new file takes the
/// folder's permissions.
#[cfg(unix)]
fn keep_owner_and_mode(file: &File, existing: &fs::Metadata) -> io::Result<()> {
    use std::os::unix::fs::{MetadataExt, fchown};
    let created = file.metadata()?;
    if (created.uid(), created.gid()) != (existing.uid(), existing.gid()) {
        fchown(file, Some(existing.uid()), Some(existing.gid()))?;
    }
    file.set_permissions(existing.permissions())
}

#[cfg(not(unix))]
fn keep_owner_and_mode(_: &File, _: &fs::Metadata) -> io::Result<()> {
    Ok(())
}

/// 官方 rollback 那一步：`rename(backup → target)` 也最多重试 10 次。
fn restore_backup(bk: &Path, target: &Path) -> bool {
    run_with_retries(|| {
        let _ = fs::rename(bk, target);
        target.is_file()
    })
}

/// 从复合标签里取字段（`CompoundTag` 键序无关，重名按最后一次）。
fn field<'a>(tag: &'a Tag, key: &str) -> Option<&'a Tag> {
    match tag {
        Tag::Compound(entries) => entries
            .iter()
            .rev()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value),
        _ => None,
    }
}

/// `level.dat` 是从哪里读出来的，交给调用方记日志。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LevelSource {
    /// 从 `level.dat` 正常读到。
    Primary,
    /// `level.dat` 坏了或读不到，退回 `level.dat_old`。
    Fallback,
    /// 老布局，返回的占位数据不能作为新世界保存。
    Legacy,
    /// 文件在，可是一份都读不出来。不能当成新世界：那样会换一个新种子，再接着写原来的区块。
    /// The files are there but none can be read. This is no fresh world: that would pick a new
    /// seed and carry on writing over the old chunks.
    Damaged,
    /// 两个文件都没有，是全新世界。
    Fresh,
}

/// 启动读到的关卡数据。
#[derive(Debug, Clone)]
pub struct LoadedLevel {
    pub data: LevelData,
    pub source: LevelSource,
    /// 读不出来的文件各是为什么，都读得出来时是空的。
    /// Why each unreadable file could not be read; empty when none was.
    pub problems: Vec<String>,
}

/// 没有这个文件是 `Ok(None)`。 / `Ok(None)` when there is no such file.
fn read_level_file(path: &Path) -> Result<Option<LevelData>, String> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.to_string()),
    };
    LevelData::from_gzip(&bytes)
        .map(Some)
        .map_err(|e| e.to_string())
}

/// 启动读 `level.dat`：正常文件优先，坏文件退回 `level.dat_old`（官方
/// `LevelStorageAccess.getUnfixedDataTagWithFallback`）。老布局和两份都读不出来的单独标记，
/// 交给存档会话拒绝。
pub fn load_level_data(dir: &WorldDir) -> LoadedLevel {
    let mut problems = Vec::new();
    let mut found = None;
    if dir.has_legacy_layout() {
        found = Some((LevelData::default(), LevelSource::Legacy));
    } else {
        for (path, source) in [
            (dir.level_dat(), LevelSource::Primary),
            (dir.level_dat_old(), LevelSource::Fallback),
        ] {
            match read_level_file(&path) {
                Ok(Some(data)) => {
                    found = Some((data, source));
                    break;
                }
                Ok(None) => {}
                Err(error) => problems.push(format!("{}: {error}", path.display())),
            }
        }
    }
    let (data, source) = found.unwrap_or_else(|| {
        // 官方 `hasWorldData` 只看文件在不在，在而读不出来就停下来。
        // Vanilla `hasWorldData` only asks whether a file exists, and stops when one does but
        // cannot be read.
        let source = if problems.is_empty() {
            LevelSource::Fresh
        } else {
            LevelSource::Damaged
        };
        (LevelData::default(), source)
    });
    LoadedLevel {
        data,
        source,
        problems,
    }
}

/// 官方 `LevelStorageAccess.restoreLevelDataFromOld`：读不出来的 `level.dat` 改名留着，
/// `level.dat_old` 顶上来。不这么做，下一次存盘会把坏的那份轮换过去，盖掉唯一的好备份。
///
/// Vanilla `LevelStorageAccess.restoreLevelDataFromOld`: an unreadable `level.dat` is renamed and
/// kept, and `level.dat_old` takes its place. Otherwise the next save would rotate the bad one over
/// the only good copy.
pub fn restore_level_from_old(dir: &WorldDir) -> io::Result<()> {
    let current = dir.level_dat();
    let kept = dir.root().join(format!(
        "level.dat_corrupted_{}",
        file_name_stamp(chrono::Local::now())
    ));
    match fs::rename(&current, kept) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    fs::rename(dir.level_dat_old(), current)
}

/// 编出 `level.dat` 的 gzip 字节。世界线程只编码，写盘交给 IO 线程。
/// Encode `level.dat` to gzip bytes; the world thread only encodes.
pub fn encode_level_data(data: &LevelData) -> io::Result<Vec<u8>> {
    data.to_gzip()
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))
}

/// 写 `level.dat`，照官方 `saveDataTag`：写临时文件 → 轮换 `level.dat_old`。
/// 测试用；运行中的保存走 [`encode_level_data`] + IO 线程。
/// Write `level.dat` (startup/tests); run-time saves use `encode_level_data` + IO.
pub fn save_level_data(dir: &WorldDir, data: &LevelData) -> io::Result<()> {
    safe_replace(
        &dir.level_dat(),
        &encode_level_data(data)?,
        Some(&dir.level_dat_old()),
    )
}

/// 编出官方 `players/data/<uuid>.dat` 的 gzip 字节。写盘交给 IO 线程。
pub fn encode_player_data(data: &PlayerData) -> io::Result<Vec<u8>> {
    data.to_gzip()
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))
}

/// 玩家存档的主文件和备份文件路径，交给 IO 线程做 `_old` 轮换。
pub fn player_paths(dir: &WorldDir, uuid: &str) -> (PathBuf, PathBuf) {
    (dir.player_dat(uuid), dir.player_dat_old(uuid))
}

/// 读玩家存档并解析好（连接任务做）。
/// 主文件坏了就另存 `<uuid>_corrupted_<本地日期和时间>.dat` 并退回 `<uuid>.dat_old`（官方 §8）。
/// 文件不存在或都坏了返回 `None`，按新玩家进服。
///
/// Read and parse a player save (done by the connection task). A damaged file is kept as
/// `<uuid>_corrupted_<local date and time>.dat` and `<uuid>.dat_old` takes its place (vanilla
/// §8). `None` when there is no readable file: the player joins as new.
pub fn read_player_data(dir: &WorldDir, uuid: &str) -> Option<PlayerData> {
    read_valid_player(dir, uuid).map(|(_, data)| data)
}

/// 同 [`read_player_data`]，返回文件的原始 gzip 字节。
/// Like [`read_player_data`], returning the raw gzip bytes of the file.
pub fn read_player_bytes(dir: &WorldDir, uuid: &str) -> Option<Vec<u8>> {
    read_valid_player(dir, uuid).map(|(bytes, _)| bytes)
}

fn read_valid_player(dir: &WorldDir, uuid: &str) -> Option<(Vec<u8>, PlayerData)> {
    let read = |path: &Path| match fs::read(path) {
        Ok(bytes) => match PlayerData::from_gzip(&bytes) {
            Ok(data) => Ok(Some((bytes, data))),
            Err(error) => Err(error.to_string()),
        },
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.to_string()),
    };
    let primary = dir.player_dat(uuid);
    let damaged = match read(&primary) {
        Ok(Some(found)) => return Some(found),
        Ok(None) => false,
        Err(error) => {
            // 官方 `PlayerDataStorage.backup`。 / Official `PlayerDataStorage.backup`.
            let copy = corrupted_copy_path(&primary);
            match fs::copy(&primary, &copy) {
                Ok(_) => {
                    tracing::error!(player = uuid, %error, copy = %copy.display(), "this player's save cannot be read; a copy was kept");
                }
                Err(copy) => {
                    tracing::error!(player = uuid, %error, %copy, file = %primary.display(), "this player's save cannot be read, and could not be copied aside either");
                }
            }
            true
        }
    };
    let old = dir.player_dat_old(uuid);
    match read(&old) {
        Ok(Some(found)) => {
            if damaged {
                tracing::warn!(player = uuid, file = %old.display(), "using this player's previous save instead");
            }
            Some(found)
        }
        Ok(None) => {
            if damaged {
                tracing::error!(
                    player = uuid,
                    "this player has no previous save either and starts over"
                );
            }
            None
        }
        Err(error) => {
            tracing::error!(player = uuid, %error, file = %old.display(), "this player's previous save cannot be read either; they start over");
            None
        }
    }
}

/// 写一份 `data/` saved data。官方 `SavedDataStorage` 的根是
/// `{ data: <codec 值>, DataVersion: <int> }`，gzip 压缩。
pub fn write_saved_data(dir: &WorldDir, id: &str, data: &Tag) -> io::Result<()> {
    write_saved_data_at(&dir.saved_data(id), data)
}

/// 编出官方 `SavedDataStorage.encodeUnchecked` 的 gzip 字节：根是
/// `{ data: <codec 值>, DataVersion: <int> }`。世界线程只编码，写盘交给 IO 线程。
/// Encode the official `SavedDataStorage.encodeUnchecked` envelope to gzip bytes.
/// The world thread only encodes; the IO thread writes.
pub fn encode_saved_data(data: &Tag) -> io::Result<Vec<u8>> {
    let root = Tag::Compound(vec![
        ("data".to_owned(), data.clone()),
        ("DataVersion".to_owned(), Tag::Int(version::DATA_VERSION)),
    ]);
    write_compressed("", &root, Compression::Gzip)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))
}

/// 按绝对路径写一份 saved data。边界（维度目录）和全局 `data/` 共用这一层。
/// 测试/启动用；运行中的保存走 [`encode_saved_data`] + IO 线程。
/// Write a saved-data file at an absolute path. Used at startup and in tests;
/// run-time saves go through `encode_saved_data` + the IO thread.
pub fn write_saved_data_at(path: &Path, data: &Tag) -> io::Result<()> {
    safe_replace(path, &encode_saved_data(data)?, None)
}

/// 读一份 `data/` saved data 的 `data` 内容，见 [`read_saved_data_at`]。
/// Read the `data` of one file under `data/`, see [`read_saved_data_at`].
pub fn read_saved_data(dir: &WorldDir, id: &str) -> Option<Tag> {
    read_saved_data_at(&dir.saved_data(id))
}

/// 按绝对路径读一份 saved data 的 `data` 内容。读不出来就当成没有，和官方
/// `SavedDataStorage.readSavedData` 一样从头建一份；下次存盘会盖掉它，所以先在旁边留一份副本。
///
/// Read a saved-data `data` compound from an absolute path. An unreadable file counts as missing
/// and starts over, as vanilla `SavedDataStorage.readSavedData` does; the next save replaces it, so
/// a copy is kept next to it first.
pub fn read_saved_data_at(path: &Path) -> Option<Tag> {
    try_read_saved_data_at(path).unwrap_or_else(|error| {
        let copy = corrupted_copy_path(path);
        match fs::copy(path, &copy) {
            Ok(_) => {
                tracing::error!(file = %path.display(), %error, copy = %copy.display(), "this world data cannot be read and starts over; a copy was kept");
            }
            Err(copy) => {
                tracing::error!(file = %path.display(), %error, %copy, "this world data cannot be read and starts over, and could not be copied aside either");
            }
        }
        None
    })
}

/// 同 [`read_saved_data_at`]，但读不出来时交给调用方决定，什么文件都不动。没有这个文件是
/// `Ok(None)`。
///
/// Like [`read_saved_data_at`], but leaves an unreadable file to the caller and touches nothing.
/// `Ok(None)` when there is no such file.
pub fn try_read_saved_data_at(path: &Path) -> io::Result<Option<Tag>> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let (_name, entries) = read_compressed(&bytes, Compression::Gzip, Accounter::saved())
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error.to_string()))?;
    Ok(field(&Tag::Compound(entries), "data").cloned())
}

/// 补 10：Bamboo 没建模的 saved data **不写空
/// `{}` 文件。官方 `SavedDataStorage.computeIfAbsent` 找不到文件就用默认构造，
/// 「没有就不写」是安全的；写空 `{}` 反而可能被官方 codec 当成坏档。已经存在的
/// 这类文件（旧世界或官方服务端写的）原样保留，读盘时照常处理。
/// Item 10: unmodelled saved data is NOT written as empty `{}` files. Official
/// `SavedDataStorage.computeIfAbsent` constructs defaults when a file is
/// missing, so not writing is safe; an empty `{}` could be read as corrupt by
/// an official codec. Existing such files are left untouched.
///
/// Written files are `level.dat`, `game_rules.dat`, `world_border.dat`,
/// `world_clocks.dat`, `world_gen_settings.dat`, `weather.dat`, `chunk_tickets.dat` and
/// one `command_storage.dat` per namespace, all via `SaveSession::encode_saves`.
/// 连接层进服时读一份官方格式的进度档案（纯文本 JSON）。
/// 文件不存在、读失败或不是 UTF-8 时返回 `None`，按新玩家处理；不 panic。
pub fn read_player_advancements(dir: &WorldDir, uuid: &str) -> Option<String> {
    fs::read_to_string(dir.player_advancements(uuid)).ok()
}

/// 玩家的两份 JSON 档案：统计（官方 `ServerStatsCounter.save`）和进度
/// （`PlayerAdvancements.save`）。两者都是世界线程编好文本、IO 线程写盘。
///
/// A player's two JSON files: statistics (official `ServerStatsCounter.save`) and
/// advancements (`PlayerAdvancements.save`). The world thread encodes the text and the
/// IO thread writes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PlayerTextFile {
    Stats,
    Advancements,
}

impl PlayerTextFile {
    /// 两份档案，顺序照官方 `PlayerList.save`：统计在进度前面。
    ///
    /// Both files in vanilla `PlayerList.save` order: statistics before advancements.
    pub const ALL: [Self; 2] = [Self::Stats, Self::Advancements];

    /// 这名玩家的这份档案在世界目录里的路径。
    ///
    /// Where this player's file lives in the world directory.
    pub fn path(self, dir: &WorldDir, uuid: &str) -> PathBuf {
        match self {
            Self::Stats => dir.player_stats(uuid),
            Self::Advancements => dir.player_advancements(uuid),
        }
    }

    /// 在 [`Self::ALL`] 里的位置，按文件分槽的定长数组用它当下标。
    ///
    /// This file's position in [`Self::ALL`], the index of per-file fixed arrays.
    pub const fn slot(self) -> usize {
        match self {
            Self::Stats => 0,
            Self::Advancements => 1,
        }
    }

    /// 日志里怎么称呼这份档案（官方 `Couldn't save stats to {}` /
    /// `Couldn't save player advancements to {}`）。
    ///
    /// How a log line names this file.
    pub const fn description(self) -> &'static str {
        match self {
            Self::Stats => "statistics",
            Self::Advancements => "advancements",
        }
    }
}

/// 写一份玩家 JSON 档案。官方先 `FileUtil.createDirectoriesSafe` 建上级目录，再用 UTF-8 的
/// `Files.newBufferedWriter` 直接覆盖，不刷盘；这里同样建目录、不刷盘，但先写
/// `<名字>.json.tmp` 再改名盖上去：进服的连接线程会同时读这个文件，改名对它是原子的，
/// 读不到写了一半的 JSON，中途关服也不会留下半个文件。
///
/// Write one player JSON file. Vanilla runs `FileUtil.createDirectoriesSafe` on the
/// parent and overwrites through a UTF-8 `Files.newBufferedWriter` without syncing; this
/// creates the parent and does not sync either, but writes `<name>.json.tmp` and renames
/// it over the target: a joining connection thread may read the file at the same time,
/// and the rename is atomic to it, so it never sees half a JSON, nor does a shutdown
/// midway leave one behind.
pub fn write_player_text(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, bytes)?;
    fs::rename(&tmp, path)
}

/// 连接层进服时读一份官方格式的统计档案（纯文本 JSON）。文件不存在、读失败或不是
/// UTF-8 时返回 `None`，按没有统计处理。
///
/// Read one official-format statistics file (plain JSON text) on join. `None` when the
/// file is missing, unreadable or not UTF-8; the player then starts without statistics.
pub fn read_player_stats(dir: &WorldDir, uuid: &str) -> Option<String> {
    fs::read_to_string(dir.player_stats(uuid)).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "bamboo-world-dir-{tag}-{}-{}",
                std::process::id(),
                TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&path);
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// F8：官方 `Util.runWithRetries(10, ...)` 的步数：最多 10 次，
    /// 第 10 次成功就算成功，一直失败返回 false 且正好试 10 次。
    /// F8: official `Util.runWithRetries(10, ...)` — at most 10 attempts;
    /// succeeding on the 10th counts, persistent failure tries exactly 10.
    #[test]
    fn run_with_retries_tries_at_most_ten_times() {
        let mut attempts = 0;
        assert!(run_with_retries(|| {
            attempts += 1;
            attempts >= 10
        }));
        assert_eq!(attempts, 10);

        let mut attempts = 0;
        assert!(!run_with_retries(|| {
            attempts += 1;
            false
        }));
        assert_eq!(attempts, 10);
    }

    /// F8：备份这一步重试 10 次仍失败时，`safe_replace` 报错，
    /// 原主文件原封不动，临时文件也清掉（绝不留下半写的世界）。
    /// F8: when the backup step fails through all 10 retries, `safe_replace`
    /// returns Err, the original file is untouched and the temp file is gone.
    #[test]
    fn a_failed_backup_leaves_the_original_intact() {
        let tmp = TempDir::new("retry-backup");
        fs::create_dir_all(&tmp.0).unwrap();
        let target = tmp.0.join("level.dat");
        fs::write(&target, b"original").unwrap();
        // 备份路径的父目录是个普通文件：rename 必然失败，10 次都不行。
        let blocker = tmp.0.join("blocker");
        fs::write(&blocker, b"not a directory").unwrap();
        let backup = blocker.join("level.dat_old");

        assert!(safe_replace(&target, b"new", Some(&backup)).is_err());
        assert_eq!(fs::read(&target).unwrap(), b"original");
        assert!(
            fs::read_dir(&tmp.0)
                .unwrap()
                .flatten()
                .all(|entry| !entry.file_name().to_string_lossy().contains(".tmp")),
            "the temporary file must be cleaned up"
        );
    }

    /// `data/` 下的文件没有 `_old` 备份（游戏规则、世界时钟、世界边界、袭击、
    /// `world_gen_settings.dat` 里的种子）。替换过程里主文件一刻都不能消失：
    /// 进程在那一刻被杀，重启后读不到文件，这些数据就全部退回默认值。
    ///
    /// Files under `data/` have no `_old` backup (game rules, world clocks, the
    /// world border, raids, the seed in `world_gen_settings.dat`). The main file
    /// must never be missing during a replace: a process killed at that instant
    /// restarts with every one of them back at its default.
    #[test]
    fn a_replace_without_backup_never_leaves_the_target_missing() {
        use std::sync::atomic::AtomicBool;

        let tmp = TempDir::new("no-gap");
        fs::create_dir_all(&tmp.0).unwrap();
        let target = tmp.0.join("game_rules.dat");
        fs::write(&target, b"0").unwrap();
        let done = AtomicBool::new(false);
        let missing = std::thread::scope(|scope| {
            let watcher = scope.spawn(|| {
                let mut missing = 0_u32;
                while !done.load(Ordering::Relaxed) {
                    // 只数「文件不存在」：别的瞬时错误不是这里要查的窗口。
                    // Count only "not found"; other transient errors are not this gap.
                    if let Err(error) = fs::metadata(&target)
                        && error.kind() == io::ErrorKind::NotFound
                    {
                        missing += 1;
                    }
                }
                missing
            });
            for round in 0..400_u32 {
                safe_replace(&target, round.to_string().as_bytes(), None).unwrap();
            }
            done.store(true, Ordering::Relaxed);
            watcher.join().unwrap()
        });
        assert_eq!(missing, 0, "the target was missing during a replace");
        assert_eq!(fs::read(&target).unwrap(), b"399");
        let leftovers: Vec<_> = fs::read_dir(&tmp.0)
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name())
            .filter(|name| name != "game_rules.dat")
            .collect();
        assert!(leftovers.is_empty(), "leftover files: {leftovers:?}");
    }

    /// 换掉用户的文件：写到一半读不到半份，不留临时文件，内容没变就不碰。
    ///
    /// Replacing a user's file: no half-written content, no leftovers, and unchanged content
    /// is not written.
    #[test]
    fn a_user_file_is_replaced_whole_and_left_alone_when_unchanged() {
        let tmp = TempDir::new("user-file");
        fs::create_dir_all(&tmp.0).unwrap();
        let path = tmp.0.join("bamboo.toml");
        replace_user_file(&path, b"new").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"new");
        let before = fs::metadata(&path).unwrap().modified().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        replace_user_file(&path, b"new").unwrap();
        assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), before);

        let [short, long] = [vec![b'a'; 10], vec![b'b'; 200_000]];
        replace_user_file(&path, &short).unwrap();
        let done = std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                while !done.load(Ordering::Relaxed) {
                    let seen = fs::read(&path).unwrap();
                    assert!(seen == short || seen == long, "{} bytes", seen.len());
                }
            });
            for round in 0..200 {
                let next = if round % 2 == 0 { &long } else { &short };
                let result = replace_user_file(&path, next);
                if result.is_err() {
                    done.store(true, Ordering::Relaxed);
                }
                result.unwrap();
            }
            done.store(true, Ordering::Relaxed);
        });
        assert_eq!(fs::read_dir(&tmp.0).unwrap().count(), 1);
    }

    /// 符号链接留着，权限照旧；目录里建不了文件时原地写。
    ///
    /// The symbolic link stays, the mode stays, and a folder that takes no new files gets the
    /// content written in place.
    #[cfg(unix)]
    #[test]
    fn a_user_file_keeps_its_link_mode_and_works_in_a_closed_folder() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
        let tmp = TempDir::new("user-file-unix");
        let shared = tmp.0.join("shared");
        fs::create_dir_all(&shared).unwrap();
        let real = shared.join("real.toml");
        fs::write(&real, b"old").unwrap();
        fs::set_permissions(&real, fs::Permissions::from_mode(0o600)).unwrap();
        let link = tmp.0.join("bamboo.toml");
        symlink(&real, &link).unwrap();

        replace_user_file(&link, b"new").unwrap();
        assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
        assert_eq!(fs::read(&real).unwrap(), b"new");
        assert_eq!(fs::metadata(&real).unwrap().mode() & 0o777, 0o600);

        fs::set_permissions(&shared, fs::Permissions::from_mode(0o555)).unwrap();
        let closed = File::create(shared.join("probe")).is_err();
        let written = replace_user_file(&link, b"in place");
        fs::set_permissions(&shared, fs::Permissions::from_mode(0o755)).unwrap();
        written.unwrap();
        assert_eq!(fs::read(&real).unwrap(), b"in place");
        assert_eq!(fs::metadata(&real).unwrap().mode() & 0o777, 0o600);
        // root 不受目录权限限制。 / Root ignores folder permissions.
        if closed {
            assert_eq!(fs::read_dir(&shared).unwrap().count(), 1);
        }
    }

    #[test]
    fn layout_uses_the_26_3_paths() {
        let tmp = TempDir::new("layout");
        let dir = WorldDir::new(&tmp.0);
        dir.create_layout().unwrap();
        assert!(dir.root().is_dir());
        assert!(dir.region_dir(DimId::Overworld).is_dir());
        assert!(dir.entities_dir(DimId::Overworld).is_dir());
        assert!(dir.poi_dir(DimId::Overworld).is_dir());
        assert!(dir.dimension_data_dir(DimId::Overworld).is_dir());
        assert!(dir.players_data_dir().is_dir());
        assert_eq!(
            dir.saved_data("minecraft:game_rules"),
            tmp.0.join("data/minecraft/game_rules.dat")
        );
        assert_eq!(
            dir.chunk_tickets(DimId::Overworld),
            tmp.0
                .join("dimensions/minecraft/overworld/data/minecraft/chunk_tickets.dat")
        );
        // 袭击按维度存（官方 `ServerLevel` 构造器取本维度的 `getDataStorage()`）。
        // Raids are per dimension (the official `ServerLevel` constructor uses
        // its own `getDataStorage()`).
        assert_eq!(
            dir.raids_dat(DimId::Overworld),
            tmp.0
                .join("dimensions/minecraft/overworld/data/minecraft/raids.dat")
        );
        assert_eq!(
            dir.legacy_raids_dat(),
            tmp.0.join("data/minecraft/raids.dat")
        );
    }

    /// 三个维度的目录照官方 `DimensionType.getStorageFolder`；`create_layout` 只建主世界，
    /// 别的维度由 `create_dimension_layout` 按需建。
    #[test]
    fn dimension_folders_follow_get_storage_folder() {
        let tmp = TempDir::new("dimensions");
        let dir = WorldDir::new(&tmp.0);
        for (dim, folder) in [
            (DimId::Overworld, "dimensions/minecraft/overworld"),
            (DimId::Nether, "dimensions/minecraft/the_nether"),
            (DimId::End, "dimensions/minecraft/the_end"),
        ] {
            assert_eq!(dir.dimension_dir(dim), tmp.0.join(folder));
            assert_eq!(dir.region_dir(dim), tmp.0.join(folder).join("region"));
            assert_eq!(
                dir.world_border_dat(dim),
                tmp.0.join(folder).join("data/minecraft/world_border.dat")
            );
        }
        dir.create_layout().unwrap();
        assert!(!dir.dimension_dir(DimId::Nether).exists());
        dir.create_dimension_layout(DimId::Nether).unwrap();
        for directory in [
            dir.region_dir(DimId::Nether),
            dir.entities_dir(DimId::Nether),
            dir.poi_dir(DimId::Nether),
            dir.dimension_data_dir(DimId::Nether),
        ] {
            assert!(directory.is_dir(), "{} 没建", directory.display());
        }
        assert!(!dir.dimension_dir(DimId::End).exists());
    }

    #[test]
    fn level_dat_round_trips_and_rotates_old() {
        let tmp = TempDir::new("level");
        let dir = WorldDir::new(&tmp.0);
        dir.create_layout().unwrap();

        assert_eq!(load_level_data(&dir).source, LevelSource::Fresh);

        let first = LevelData {
            time: 100,
            ..LevelData::default()
        };
        save_level_data(&dir, &first).unwrap();
        assert!(dir.level_dat().exists());
        assert_eq!(load_level_data(&dir).data.time, 100);

        let second = LevelData {
            time: 200,
            ..LevelData::default()
        };
        save_level_data(&dir, &second).unwrap();
        assert_eq!(load_level_data(&dir).data.time, 200);
        // 旧的 level.dat 应该轮换到 level.dat_old。
        assert!(dir.level_dat_old().exists());
        assert_eq!(
            read_level_file(&dir.level_dat_old()).unwrap().unwrap().time,
            100
        );
    }

    #[test]
    fn a_corrupt_primary_falls_back_to_old() {
        let tmp = TempDir::new("fallback");
        let dir = WorldDir::new(&tmp.0);
        dir.create_layout().unwrap();
        let data = LevelData {
            time: 777,
            ..LevelData::default()
        };
        save_level_data(&dir, &data).unwrap();
        // 造一份备份：再存一次把 777 挪到 _old。
        let newer = LevelData {
            time: 888,
            ..LevelData::default()
        };
        save_level_data(&dir, &newer).unwrap();
        // 打坏主文件，读取应退回 _old 的 777。
        fs::write(dir.level_dat(), b"not gzip nbt").unwrap();
        let loaded = load_level_data(&dir);
        assert_eq!(loaded.source, LevelSource::Fallback);
        assert_eq!(loaded.data.time, 777);
        assert_eq!(loaded.problems.len(), 1);

        // 好的那份顶上来，坏的改名留着；再存一次也不会盖掉唯一的好备份。
        // The good one moves up and the bad one is kept under another name, so another save does
        // not cost the only good copy.
        restore_level_from_old(&dir).unwrap();
        assert_eq!(load_level_data(&dir).source, LevelSource::Primary);
        assert!(!dir.level_dat_old().exists());
        save_level_data(&dir, &newer).unwrap();
        assert_eq!(
            read_level_file(&dir.level_dat_old()).unwrap().unwrap().time,
            777
        );
        let kept: Vec<_> = fs::read_dir(&tmp.0)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.to_string_lossy().contains("level.dat_corrupted_"))
            .collect();
        assert_eq!(kept.len(), 1, "{kept:?}");
        assert_eq!(fs::read(&kept[0]).unwrap(), b"not gzip nbt");
    }

    /// 文件在却读不出来不是新世界，哪怕另一份干脆没有。
    /// Files that are there but unreadable are no fresh world, even with the other one gone.
    #[test]
    fn unreadable_level_files_are_not_a_fresh_world() {
        let tmp = TempDir::new("damaged-level");
        let dir = WorldDir::new(&tmp.0);
        dir.create_layout().unwrap();
        fs::write(dir.level_dat_old(), b"cut off").unwrap();
        let loaded = load_level_data(&dir);
        assert_eq!(loaded.source, LevelSource::Damaged);
        assert_eq!(loaded.problems.len(), 1);
        fs::write(dir.level_dat(), b"").unwrap();
        let loaded = load_level_data(&dir);
        assert_eq!(loaded.source, LevelSource::Damaged);
        assert_eq!(loaded.problems.len(), 2);
    }

    #[test]
    fn legacy_layout_is_distinct_from_a_fresh_world() {
        let tmp = TempDir::new("legacy");
        let dir = WorldDir::new(&tmp.0);
        fs::create_dir_all(tmp.0.join("region")).unwrap();
        let loaded = load_level_data(&dir);
        assert_eq!(loaded.source, LevelSource::Legacy);
        assert_eq!(loaded.data.time, 0);
    }

    #[test]
    fn saved_data_writes_the_official_envelope() {
        let tmp = TempDir::new("saved");
        let dir = WorldDir::new(&tmp.0);
        dir.create_layout().unwrap();
        let value = Tag::Compound(vec![("keepTerrain".to_owned(), Tag::Byte(0))]);
        write_saved_data(&dir, "minecraft:game_rules", &value).unwrap();
        assert_eq!(read_saved_data(&dir, "minecraft:game_rules"), Some(value));
        // 补 10：建目录不会凭空写出 saved data，官方 computeIfAbsent 会自己造默认值。
        assert!(
            read_saved_data(&dir, "minecraft:weather").is_none(),
            "creating the layout must not write saved data files"
        );
    }

    /// 官方 `Player.getStringUUID()` 带连字符，玩家文件名必须是这个形式。
    /// Official `Player.getStringUUID()` is hyphenated; the file stem must be too.
    #[test]
    fn player_file_uses_the_hyphenated_uuid() {
        let bytes = [
            0x06, 0x9a, 0x79, 0xf4, 0x44, 0xe9, 0x47, 0x26, 0xa5, 0xbe, 0xfc, 0xa9, 0x0e, 0x38,
            0xaa, 0xf5,
        ];
        let uuid = player_uuid_string(&bytes);
        assert_eq!(uuid, "069a79f4-44e9-4726-a5be-fca90e38aaf5");
        let dir = WorldDir::new("world");
        assert_eq!(
            dir.player_dat(&uuid),
            PathBuf::from("world/players/data/069a79f4-44e9-4726-a5be-fca90e38aaf5.dat")
        );
        assert_eq!(
            dir.player_dat_old(&uuid),
            PathBuf::from("world/players/data/069a79f4-44e9-4726-a5be-fca90e38aaf5.dat_old")
        );
    }

    /// 坏文件的备份名照 `FileNameDateFormatter`：`yyyy-MM-dd_HH-mm-ss`，不是毫秒。
    /// The corrupted-backup name follows `FileNameDateFormatter` (a date, not millis).
    #[cfg(unix)]
    #[test]
    fn corrupted_backup_name_uses_the_local_date_after_midnight() {
        if std::env::var_os("BAMBOO_TEST_BACKUP_ZONE").is_none() {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .env("TZ", "Asia/Shanghai")
                .env("BAMBOO_TEST_BACKUP_ZONE", "1")
                .arg("--exact")
                .arg("world_dir::tests::corrupted_backup_name_uses_the_local_date_after_midnight")
                .status()
                .unwrap();
            assert!(status.success());
            return;
        }
        let instant = chrono::DateTime::parse_from_rfc3339("2026-12-31T16:02:03Z").unwrap();
        assert_eq!(file_name_stamp(instant.into()), "2027-01-01_00-02-03");
    }

    /// 官方存档时不看有多深，读档到 512 层就整份放弃。自己存的要读得回来：外面多包几层也不丢。
    ///
    /// Vanilla does not look at the nesting while saving and gives up on all of it past 512 levels
    /// while loading. What we save has to load again, a few more levels around it included.
    #[test]
    fn a_player_with_deeply_nested_data_loads_again() {
        let tmp = TempDir::new("deep-player");
        let dir = WorldDir::new(&tmp.0);
        dir.create_layout().unwrap();
        let uuid = player_uuid_string(&[0xcd; 16]);
        let deep = (0..mc_bamboo_nbt::MAX_DEPTH + 60).fold(Tag::Int(5), |inner, _| {
            Tag::Compound(vec![("in".to_owned(), inner)])
        });
        let mut player = PlayerData::default();
        player.preserved.push(("BukkitValues".to_owned(), deep));
        fs::write(dir.player_dat(&uuid), encode_player_data(&player).unwrap()).unwrap();
        let loaded = read_player_data(&dir, &uuid).expect("读得回来");
        assert_eq!(loaded.preserved, player.preserved);
        assert!(!has_corrupted_copy(&dir));
    }

    fn has_corrupted_copy(dir: &WorldDir) -> bool {
        fs::read_dir(dir.players_data_dir()).unwrap().any(|entry| {
            entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .contains("_corrupted_")
        })
    }

    #[test]
    fn corrupted_backup_name_uses_the_official_date_format() {
        use chrono::{Local, TimeZone};
        let epoch = Local
            .with_ymd_and_hms(1970, 1, 1, 0, 0, 0)
            .single()
            .unwrap();
        assert_eq!(file_name_stamp(epoch), "1970-01-01_00-00-00");
        let stamp = file_name_stamp(Local.timestamp_opt(1_763_000_000, 0).unwrap());
        assert_eq!(stamp.len(), 19, "yyyy-MM-dd_HH-mm-ss");
        assert_eq!(&stamp[4..5], "-");
        assert_eq!(&stamp[7..8], "-");
        assert_eq!(&stamp[10..11], "_");
        assert_eq!(&stamp[13..14], "-");
        assert_eq!(&stamp[16..17], "-");

        let tmp = TempDir::new("corrupt-name");
        let dir = WorldDir::new(&tmp.0);
        dir.create_layout().unwrap();
        let uuid = player_uuid_string(&[0xab; 16]);
        let (main, old) = player_paths(&dir, &uuid);
        let good = PlayerData::default();
        let good_bytes = encode_player_data(&good).unwrap();
        safe_replace(&main, &good_bytes, Some(&old)).unwrap();
        fs::write(&main, b"broken").unwrap();

        assert_eq!(read_player_bytes(&dir, &uuid), None);
        let backups: Vec<String> = fs::read_dir(dir.players_data_dir())
            .unwrap()
            .filter_map(Result::ok)
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains("_corrupted_"))
            .collect();
        assert_eq!(backups.len(), 1, "坏文件要另存一份");
        assert!(
            backups[0].starts_with(&format!("{uuid}_corrupted_")),
            "备份名以带连字符的 uuid 开头：{}",
            backups[0]
        );
        assert!(backups[0].ends_with(".dat"), "备份名以 .dat 结尾");
        // 中间是 yyyy-MM-dd_HH-mm-ss，不含毫秒那种纯数字串。
        let middle = &backups[0][format!("{uuid}_corrupted_").len()..backups[0].len() - 4];
        assert_eq!(middle.len(), 19, "日期段是 19 个字符：{middle}");
        assert_eq!(&middle[10..11], "_", "日期和时间之间是下划线");
    }

    #[test]
    fn player_data_round_trips_with_old_rotation() {
        let tmp = TempDir::new("player");
        let dir = WorldDir::new(&tmp.0);
        dir.create_layout().unwrap();
        let uuid = "01234567-89ab-cdef-0123-456789abcdef";
        let (main, old) = player_paths(&dir, uuid);

        let first = PlayerData {
            position: [1.0, 2.0, 3.0],
            ..PlayerData::default()
        };
        let first_bytes = encode_player_data(&first).unwrap();
        safe_replace(&main, &first_bytes, Some(&old)).unwrap();
        assert_eq!(read_player_bytes(&dir, uuid), Some(first_bytes));

        let second = PlayerData {
            position: [9.0, 9.0, 9.0],
            ..PlayerData::default()
        };
        let second_bytes = encode_player_data(&second).unwrap();
        safe_replace(&main, &second_bytes, Some(&old)).unwrap();
        assert_eq!(read_player_bytes(&dir, uuid), Some(second_bytes));
        assert_eq!(
            PlayerData::from_gzip(&fs::read(&old).unwrap())
                .unwrap()
                .position,
            [1.0, 2.0, 3.0]
        );
    }

    #[test]
    fn a_corrupt_player_file_is_backed_up_and_falls_back_to_old() {
        let tmp = TempDir::new("player-corrupt");
        let dir = WorldDir::new(&tmp.0);
        dir.create_layout().unwrap();
        let uuid = "aaaa";
        let (main, old) = player_paths(&dir, uuid);
        let good = PlayerData {
            position: [7.0, 7.0, 7.0],
            ..PlayerData::default()
        };
        let good_bytes = encode_player_data(&good).unwrap();
        safe_replace(&main, &good_bytes, Some(&old)).unwrap();
        // 再写一次把 good 挪到 _old，然后打坏主文件。
        safe_replace(&main, &good_bytes, Some(&old)).unwrap();
        fs::write(&main, b"broken").unwrap();

        assert_eq!(read_player_bytes(&dir, uuid), Some(good_bytes));
        let backups: Vec<_> = fs::read_dir(dir.players_data_dir())
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().contains("corrupted"))
            .collect();
        assert_eq!(backups.len(), 1, "坏文件要另存一份");
    }

    #[test]
    fn another_opener_creating_a_lock_invalidates_the_preflight() {
        let tmp = TempDir::new("lock-race");
        let dir = WorldDir::new(&tmp.0);
        let mut attempts = 0;
        let (_lock, result) = SessionLock::acquire_validated(&dir, || {
            attempts += 1;
            if attempts == 1 {
                drop(SessionLock::acquire(&dir)?);
            }
            Ok(attempts)
        })
        .unwrap();
        assert_eq!(result, 2);
    }

    #[test]
    fn session_lock_is_exclusive_and_writes_the_snowman() {
        let tmp = TempDir::new("lock");
        let dir = WorldDir::new(&tmp.0);
        let first = SessionLock::acquire(&dir).unwrap();
        // 第二个进程（这里是同一进程里的另一把锁）拿不到。
        assert!(SessionLock::acquire(&dir).is_err());
        drop(first);
        // 释放之后能读到内容，也能再拿锁。
        assert_eq!(fs::read(dir.session_lock()).unwrap(), SNOWMAN);
        assert!(SessionLock::acquire(&dir).is_ok());
    }
}
