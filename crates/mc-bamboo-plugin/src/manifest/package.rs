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
    ) -> Result<(PathBuf, Option<TempDir>, String), String> {
        self.cache_library(path, library).map_err(|e| e.to_string())
    }

    fn cache_library(
        mut self,
        path: &Path,
        library: &OsStr,
    ) -> io::Result<(PathBuf, Option<TempDir>, String)> {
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

    fn extract_datapack(&mut self, cache: &Path) -> io::Result<Option<TempDir>> {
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
        let pack = tempfile::Builder::new()
            .prefix("datapack-")
            .tempdir_in(cache)?;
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
                || relative.split('/').any(|s| matches!(s, "" | "." | ".."))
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

/// 把散装插件的库按内容拷进缓存，内容没变就还是原来那份。`home` 是插件的目录。
/// Copy a loose plugin's library into the cache by content; unchanged content keeps its copy.
/// `home` is the plugin's directory.
pub(super) fn cache_loose(home: &Path, library: &Path) -> io::Result<PathBuf> {
    let missing = || io::Error::other("missing plugin directory");
    let root = cache_root(home.parent().ok_or_else(missing)?)?;
    let name = library
        .file_name()
        .and_then(OsStr::to_str)
        .ok_or_else(missing)?;
    let mut copy = NamedTempFile::new_in(&root)?;
    let digest = hash(&mut File::open(library)?, &mut copy)?;
    let cached = root.join(format!("{digest}-{}-{name}", crate::TARGET));
    let same = cached.symlink_metadata().is_ok_and(|meta| meta.is_file())
        && File::open(&cached)
            .and_then(|mut file| hash(&mut file, &mut io::sink()))
            .is_ok_and(|other| other == digest);
    if !same {
        copy.persist(&cached)?;
    }
    Ok(cached)
}

/// 删掉这次开服没用到的旧库。一天以内的留着：开发时正在来回换的，别的服务器刚放进来的。
/// Delete cached libraries this start did not use. Those of the last day stay: they may be going
/// back and forth in development, or another server may just have put them there.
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
        // 只认自己放的：`<sha256>-<平台>-<库名>`。 / Only our own `<sha256>-<target>-<library>`.
        let ours = name.to_str().and_then(|name| name.split_once('-'));
        let ours = ours.is_some_and(|(hash, _)| {
            hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit())
        });
        let old = entry.metadata().is_ok_and(|meta| {
            let age = meta.modified().ok().and_then(|at| at.elapsed().ok());
            meta.is_file() && age.is_some_and(|age| age > KEEP)
        });
        if ours && old && !used.iter().any(|path| path.file_name() == Some(&name)) {
            // Windows 上还在内存里的删不掉，下次再说。 / Windows keeps mapped ones for later.
            let _ = fs::remove_file(entry.path());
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
                hasher.update(file_digest(&library).unwrap_or_default());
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
