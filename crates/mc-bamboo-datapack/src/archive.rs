//! 压缩包在一次发现期间共享一个中央目录和读句柄。
//! A discovery pass shares one central directory and reader per archive.

use std::{
    fs::File,
    io::{self, BufReader, Read},
    sync::Mutex,
};

use zip::ZipArchive;

#[derive(Debug)]
pub(crate) struct Archive {
    reader: Mutex<ZipArchive<BufReader<File>>>,
    entries: Vec<String>,
}

impl Archive {
    pub(crate) fn open(file: File) -> io::Result<Self> {
        let mut reader = ZipArchive::new(BufReader::new(file))?;
        let mut entries = Vec::new();
        for index in 0..reader.len() {
            let name = reader.name_for_index(index).unwrap_or_default().to_owned();
            if name.ends_with('/') || !safe_path(&name) {
                continue;
            }
            let entry = reader.by_index_raw(index).map_err(|error| {
                io::Error::new(io::ErrorKind::InvalidData, format!("{name}: {error}"))
            })?;
            if entry.is_file() && !entry.is_symlink() {
                entries.push(name);
            }
        }
        entries.sort_unstable();
        Ok(Self {
            reader: Mutex::new(reader),
            entries,
        })
    }

    pub(crate) fn entries(&self) -> &[String] {
        &self.entries
    }

    pub(crate) fn read(&self, name: &str) -> io::Result<Vec<u8>> {
        let mut reader = self
            .reader
            .lock()
            .map_err(|_| io::Error::other("archive reader unavailable"))?;
        let entry = reader.by_name(name)?;
        let size = entry.size();
        let mut bytes = Vec::new();
        let actual = entry.take(size.saturating_add(1)).read_to_end(&mut bytes)?;
        if actual as u64 != size {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "incorrect uncompressed size",
            ));
        }
        Ok(bytes)
    }
}

pub(crate) fn safe_path(path: &str) -> bool {
    !path.contains(['\\', '\0', ':'])
        && path.split('/').all(|part| !matches!(part, "" | "." | ".."))
}
