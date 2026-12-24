//! Anvil 区域文件：`r.<x>.<z>.mca` 和 `.mcc` 外置大区块。
//!
//! 对应官方 `RegionFile`、`RegionFileStorage` 里的扇区 bitset 和
//! `RegionFileVersion`。扇区 4096 字节，头 8192 字节，offset / timestamp 各 1024 项。
//! 写出顺序照官方：在空闲扇区分配新位置 → 写载荷 → 改内存里的头 → 一次写回
//! 8192 字节头 → 提交 `.mcc` 的 rename → 释放旧扇区。
//!
//! 压缩 ID：1 gzip、2 zlib（官方叫 `deflate`）、3 不压缩、4 lz4、127 自定义。
//! 读支持 1 / 2 / 3；读到 4 报错里明确写清不支持，不引入 lz4 依赖（Q2）。
//! Linear 格式不在这一层。

use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

use flate2::{
    Compression as ZlibLevel,
    bufread::{GzDecoder, ZlibDecoder},
    write::{GzEncoder, ZlibEncoder},
};
use mc_bamboo_core::ChunkPos;

/// 一个扇区的字节数，官方 `SECTOR_BYTES`。
pub const SECTOR_BYTES: usize = 4096;
/// 头的字节数（两个扇区）。
pub const HEADER_BYTES: usize = 8192;
/// 一个区域文件里的区块数。
pub const ENTRIES: usize = 1024;
/// 区块载荷超过这么多扇区时写外置文件，官方 `EXTERNAL_CHUNK_THRESHOLD`。
const EXTERNAL_SECTORS: usize = 256;
/// 外置流标记，官方 `EXTERNAL_STREAM_FLAG`。
const EXTERNAL_FLAG: u8 = 128;
/// 一个区块记录的长度字段含压缩 ID 这一字节。
const CHUNK_HEADER: usize = 5;

/// 压缩种类，对应 `RegionFileVersion` 的 ID。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegionCompression {
    Gzip = 1,
    Zlib = 2,
    None = 3,
}

/// 从区域文件脱离的压缩流，保留原缓冲区以免移动载荷。
/// Owned compressed bytes detached from the file, keeping the original payload in place.
pub(crate) struct CompressedCell {
    compression: RegionCompression,
    bytes: Vec<u8>,
    start: usize,
}

impl CompressedCell {
    /// 压缩方式和压着的字节。 / The compression and the bytes still under it.
    pub(crate) fn parts(&self) -> (RegionCompression, &[u8]) {
        (self.compression, &self.bytes[self.start..])
    }

    /// 对内联和外置流应用相同的解压上限。 / Apply the same limit to inline and external streams.
    pub(crate) fn decompress(self, limit: usize) -> Result<Vec<u8>, AnvilError> {
        self.compression
            .decompress(&self.bytes[self.start..], limit)
    }
}

/// 从表头里去掉的那一项，偏移为零是本来就没有。
/// An entry taken out of the header; a zero offset means there was none.
#[derive(Clone, Copy)]
pub(crate) struct Unlisted {
    offset: i32,
    timestamp: i32,
}

impl RegionCompression {
    pub const ALL: [Self; 3] = [Self::Gzip, Self::Zlib, Self::None];

    pub const fn id(self) -> u8 {
        self as u8
    }

    pub fn from_id(id: u8) -> Result<Self, AnvilError> {
        match id {
            1 => Ok(Self::Gzip),
            2 => Ok(Self::Zlib),
            3 => Ok(Self::None),
            4 => Err(AnvilError::Lz4Unsupported),
            127 => Err(AnvilError::CustomUnsupported),
            other => Err(AnvilError::UnknownCompression(other)),
        }
    }

    /// 按这种方式解压一段字节，解出来超过 `limit` 字节就报错（`RegionFile.read` 的那一步）。
    /// Decompress bytes this way, failing past `limit` bytes (the step inside `RegionFile.read`).
    pub fn decompress(self, input: &[u8], limit: usize) -> Result<Vec<u8>, AnvilError> {
        if self == Self::None {
            return if input.len() > limit {
                Err(AnvilError::TooLarge(input.len()))
            } else {
                Ok(input.to_vec())
            };
        }
        let bound = (limit as u64).saturating_add(1);
        let bounded = input.take(bound);
        // 输入切片已经有缓冲。按常见区块的压缩比预留，避免小实体文件和坏数据占满配额。
        // The input slice is already buffered. Cap the typical chunk expansion estimate
        // so small entity files and corrupt streams never reserve the entire quota.
        let mut out = Vec::with_capacity(input.len().saturating_mul(16).min(96 * 1024).min(limit));
        if self == Self::Gzip {
            GzDecoder::new(bounded).take(bound).read_to_end(&mut out)
        } else {
            ZlibDecoder::new(bounded).take(bound).read_to_end(&mut out)
        }
        .map_err(|error| AnvilError::Io(error.to_string()))?;
        if out.len() > limit {
            return Err(AnvilError::TooLarge(out.len()));
        }
        Ok(out)
    }

    /// 按这种方式压缩一段字节（`RegionFile.write` 的那一步）。
    /// Compress bytes this way (the step inside `RegionFile.write`).
    pub fn compress(self, input: &[u8]) -> Result<Vec<u8>, AnvilError> {
        match self {
            Self::None => Ok(input.to_vec()),
            Self::Gzip => {
                let mut encoder = GzEncoder::new(Vec::new(), ZlibLevel::default());
                encoder
                    .write_all(input)
                    .map_err(|error| AnvilError::Io(error.to_string()))?;
                encoder
                    .finish()
                    .map_err(|error| AnvilError::Io(error.to_string()))
            }
            Self::Zlib => {
                let mut encoder = ZlibEncoder::new(Vec::new(), ZlibLevel::default());
                encoder
                    .write_all(input)
                    .map_err(|error| AnvilError::Io(error.to_string()))?;
                encoder
                    .finish()
                    .map_err(|error| AnvilError::Io(error.to_string()))
            }
        }
    }
}

/// 区域文件读写失败的原因。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AnvilError {
    #[error("region file I/O failed: {0}")]
    Io(String),
    #[error("chunk is outside the 32x32 region")]
    OutsideRegion(ChunkPos),
    #[error(
        "LZ4 (compression id 4) is not supported; re-save the world with region-file-compression=deflate"
    )]
    Lz4Unsupported,
    #[error("custom region compression (id 127) is not supported")]
    CustomUnsupported,
    #[error("unknown region compression id {0}")]
    UnknownCompression(u8),
    #[error("chunk record is larger than the {0} byte limit")]
    TooLarge(usize),
    #[error("chunk record is truncated or has an invalid length")]
    Truncated,
    /// 表项指着的扇区里没有记录，长度是 0 或负数：断电时常见，头写下去了，数据没有。
    /// The entry points at sectors holding no record (zero or negative length), typical of a
    /// power cut that kept the header but lost the data.
    #[error("the chunk is allocated in the header but its data is blank")]
    Blank,
    #[error("external chunk file is missing")]
    MissingExternal,
    #[error("region file has a truncated header")]
    TruncatedHeader,
}

impl From<io::Error> for AnvilError {
    fn from(error: io::Error) -> Self {
        Self::Io(error.to_string())
    }
}

