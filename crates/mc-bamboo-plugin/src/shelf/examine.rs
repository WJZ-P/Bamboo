//! 装之前把一个来路不明的包从头看到尾：文件名会不会写到外面去、解开有多大、清单对不对、库在本机上
//! 能不能用。什么都不解到盘上，也不加载。
//!
//! Goes through a package of unknown origin before it is installed: names that lead outside, the
//! size once unpacked, the manifest and whether the library can work here. Nothing is written to
//! disk or loaded.

use std::{
    collections::HashSet,
    fs::File,
    io::{self, BufReader, Read},
    path::Path,
};

use zip::ZipArchive;

use crate::{
    TARGET, abi, check,
    facts::{Layout, PluginFacts},
    manifest::{Manifest, package, valid_id},
    report::SkipReason,
};

const MAX_FILES: usize = 4096;
/// 库要整个读进内存才看得了文件头。 / The library is read into memory to look at its headers.
const MAX_LIBRARY: u64 = 128 << 20;
const MAX_DATAPACK: u64 = 256 << 20;
/// 一个 zip 里最多这么多个「目录结尾」：装着别的 zip 的合集也用不到这么多。
/// The most ends of a directory in one zip; not even a bundle of other zips comes near.
const MAX_ENDS: usize = 256;

/// 不能装的原因。 / Why it cannot be installed.
pub(super) struct Fault {
    pub reason: SkipReason,
    pub detail: String,
    pub facts: PluginFacts,
}

impl Fault {
    fn layout(found: Layout, detail: impl Into<String>) -> Self {
        Self {
            reason: SkipReason::Manifest,
            detail: detail.into(),
            facts: PluginFacts::Layout { found },
        }
    }

    fn damaged(error: impl ToString) -> Self {
        Self::layout(Layout::Damaged, error.to_string())
    }
}

#[derive(Default)]
pub(super) struct Seen {
    pub manifest: Option<Manifest>,
    pub targets: Vec<String>,
}

/// 看一遍；`seen` 里是出错之前已经知道的。
/// Look through it; `seen` keeps what was known before anything went wrong.
pub(super) fn examine(path: &Path, seen: &mut Seen) -> Result<(), Fault> {
    let ends = Ends::find(path).map_err(Fault::damaged)?;
    let Some(files) = ends.last else {
        // 开头像 zip、没有结尾，是没下载完。 / Starting like a zip without an end is a cut download.
        return Err(if ends.started {
            Fault::damaged("the zip file ends early")
        } else {
            Fault::layout(Layout::Nothing, "not a zip file")
        });
    };
    if ends.huge {
        let detail = format!("more than {MAX_FILES} files in the package");
        return Err(Fault::layout(Layout::Huge, detail));
    }
    let file = File::open(path).map_err(Fault::damaged)?;
    let mut archive = ZipArchive::new(BufReader::new(file)).map_err(Fault::damaged)?;
    // 同名的只剩最后一个，数目就对不上了。 / Of equal names only the last is kept.
    if archive.len() != files {
        let detail = "several files in the package have the same name";
        return Err(Fault::layout(Layout::Unsafe, detail));
    }
    seen.targets = package::targets_among(archive.file_names());
    seen.targets.sort_unstable();
    seen.targets.dedup();
    check_names(&mut archive)?;
    if let Some(found) = package::layout(archive.file_names()) {
        return Err(Fault::layout(found, "no plugin.toml at the top"));
    }
    let manifest = match package::Archive::open(path) {
        Ok((_, manifest)) => seen.manifest.insert(manifest),
        Err(error) => {
            let detail = error.to_string();
            return Err(Fault {
                reason: SkipReason::Manifest,
                facts: PluginFacts::manifest(&detail),
                detail,
            });
        }
    };
    if !usable_id(&manifest.id) {
        return Err(Fault {
            reason: SkipReason::Manifest,
            detail: format!("{:?} cannot be a plugin id", manifest.id),
            facts: PluginFacts::Manifest {
                line: None,
                key: Some("id".to_owned()),
            },
        });
    }
    if manifest.abi != abi::ABI_MAJOR {
        return Err(Fault {
            reason: SkipReason::Abi,
            detail: format!(
                "requires ABI major {}, host provides {}",
                manifest.abi,
                abi::ABI_MAJOR
            ),
            facts: PluginFacts::abi(manifest.abi),
        });
    }
    check_library(&mut archive, &manifest.id, &seen.targets)?;
    check_datapack(&mut archive)
}

