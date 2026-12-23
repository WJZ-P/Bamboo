use std::{
    collections::HashMap,
    ffi::OsStr,
    fs::{self, File},
    io::{self, BufReader, Read, Seek, Write},
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
    time::SystemTime,
};

use sha2::{Digest, Sha256};
use tempfile::{NamedTempFile, TempDir};
use zip::{ZipArchive, read::ZipFile, result::ZipError};

use super::Manifest;
use crate::{
    facts::{Layout, PluginFacts},
    report::PluginSource,
};

const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;
pub(crate) const CACHE_DIR: &str = ".plugin-cache";

pub(crate) struct Archive(ZipArchive<BufReader<File>>);

impl Archive {
    pub(crate) fn open(path: &Path) -> io::Result<(Self, Manifest)> {
        let mut archive = ZipArchive::new(BufReader::new(File::open(path)?))?;
        let manifest = {
            let mut entry = open_file(&mut archive, "plugin.toml")?;
            let (size, crc) = (entry.size(), entry.crc32());
            if size > MAX_MANIFEST_BYTES {
                return Err(io::Error::other("plugin.toml exceeds 1 MiB"));
            }
            let mut bytes = Vec::new();
            copy_checked(&mut entry, &mut bytes, size, crc)?;
            let text = std::str::from_utf8(&bytes).map_err(io::Error::other)?;
            toml::from_str(text).map_err(io::Error::other)?
        };
        Ok((Self(archive), manifest))
    }

    /// 只读检查包里有没有当前平台的库。 / Read-only check for this target's library.
    pub(super) fn has_library(&mut self, library: &OsStr) -> bool {
        library.to_str().is_some_and(|library| {
            open_file(&mut self.0, &format!("lib/{}/{library}", crate::TARGET)).is_ok()
        })
    }

    /// 只读检查包里有没有随附的数据包。 / Read-only check for a bundled data pack.
    pub(super) fn has_datapack(&self) -> bool {
        self.0
            .file_names()
            .any(|name| name.starts_with("datapack/"))
    }

    pub(super) fn install(
        self,
        path: &Path,
        library: &OsStr,
    ) -> Result<(PathBuf, Option<Pack>, String), String> {
        self.cache_library(path, library).map_err(|e| e.to_string())
    }

    fn cache_library(
        mut self,
        path: &Path,
        library: &OsStr,
    ) -> io::Result<(PathBuf, Option<Pack>, String)> {
        let library = library
            .to_str()
            .ok_or_else(|| io::Error::other("invalid library name"))?;
        let name = format!("lib/{}/{library}", crate::TARGET);
        let mut reader = self.0.into_inner();
        reader.rewind()?;
        let mut hash = Sha256::new();
        io::copy(&mut reader, &mut hash)?;
        let digest = hash.finalize();
        self.0 = ZipArchive::new(reader)?;
        let mut entry = open_file(&mut self.0, &name).map_err(|e| match e {
            ZipError::FileNotFound => {
                io::Error::other(format!("missing library for {}: {name}", crate::TARGET))
            }
            e => e.into(),
        })?;
        let (size, crc) = (entry.size(), entry.crc32());
        let root = path
            .parent()
            .ok_or_else(|| io::Error::other("missing server directory"))
            .and_then(cache_root)?;
        let cached = root.join(format!("{digest:x}-{}-{library}", crate::TARGET));
        let valid = cached
            .symlink_metadata()
            .is_ok_and(|m| m.is_file() && m.len() == size)
            && File::open(&cached)
                .and_then(|mut file| copy_checked(&mut file, &mut io::sink(), size, crc))
                .is_ok();
        if !valid {
            let mut file = NamedTempFile::new_in(&root)?;
            copy_checked(&mut entry, &mut file, size, crc)?;
            file.persist(&cached)?;
        }
        drop(entry);
        Ok((cached, self.extract_datapack(&root)?, format!("{digest:x}")))
    }

