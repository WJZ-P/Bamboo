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
pub fn verify(server_dir: &Path, name: &str) -> io::Result<BackupCheck> {
    let ms = timestamp(name).ok_or_else(|| invalid("请指定 Bamboo 备份文件名，不含路径"))?;
    let backups = child(&root(server_dir)?, BACKUPS)?;
    let mut file = regular(&backups, name)?;
    let before = file.metadata()?;
    let info = inspect(&mut file, name.to_owned(), ms)?;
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
        return Err(invalid("备份为空"));
    }
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i)?;
        let size = entry.size();
        if i == 0 && (entry.name() != level || size == 0) {
            return Err(invalid("备份缺少有效的 level.dat"));
        }
        if entry.is_symlink()
            || (entry.is_dir() && size != 0)
            || entry.name_raw() != entry.name().as_bytes()
            || !valid_entry(entry.name(), &info.world, entry.is_dir())
        {
            return Err(invalid("ZIP 条目与世界备份范围不符"));
        }
        if entry.header_start() != end || entry.data_start() <= end {
            return Err(invalid("备份中的文件位置不连续"));
        }
        end = entry
            .data_start()
            .checked_add(entry.compressed_size())
            .filter(|&n| n <= central)
            .ok_or_else(|| invalid("备份中的文件超出 ZIP 数据范围"))?;
        // The CRC is checked only on an EOF read, not on the last byte.
        let mut reader = Read::by_ref(&mut entry).take(size.saturating_add(1));
        let read = io::copy(&mut reader, &mut io::sink())
            .map_err(|e| invalid(&format!("{}：{e}", entry.name())))?;
        if read != size {
            return Err(invalid(&format!("{} 长度不符", entry.name())));
        }
        if entry.is_file() {
            result.files += 1;
            result.uncompressed_bytes = result
                .uncompressed_bytes
                .checked_add(size)
                .ok_or_else(|| invalid("备份总大小超出范围"))?;
        }
    }
    if end != central {
        return Err(invalid("备份目录与文件范围不符"));
    }
    let after = archive.into_inner().into_inner().metadata()?;
    if after.len() != info.size
        || before.modified()? != after.modified()?
        || identity(&before) != identity(&regular(&backups, name)?.metadata()?)
    {
        return Err(invalid("校验期间备份文件发生了变化"));
    }
    Ok(result)
}
