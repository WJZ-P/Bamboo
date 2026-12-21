//! The adapter owns the dev-restart files. Only byte arrays enter Wasm.
use std::{
    fs,
    io::{Read, Write},
    path::Path,
};

fn state_directory(path: &Path) -> Option<&Path> {
    path.parent()
        .filter(|dir| dir.symlink_metadata().is_ok_and(|m| m.is_dir()))
}
pub(crate) fn requested(path: &Path) -> bool {
    state_directory(path).is_some_and(|dir| dir.join("restarting").is_file())
}
pub(crate) fn read(path: &Path) -> Result<Option<Vec<u8>>, String> {
    if state_directory(path).is_none() {
        return Ok(None);
    }
    match path.symlink_metadata() {
        Ok(m) if m.is_file() && m.len() <= crate::limits::INPUT_BYTES as u64 => {}
        Ok(_) => return Err("invalid or oversized dev state".into()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err.to_string()),
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .map_err(|e| e.to_string())?
        .take(crate::limits::INPUT_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > crate::limits::INPUT_BYTES {
        return Err("oversized dev state".into());
    }
    Ok(Some(bytes))
}
pub(crate) fn write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if bytes.is_empty() {
        return Ok(());
    }
    if bytes.len() > crate::limits::INPUT_BYTES {
        return Err("dev state exceeds 1 MiB".into());
    }
    let partial = path.with_extension("bin.partial");
    let mut file = fs::File::create_new(&partial).map_err(|e| e.to_string())?;
    let saved = file.write_all(bytes).and_then(|_| file.sync_all());
    drop(file);
    saved.and_then(|_| fs::rename(&partial, path)).map_err(|e| {
        let _ = fs::remove_file(partial);
        e.to_string()
    })
}
