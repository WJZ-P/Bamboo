//! 开服前查一遍存档里每个区块的 `DataVersion`。
//!
//! 官方 26.3 打开旧存档时 `level.dat` 马上变成新版本，区块却是谁走到才升级谁，没去过的还是旧
//! 格式。Bamboo 不会升级，也绝不能当它们不存在、拿重新生成的盖掉，所以要在开服前就认出来。
//!
//! 官方把 `CompoundTag` 按 `HashMap` 的顺序写出，区块的 `DataVersion` 排在 `sections` 后面，
//! 几乎要解压到底；Bamboo 自己写的排在最前面，解压开头一点就够。
//!
//! Checks the `DataVersion` of every saved chunk before the server opens.
//!
//! When vanilla 26.3 opens an older world, `level.dat` takes the new version at once while a chunk
//! is upgraded only when someone goes there; the rest stay in the old format. Bamboo cannot
//! upgrade them and must never regenerate over them, so they have to be found up front.
//!
//! Vanilla writes a `CompoundTag` in `HashMap` order, which puts a chunk's `DataVersion` after its
//! `sections`, so nearly all of it is inflated; Bamboo writes it first, and a little is enough.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
    thread,
    time::Instant,
};

use flate2::{Decompress, FlushDecompress, Status};
use mc_bamboo_core::{ChunkPos, DimId};
use mc_bamboo_data::version::DATA_VERSION;
use mc_bamboo_nbt::SAVED_DEPTH;

use crate::{
    anvil::{AnvilError, CompressedCell, RegionCompression, RegionPos, RegionReader},
    chunk_io::READ_LIMIT,
    world_dir::WorldDir,
};

/// 没有 `DataVersion` 的数据，官方 `NbtUtils.getDataVersion` 也当成 -1（1.9 以前的）。
///
/// Data without a `DataVersion`; vanilla `NbtUtils.getDataVersion` treats it as -1 too (from
/// before 1.9).
const NO_VERSION: i32 = -1;
/// 最多记下几个例子。 / How many examples to keep.
const EXAMPLES: usize = 5;
/// 先解压这么多，Bamboo 存的在这里面就有；没有再全解开。
///
/// Inflated first, which is enough for what Bamboo saved; everything is inflated otherwise.
const FIRST_BYTES: usize = 1024;
/// 接着解压到这么多，几乎所有区块都够；更大的才另外要一块。
///
/// Inflated next, which is enough for nearly every chunk; larger ones get room of their own.
const USUAL_BYTES: usize = 1 << 24;

/// 一份区块、实体或 POI 的 NBT 字节（解压好的）不是当前版本存的时，是哪个版本。读到 `DataVersion`
/// 之前就坏了的是 `None`。
///
/// The version of a chunk's, entity file's or POI file's inflated NBT bytes when the current
/// version did not save them; `None` when they are damaged before the `DataVersion`.
pub fn other_version(bytes: &[u8]) -> Option<i32> {
    Search::default()
        .look(bytes)
        .ok()
        .filter(|&saved| saved != DATA_VERSION)
}

/// 查完一个存档的结果。一个区块的主体、实体、POI 三份里有一份不对就算一个。
///
/// The result for one save. A chunk counts once when any of its block, entity or POI data is
/// affected.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Checked {
    /// 查了多少个区块。 / How many chunks were checked.
    pub chunks: usize,
    /// 更旧的版本存的。 / Saved by an older version.
    pub older: Chunks,
    /// 更新的版本存的。 / Saved by a newer version.
    pub newer: Chunks,
    /// 压缩方式 Bamboo 读不了（官方的 `lz4`）。
    ///
    /// In a compression Bamboo cannot read (vanilla's `lz4`).
    pub unreadable: Chunks,
    /// 有区域文件没读成，没查全。 / Some region file could not be read, so this is incomplete.
    pub incomplete: bool,
}