/// 一个 offset 表项：高 24 位扇区号、低 8 位扇区数。
fn pack_offset(sector: u32, count: u32) -> i32 {
    ((sector << 8) | (count & 0xff)) as i32
}

fn sector_number(offset: i32) -> usize {
    ((offset as u32) >> 8) as usize
}

fn sector_count(offset: i32) -> usize {
    (offset as u32 & 0xff) as usize
}

fn offset_index(pos: ChunkPos) -> Result<usize, AnvilError> {
    let x = pos.x.rem_euclid(32);
    let z = pos.z.rem_euclid(32);
    Ok(x as usize + z as usize * 32)
}

/// 扇区 bitset，官方 `RegionBitmap`。
#[derive(Debug, Default)]
struct Sectors {
    used: Vec<u64>,
}

impl Sectors {
    fn get(&self, index: usize) -> bool {
        self.used
            .get(index / 64)
            .is_some_and(|word| word & (1 << (index % 64)) != 0)
    }

    fn set(&mut self, start: usize, count: usize, value: bool) {
        if count == 0 {
            return;
        }
        let end = start.saturating_add(count);
        if self.used.len() < end.div_ceil(64) {
            self.used.resize(end.div_ceil(64), 0);
        }
        for index in start..end {
            let word = &mut self.used[index / 64];
            let mask = 1 << (index % 64);
            if value {
                *word |= mask;
            } else {
                *word &= !mask;
            }
        }
    }

    /// 找第一段连续的 `count` 个空闲扇区，标成已用并返回起点。
    fn allocate(&mut self, count: usize) -> usize {
        let mut start = 0;
        loop {
            while self.get(start) {
                start += 1;
            }
            let mut run = 0;
            while run < count && !self.get(start + run) {
                run += 1;
            }
            if run == count {
                self.set(start, count, true);
                return start;
            }
            start += run + 1;
        }
    }
}

/// 打开的区域文件。
#[derive(Debug)]
pub struct RegionFile {
    path: PathBuf,
    external_dir: PathBuf,
    file: File,
    offsets: [i32; ENTRIES],
    timestamps: [i32; ENTRIES],
    sectors: Sectors,
    compression: RegionCompression,
    /// 指到文件外面、当成没有的坏表项个数。只在内存里清掉，盘上的头等下一次写区块才换，
    /// 之前来得及留副本。
    /// Bad header entries treated as absent. They are cleared in memory only; the header on
    /// disk is replaced by the next chunk write, leaving time to keep a copy.
    pub repaired: usize,
    /// 文件不空，头却没有 8192 字节。 / Not an empty file, yet the header is short of 8192 bytes.
    pub short_header: bool,
    /// 上次成功落盘以来改过文件（写、删区块，新建）。没改过的文件不用再落盘。
    /// Modified since the last successful sync (chunk writes or deletes, a new
    /// file); untouched files need no sync.
    dirty: bool,
}

/// 一个区域的坐标。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RegionPos {
    pub x: i32,
    pub z: i32,
}

impl RegionPos {
    pub const fn of(pos: ChunkPos) -> Self {
        Self {
            x: pos.x >> 5,
            z: pos.z >> 5,
        }
    }

    /// 官方的文件名 `r.<x>.<z>.mca`。
    pub fn file_name(self) -> String {
        format!("r.{}.{}.mca", self.x, self.z)
    }

    /// [`Self::file_name`] 反过来；别的文件名是 `None`。
    ///
    /// The inverse of [`Self::file_name`]; `None` for any other name.
    pub fn from_file_name(name: &str) -> Option<Self> {
        let (x, z) = name
            .strip_prefix("r.")?
            .strip_suffix(".mca")?
            .split_once('.')?;
        Some(Self {
            x: x.parse().ok()?,
            z: z.parse().ok()?,
        })
    }

    /// 头里第 `index` 项是哪个区块。 / The chunk of header entry `index`.
    pub fn chunk(self, index: usize) -> ChunkPos {
        ChunkPos::new(
            self.x.wrapping_mul(32) + (index % 32) as i32,
            self.z.wrapping_mul(32) + (index / 32) as i32,
        )
    }
}

/// 区域文件头里的一项。 / One entry of a region file's header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stamp {
    pub offset: i32,
    pub written: i32,
}

/// 存档查询只读已有的区域文件，不创建文件、不回写修复后的头。
/// Read existing regions for lookups without creating files or writing repaired headers.
#[derive(Debug)]
pub struct RegionReader(RegionFile);

impl RegionReader {
    /// 区域文件和外部区块文件在同一目录。 / External chunks live next to the region file.
    pub fn open(directory: &Path, pos: RegionPos) -> Result<Self, AnvilError> {
        let path = directory.join(pos.file_name());
        let file = File::open(&path)?;
        RegionFile::from_file(
            file,
            path,
            directory.to_owned(),
            RegionCompression::Zlib,
            false,
        )
        .map(Self)
    }

    /// 头里 1024 项各自的位置和写入时间（秒），没有区块的是空的。区块每次重写都换地方，这两样都没变
    /// 就是没写过。
    ///
    /// Where each of the 1024 header entries points and when it was written, in seconds; `None`
    /// without a chunk. A rewritten chunk always moves, so with both unchanged it was not written.
    pub fn stamps(&self) -> [Option<Stamp>; ENTRIES] {
        std::array::from_fn(|index| {
            (self.0.offsets[index] != 0).then(|| Stamp {
                offset: self.0.offsets[index],
                written: self.0.timestamps[index],
            })
        })
    }

    /// 这个区块的数据是不是放在旁边的 `.mcc` 里。读不到的算是。
    /// Whether the data of this chunk is in a `.mcc` of its own. Unreadable counts as yes.
    pub fn is_external(&mut self, pos: ChunkPos) -> bool {
        let Ok(index) = offset_index(pos) else {
            return true;
        };
        let start = sector_number(self.0.offsets[index]) as u64 * SECTOR_BYTES as u64;
        let mut head = [0; CHUNK_HEADER];
        let read = read_at(&mut self.0.file, start, &mut head);
        read != Ok(CHUNK_HEADER) || head[4] & EXTERNAL_FLAG != 0
    }

    /// 有表项的区块，按数据在文件里的先后；要全读一遍时这样最快。`at` 是这个文件的坐标。
    ///
    /// The chunks with a header entry in the order of their data, the fastest way to read them
    /// all. `at` is this file's position.
    pub(crate) fn chunks_in_file_order(&self, at: RegionPos) -> Vec<ChunkPos> {
        let offsets = &self.0.offsets;
        let mut found: Vec<usize> = (0..ENTRIES).filter(|&index| offsets[index] != 0).collect();
        found.sort_unstable_by_key(|&index| sector_number(offsets[index]));
        found.into_iter().map(|index| at.chunk(index)).collect()
    }

    pub(crate) fn read_compressed(
        &mut self,
        pos: ChunkPos,
    ) -> Result<Option<CompressedCell>, AnvilError> {
        self.0.read_compressed(pos)
    }

    /// 读取一列，按解压后的字节数限长。 / Read a column with an uncompressed byte limit.
    pub fn read(&mut self, pos: ChunkPos, limit: usize) -> Result<Option<Vec<u8>>, AnvilError> {
        self.0.read(pos, limit)
    }
}