/// 能拿来装的 id。Windows 上有几个名字是设备，建不了文件。
/// Ids that can be installed. On Windows some names are devices and cannot be files.
fn usable_id(id: &str) -> bool {
    valid_id(id) && id.len() <= 100 && (!cfg!(windows) || package::fits_windows(id))
}

fn check_names<R: Read + io::Seek>(archive: &mut ZipArchive<R>) -> Result<(), Fault> {
    let bad = |name: &str| {
        // 名字是包里写的，不照原样进日志。 / The name comes from the package; log it escaped.
        let detail = format!("unsafe or repeated file name in the package: {name:?}");
        Err(Fault::layout(Layout::Unsafe, detail))
    };
    let mut files = HashSet::new();
    let mut folders = HashSet::new();
    for index in 0..archive.len() {
        let entry = archive.by_index_raw(index).map_err(Fault::damaged)?;
        let name = entry.name();
        let path = name.strip_suffix('/').unwrap_or(name);
        let plain = path.split('/').all(|part| !matches!(part, "" | "." | ".."))
            && !name.contains(|c: char| matches!(c, '\\' | ':') || c.is_control());
        // 只有数据包会照着名字解到盘上。 / Only the data pack is unpacked under its own names.
        let fits = !cfg!(windows)
            || !path.starts_with("datapack/")
            || path.split('/').all(package::fits_windows);
        if !plain || !fits || entry.is_symlink() {
            return bad(name);
        }
        // 有的系统不分大小写，`A` 和 `a` 会互相盖掉。 / `A` and `a` are one file on some systems.
        let path = path.to_lowercase();
        for (at, _) in path.match_indices('/') {
            folders.insert(path[..at].to_owned());
        }
        if entry.is_dir() {
            folders.insert(path);
        } else if !files.insert(path) {
            return bad(name);
        }
    }
    match files.intersection(&folders).next() {
        Some(both) => bad(both),
        None => Ok(()),
    }
}

fn check_library<R: Read + io::Seek>(
    archive: &mut ZipArchive<R>,
    id: &str,
    targets: &[String],
) -> Result<(), Fault> {
    let library = libloading::library_filename(id);
    let name = format!("lib/{TARGET}/{}", library.to_string_lossy());
    let Ok(mut entry) = package::open_file(archive, &name) else {
        return Err(Fault {
            reason: SkipReason::MissingLibrary,
            detail: format!("missing library for {TARGET}: {name}"),
            facts: PluginFacts::MissingLibrary {
                wanted: TARGET.to_owned(),
                has: targets.to_vec(),
            },
        });
    };
    let (size, crc) = (entry.size(), entry.crc32());
    if size > MAX_LIBRARY {
        return Err(Fault::layout(
            Layout::Huge,
            format!("the library is {size} bytes, over the limit of {MAX_LIBRARY}"),
        ));
    }
    let mut data = Vec::new();
    data.try_reserve_exact(size as usize)
        .map_err(Fault::damaged)?;
    package::copy_checked(&mut entry, &mut data, size, crc).map_err(Fault::damaged)?;
    match check::problem(&data) {
        None => Ok(()),
        Some((why, found)) => Err(Fault {
            reason: SkipReason::LoadFailed,
            detail: format!("the library cannot work on {TARGET}: {why:?} {found}"),
            facts: PluginFacts::BadLibrary { why, found },
        }),
    }
}