impl Checked {
    /// 查到的区块都是当前版本存的，都能读。
    ///
    /// Every chunk found is readable and was saved by the current version.
    pub fn all_current(&self) -> bool {
        [&self.older, &self.newer, &self.unreadable]
            .iter()
            .all(|chunks| chunks.total() == 0)
    }
}

/// 一类区块有多少，和其中几个。 / How many chunks of one sort, and a few of them.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Chunks {
    pub count: [usize; DimId::COUNT],
    pub examples: Vec<(DimId, ChunkPos)>,
}

impl Chunks {
    pub fn total(&self) -> usize {
        self.count.iter().sum()
    }

    fn insert(&mut self, dim: DimId, pos: ChunkPos) {
        self.count[dim.index()] += 1;
        self.examples.push((dim, pos));
    }

    /// 只留排在最前面的几个。各线程查完的先后不固定，排过序每次启动说的才一样。
    ///
    /// Keep the first few in order. Threads finish in any order; sorting makes every start name
    /// the same ones.
    fn trim(&mut self) {
        self.examples
            .sort_unstable_by_key(|(dim, pos)| (dim.index(), pos.x, pos.z));
        self.examples.truncate(EXAMPLES);
    }

    fn append(&mut self, other: Self) {
        for (mine, theirs) in self.count.iter_mut().zip(other.count) {
            *mine += theirs;
        }
        self.examples.extend(other.examples);
        self.trim();
    }
}

/// 查一遍三个维度的 `region/`、`entities/`、`poi/`。只读，全部核一起查。坏掉的区块（截断、
/// 解不了压）不算，它们照旧按读坏处理。
///
/// Check `region/`, `entities/` and `poi/` of all three dimensions, read-only and on every core.
/// Damaged chunks (truncated, not inflatable) are not counted; they are handled as before.
pub fn check(dir: &WorldDir) -> Checked {
    let mut total = Checked::default();
    let mut regions = BTreeSet::new();
    for dim in DimId::ALL {
        for folder in folders(dir, dim) {
            match region_files(&folder) {
                Ok(files) => regions.extend(files.map(|at| (dim.index(), at.x, at.z))),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => {
                    tracing::warn!(%error, folder = %folder.display(), "could not check which Minecraft version saved the chunks in this folder");
                    total.incomplete = true;
                }
            }
        }
    }
    if regions.is_empty() {
        return total;
    }
    tracing::info!(
        region_files = regions.len(),
        "checking which Minecraft version saved each chunk; this happens once per world"
    );
    let started = Instant::now();
    let regions: Vec<_> = regions.into_iter().collect();
    let next = AtomicUsize::new(0);
    let threads = thread::available_parallelism()
        .map_or(1, |count| count.get())
        .min(regions.len());
    let work = || {
        let mut found = Checked::default();
        let mut inflater = Inflater::default();
        while let Some(&(dim, x, z)) = regions.get(next.fetch_add(1, Ordering::Relaxed)) {
            let dim = DimId::ALL[dim];
            inflater.region(&folders(dir, dim), dim, RegionPos { x, z }, &mut found);
        }
        found
    };
    thread::scope(|scope| {
        let workers: Vec<_> = (0..threads).map(|_| scope.spawn(work)).collect();
        for worker in workers {
            let part = worker.join().expect("查版本的线程不会 panic");
            total.chunks += part.chunks;
            total.older.append(part.older);
            total.newer.append(part.newer);
            total.unreadable.append(part.unreadable);
            total.incomplete |= part.incomplete;
        }
    });
    tracing::info!(
        chunks = total.chunks,
        elapsed_ms = started.elapsed().as_millis() as u64,
        "checked which Minecraft version saved each chunk"
    );
    total
}

fn folders(dir: &WorldDir, dim: DimId) -> [PathBuf; 3] {
    [dir.region_dir(dim), dir.entities_dir(dim), dir.poi_dir(dim)]
}

fn region_files(folder: &Path) -> io::Result<impl Iterator<Item = RegionPos>> {
    Ok(fs::read_dir(folder)?
        .flatten()
        .filter_map(|entry| RegionPos::from_file_name(&entry.file_name().to_string_lossy())))
}