    fn extract_datapack(&mut self, cache: &Path) -> io::Result<Option<Pack>> {
        const PREFIX: &str = "datapack/";
        let entries: Vec<_> = (0..self.0.len())
            .filter(|&i| {
                self.0
                    .name_for_index(i)
                    .is_some_and(|name| name.starts_with(PREFIX))
            })
            .collect();
        if entries.is_empty() {
            return Ok(None);
        }
        let pack = Pack::new(cache)?;
        for index in entries {
            let mut entry = self.0.by_index(index)?;
            let name = &entry.name()[PREFIX.len()..];
            let directory = entry.is_dir();
            let relative = if directory {
                name.trim_end_matches('/')
            } else {
                name
            };
            if relative.is_empty() && directory {
                continue;
            }
            if entry.enclosed_name().is_none()
                || entry.is_symlink()
                || relative.contains(['\\', ':'])
                || relative.split('/').any(|part| {
                    matches!(part, "" | "." | "..") || (cfg!(windows) && !fits_windows(part))
                })
            {
                return Err(io::Error::other("invalid bundled data pack entry"));
            }
            let path = pack.path().join(relative);
            if directory {
                fs::create_dir_all(&path)?;
            } else {
                fs::create_dir_all(path.parent().unwrap())?;
                let mut file = File::create_new(path)?;
                let (size, crc) = (entry.size(), entry.crc32());
                copy_checked(&mut entry, &mut file, size, crc)?;
            }
        }
        Ok(Some(pack))
    }
}

/// 放库的缓存目录，在 `plugins/` 旁边。 / The library cache, next to `plugins/`.
fn cache_root(plugins: &Path) -> io::Result<PathBuf> {
    let root = plugins
        .parent()
        .ok_or_else(|| io::Error::other("missing server directory"))?
        .join(CACHE_DIR);
    match fs::create_dir(&root) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    if !root.symlink_metadata()?.is_dir() {
        return Err(io::Error::other("plugin cache is not a directory"));
    }
    Ok(root)
}

/// 解出来的数据包，不用了就删。旁边的 `.lock` 在用着时一直锁着：进程被杀掉、没来得及删的，下次开服
/// 锁得上，就知道没人用了。
/// An unpacked data pack, deleted when done. The `.lock` next to it stays locked while in use, so a
/// later start can tell one left by a killed process: that one can be locked.
pub(crate) struct Pack {
    folder: TempDir,
    _lock: File,
}

impl Pack {
    const PREFIX: &str = "datapack-";

    fn new(cache: &Path) -> io::Result<Self> {
        let folder = tempfile::Builder::new()
            .prefix(Self::PREFIX)
            .tempdir_in(cache)?;
        let lock = File::create(Self::lock_of(folder.path()))?;
        // 有的网络盘不支持锁，那就只是不自动清理。 / Some network disks cannot lock; carry on.
        let _ = lock.try_lock();
        Ok(Self {
            folder,
            _lock: lock,
        })
    }

    fn lock_of(folder: &Path) -> PathBuf {
        folder.with_extension("lock")
    }

    pub(crate) fn path(&self) -> &Path {
        self.folder.path()
    }

    /// 没人用了就删掉。 / Delete it unless someone uses it.
    fn clear(folder: &Path) {
        let path = Self::lock_of(folder);
        let Ok(lock) = File::create(&path) else {
            return;
        };
        if lock.try_lock().is_ok() && fs::remove_dir_all(folder).is_ok() {
            let _ = fs::remove_file(path);
        }
    }
}

impl Drop for Pack {
    fn drop(&mut self) {
        let _ = fs::remove_file(Self::lock_of(self.folder.path()));
    }
}

/// Windows 上能不能照原样建这个名字：设备名、结尾的点和空格、几个符号都不行。
/// Whether Windows can create this name as it is: no device names, trailing dots or spaces, or
/// reserved characters.
pub(crate) fn fits_windows(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default().trim_end();
    let stem = stem.to_ascii_lowercase();
    let port = |prefix: &str| {
        let number = stem.strip_prefix(prefix);
        number.is_some_and(|number| {
            matches!(number, "¹" | "²" | "³")
                || (number.len() == 1 && number.as_bytes()[0].is_ascii_digit())
        })
    };
    let device = matches!(
        stem.as_str(),
        "con" | "prn" | "aux" | "nul" | "conin$" | "conout$"
    ) || port("com")
        || port("lpt");
    !device
        && !name.ends_with(['.', ' '])
        && !name.contains(['<', '>', ':', '"', '|', '?', '*', '\\'])
}

/// 是不是动态库，`libx.so.1` 也算。 / Whether it is a dynamic library, `libx.so.1` included.
fn is_library(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    !name.starts_with('.')
        && ([".so", ".dylib", ".dll"]
            .iter()
            .any(|end| name.ends_with(end))
            || name.contains(".so."))
}