impl RegionFile {
    /// 打开（没有就创建）一个区域文件。`external_dir` 是 `.mcc` 的存放目录，通常是 region/。
    pub fn open(
        path: impl AsRef<Path>,
        external_dir: impl AsRef<Path>,
        compression: RegionCompression,
    ) -> Result<Self, AnvilError> {
        let path = path.as_ref().to_path_buf();
        let external_dir = external_dir.as_ref().to_path_buf();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::create_dir_all(&external_dir)?;
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)?;
        Self::from_file(file, path, external_dir, compression, true)
    }

    fn from_file(
        mut file: File,
        path: PathBuf,
        external_dir: PathBuf,
        compression: RegionCompression,
        writable: bool,
    ) -> Result<Self, AnvilError> {
        let mut header = [0u8; HEADER_BYTES];
        let read = read_at(&mut file, 0, &mut header)?;
        // 先读头再看多长：别人正在写时，载荷总比指着它的头先写，反过来会把刚加的区块当成坏表项。
        // Header first, then the length. A writer puts a payload down before the header that points
        // to it, so the other way round takes chunks added in between for damaged entries.
        let size = file.metadata()?.len() as usize;
        let short_header = (1..HEADER_BYTES).contains(&read);
        let mut offsets = [0i32; ENTRIES];
        let mut timestamps = [0i32; ENTRIES];
        for index in 0..ENTRIES {
            offsets[index] = i32::from_be_bytes(
                header[index * 4..index * 4 + 4]
                    .try_into()
                    .expect("四个字节"),
            );
            timestamps[index] = i32::from_be_bytes(
                header[4096 + index * 4..4096 + index * 4 + 4]
                    .try_into()
                    .expect("四个字节"),
            );
        }
        let mut sectors = Sectors::default();
        sectors.set(0, 2, true);
        let mut repaired = 0;
        if read > 0 {
            for entry in offsets.iter_mut() {
                let offset = *entry;
                if offset == 0 {
                    continue;
                }
                let sector = sector_number(offset);
                let count = sector_count(offset);
                let bad = sector < 2 || count == 0 || sector.saturating_mul(SECTOR_BYTES) > size;
                if bad {
                    *entry = 0;
                    repaired += 1;
                } else {
                    sectors.set(sector, count, true);
                }
            }
        }
        let mut region = Self {
            path,
            external_dir,
            file,
            offsets,
            timestamps,
            sectors,
            compression,
            repaired,
            short_header,
            dirty: false,
        };
        if writable && size == 0 {
            region.dirty = true;
            region.file.set_len(HEADER_BYTES as u64)?;
        }
        Ok(region)
    }

    /// 打开时头就是坏的：有表项指到文件外面，或者头没写全。
    /// Whether the header was damaged when opened: entries outside the file, or cut short.
    pub(crate) fn damaged(&self) -> bool {
        self.repaired > 0 || self.short_header
    }

    /// 这个区块在区域文件里有没有表项。
    pub fn has_chunk(&self, pos: ChunkPos) -> bool {
        offset_index(pos).is_ok_and(|index| self.offsets[index] != 0)
    }

    /// 有表项的区块。`at` 是这个文件的坐标。 / The chunks with a header entry; `at` is this file's position.
    pub(crate) fn chunks(&self, at: RegionPos) -> impl Iterator<Item = ChunkPos> {
        (0..ENTRIES)
            .filter(|&index| self.offsets[index] != 0)
            .map(move |index| at.chunk(index))
    }

    /// 读一个区块的**未压缩** NBT 字节，区块不存在时返回 `None`。
    pub fn read(&mut self, pos: ChunkPos, limit: usize) -> Result<Option<Vec<u8>>, AnvilError> {
        self.read_compressed(pos)?
            .map(|cell| cell.decompress(limit))
            .transpose()
    }

    /// 只读记录和检查边界，解压不需要再访问文件。
    /// Read and validate the record. No file access is needed for decompression.
    pub(crate) fn read_compressed(
        &mut self,
        pos: ChunkPos,
    ) -> Result<Option<CompressedCell>, AnvilError> {
        let index = offset_index(pos)?;
        let offset = self.offsets[index];
        if offset == 0 {
            return Ok(None);
        }
        let sector = sector_number(offset);
        let count = sector_count(offset);
        let mut payload = vec![0u8; count.saturating_mul(SECTOR_BYTES)];
        let read = read_at(
            &mut self.file,
            sector as u64 * SECTOR_BYTES as u64,
            &mut payload,
        )?;
        payload.truncate(read);
        if payload.len() < CHUNK_HEADER {
            return Err(AnvilError::Truncated);
        }
        let raw_length = i32::from_be_bytes(payload[..4].try_into().expect("四个字节"));
        if raw_length <= 0 {
            return Err(AnvilError::Blank);
        }
        let id = payload[4];
        if id & EXTERNAL_FLAG != 0 {
            let compression = RegionCompression::from_id(id & !EXTERNAL_FLAG)?;
            let mut external = Vec::new();
            let path = self.external_path(pos);
            if !path.is_file() {
                return Err(AnvilError::MissingExternal);
            }
            File::open(path)?.read_to_end(&mut external)?;
            // 官方把桩留在 .mca；早期 Bamboo 会在 .mcc 里也写一遍，仍允许读回。
            // Vanilla keeps the stub in the .mca; older Bamboo duplicated it in the .mcc.
            let body = external
                .strip_prefix(&[0, 0, 0, 1, id])
                .unwrap_or(&external);
            if body.is_empty() {
                return Err(AnvilError::Truncated);
            }
            return Ok(Some(CompressedCell {
                compression,
                start: external.len() - body.len(),
                bytes: external,
            }));
        }
        let compression = RegionCompression::from_id(id)?;
        let length = usize::try_from(raw_length - 1).map_err(|_| AnvilError::Truncated)?;
        if length > payload.len() - CHUNK_HEADER {
            return Err(AnvilError::Truncated);
        }
        payload.truncate(CHUNK_HEADER + length);
        Ok(Some(CompressedCell {
            compression,
            bytes: payload,
            start: CHUNK_HEADER,
        }))
    }

    /// 写一个区块的未压缩 NBT 字节。`None` 等于删除这个区块。
    pub fn write(
        &mut self,
        pos: ChunkPos,
        data: Option<&[u8]>,
        timestamp: i32,
    ) -> Result<(), AnvilError> {
        match data {
            Some(data) => {
                let compressed = self.compression.compress(data)?;
                self.write_compressed(pos, Some(&compressed), timestamp)
            }
            None => self.write_compressed(pos, None, timestamp),
        }
    }

    /// 把一个区块从表头里去掉，数据还留在原处：[`Self::relist`] 能原样放回去，
    /// [`Self::release`] 才真的放掉。写不成表头时内存里的也还原。
    ///
    /// Take a chunk out of the header and leave its data where it is: [`Self::relist`] restores
    /// it exactly and only [`Self::release`] lets the data go. When the header cannot be written
    /// the one in memory is put back too.
    pub(crate) fn unlist(&mut self, pos: ChunkPos, timestamp: i32) -> Result<Unlisted, AnvilError> {
        let index = offset_index(pos)?;
        let unlisted = Unlisted {
            offset: self.offsets[index],
            timestamp: self.timestamps[index],
        };
        if unlisted.offset != 0 {
            self.dirty = true;
            self.offsets[index] = 0;
            self.timestamps[index] = timestamp;
            self.write_header().inspect_err(|_| {
                self.offsets[index] = unlisted.offset;
                self.timestamps[index] = unlisted.timestamp;
            })?;
        }
        Ok(unlisted)
    }

    /// 见 [`Self::unlist`]。 / See [`Self::unlist`].
    pub(crate) fn relist(&mut self, pos: ChunkPos, unlisted: Unlisted) -> Result<(), AnvilError> {
        if unlisted.offset == 0 {
            return Ok(());
        }
        let index = offset_index(pos)?;
        self.offsets[index] = unlisted.offset;
        self.timestamps[index] = unlisted.timestamp;
        self.write_header()
    }

    /// 见 [`Self::unlist`]。 / See [`Self::unlist`].
    pub(crate) fn release(&mut self, pos: ChunkPos, unlisted: Unlisted) {
        if unlisted.offset != 0 {
            let _ = fs::remove_file(self.external_path(pos));
            let (sector, count) = (
                sector_number(unlisted.offset),
                sector_count(unlisted.offset),
            );
            self.sectors.set(sector, count, false);
        }
    }

    /// 写一段已经按这个文件的压缩方式（[`Self::compression`]）压好的区块数据；
    /// `None` 等于删除。压缩可以在别的线程上先做好，这里只落盘。
    ///
    /// Write chunk data already compressed with this file's compression
    /// ([`Self::compression`]); `None` deletes. The compression may run on
    /// another thread beforehand; this only touches the disk.
    pub fn write_compressed(
        &mut self,
        pos: ChunkPos,
        compressed: Option<&[u8]>,
        timestamp: i32,
    ) -> Result<(), AnvilError> {
        let index = offset_index(pos)?;
        let Some(compressed) = compressed else {
            let unlisted = self.unlist(pos, timestamp)?;
            self.release(pos, unlisted);
            return Ok(());
        };
        let payload_len = compressed
            .len()
            .checked_add(1)
            .ok_or(AnvilError::TooLarge(compressed.len()))?;
        let record_len = payload_len
            .checked_add(4)
            .ok_or(AnvilError::TooLarge(compressed.len()))?;
        // 官方 `RegionFile.write`：`sizeToSectors(size) >= 256` 就外置，也就是记录
        // 超过 255 个扇区。正好 256 个扇区的记录放不进 8 位的扇区数。
        // Official `RegionFile.write`: external when `sizeToSectors(size) >= 256`,
        // i.e. past 255 sectors. A 256-sector record cannot fit the 8-bit count.
        let external = record_len.div_ceil(SECTOR_BYTES) >= EXTERNAL_SECTORS;
        let length = if external {
            1i32
        } else {
            i32::try_from(payload_len).map_err(|_| AnvilError::TooLarge(compressed.len()))?
        };
        let id = if external {
            self.compression.id() | EXTERNAL_FLAG
        } else {
            self.compression.id()
        };
        let mut body = Vec::with_capacity(if external { CHUNK_HEADER } else { record_len });
        body.extend_from_slice(&length.to_be_bytes());
        body.push(id);
        if !external {
            body.extend_from_slice(compressed);
        }
        let count = if external {
            1
        } else {
            record_len.div_ceil(SECTOR_BYTES)
        };
        // offset 的低 8 位只能放 255 个扇区；超出的都走外置文件。
        if count > u8::MAX as usize {
            return Err(AnvilError::TooLarge(record_len));
        }
        let sector = self.sectors.allocate(count);
        self.dirty = true;

        // 官方顺序：先写载荷，再改头，最后跑提交动作（`.mcc` 的 rename）并释放旧扇区。
        let tmp_path = self.external_dir.join(format!(
            ".{}.{}.{}.tmp",
            self.path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default(),
            pos.x,
            pos.z
        ));
        let commit = if external {
            write_at(&mut self.file, sector as u64 * SECTOR_BYTES as u64, &body)?;
            {
                let mut file = File::create(&tmp_path)?;
                file.write_all(compressed)?;
                file.sync_all()?;
            }
            // 先不改名：等头写完再提交，头写到一半断电时旧的 `.mcc` 还在。
            Some(&tmp_path)
        } else {
            write_at(&mut self.file, sector as u64 * SECTOR_BYTES as u64, &body)?;
            None
        };
        let old = self.offsets[index];
        let old_timestamp = self.timestamps[index];
        self.offsets[index] = pack_offset(
            u32::try_from(sector).map_err(|_| AnvilError::TooLarge(sector))?,
            count as u32,
        );
        self.timestamps[index] = timestamp;
        self.write_header()?;
        if let Some(tmp) = commit {
            if let Err(error) = fs::rename(tmp, self.external_path(pos)) {
                // 改名失败时新桩不可用：先还原头，再释放新扇区。
                // A failed rename leaves the new stub unusable; restore the header before freeing it.
                self.offsets[index] = old;
                self.timestamps[index] = old_timestamp;
                if let Err(rollback) = self.write_header() {
                    // 头状态不确定时保留新旧扇区和暂存载荷。
                    // Keep both allocations and the temporary payload if the header is uncertain.
                    return Err(AnvilError::Io(format!(
                        "external chunk rename failed: {error}; restoring region header failed: {rollback}"
                    )));
                }
                self.sectors.set(sector, count, false);
                let _ = fs::remove_file(tmp);
                return Err(error.into());
            }
        } else if old != 0 {
            let _ = fs::remove_file(self.external_path(pos));
        }
        if old != 0 {
            self.sectors
                .set(sector_number(old), sector_count(old), false);
        }
        Ok(())
    }

    /// 把整个 8192 字节头一次写回。
    fn write_header(&mut self) -> Result<(), AnvilError> {
        let mut header = [0u8; HEADER_BYTES];
        for (index, &offset) in self.offsets.iter().enumerate() {
            header[index * 4..index * 4 + 4].copy_from_slice(&offset.to_be_bytes());
        }
        for (index, &timestamp) in self.timestamps.iter().enumerate() {
            header[4096 + index * 4..4096 + index * 4 + 4]
                .copy_from_slice(&timestamp.to_be_bytes());
        }
        write_at(&mut self.file, 0, &header)?;
        Ok(())
    }

    fn external_path(&self, pos: ChunkPos) -> PathBuf {
        self.external_dir.join(format!("c.{}.{}.mcc", pos.x, pos.z))
    }

    /// 关服时落盘：补到整扇区再 `sync_all`。
    pub fn sync(&mut self) -> Result<(), AnvilError> {
        self.pad_to_sector()?;
        self.file.sync_all()?;
        self.dirty = false;
        Ok(())
    }

    /// 上次成功落盘以来有没有改过这个文件；没改过的不用再 [`sync`](Self::sync)。
    ///
    /// Whether the file changed since its last successful sync; an unchanged
    /// file needs no [`sync`](Self::sync).
    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// 文件补到整扇区（官方 `RegionFile.padToFullSector`），返回元数据。
    /// Pad the file to a whole sector (vanilla `padToFullSector`).
    fn pad_to_sector(&mut self) -> Result<fs::Metadata, AnvilError> {
        let metadata = self.file.metadata()?;
        let size = metadata.len();
        let padded = size.div_ceil(SECTOR_BYTES as u64) * SECTOR_BYTES as u64;
        if padded > size {
            self.file.set_len(padded)?;
        }
        Ok(metadata)
    }

    /// 文件路径，供日志使用。
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// 这个区域文件写新区块时用的压缩 ID。
    pub fn compression(&self) -> RegionCompression {
        self.compression
    }
}