/// 一份数据是谁存的。 / Who saved one piece of data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cell {
    Current,
    Other(i32),
    /// 压缩方式读不了。 / In a compression that cannot be read.
    Unreadable,
    /// 坏的，不归这里管。 / Damaged, not a matter for this check.
    Damaged,
}

/// 一条线程反复用的解压状态。 / The inflate state one thread reuses.
struct Inflater {
    state: Decompress,
    /// 没写到的内存页系统不会真的分配。
    ///
    /// The system does not back pages that are never written.
    out: Vec<u8>,
}

impl Default for Inflater {
    fn default() -> Self {
        Self {
            state: Decompress::new(true),
            out: vec![0; USUAL_BYTES],
        }
    }
}

impl Inflater {
    /// 一个区域的三份文件一起查，才数得清有几个区块。
    ///
    /// Check the three files of a region together, so chunks are counted once.
    fn region(
        &mut self,
        folders: &[PathBuf; 3],
        dim: DimId,
        region: RegionPos,
        found: &mut Checked,
    ) {
        let mut chunks = BTreeMap::<(i32, i32), Cell>::new();
        for folder in folders {
            if let Err(error) = self.file(folder, region, &mut chunks) {
                tracing::warn!(%error, file = %folder.join(region.file_name()).display(), "could not check which version saved the chunks in this region file");
                found.incomplete = true;
            }
        }
        found.chunks += chunks.len();
        for ((x, z), cell) in chunks {
            let sort = match cell {
                Cell::Current | Cell::Damaged => continue,
                Cell::Other(version) if version < DATA_VERSION => &mut found.older,
                Cell::Other(_) => &mut found.newer,
                Cell::Unreadable => &mut found.unreadable,
            };
            sort.insert(dim, ChunkPos::new(x, z));
        }
        for sort in [&mut found.older, &mut found.newer, &mut found.unreadable] {
            sort.trim();
        }
    }

    fn file(
        &mut self,
        folder: &Path,
        region: RegionPos,
        chunks: &mut BTreeMap<(i32, i32), Cell>,
    ) -> Result<(), AnvilError> {
        if !folder.join(region.file_name()).exists() {
            return Ok(());
        }
        let mut file = RegionReader::open(folder, region)?;
        for pos in file.chunks_in_file_order(region) {
            let cell = match file.read_compressed(pos) {
                Ok(Some(cell)) => self.cell(&cell),
                Ok(None) => continue,
                Err(AnvilError::Lz4Unsupported | AnvilError::CustomUnsupported) => Cell::Unreadable,
                Err(error @ AnvilError::Io(_)) => return Err(error),
                Err(_) => Cell::Damaged,
            };
            let known = chunks.entry((pos.x, pos.z)).or_insert(cell);
            if matches!(known, Cell::Current | Cell::Damaged) {
                *known = cell;
            }
        }
        Ok(())
    }

    fn cell(&mut self, cell: &CompressedCell) -> Cell {
        let version = match cell.parts() {
            (RegionCompression::Zlib, bytes) => self.zlib(bytes),
            (compression, bytes) => compression
                .decompress(bytes, READ_LIMIT)
                .ok()
                .and_then(|bytes| Search::default().look(&bytes).ok()),
        };
        match version {
            None => Cell::Damaged,
            Some(DATA_VERSION) => Cell::Current,
            Some(version) => Cell::Other(version),
        }
    }