/// 散装插件的库，和放在同一个文件夹里给它用的其他动态库，按名字排好。
/// A loose plugin's library and the other dynamic libraries in the same folder, by name.
fn loose_libraries(library: &Path) -> io::Result<Vec<PathBuf>> {
    let folder = library
        .parent()
        .ok_or_else(|| io::Error::other("missing library directory"))?;
    let mut all = vec![library.to_owned()];
    for entry in fs::read_dir(folder)? {
        let path = entry?.path();
        let named = path.file_name().and_then(OsStr::to_str);
        if path != library && named.is_some_and(is_library) && path.is_file() {
            all.push(path);
        }
    }
    all.sort();
    Ok(all)
}

/// 库的文件夹里还有放着库的文件夹。 / Whether folders next to the library hold libraries, too.
fn nested_libraries(folder: &Path) -> bool {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    entries
        .filter(|entry| {
            // macOS 的调试信息，名字和库一样，不是库。 / Debug info on macOS, named like libraries.
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            !name.starts_with('.') && !name.ends_with(".dsym") && entry.path().is_dir()
        })
        .flat_map(|entry| fs::read_dir(entry.path()).into_iter().flatten().flatten())
        .any(|entry| entry.file_name().to_str().is_some_and(is_library))
}

/// 把散装插件的库按内容拷进缓存，内容没变就还是原来那份。`home` 是插件的目录。
///
/// 旁边还有别的动态库时一起放进一个文件夹，库照样在自己旁边找得到它们。
///
/// Copy a loose plugin's library into the cache by content; unchanged content keeps its copy.
/// `home` is the plugin's directory. Other dynamic libraries next to it come along into one
/// folder, where it finds them beside itself as before.
pub(super) fn cache_loose(home: &Path, library: &Path) -> io::Result<PathBuf> {
    let missing = || io::Error::other("missing plugin directory");
    if library.parent().is_some_and(nested_libraries) {
        return Err(io::Error::other(
            "there are more libraries in folders next to it, which must stay where they are",
        ));
    }
    let root = cache_root(home.parent().ok_or_else(missing)?)?;
    let all = loose_libraries(library)?;
    if all.len() > 1 {
        return cache_together(&root, library, &all);
    }
    let name = library
        .file_name()
        .and_then(OsStr::to_str)
        .ok_or_else(missing)?;
    let mut copy = NamedTempFile::new_in(&root)?;
    let digest = hash(&mut File::open(library)?, &mut copy)?;
    let cached = root.join(format!("{digest}-{}-{name}", crate::TARGET));
    if !has_content(&cached, &digest) {
        copy.persist(&cached)?;
    }
    Ok(cached)
}

fn cache_together(root: &Path, library: &Path, all: &[PathBuf]) -> io::Result<PathBuf> {
    let copy = tempfile::Builder::new().prefix(".tmp").tempdir_in(root)?;
    let mut hasher = Sha256::new();
    let mut parts = Vec::with_capacity(all.len());
    for path in all {
        let name = path.file_name().unwrap_or_default();
        let mut file = File::create_new(copy.path().join(name))?;
        let digest = hash(&mut File::open(path)?, &mut file)?;
        hasher.update(name.as_encoded_bytes());
        hasher.update([0]);
        hasher.update(&digest);
        parts.push((name, digest));
    }
    let name = library.file_name().unwrap_or_default();
    let digest = hasher.finalize();
    let folder = root.join(format!(
        "{digest:x}-{}-{}",
        crate::TARGET,
        name.to_string_lossy()
    ));
    let whole = folder.symlink_metadata().is_ok_and(|meta| meta.is_dir())
        && parts
            .iter()
            .all(|(name, digest)| has_content(&folder.join(name), digest));
    if !whole {
        if folder.symlink_metadata().is_ok() {
            fs::remove_dir_all(&folder)?;
        }
        fs::rename(copy.path(), &folder)?;
    }
    Ok(folder.join(name))
}

/// 缓存里的库和别的库放在一起时，是哪个文件夹。
/// The folder of a cached library that has other libraries along.
pub(crate) fn shared_folder(library: &Path) -> Option<&Path> {
    let folder = library.parent()?;
    let cache = folder.parent()?;
    (cache.file_name() == Some(OsStr::new(CACHE_DIR))).then_some(folder)
}