/// 把一批区域文件一起落盘，返回失败文件的 `(下标, 原因)`。效果和逐个
/// [`RegionFile::sync`] 相同：没报失败的文件，数据和元数据都已经在介质上。
///
/// 苹果系统上 `sync_all` 是 `F_FULLFSYNC`：先把文件交给磁盘，再让磁盘把整个写缓存
/// 刷进介质；后一步是整块盘的，逐个文件做就要刷很多遍。这里先对每个文件做普通
/// `fsync`（把数据交给磁盘），再在每块盘上对一个文件做一次 `F_FULLFSYNC`，落盘
/// 保证不变，刷缓存只做一次。别的系统上 `sync_all` 本来就是 `fsync`，逐个做。
///
/// Sync a batch of region files; returns `(index, error)` per failure. Same
/// effect as calling [`RegionFile::sync`] on each: every file not reported has
/// its data and metadata on stable storage. On Apple systems `sync_all` is
/// `F_FULLFSYNC`, which hands the file to the drive and then flushes the
/// drive's whole write cache; doing that per file flushes the cache over and
/// over. Here each file gets a plain `fsync` (handing its data to the drive)
/// and each device then gets one `F_FULLFSYNC`, so the guarantee is the same
/// with a single cache flush. Elsewhere `sync_all` already is `fsync`.
#[cfg(target_vendor = "apple")]
pub fn sync_batch(files: &mut [&mut RegionFile]) -> Vec<(usize, AnvilError)> {
    use std::os::{fd::AsRawFd, unix::fs::MetadataExt};

    let mut failures = Vec::new();
    // 已经交给磁盘的文件：(设备号, 下标)。
    // Files handed to their drive: (device, index).
    let mut handed: Vec<(u64, usize)> = Vec::with_capacity(files.len());
    for (index, region) in files.iter_mut().enumerate() {
        let handed_over = region.pad_to_sector().and_then(|metadata| {
            loop {
                // SAFETY: 描述符来自还开着的 `File`，`fsync` 不碰内存。
                // SAFETY: the descriptor belongs to a live `File`; `fsync` touches no memory.
                if unsafe { libc::fsync(region.file.as_raw_fd()) } == 0 {
                    return Ok(metadata.dev());
                }
                let error = io::Error::last_os_error();
                if error.kind() != io::ErrorKind::Interrupted {
                    return Err(error.into());
                }
            }
        });
        match handed_over {
            Ok(device) => handed.push((device, index)),
            Err(error) => failures.push((index, error)),
        }
    }
    handed.sort_unstable();
    for group in handed.chunk_by(|a, b| a.0 == b.0) {
        let (_, last) = group[group.len() - 1];
        // 整块盘的写缓存刷一次：这一组交给磁盘的数据都落到介质上。
        // One cache flush per device puts everything handed to it on stable storage.
        match files[last].file.sync_all() {
            Ok(()) => {
                for &(_, index) in group {
                    files[index].dirty = false;
                }
            }
            Err(error) => {
                for &(_, index) in group {
                    failures.push((index, AnvilError::Io(error.to_string())));
                }
            }
        }
    }
    failures.sort_by_key(|&(index, _)| index);
    failures
}

