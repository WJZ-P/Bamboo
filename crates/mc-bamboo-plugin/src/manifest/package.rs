use std::{
    ffi::OsStr,
    fs::{self, File},
    io::{self, BufReader, Read, Seek, Write},
    path::{Path, PathBuf},
};

use sha2::{Digest, Sha256};
use tempfile::{NamedTempFile, TempDir};
use zip::{ZipArchive, read::ZipFile, result::ZipError};

use super::Manifest;

const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;
pub(crate) const CACHE_DIR: &str = ".plugin-cache";

pub(super) struct Archive(ZipArchive<BufReader<File>>);

impl Archive {
    pub(super) fn open(path: &Path) -> io::Result<(Self, Manifest)> {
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
    ) -> Result<(PathBuf, Option<TempDir>), String> {
        self.cache_library(path, library).map_err(|e| e.to_string())
    }

    fn cache_library(
        mut self,
        path: &Path,
        library: &OsStr,
    ) -> io::Result<(PathBuf, Option<TempDir>)> {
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
            .and_then(Path::parent)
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
        Ok((cached, self.extract_datapack(&root)?))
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

fn open_file<'a, R: Read + Seek>(
    archive: &'a mut ZipArchive<R>,
    name: &str,
) -> zip::result::ZipResult<ZipFile<'a, R>> {
    let entry = archive.by_name(name)?;
    if !entry.is_file() {
        return Err(ZipError::InvalidArchive("expected a regular file".into()));
    }
    Ok(entry)
}

fn copy_checked(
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