fn has_content(path: &Path, digest: &str) -> bool {
    path.symlink_metadata().is_ok_and(|meta| meta.is_file())
        && File::open(path)
            .and_then(|mut file| hash(&mut file, &mut io::sink()))
            .is_ok_and(|other| other == digest)
}

/// 删掉这次开服没用到的旧库，和被杀掉的进程留下的东西。一天以内的留着：开发时正在来回换的，别的
/// 服务器刚放进来的。
/// Delete cached libraries this start did not use and what killed processes left. Those of the last
/// day stay: they may be going back and forth in development, or another server may just have put
/// them there.
pub(crate) fn tidy_cache(plugins: &Path, used: &[PathBuf]) {
    const KEEP: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);
    let Some(root) = plugins.parent().map(|parent| parent.join(CACHE_DIR)) else {
        return;
    };
    if !root.symlink_metadata().is_ok_and(|meta| meta.is_dir()) {
        return;
    }
    for entry in fs::read_dir(root).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let Ok(meta) = entry.metadata() else { continue };
        let age = meta.modified().ok().and_then(|at| at.elapsed().ok());
        if age.is_none_or(|age| age <= KEEP) {
            continue;
        }
        let path = entry.path();
        let text = name.to_str().unwrap_or_default();
        if text.starts_with(Pack::PREFIX) && meta.is_dir() {
            Pack::clear(&path);
            continue;
        }
        // 只认自己放的：`<sha256>-<平台>-<库名>`，和拷到一半的 `.tmp`。
        // Only our own `<sha256>-<target>-<library>`, and `.tmp` for copies never finished.
        let ours = text.split_once('-').is_some_and(|(hash, _)| {
            hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit())
        });
        // 带着别的库的，在用的是文件夹里面那个。 / With others along, the used one is in a folder.
        let in_use = used.iter().any(|path| {
            let folder = path.parent().and_then(Path::file_name);
            path.file_name() == Some(&name) || folder == Some(&name)
        });
        if (ours && !in_use) || text.starts_with(".tmp") {
            // Windows 上还在内存里的删不掉，下次再说。 / Windows keeps mapped ones for later.
            let _ = if meta.is_dir() {
                fs::remove_dir_all(path)
            } else {
                fs::remove_file(path)
            };
        }
    }
}

/// 边抄边算 SHA-256。 / Copy and return the SHA-256.
fn hash(input: &mut impl Read, output: &mut impl Write) -> io::Result<String> {
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 1 << 16];
    loop {
        match input.read(&mut buffer)? {
            0 => return Ok(format!("{:x}", hasher.finalize())),
            n => {
                hasher.update(&buffer[..n]);
                output.write_all(&buffer[..n])?;
            }
        }
    }
}

/// 一个文件的 SHA-256。大小和修改时间都没变就用上次算的：界面隔几秒就问一次。
/// The SHA-256 of a file, remembered while its size and time stay the same: the UI asks every few
/// seconds.
pub(crate) fn file_digest(path: &Path) -> io::Result<String> {
    type Known = HashMap<PathBuf, ((u64, SystemTime), String)>;
    static KNOWN: Mutex<Option<Known>> = Mutex::new(None);
    let known = || KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
    let mut file = File::open(path)?;
    let meta = file.metadata()?;
    let mark = (meta.len(), meta.modified()?);
    if let Some((seen, digest)) = known().as_ref().and_then(|known| known.get(path))
        && *seen == mark
    {
        return Ok(digest.clone());
    }
    let digest = hash(&mut file, &mut io::sink())?;
    // 刚刚才改过的不记：同一个时间刻度里再改一次就认不出来了。
    // One changed just now is not remembered: another change within the clock's step would go
    // unnoticed.
    if mark.1.elapsed().is_ok_and(|age| age.as_secs() >= 3) {
        let mut known = known();
        let known = known.get_or_insert_default();
        if known.len() >= 1024 {
            known.clear();
        }
        known.insert(path.to_owned(), (mark, digest.clone()));
    }
    Ok(digest)
}

/// 现读现算，不用记着的：装之前要确认就是看过的那一份。
/// Read anew instead of remembered, to make sure before installing that it is what was looked at.
pub(crate) fn fresh_digest(path: &Path) -> io::Result<String> {
    hash(&mut File::open(path)?, &mut io::sink())
}