    fn zlib(&mut self, input: &[u8]) -> Option<i32> {
        self.state.reset(true);
        let mut search = Search::default();
        for wanted in [FIRST_BYTES, USUAL_BYTES, READ_LIMIT] {
            let (read, filled) = (
                self.state.total_in() as usize,
                self.state.total_out() as usize,
            );
            if self.out.len() < wanted {
                // 新要一块，不在原地撑大：撑大会把整块清零，没写到的页也跟着占内存。
                // A new buffer rather than growing this one: growing zeroes all of it, and pages
                // that are never written would take memory too.
                let mut out = vec![0; wanted];
                out[..filled].copy_from_slice(&self.out[..filled]);
                self.out = out;
            }
            // 解坏了也看一眼已经解出来的：版本要是在里面，这个区块就不能盖掉。
            // Look at whatever came out even after an error: a version found there still means the
            // chunk must not be overwritten.
            let inflated = self.state.decompress(
                &input[read..],
                &mut self.out[filled..wanted],
                FlushDecompress::None,
            );
            match search.look(&self.out[..self.state.total_out() as usize]) {
                Ok(version) => return Some(version),
                Err(Stop::More) if matches!(inflated, Ok(Status::Ok | Status::BufError)) => {}
                Err(_) => return None,
            }
        }
        None
    }
}

/// 没找到版本的原因。 / Why no version was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stop {
    /// 字节还不够。 / More bytes are needed.
    More,
    Damaged,
}

/// 在根标签里找 `DataVersion`，别的项只跳过、不建出来。字节不够时记得看到了哪一项，给更多字节
/// 再看就从那里接着。
///
/// Finds `DataVersion` in the root compound, skipping the other entries without building them.
/// When the bytes run out it remembers the entry it was at, and continues there given more.
#[derive(Debug, Default)]
struct Search {
    entry: usize,
}

impl Search {
    fn look(&mut self, bytes: &[u8]) -> Result<i32, Stop> {
        let mut walk = Walk {
            bytes,
            at: self.entry,
        };
        if self.entry == 0 {
            if walk.byte()? != COMPOUND {
                return Err(Stop::Damaged);
            }
            walk.string()?;
        }
        loop {
            self.entry = walk.at;
            let kind = walk.byte()?;
            if kind == END {
                return Ok(NO_VERSION);
            }
            if walk.string()? != b"DataVersion" {
                walk.skip(kind, 1)?;
            } else if kind == INT {
                return walk.int();
            } else {
                return Ok(NO_VERSION);
            }
        }
    }
}

const END: u8 = 0;
const INT: u8 = 3;
const COMPOUND: u8 = 10;

/// 顺着 NBT 字节走。 / A walk along NBT bytes.
struct Walk<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Walk<'a> {
    fn take(&mut self, count: usize) -> Result<&'a [u8], Stop> {
        let end = self.at.checked_add(count).ok_or(Stop::Damaged)?;
        let taken = self.bytes.get(self.at..end).ok_or(Stop::More)?;
        self.at = end;
        Ok(taken)
    }

    fn byte(&mut self) -> Result<u8, Stop> {
        Ok(self.take(1)?[0])
    }

    fn int(&mut self) -> Result<i32, Stop> {
        Ok(i32::from_be_bytes(
            self.take(4)?.try_into().expect("四个字节"),
        ))
    }

    fn string(&mut self) -> Result<&'a [u8], Stop> {
        let length = u16::from_be_bytes(self.take(2)?.try_into().expect("两个字节"));
        self.take(usize::from(length))
    }

    /// 开头写着个数、每个 `size` 字节的一串。 / A counted run of `size`-byte items.
    fn run(&mut self, size: usize) -> Result<(), Stop> {
        let count = usize::try_from(self.int()?).map_err(|_| Stop::Damaged)?;
        self.take(count.checked_mul(size).ok_or(Stop::Damaged)?)
            .map(drop)
    }

    fn skip(&mut self, kind: u8, depth: u32) -> Result<(), Stop> {
        if depth > SAVED_DEPTH {
            return Err(Stop::Damaged);
        }
        match kind {
            1 => self.take(1).map(drop),
            2 => self.take(2).map(drop),
            INT | 5 => self.take(4).map(drop),
            4 | 6 => self.take(8).map(drop),
            7 => self.run(1),
            8 => self.string().map(drop),
            9 => {
                let item = self.byte()?;
                let count = self.int()?;
                for _ in 0..count {
                    self.skip(item, depth + 1)?;
                }
                Ok(())
            }
            COMPOUND => loop {
                let kind = self.byte()?;
                if kind == END {
                    return Ok(());
                }
                self.string()?;
                self.skip(kind, depth + 1)?;
            },
            11 => self.run(4),
            12 => self.run(8),
            _ => Err(Stop::Damaged),
        }
    }
}

