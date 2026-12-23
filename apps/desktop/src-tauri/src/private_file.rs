//! 界面自己记的小文件：整个写好再换上去，别的用户读不了。
//! Small files the UI keeps for itself, written whole before they are swapped in and closed to
//! other users.

use std::{
    fs,
    io::{self, Write},
    path::Path,
};

pub fn replace(file: &Path, bytes: &[u8]) -> io::Result<()> {
    let new = file.with_extension("json.tmp");
    // 上次没写完的可能权限不对。 / One left from before may have other permissions.
    let _ = fs::remove_file(&new);
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let written = options
        .open(&new)
        .and_then(|mut out| out.write_all(bytes))
        .and_then(|()| fs::rename(&new, file));
    if written.is_err() {
        let _ = fs::remove_file(&new);
    }
    written
}