/// 见上面苹果系统的版本；这里逐个 [`RegionFile::sync`]。
/// See the Apple version above; here every file is synced on its own.
#[cfg(not(target_vendor = "apple"))]
pub fn sync_batch(files: &mut [&mut RegionFile]) -> Vec<(usize, AnvilError)> {
    files
        .iter_mut()
        .enumerate()
        .filter_map(|(index, region)| region.sync().err().map(|error| (index, error)))
        .collect()
}

fn read_at(file: &mut File, offset: u64, out: &mut [u8]) -> Result<usize, AnvilError> {
    file.seek(SeekFrom::Start(offset))?;
    let mut total = 0;
    while total < out.len() {
        let read = file.read(&mut out[total..])?;
        if read == 0 {
            break;
        }
        total += read;
    }
    Ok(total)
}

fn write_at(file: &mut File, offset: u64, data: &[u8]) -> Result<(), AnvilError> {
    file.seek(SeekFrom::Start(offset))?;
    file.write_all(data)?;
    Ok(())
}

/// 按区域坐标打开区域文件的便捷入口，目录是 `region/`。
pub fn open_region(
    dir: impl AsRef<Path>,
    region: RegionPos,
    compression: RegionCompression,
) -> Result<RegionFile, AnvilError> {
    let dir = dir.as_ref();
    RegionFile::open(dir.join(region.file_name()), dir, compression)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            // Windows 路径里不能有 `:`：libtest 的线程名是 `模块::测试名`，直接拼进
            // 目录名会让 `create_dir_all` 报 ERROR_INVALID_NAME。
            //
            // Windows paths cannot contain `:`: the libtest thread name is
            // `module::test`, which makes `create_dir_all` fail with ERROR_INVALID_NAME.
            let thread = std::thread::current()
                .name()
                .unwrap_or("test")
                .replace(':', "_");
            let path = std::env::temp_dir().join(format!(
                "bamboo-anvil-{name}-{}-{thread}",
                std::process::id(),
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("创建临时目录");
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn region_reader_never_repairs_or_creates_files() {
        let dir = TempDir::new("reader");
        let pos = ChunkPos::new(-1, 2);
        let region = RegionPos::of(pos);
        let path = dir.0.join(region.file_name());
        assert!(RegionReader::open(&dir.0, region).is_err());
        assert!(!path.exists());
        fs::write(&path, [0, 0, 1, 1]).unwrap();
        let mut reader = RegionReader::open(&dir.0, region).unwrap();
        assert!(reader.read(pos, 1024).unwrap().is_none());
        assert_eq!(fs::read(&path).unwrap(), [0, 0, 1, 1]);
        drop(reader);
        let mut writer = RegionFile::open(&path, &dir.0, RegionCompression::Zlib).unwrap();
        writer.write(pos, Some(b"test"), 42).unwrap();
        writer.sync().unwrap();
        let mut reader = RegionReader::open(&dir.0, region).unwrap();
        assert_eq!(
            reader.read(pos, 1024).unwrap().as_deref(),
            Some(b"test".as_slice())
        );
    }

    /// 一边不停往文件后面加区块一边打开来读：表项都是好的，一个都不能当成坏的丢掉。
    /// Opened while chunks keep being added at the end: every entry is good, and none may be dropped
    /// as damaged.
    #[test]
    fn chunks_being_added_are_not_taken_for_damaged() {
        let dir = TempDir::new("adding");
        let done = std::sync::atomic::AtomicBool::new(false);
        let order = std::sync::atomic::Ordering::Relaxed;
        // 读的比核多，好让它们在最不巧的地方被打断。
        // More readers than cores, so that they get interrupted at the worst moments.
        let readers = std::thread::available_parallelism().map_or(8, |cores| cores.get() * 2);
        std::thread::scope(|scope| {
            for _ in 0..readers {
                scope.spawn(|| {
                    while !done.load(order) {
                        for x in 0..8 {
                            if let Ok(region) = RegionReader::open(&dir.0, RegionPos { x, z: 0 }) {
                                assert_eq!(region.0.repaired, 0);
                            }
                        }
                    }
                });
            }
            for x in 0..8 {
                let at = RegionPos { x, z: 0 };
                let mut region = open_region(&dir.0, at, RegionCompression::None).expect("打开");
                for index in 0..ENTRIES {
                    region.write(at.chunk(index), Some(b"x"), 1).expect("写");
                }
            }
            done.store(true, order);
        });
    }

    fn sample(seed: u64) -> Vec<u8> {
        let mut state = seed | 1;
        let mut out = Vec::new();
        for _ in 0..4096 {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            out.push((state >> 24) as u8);
        }
        out
    }

    /// 只有改过的文件才算脏：新建、写、删已有的区块会置位，落盘后清掉；原样打开的
    /// 完好文件和删不存在的区块不置位。
    /// Only modified files are dirty: creating, writing and deleting an existing
    /// chunk set it, a sync clears it; reopening an intact file or deleting a
    /// missing chunk does not.
    #[test]
    fn only_modified_region_files_need_a_sync() {
        let dir = TempDir::new("dirty");
        let place = RegionPos { x: 0, z: 0 };
        let pos = ChunkPos::new(3, 4);
        let mut region = open_region(&dir.0, place, RegionCompression::Zlib).expect("打开");
        assert!(region.is_dirty(), "新建的文件要落盘");
        region.sync().expect("落盘");
        assert!(!region.is_dirty());
        region
            .write(ChunkPos::new(5, 5), None, 1)
            .expect("删不存在的");
        assert!(!region.is_dirty(), "什么都没改");
        region.write(pos, Some(&sample(1)), 1).expect("写");
        assert!(region.is_dirty());
        region.sync().expect("落盘");
        drop(region);

        let mut region = open_region(&dir.0, place, RegionCompression::Zlib).expect("重开");
        assert!(!region.is_dirty(), "原样打开不用落盘");
        region.write(pos, None, 2).expect("删");
        assert!(region.is_dirty());
    }

    /// 一批一起落盘：全部成功、全部清掉脏标记，重开后数据都在。
    /// A batch sync succeeds for every file, clears them all and keeps the data.
    #[test]
    fn batch_sync_lands_every_file() {
        let dir = TempDir::new("batch");
        let mut regions: Vec<RegionFile> = (0..5)
            .map(|x| {
                open_region(&dir.0, RegionPos { x, z: 0 }, RegionCompression::Zlib).expect("打开")
            })
            .collect();
        for (x, region) in regions.iter_mut().enumerate() {
            region
                .write(ChunkPos::new(x as i32 * 32, 1), Some(&sample(x as u64)), 7)
                .expect("写");
        }
        // 中间一个先落过盘、没再改：它不进这一批。
        regions[2].sync().expect("落盘");
        let mut dirty: Vec<&mut RegionFile> = regions
            .iter_mut()
            .filter(|region| region.is_dirty())
            .collect();
        assert_eq!(dirty.len(), 4);
        assert!(sync_batch(&mut dirty).is_empty());
        assert!(regions.iter().all(|region| !region.is_dirty()));
        drop(regions);
        for x in 0..5 {
            let mut region =
                open_region(&dir.0, RegionPos { x, z: 0 }, RegionCompression::Zlib).expect("重开");
            let size = fs::metadata(region.path()).expect("元数据").len();
            assert_eq!(size % SECTOR_BYTES as u64, 0, "补到整扇区");
            assert_eq!(
                region
                    .read(ChunkPos::new(x * 32, 1), 1 << 20)
                    .expect("读")
                    .as_deref(),
                Some(&sample(x as u64)[..])
            );
        }
    }

    #[test]
    fn header_offsets_and_timestamps_follow_the_official_layout() {
        let dir = TempDir::new("header");
        let mut region = open_region(&dir.0, RegionPos { x: 1, z: -1 }, RegionCompression::Zlib)
            .expect("打开成功");
        assert_eq!(region.path().file_name().unwrap(), "r.1.-1.mca");
        let pos = ChunkPos::new(35, -29);
        region
            .write(pos, Some(&[1, 2, 3]), 0x1122_3344)
            .expect("写入成功");

        let mut header = [0u8; HEADER_BYTES];
        read_at(&mut region.file, 0, &mut header).expect("读头");
        let index = 3 + 3 * 32;
        let offset = i32::from_be_bytes(header[index * 4..index * 4 + 4].try_into().unwrap());
        let timestamp = i32::from_be_bytes(
            header[4096 + index * 4..4096 + index * 4 + 4]
                .try_into()
                .unwrap(),
        );
        assert_eq!(sector_number(offset), 2, "头两个扇区预留");
        assert!(sector_count(offset) >= 1);
        assert_eq!(timestamp, 0x1122_3344);
        assert_eq!(header.len(), HEADER_BYTES);
    }

    #[test]
    fn slice_inflation_preserves_limits_and_buffered_reader_results() {
        let bytes: Vec<_> = (0..160_000).map(|i| (i * 17 + i / 211) as u8).collect();
        for compression in [RegionCompression::Zlib, RegionCompression::Gzip] {
            let mut data = compression.compress(&bytes).unwrap();
            assert_eq!(compression.decompress(&data, bytes.len()).unwrap(), bytes);
            for limit in [4096, bytes.len() - 1] {
                assert!(matches!(compression.decompress(&data, limit),
                    Err(AnvilError::TooLarge(size)) if size == limit + 1));
            }
            data.extend_from_slice(&[1, 2, 3]);
            for cut in [0, 1, 2, data.len() / 2, data.len() - 5, data.len()] {
                let input = &data[..cut];
                let mut previous = Vec::new();
                let result = match compression {
                    RegionCompression::Gzip => {
                        flate2::read::GzDecoder::new(input).read_to_end(&mut previous)
                    }
                    _ => flate2::read::ZlibDecoder::new(input).read_to_end(&mut previous),
                };
                let actual = compression.decompress(input, bytes.len());
                match result {
                    Ok(_) => assert_eq!(actual.unwrap(), previous),
                    Err(e) => assert!(
                        matches!(actual, Err(AnvilError::Io(message)) if message == e.to_string())
                    ),
                }
            }
        }
    }

    #[test]
    fn every_compression_round_trips_and_lz4_is_rejected_clearly() {
        for compression in RegionCompression::ALL {
            let dir = TempDir::new(match compression {
                RegionCompression::Gzip => "gzip",
                RegionCompression::Zlib => "zlib",
                RegionCompression::None => "none",
            });
            let mut region =
                open_region(&dir.0, RegionPos { x: 0, z: 0 }, compression).expect("打开成功");
            let data = sample(7);
            region
                .write(ChunkPos::new(1, 2), Some(&data), 42)
                .expect("写入成功");
            assert_eq!(region.read(ChunkPos::new(1, 2), 1 << 20), Ok(Some(data)));
            assert_eq!(region.read(ChunkPos::new(3, 4), 1 << 20), Ok(None));
        }

        let dir = TempDir::new("lz4");
        let mut region = open_region(&dir.0, RegionPos { x: 0, z: 0 }, RegionCompression::Zlib)
            .expect("打开成功");
        region
            .write(ChunkPos::new(0, 0), Some(&[1]), 0)
            .expect("写入成功");
        let mut payload = [0u8; 16];
        payload[..4].copy_from_slice(&2i32.to_be_bytes());
        payload[4] = 4;
        payload[5] = 0xaa;
        // 官方的 `getChunkDataInputStream` 先读 5 字节头再看压缩 ID。
        let offset = region.offsets[0];
        write_at(
            &mut region.file,
            sector_number(offset) as u64 * SECTOR_BYTES as u64,
            &payload,
        )
        .expect("改压缩 ID");
        assert!(matches!(
            region.read(ChunkPos::new(0, 0), 1 << 20),
            Err(AnvilError::Lz4Unsupported)
        ));
        assert!(
            RegionCompression::from_id(4)
                .unwrap_err()
                .to_string()
                .contains("LZ4")
        );
    }

    #[test]
    fn resizing_and_deleting_reuses_free_sectors_without_overlap() {
        let dir = TempDir::new("reuse");
        let mut region = open_region(&dir.0, RegionPos { x: 0, z: 0 }, RegionCompression::None)
            .expect("打开成功");
        let a = ChunkPos::new(0, 0);
        let b = ChunkPos::new(1, 0);
        let large = sample(1);
        let mut bigger = large.clone();
        bigger.extend(sample(2));
        region.write(a, Some(&large), 1).expect("写 A");
        let first_a = sector_number(region.offsets[0]);
        region.write(b, Some(&sample(3)), 2).expect("写 B");
        let first_b = sector_number(region.offsets[1]);
        assert_ne!(first_a, first_b, "两个区块不重叠");

        // 改大：分配新的位置，旧扇区随后释放；B 还在原位，读出来不变。
        region.write(a, Some(&bigger), 3).expect("改大 A");
        assert_eq!(region.read(b, 1 << 20), Ok(Some(sample(3))));
        assert_eq!(region.read(a, 1 << 20), Ok(Some(bigger)));

        // 改小、删除：释放的扇区可以给下一个区块用。
        region.write(a, Some(&[9, 8, 7]), 4).expect("改小 A");
        assert_eq!(region.read(a, 1 << 20), Ok(Some(vec![9, 8, 7])));
        region.write(a, None, 5).expect("删除 A");
        assert_eq!(region.read(a, 1 << 20), Ok(None));
        assert!(!region.has_chunk(a));
        let reused = sector_number({
            region.write(b, Some(&[1, 2]), 6).expect("再写 B");
            region.offsets[1]
        });
        assert!(reused >= 2, "分配到的扇区在头之后");
        assert_eq!(region.read(b, 1 << 20), Ok(Some(vec![1, 2])));
    }

    #[test]
    fn missing_external_chunk_is_absent_without_a_backup_or_header_change() {
        let dir = TempDir::new("missing-external");
        let mut region =
            open_region(&dir.0, RegionPos { x: 0, z: 0 }, RegionCompression::None).unwrap();
        let pos = ChunkPos::new(5, 6);
        region.write(pos, Some(&vec![1; 1 << 20]), 7).unwrap();
        let raw = fs::read(region.path()).unwrap();
        fs::remove_file(region.external_path(pos)).unwrap();
        assert_eq!(region.read(pos, 1 << 24), Err(AnvilError::MissingExternal));
        assert_eq!(fs::read(region.path()).unwrap(), raw);
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
    }

    #[test]
    fn an_oversized_chunk_goes_to_an_mcc_file() {
        let dir = TempDir::new("external");
        let mut region = open_region(&dir.0, RegionPos { x: 0, z: 0 }, RegionCompression::None)
            .expect("打开成功");
        let pos = ChunkPos::new(5, 6);
        // 不压缩时 1 MiB 以上才会走外置文件。
        let mut data = Vec::new();
        for _ in 0..300 {
            data.extend(sample(data.len() as u64));
        }
        assert!(data.len() > EXTERNAL_SECTORS * SECTOR_BYTES);
        region.write(pos, Some(&data), 7).expect("写大区块");
        let external = dir.0.join("c.5.6.mcc");
        assert!(external.exists(), ".mcc 文件存在");
        assert_eq!(sector_count(region.offsets[5 + 6 * 32]), 1, "只留 5 字节桩");
        assert_eq!(fs::read(&external).unwrap(), data);
        assert_eq!(region.read(pos, 1 << 24), Ok(Some(data.clone())));
        let mut legacy = vec![0, 0, 0, 1, RegionCompression::None.id() | EXTERNAL_FLAG];
        legacy.extend_from_slice(&data);
        fs::write(&external, legacy).unwrap();
        assert_eq!(region.read(pos, 1 << 24), Ok(Some(data)));
        region.write(pos, None, 8).expect("删除");
        assert!(!external.exists(), "删除时 .mcc 也删掉");
    }

    /// 官方 `RegionFile.write`：`sizeToSectors(记录长度) >= 256` 就外置。记录正好
    /// 占 256 个扇区时 offset 的低 8 位放不下扇区数，必须走 `.mcc`，不能报错丢掉。
    ///
    /// Official `RegionFile.write` goes external when `sizeToSectors(record) >= 256`.
    /// A record that needs exactly 256 sectors cannot fit the 8-bit sector count,
    /// so it must use the `.mcc` file instead of failing the save.
    #[test]
    fn a_record_needing_exactly_256_sectors_goes_external() {
        let dir = TempDir::new("external-boundary");
        let region_pos = RegionPos { x: 0, z: 0 };
        let mut region = open_region(&dir.0, region_pos, RegionCompression::None).unwrap();
        // 不压缩时记录长度 = 数据长度 + 5。覆盖 255 个扇区之后的整个第 256 个扇区。
        // Without compression the record is the data plus 5 bytes; cover the whole
        // 256th sector, both ends included.
        let cases = [
            (
                ChunkPos::new(1, 1),
                255 * SECTOR_BYTES - CHUNK_HEADER,
                false,
            ),
            (
                ChunkPos::new(2, 1),
                255 * SECTOR_BYTES - CHUNK_HEADER + 1,
                true,
            ),
            (ChunkPos::new(3, 1), 256 * SECTOR_BYTES - CHUNK_HEADER, true),
            (
                ChunkPos::new(4, 1),
                256 * SECTOR_BYTES - CHUNK_HEADER + 1,
                true,
            ),
        ];
        for (pos, len, external) in cases {
            let data: Vec<u8> = (0..len).map(|index| (index % 251) as u8).collect();
            region
                .write(pos, Some(&data), 9)
                .unwrap_or_else(|error| panic!("{len} byte chunk must be saved: {error}"));
            let file = dir.0.join(format!("c.{}.{}.mcc", pos.x, pos.z));
            assert_eq!(file.exists(), external, "{len} bytes");
            let count = sector_count(region.offsets[offset_index(pos).unwrap()]);
            assert_eq!(count, if external { 1 } else { 255 }, "{len} bytes");
            assert_eq!(region.read(pos, 2 << 20), Ok(Some(data)), "{len} bytes");
        }
    }

    /// 外置文件的提交动作在头写完之后才跑：旧 `.mcc` 在头写坏时还在。
    #[test]
    fn external_files_keep_the_old_version_until_the_header_is_written() {
        let dir = TempDir::new("external-staging");
        let pos = ChunkPos::new(2, 3);
        let mut big = Vec::new();
        for _ in 0..300 {
            big.extend(sample(big.len() as u64));
        }
        let mut region = open_region(&dir.0, RegionPos { x: 0, z: 0 }, RegionCompression::None)
            .expect("打开成功");
        region.write(pos, Some(&big), 1).expect("第一次写");
        let external = dir.0.join("c.2.3.mcc");
        let first = fs::read(&external).expect("读到 .mcc");
        let mut second = big.clone();
        second.extend_from_slice(&[0xab; 64]);
        region.write(pos, Some(&second), 2).expect("第二次写");
        let written = fs::read(&external).expect("读到 .mcc");
        assert_ne!(first, written, "内容确实更新了");
        assert_eq!(region.read(pos, 1 << 24), Ok(Some(second)));
        // 暂存文件提交后不该留下。
        let leftovers: Vec<_> = fs::read_dir(&dir.0)
            .expect("读目录")
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().starts_with('.'))
            .collect();
        assert!(leftovers.is_empty(), "暂存文件没有清理");
    }

    #[test]
    fn failed_external_commit_preserves_the_previous_inline_chunk() {
        let dir = TempDir::new("external-commit-failure");
        let region_pos = RegionPos { x: 0, z: 0 };
        let mut region = open_region(&dir.0, region_pos, RegionCompression::None).unwrap();
        let pos = ChunkPos::new(2, 3);
        let neighbor = ChunkPos::new(3, 3);
        region.write(pos, Some(b"previous"), 11).unwrap();
        region.write(neighbor, Some(b"neighbor"), 12).unwrap();
        let index = offset_index(pos).unwrap();
        let previous_offset = region.offsets[index];
        let blocker = dir.0.join("c.2.3.mcc");
        fs::create_dir(&blocker).unwrap();
        let large = vec![0x6c; 1 << 20];

        assert!(matches!(
            region.write(pos, Some(&large), 13),
            Err(AnvilError::Io(_))
        ));
        assert_eq!(
            region.read(pos, 2 << 20).unwrap().as_deref(),
            Some(&b"previous"[..])
        );
        region.sync().unwrap();
        drop(region);

        let mut reopened = open_region(&dir.0, region_pos, RegionCompression::None).unwrap();
        assert_eq!(reopened.offsets[index], previous_offset);
        assert_eq!(reopened.timestamps[index], 11);
        assert_eq!(
            reopened.read(pos, 2 << 20).unwrap().as_deref(),
            Some(&b"previous"[..])
        );
        assert_eq!(
            reopened.read(neighbor, 2 << 20).unwrap().as_deref(),
            Some(&b"neighbor"[..])
        );
        assert!(!fs::read_dir(&dir.0).unwrap().any(|entry| {
            entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .ends_with(".tmp")
        }));
        fs::remove_dir(&blocker).unwrap();
        reopened.write(pos, Some(&large), 14).unwrap();
        assert_eq!(reopened.read(pos, 2 << 20), Ok(Some(large)));
    }

    #[test]
    fn bad_header_entries_are_cleared_but_other_chunks_survive() {
        let dir = TempDir::new("bad-header");
        let mut region = open_region(&dir.0, RegionPos { x: 0, z: 0 }, RegionCompression::None)
            .expect("打开成功");
        let good = ChunkPos::new(0, 0);
        let data = sample(4);
        region.write(good, Some(&data), 1).expect("写正常区块");
        let good_offset = region.offsets[0];
        // 三个坏表项：扇区落在头上、扇区数为 0、扇区超出文件大小。
        let bad = [
            pack_offset(1, 1),
            pack_offset(sector_number(good_offset) as u32, 0),
            pack_offset(100_000, 1),
        ];
        for (index, &offset) in bad.iter().enumerate() {
            region.offsets[index + 1] = offset;
        }
        region.write_header().expect("写头");
        drop(region);

        let mut reopened = open_region(&dir.0, RegionPos { x: 0, z: 0 }, RegionCompression::None)
            .expect("重新打开");
        assert_eq!(reopened.repaired, 3);
        assert_eq!(reopened.offsets[0], good_offset);
        for index in 1..=3 {
            assert_eq!(reopened.offsets[index], 0);
        }
        assert_eq!(reopened.read(good, 1 << 20), Ok(Some(data)));
        // 盘上的头等到下一次写才换。 / The header on disk waits for the next write.
        let bad_on_disk = |path: &Path| fs::read(path).unwrap()[4..16].iter().any(|&b| b != 0);
        let path = dir.0.join("r.0.0.mca");
        assert!(reopened.damaged() && bad_on_disk(&path));
        reopened.write(good, Some(&sample(5)), 2).expect("再写一次");
        assert!(!bad_on_disk(&path));
    }

    /// 表项还在、扇区全是 0（断电没落盘）要报错，不能当成从没生成过。
    /// An entry whose sectors are all zeros (lost to a power cut) is an error, not a chunk that
    /// was never generated.
    #[test]
    fn an_allocated_but_blank_chunk_is_an_error() {
        let dir = TempDir::new("blank");
        let pos = ChunkPos::new(0, 0);
        let mut region = open_region(&dir.0, RegionPos::of(pos), RegionCompression::None).unwrap();
        assert!(!region.damaged(), "a new file is fine");
        region.write(pos, Some(&sample(4)), 1).unwrap();
        let start = sector_number(region.offsets[0]) as u64 * SECTOR_BYTES as u64;
        write_at(&mut region.file, start, &[0; SECTOR_BYTES]).unwrap();
        assert_eq!(region.read(pos, 1 << 20), Err(AnvilError::Blank));
        assert_eq!(region.read(ChunkPos::new(1, 0), 1 << 20), Ok(None));
    }

    #[test]
    fn truncated_files_and_fuzzed_payloads_never_panic() {
        let dir = TempDir::new("fuzz");
        let mut seed = 0xabcd_ef01_2345_6789u64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for case in 0..80 {
            let path = dir.0.join("r.0.0.mca");
            let mut bytes = vec![0u8; HEADER_BYTES];
            let length = (next() as usize) % (HEADER_BYTES + 64);
            bytes.truncate(length);
            for byte in &mut bytes {
                *byte = (next() >> 32) as u8;
            }
            // 大部分随机字节会被当成坏表项清掉；这里只要求不 panic、不超时。
            fs::write(&path, &bytes).expect("写文件");
            let mut region =
                RegionFile::open(&path, &dir.0, RegionCompression::Zlib).expect("打开截断文件");
            for _ in 0..4 {
                let _ = region.read(
                    ChunkPos::new((next() % 32) as i32, (next() % 32) as i32),
                    1 << 16,
                );
            }
            let _ = case;
        }
    }
}