#[cfg(test)]
mod tests {
    use mc_bamboo_nbt::Tag;

    use super::*;
    use crate::anvil::RegionFile;

    fn compound(entries: &[(&str, Tag)]) -> Tag {
        Tag::Compound(
            entries
                .iter()
                .map(|(key, value)| ((*key).to_owned(), value.clone()))
                .collect(),
        )
    }

    fn bytes(entries: &[(&str, Tag)]) -> Vec<u8> {
        let mut out = Vec::new();
        mc_bamboo_nbt::write_named("", &compound(entries), &mut out);
        out
    }

    /// 每种标签都有，还有同名的里层键；编出来远超 [`FIRST_BYTES`]。
    ///
    /// Every kind of tag and an inner key of the same name, far beyond [`FIRST_BYTES`].
    fn sections() -> Tag {
        let section = compound(&[
            ("DataVersion", Tag::Int(1)),
            ("Y", Tag::Byte(-4)),
            ("s", Tag::Short(3)),
            ("l", Tag::Long(3)),
            ("f", Tag::Float(1.5)),
            ("d", Tag::Double(2.5)),
            ("BlockLight", Tag::ByteArray(vec![7; 2048])),
            ("ints", Tag::IntArray(vec![-1; 70])),
            (
                "block_states",
                compound(&[
                    ("data", Tag::LongArray((0..256).collect())),
                    (
                        "palette",
                        Tag::List(vec![
                            compound(&[("Name", Tag::String("minecraft:stone".into()))]),
                            compound(&[]),
                        ]),
                    ),
                ]),
            ),
            (
                "lists",
                Tag::List(vec![
                    Tag::List(vec![]),
                    Tag::List(vec![Tag::Short(1), Tag::Short(2)]),
                    Tag::List(vec![Tag::LongArray(vec![5]), Tag::LongArray(vec![])]),
                ]),
            ),
        ]);
        Tag::List(vec![section; 8])
    }

    fn version(saved: i32) -> (&'static str, Tag) {
        ("DataVersion", Tag::Int(saved))
    }

    #[test]
    fn the_version_is_found_wherever_the_bytes_were_cut() {
        for (entries, expected) in [
            // 官方的顺序、Bamboo 的顺序、1.9 以前没有这一项的。
            // Vanilla's order, Bamboo's order, and one from before 1.9 without the entry.
            (vec![("sections", sections()), version(3465)], 3465),
            (
                vec![version(DATA_VERSION), ("sections", sections())],
                DATA_VERSION,
            ),
            (vec![("Level", sections())], NO_VERSION),
            (vec![], NO_VERSION),
        ] {
            let bytes = bytes(&entries);
            for cut in (0..bytes.len()).step_by(7).chain([bytes.len() - 1]) {
                let mut search = Search::default();
                match search.look(&bytes[..cut]) {
                    Err(Stop::More) => assert_eq!(search.look(&bytes), Ok(expected), "{cut}"),
                    found => assert_eq!(found, Ok(expected), "{cut}"),
                }
            }
            assert_eq!(
                other_version(&bytes),
                (expected != DATA_VERSION).then_some(expected)
            );
        }
        // 坏数据：根不是复合标签、认不得的标签、负的长度、套得太深。
        // Damaged: a root that is no compound, an unknown tag, a negative length, nested too deep.
        for bad in [
            &[9, 0, 0][..],
            &[10, 0, 0, 13, 0, 1, b'a', 0],
            &[10, 0, 0, 7, 0, 1, b'a', 0xff, 0xff, 0xff, 0xff],
            &[&[10, 0, 0, 9, 0, 1, b'a'][..], &[9, 0, 0, 0, 1].repeat(700)].concat(),
        ] {
            assert_eq!(Search::default().look(bad), Err(Stop::Damaged), "{bad:?}");
            assert_eq!(other_version(bad), None);
        }
    }