/// 数据包开服时要整个解出来，先确认解得开、不会撑满盘。
/// The data pack is unpacked at start, so make sure that it can be and will not fill the disk.
fn check_datapack<R: Read + io::Seek>(archive: &mut ZipArchive<R>) -> Result<(), Fault> {
    let mut total = 0u64;
    let ours: Vec<usize> = (0..archive.len())
        .filter(|&index| {
            let name = archive.name_for_index(index);
            name.is_some_and(|name| name.starts_with("datapack/"))
        })
        .collect();
    for index in ours {
        let mut entry = archive.by_index(index).map_err(Fault::damaged)?;
        if entry.is_dir() {
            continue;
        }
        let (size, crc) = (entry.size(), entry.crc32());
        total = total.saturating_add(size);
        if total > MAX_DATAPACK {
            let detail = format!("the data pack is over the limit of {MAX_DATAPACK} bytes");
            return Err(Fault::layout(Layout::Huge, detail));
        }
        package::copy_checked(&mut entry, &mut io::sink(), size, crc).map_err(Fault::damaged)?;
    }
    Ok(())
}

/// zip 的「目录结尾」。解析的库照它写的数目一次读完整个目录，写几百万个就能吃掉几百 MB 内存，
/// 所以先自己看一遍；从后往前哪个能用它就用哪个，所以每个都要看。
///
/// The ends of the zip's directory. The parser reads as many entries as one says, and millions of
/// them take hundreds of megabytes, so look first. It falls back to earlier ends, so all of them
/// count.
struct Ends {
    /// 最后一个写着有几个文件。 / The file count of the last one.
    last: Option<usize>,
    huge: bool,
    /// 文件开头是 zip 的样子。 / The file starts the way a zip does.
    started: bool,
}

impl Ends {
    const SIZE: usize = 22;

    fn find(path: &Path) -> io::Result<Self> {
        let mut file = File::open(path)?;
        let whole = file.metadata()?.len();
        let mut ends = Self {
            last: None,
            huge: false,
            started: false,
        };
        let mut count = 0;
        // 每次把上一段的尾巴留在前面，跨在两段中间的也看得到。
        // The tail of each piece is kept in front of the next, so none is missed in between.
        let mut buffer = vec![0; 1 << 16];
        let (mut kept, mut start) = (0, 0u64);
        loop {
            let read = file.read(&mut buffer[kept..])?;
            let filled = kept + read;
            let data = &buffer[..filled];
            ends.started |= start == 0 && data.starts_with(b"PK\x03\x04");
            let usable = (filled + 1).saturating_sub(Self::SIZE);
            for at in 0..usable {
                if data[at..].starts_with(b"PK\x05\x06") {
                    let record: &[u8; Self::SIZE] =
                        data[at..at + Self::SIZE].try_into().expect("checked above");
                    if let Some(files) = Self::files(record, whole - start - at as u64) {
                        count += 1;
                        ends.last = Some(files);
                        ends.huge |= files > MAX_FILES || count > MAX_ENDS;
                    }
                }
            }
            if read == 0 {
                return Ok(ends);
            }
            buffer.copy_within(usable..filled, 0);
            kept = filled - usable;
            start += usable as u64;
        }
    }

    /// 这一个写着有几个文件；看起来不像的是空的，压缩过的数据里也会碰巧出现那四个字节。
    /// How many files this one says; none when it does not look like one, since the four bytes may
    /// also turn up in compressed data.
    fn files(record: &[u8; Self::SIZE], left: u64) -> Option<usize> {
        let short = |at: usize| u16::from_le_bytes([record[at], record[at + 1]]);
        let comment = u64::from(short(20));
        if short(4) != short(6) || Self::SIZE as u64 + comment > left {
            return None;
        }
        // 位置写满了表示数目在别处、是 64 位的，这么小的包用不着。
        // An offset of all ones says that the count is elsewhere, in 64 bits: never needed here.
        if record[16..20] == [0xff; 4] {
            return Some(usize::MAX);
        }
        Some(short(8).max(short(10)).into())
    }
}
