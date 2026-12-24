//! 写文件：先写临时文件再改名，写到一半断电也不会留下半份。
//! Writing files: a temporary file first and then a rename, so a power cut never leaves half of one.
use std::{
    fs::{self, File},
    io::{self, Write as _},
    path::{Path, PathBuf},
};

pub(super) fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let partial = with_tail(path, ".partial");
    let mut file = File::create(&partial)?;
    file.write_all(bytes)?;
    // 改名之前要真的在盘上，不然断电后可能换上一份空的。
    // It must be on disk before the rename, or a power cut may leave an empty file in its place.
    file.sync_all()?;
    fs::rename(partial, path)
}
/// 文件不在才写。 / Writes only when the file is missing.
#[cfg(feature = "config")]
pub(super) fn write_new(path: &Path, bytes: &[u8]) -> io::Result<()> {
    match path.try_exists()? {
        true => Ok(()),
        false => write(path, bytes),
    }
}
/// 挪开读不懂的文件，返回新名字；旧的留底也不覆盖。
/// Moves an unreadable file aside and returns its new name, never over an earlier one.
pub(super) fn set_aside(path: &Path) -> io::Result<PathBuf> {
    let mut to = with_tail(path, ".bad");
    let mut n = 1;
    while to.try_exists()? {
        n += 1;
        to = with_tail(path, &format!(".bad{n}"));
    }
    fs::rename(path, &to)?;
    Ok(to)
}
fn with_tail(path: &Path, tail: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(tail);
    name.into()
}
