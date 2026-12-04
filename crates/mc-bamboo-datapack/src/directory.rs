//! 目录包每一级都从已打开的父目录查找。
//! Resolve every component in a directory pack from an open parent.

use std::{
    ffi::OsStr,
    fs::File,
    io::{self, Read},
    path::Path,
};

use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
use cap_std::{
    ambient_authority,
    fs::{Dir, OpenOptions},
};

#[derive(Debug)]
pub(crate) struct Directory(pub(crate) Dir);

impl Directory {
    fn parent(path: &Path) -> io::Result<(Dir, &OsStr)> {
        let name = path
            .file_name()
            .ok_or_else(|| io::Error::other("missing pack directory name"))?;
        let parent = path
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let dir = Dir::open_ambient_dir(parent, ambient_authority())?;
        Ok((dir, name))
    }

    pub(crate) fn existing_folder(path: &Path) -> io::Result<Self> {
        let (dir, name) = Self::parent(path)?;
        dir.open_dir_nofollow(name).map(Self)
    }

    pub(crate) fn packs_folder(path: &Path) -> io::Result<Self> {
        let (dir, name) = Self::parent(path)?;
        match dir.create_dir(name) {
            Ok(()) => {}
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
            Err(err) => return Err(err),
        }
        dir.open_dir_nofollow(name).map(Self)
    }

    pub(crate) fn child(&self, name: &str) -> io::Result<Self> {
        self.0.open_dir_nofollow(name).map(Self)
    }

    pub(crate) fn file(&self, name: &str) -> io::Result<File> {
        let mut opts = OpenOptions::new();
        opts.read(true).follow(FollowSymlinks::No);
        self.0.open_with(name, &opts).map(|file| file.into_std())
    }

    pub(crate) fn read(&self, path: &str) -> io::Result<Vec<u8>> {
        let mut owned;
        let mut dir = self;
        let mut parts = path.split('/').peekable();
        while let Some(part) = parts.next() {
            if parts.peek().is_none() {
                let mut bytes = Vec::new();
                dir.file(part)?.read_to_end(&mut bytes)?;
                return Ok(bytes);
            }
            owned = dir.child(part)?;
            dir = &owned;
        }
        Err(io::Error::other("empty resource path"))
    }

    pub(crate) fn entries(&self, overlays: &[String]) -> io::Result<Vec<String>> {
        let mut out = Vec::new();
        for prefix in std::iter::once("").chain(overlays.iter().map(String::as_str)) {
            let base;
            let (dir, path) = if prefix.is_empty() {
                (self, "data".to_owned())
            } else {
                if !self.is_directory(prefix)? {
                    continue;
                }
                base = self.child(prefix)?;
                (&base, format!("{prefix}/data"))
            };
            if dir.is_directory("data")? {
                dir.child("data")?.walk(&path, &mut out)?;
            }
        }
        Ok(out)
    }

    fn is_directory(&self, name: &str) -> io::Result<bool> {
        match self.0.symlink_metadata(name) {
            Ok(meta) => Ok(meta.is_dir()),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(err) => Err(err),
        }
    }

    fn walk(&self, prefix: &str, out: &mut Vec<String>) -> io::Result<()> {
        for entry in self.0.entries()? {
            let entry = entry?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            if !crate::ident::valid_path(name) {
                continue;
            }
            let kind = entry.file_type()?;
            let path = format!("{prefix}/{name}");
            if kind.is_dir() {
                self.child(name)?.walk(&path, out)?;
            } else if kind.is_file() {
                out.push(path);
            }
        }
        Ok(())
    }
}
