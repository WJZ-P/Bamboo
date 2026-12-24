//! Stream a completed snapshot through the ZIP decoder, never onto disk.
use super::*;
use std::io::BufReader;
use zip::ZipArchive;

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupCheck {
    pub files: usize,
    pub uncompressed_bytes: u64,
}

fn valid_entry(path: &str, world: &str, directory: bool) -> bool {
    let Some(relative) = path.strip_prefix(world).and_then(|s| s.strip_prefix('/')) else {
        return false;
    };
    let relative = relative.strip_suffix('/').unwrap_or(relative);
    if plugin_data(relative) {
        return relative.split('/').all(safe_name);
    }
    let mut parts = relative.split('/');
    let first = parts.next().unwrap_or_default();
    if !directory && !relative.contains('/') {
        return first == "level.dat" || save_file(first);
    }
    SAVE_DIRS.contains(&first) && parts.all(|name| safe_name(name) && !excluded(name))
}

/// Check the layout, byte counts and CRCs of one Bamboo ZIP by basename.
/// Neither the current world nor its configuration has to exist. This tests
/// the archive, not whether a particular game version can load the save.
pub fn verify(server_dir: &Path, name: &str, watch: &mut dyn Watch) -> io::Result<BackupCheck> {
    let (backups, file, info) = listed(server_dir, name)?;
    let before = file.metadata()?;
    let (result, after) = read(file, &info, watch, |_| Ok(()), &mut |_, _| Ok(None))?;
    if after.len() != info.size
        || before.modified()? != after.modified()?
        || identity(&before) != identity(&regular(&backups, name)?.metadata()?)
    {
        return Err(invalid(
            "校验期间备份文件发生了变化",
            "The backup file changed during the check",
        ));
    }
    Ok(result)
}

/// Read every byte of the archive once. `start` is told the total size before the first
/// entry; `target` gets each path relative to the world directory (and whether it is a
/// directory) and may return a file to receive the bytes, which is synced when complete.
pub(super) fn read(
    file: File,
    info: &BackupInfo,
    watch: &mut dyn Watch,
    start: impl FnOnce(u64) -> io::Result<()>,
    target: &mut dyn FnMut(&str, bool) -> io::Result<Option<File>>,
) -> io::Result<(BackupCheck, Metadata)> {
    let mut archive = ZipArchive::new(BufReader::new(file))?;
    let central = archive.central_directory_start();
    let level = format!("{}/level.dat", info.world);
    let mut end = 0;
    let mut result = BackupCheck {
        files: 0,
        uncompressed_bytes: 0,
    };
    // The writer emits level.dat first and packs entries consecutively.
    // Checking offsets in a single pass also catches overlapping ranges or
    // duplicate names collapsed by the ZIP reader without a quadratic scan.
    if archive.is_empty() {
        return Err(invalid("备份为空", "The backup is empty"));
    }
    let total = archive.decompressed_size().unwrap_or(u128::MAX);
    let whole = u64::try_from(total).map_err(|_| too_large())?;
    start(whole)?;
    let mut done = 0;
    let mut buffer = vec![0; 256 * 1024];
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i)?;
        let size = entry.size();
        if i == 0 && (entry.name() != level || size == 0) {
            return Err(invalid(
                "备份缺少有效的 level.dat",
                "The backup has no valid level.dat",
            ));
        }
        if entry.is_symlink()
            || (entry.is_dir() && size != 0)
            || entry.name_raw() != entry.name().as_bytes()
            || !valid_entry(entry.name(), &info.world, entry.is_dir())
        {
            return Err(invalid(
                "ZIP 条目与世界备份范围不符",
                "The ZIP has entries that do not belong in a world backup",
            ));
        }
        if entry.header_start() != end || entry.data_start() <= end {
            return Err(invalid(
                "备份中的文件位置不连续",
                "The files in the backup are not next to each other",
            ));
        }
        end = entry
            .data_start()
            .checked_add(entry.compressed_size())
            .filter(|&n| n <= central)
            .ok_or_else(|| {
                invalid(
                    "备份中的文件超出 ZIP 数据范围",
                    "A file in the backup lies outside the ZIP data",
                )
            })?;
        let name = entry.name().to_owned();
        let relative = name[info.world.len() + 1..].trim_end_matches('/');
        let mut out = target(relative, entry.is_dir())?;
        // The CRC is checked only on an EOF read, not on the last byte.
        let mut reader = Read::by_ref(&mut entry).take(size.saturating_add(1));
        let mut copied = 0;
        loop {
            let n = match reader.read(&mut buffer) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => {
                    return Err(invalid(&format!("{name}：{e}"), &format!("{name}: {e}")));
                }
            };
            if watch.cancelled() {
                return Err(cancelled());
            }
            copied += n as u64;
            done += n as u64;
            watch.progress(done, whole);
            if let Some(out) = &mut out {
                out.write_all(&buffer[..n])?;
            }
        }
        if copied != size {
            return Err(invalid(
                &format!("{name} 长度不符"),
                &format!("{name} has the wrong length"),
            ));
        }
        if let Some(out) = out {
            out.sync_all()?;
        }
        if entry.is_file() {
            result.files += 1;
            result.uncompressed_bytes = result
                .uncompressed_bytes
                .checked_add(size)
                .ok_or_else(too_large)?;
        }
    }
    if end != central {
        return Err(invalid(
            "备份目录与文件范围不符",
            "The ZIP directory does not match its files",
        ));
    }
    let after = archive.into_inner().into_inner().metadata()?;
    Ok((result, after))
}

fn too_large() -> io::Error {
    invalid(
        "备份总大小超出范围",
        "The total size of the backup is out of range",
    )
}