/// 见 [`crate::PluginInfo::digest`]。 / See [`crate::PluginInfo::digest`].
pub(crate) fn digest(source: &PluginSource) -> String {
    let digest = match source {
        PluginSource::Archive { path, .. } => file_digest(path),
        PluginSource::Directory { path } => {
            let library = libloading::library_filename(path.file_name().unwrap_or_default());
            let library = path.join("lib").join(crate::TARGET).join(library);
            fs::read(path.join("plugin.toml")).map(|manifest| {
                let mut hasher = Sha256::new();
                hasher.update(manifest);
                for path in loose_libraries(&library).unwrap_or_default() {
                    if path != library {
                        hasher.update(path.file_name().unwrap_or_default().as_encoded_bytes());
                    }
                    hasher.update(file_digest(&path).unwrap_or_default());
                }
                format!("{:x}", hasher.finalize())
            })
        }
    };
    digest.unwrap_or_default()
}

/// 包里有哪些平台的库。 / The targets a package has libraries for.
pub(crate) fn targets(source: &PluginSource) -> Vec<String> {
    let mut targets: Vec<_> = match source {
        PluginSource::Archive { path, .. } => File::open(path)
            .ok()
            .and_then(|file| ZipArchive::new(BufReader::new(file)).ok())
            .map_or_else(Vec::new, |archive| targets_among(archive.file_names())),
        PluginSource::Directory { path } => fs::read_dir(path.join("lib"))
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| entry.path().is_dir())
            .filter_map(|entry| entry.file_name().into_string().ok())
            .collect(),
    };
    targets.sort_unstable();
    targets.dedup();
    targets
}

pub(crate) fn targets_among<'a>(names: impl Iterator<Item = &'a str>) -> Vec<String> {
    names
        .filter_map(|name| name.strip_prefix("lib/")?.split_once('/'))
        .filter(|(_, file)| !file.is_empty())
        .map(|(target, _)| target.to_owned())
        .collect()
}

/// 读不出清单的包是怎么回事。 / What is wrong with a package whose manifest cannot be read.
pub(crate) fn unreadable(source: &PluginSource, detail: &str) -> PluginFacts {
    let PluginSource::Archive { path, .. } = source else {
        return PluginFacts::manifest(detail);
    };
    let Ok(archive) = File::open(path)
        .map_err(ZipError::from)
        .and_then(|file| ZipArchive::new(BufReader::new(file)))
    else {
        return PluginFacts::Layout {
            found: Layout::Nothing,
        };
    };
    match layout(archive.file_names()) {
        Some(found) => PluginFacts::Layout { found },
        None => PluginFacts::manifest(detail),
    }
}

/// 最外层没有 `plugin.toml` 时，看看它在哪。 / Where `plugin.toml` went when not at the top.
pub(crate) fn layout<'a>(names: impl Iterator<Item = &'a str>) -> Option<Layout> {
    let mut found = Layout::Nothing;
    for name in names {
        match name.rsplit('/').next() {
            _ if name == "plugin.toml" => return None,
            Some("plugin.toml") => found = Layout::Folder,
            Some(file)
                if found == Layout::Nothing && file.to_ascii_lowercase().ends_with(".zip") =>
            {
                found = Layout::Bundle;
            }
            _ => {}
        }
    }
    Some(found)
}

pub(crate) fn open_file<'a, R: Read + Seek>(
    archive: &'a mut ZipArchive<R>,
    name: &str,
) -> zip::result::ZipResult<ZipFile<'a, R>> {
    let entry = archive.by_name(name)?;
    if !entry.is_file() {
        return Err(ZipError::InvalidArchive("expected a regular file".into()));
    }
    Ok(entry)
}

pub(crate) fn copy_checked(
    input: &mut impl Read,
    output: &mut impl Write,
    size: u64,
    crc: u32,
) -> io::Result<()> {
    let mut input = input.take(size.saturating_add(1));
    let mut hasher = crc32fast::Hasher::new();
    let mut count = 0;
    let mut buf = [0; 16384];
    loop {
        let n = input.read(&mut buf)?;
        if n == 0 {
            break;
        }
        count += n as u64;
        hasher.update(&buf[..n]);
        output.write_all(&buf[..n])?;
    }
    if count != size || hasher.finalize() != crc {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "zip entry size or CRC mismatch",
        ));
    }
    Ok(())
}