    /// 官方存的区块版本排在最后，再大也要解到底才知道；断在半路的才算坏。
    ///
    /// Vanilla puts the version last, so however large a chunk is, all of it is inflated to find
    /// it; only one that stops half way is damaged.
    #[test]
    fn the_version_of_a_huge_chunk_is_found_too() {
        let huge = Tag::ByteArray(vec![3; USUAL_BYTES + 100]);
        let whole = bytes(&[("sections", huge), version(3465)]);
        let mut inflater = Inflater::default();
        let zlib = |bytes: &[u8]| RegionCompression::Zlib.compress(bytes).unwrap();
        assert_eq!(inflater.zlib(&zlib(&whole)), Some(3465));
        assert_eq!(inflater.zlib(&zlib(&whole[..whole.len() / 2])), None);
        assert_eq!(inflater.zlib(&zlib(&bytes(&[version(12)]))), Some(12));
        assert_eq!(inflater.zlib(&zlib(&[10, 0, 0, 1])), None);
    }

    struct Save(PathBuf);

    impl Drop for Save {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    impl Save {
        fn new() -> Self {
            let path =
                std::env::temp_dir().join(format!("bamboo-data-versions-{}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            Self(path)
        }

        fn put(&self, folder: &Path, compression: RegionCompression, pos: ChunkPos, nbt: &[u8]) {
            RegionFile::open(
                folder.join(RegionPos::of(pos).file_name()),
                folder,
                compression,
            )
            .unwrap()
            .write(pos, Some(nbt), 1)
            .unwrap();
        }

        /// 每个文件的内容。 / The contents of every file.
        fn files(&self) -> BTreeMap<PathBuf, Vec<u8>> {
            let mut open = vec![self.0.clone()];
            let mut files = BTreeMap::new();
            while let Some(folder) = open.pop() {
                for entry in fs::read_dir(folder).unwrap() {
                    let path = entry.unwrap().path();
                    if path.is_dir() {
                        open.push(path);
                    } else {
                        files.insert(path.clone(), fs::read(path).unwrap());
                    }
                }
            }
            files
        }
    }

    /// 三个维度、三份数据、三种能读的压缩和外置文件都查得到；一个区块只算一次；坏的不算；
    /// 一个字节都不改。
    ///
    /// Finds them in all dimensions, all three folders, every readable compression and external
    /// files; counts a chunk once; ignores damaged ones; changes nothing.
    #[test]
    fn a_save_is_counted_by_dimension_without_touching_it() {
        let save = Save::new();
        let dir = WorldDir::new(&save.0);
        assert_eq!(check(&dir), Checked::default());
        let vanilla = |saved| bytes(&[("sections", sections()), version(saved)]);
        let entities = |saved| bytes(&[version(saved), ("Entities", Tag::List(vec![]))]);
        let zlib = RegionCompression::Zlib;
        let [home, nether, end] = DimId::ALL;
        for x in 0..40 {
            save.put(
                &dir.region_dir(home),
                zlib,
                ChunkPos::new(x, 0),
                &vanilla(DATA_VERSION),
            );
        }
        let clean = check(&dir);
        assert!(clean.all_current() && !clean.incomplete);
        assert_eq!(clean.chunks, 40);

        // 方块旧、实体旧、三份都旧、两种别的压缩、没有版本、外置文件。
        // Old blocks, old entities, all three old, the other compressions, no version, external.
        save.put(
            &dir.region_dir(home),
            zlib,
            ChunkPos::new(3, 0),
            &vanilla(3465),
        );
        save.put(
            &dir.entities_dir(home),
            zlib,
            ChunkPos::new(35, 0),
            &entities(3465),
        );
        for folder in folders(&dir, nether) {
            save.put(&folder, zlib, ChunkPos::new(-1, -1), &entities(4189));
        }
        save.put(
            &dir.poi_dir(nether),
            RegionCompression::Gzip,
            ChunkPos::new(-2, -1),
            &vanilla(4189),
        );
        save.put(
            &dir.region_dir(end),
            RegionCompression::None,
            ChunkPos::new(100, 0),
            &vanilla(-7),
        );
        save.put(
            &dir.region_dir(end),
            zlib,
            ChunkPos::new(0, 0),
            &bytes(&[("Level", sections())]),
        );
        let mut noise = 1_u64;
        let huge = Tag::LongArray(
            (0..200_000)
                .map(|_| {
                    noise ^= noise << 13;
                    noise ^= noise >> 7;
                    noise ^= noise << 17;
                    noise as i64
                })
                .collect(),
        );
        save.put(
            &dir.region_dir(end),
            zlib,
            ChunkPos::new(1, 0),
            &bytes(&[("sections", huge), version(3465)]),
        );
        assert!(dir.region_dir(end).join("c.1.0.mcc").exists());
        // 更新的版本存的、解不了压的、`lz4` 的、根本不是 NBT 的。
        // One from a newer version, one that does not inflate, one in `lz4`, one that is no NBT.
        save.put(
            &dir.region_dir(end),
            zlib,
            ChunkPos::new(-64, 0),
            &vanilla(DATA_VERSION + 1),
        );
        save.put(
            &dir.region_dir(home),
            zlib,
            ChunkPos::new(64, 0),
            &vanilla(3465),
        );
        save.put(
            &dir.region_dir(home),
            zlib,
            ChunkPos::new(-32, 5),
            &vanilla(3465),
        );
        save.put(
            &dir.region_dir(home),
            zlib,
            ChunkPos::new(-32, -32),
            b"rubbish",
        );
        let region = |x: i32, z: i32| dir.region_dir(home).join(format!("r.{x}.{z}.mca"));
        let patch = |path: PathBuf, at: usize, new: &[u8]| {
            let mut file = fs::read(&path).unwrap();
            file[at..at + new.len()].copy_from_slice(new);
            fs::write(path, file).unwrap();
        };
        patch(region(2, 0), 8192 + 5, &[0; 16]);
        patch(region(-1, 0), 8192 + 4, &[4]);

        let before = save.files();
        let checked = check(&dir);
        assert_eq!(save.files(), before);
        assert_eq!(checked.older.count, [2, 2, 3]);
        assert_eq!(
            checked.older.examples,
            [
                (home, 3, 0),
                (home, 35, 0),
                (nether, -2, -1),
                (nether, -1, -1),
                (end, 0, 0)
            ]
            .map(|(dim, x, z)| (dim, ChunkPos::new(x, z)))
        );
        assert_eq!(checked.newer.count, [0, 0, 1]);
        assert_eq!(checked.unreadable.count, [1, 0, 0]);
        assert_eq!(checked.chunks, 40 + 3 + 2 + 4);
        assert!(!checked.incomplete && !checked.all_current());

        // 读不了的区域文件：说没查全，不当成都没问题。
        // A region file that cannot be read: reported as incomplete, not as fine.
        fs::create_dir(dir.region_dir(home).join("r.9.9.mca")).unwrap();
        assert!(check(&dir).incomplete);
    }

    /// 查一个真实存档要多久：
    ///
    /// ```text
    /// CHECK_WORLD=<存档> cargo test --release -p mc-bamboo-storage data_versions::tests::cost -- --ignored --nocapture
    /// ```
    #[test]
    #[ignore = "基准测试，用 release 手动跑"]
    fn cost() {
        let dir = WorldDir::new(std::env::var("CHECK_WORLD").expect("CHECK_WORLD 是存档目录"));
        let start = Instant::now();
        let checked = check(&dir);
        println!("{:.3?} {checked:?}", start.elapsed());
    }
}
