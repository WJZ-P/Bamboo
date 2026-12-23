//! 画好的一个区域，一个文件：三张图、下次只重画变过的区块要用的地表，和它们是照什么画的。
//!
//! 每一部分各有校验，坏了、版本不对、属于别的世界的都当没有，重画一遍就好。
//!
//! One drawn region per file: the three pictures, the surface that lets the next drawing touch
//! only what changed, and what they were drawn from.
//!
//! Every part carries a checksum. A damaged file, one of another version or of another world
//! counts as missing and is simply drawn again.

use std::{
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom, Write},
    path::Path,
};

use mc_bamboo_data::version::DATA_VERSION;
use mc_bamboo_storage::anvil::{ENTRIES, Stamp};
use sha2::{Digest, Sha256};

/// 画法变了就加一，旧的全部重画。 / Raise when drawing changes, so that everything is redrawn.
const FORMAT: u32 = 1;
const MAGIC: [u8; 8] = *b"BambooMp";
const FIELDS: usize = 7;
const HEADER: usize = 16 + FIELDS * 8 + PARTS * 12 + 8;
const PARTS: usize = 6;
/// 哪一部分都不会有这么大。 / No part ever gets this large.
const MAX_PART: u32 = 8 << 20;

/// 文件里的各部分。三张图的下标就是级别。 / The parts of a file. A picture's index is its level.
#[derive(Debug, Clone, Copy)]
pub enum Part {
    Picture(usize),
    /// 最南边一排的高度。 / The heights of the southernmost row.
    South,
    /// 每个区块是照哪一次写入画的。 / Which write of each chunk was drawn.
    Stamps,
    Plane,
}

impl Part {
    const fn index(self) -> usize {
        match self {
            Self::Picture(level) => level,
            Self::South => 3,
            Self::Stamps => 4,
            Self::Plane => 5,
        }
    }
}

/// 照什么画的，画出来是什么。 / What it was drawn from and what came out.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Head {
    pub world: u64,
    /// 图的内容的散列，内容变了就变；0 是一个区块都没有。
    /// A hash of the pictures, changing with them; 0 without a single chunk.
    pub version: u64,
    /// 画的时候区域文件的长度和修改时间。 / Length and time of the region file when drawn.
    pub from: FileState,
    /// 有刚写的区块没读，过一会儿要再看。 / Fresh chunks were left out; look again in a while.
    pub again: bool,
    /// 最南边一排的散列，和算明暗时用的北边那一排的散列。
    /// The hashes of its southernmost row, and of the northern neighbour's row it was shaded by.
    pub south: u64,
    pub north: u64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FileState {
    pub len: u64,
    /// 从 1970 年起的纳秒数。 / Nanoseconds since 1970.
    pub modified: u64,
}

pub fn hash(bytes: &[u8]) -> u64 {
    let digest = Sha256::digest(bytes);
    u64::from_le_bytes(digest[..8].try_into().expect("八个字节"))
}

pub struct CacheFile {
    file: File,
    pub head: Head,
    parts: [(u32, u64); PARTS],
}

impl CacheFile {
    pub fn open(path: &Path, world: u64) -> Option<Self> {
        let mut file = File::open(path).ok()?;
        let mut bytes = [0; HEADER];
        file.read_exact(&mut bytes).ok()?;
        let (content, sum) = bytes.split_at(HEADER - 8);
        if sum != hash(content).to_le_bytes() || content[..16] != preamble() {
            return None;
        }
        let (fields, parts) = content[16..].split_at(FIELDS * 8);
        let mut fields = fields.as_chunks().0.iter().map(|&b| u64::from_le_bytes(b));
        let mut next = || fields.next().expect("七个字段");
        let head = Head {
            world: next(),
            version: next(),
            from: FileState {
                len: next(),
                modified: next(),
            },
            again: next() != 0,
            south: next(),
            north: next(),
        };
        let mut read = [(0, 0); PARTS];
        for (part, bytes) in read.iter_mut().zip(parts.as_chunks::<12>().0) {
            let (len, sum) = bytes.split_at(4);
            *part = (
                u32::from_le_bytes(len.try_into().expect("四个字节")),
                u64::from_le_bytes(sum.try_into().expect("八个字节")),
            );
        }
        (head.world == world).then_some(Self {
            file,
            head,
            parts: read,
        })
    }

    pub fn read(&mut self, part: Part) -> Option<Vec<u8>> {
        let index = part.index();
        let (len, sum) = self.parts[index];
        if len > MAX_PART {
            return None;
        }
        let before: u64 = self.parts[..index]
            .iter()
            .map(|part| u64::from(part.0))
            .sum();
        self.file
            .seek(SeekFrom::Start(HEADER as u64 + before))
            .ok()?;
        let mut bytes = vec![0; len as usize];
        self.file.read_exact(&mut bytes).ok()?;
        (hash(&bytes) == sum).then_some(bytes)
    }
}

fn preamble() -> [u8; 16] {
    let mut bytes = [0; 16];
    bytes[..8].copy_from_slice(&MAGIC);
    bytes[8..12].copy_from_slice(&FORMAT.to_le_bytes());
    bytes[12..].copy_from_slice(&DATA_VERSION.to_le_bytes());
    bytes
}

/// 换上新画的，返回文件多大。写到一半断了，旧的还在。 / Swap in a new drawing and return its size.
pub fn write(path: &Path, head: &Head, parts: [&[u8]; PARTS]) -> io::Result<u64> {
    let mut bytes = preamble().to_vec();
    for field in [
        head.world,
        head.version,
        head.from.len,
        head.from.modified,
        u64::from(head.again),
        head.south,
        head.north,
    ] {
        bytes.extend_from_slice(&field.to_le_bytes());
    }
    for part in parts {
        bytes.extend_from_slice(&(part.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&hash(part).to_le_bytes());
    }
    let sum = hash(&bytes);
    bytes.extend_from_slice(&sum.to_le_bytes());
    for part in parts {
        bytes.extend_from_slice(part);
    }
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    let half = path.with_extension("part");
    let written = File::create(&half)
        .and_then(|mut file| file.write_all(&bytes))
        .and_then(|()| fs::rename(&half, path));
    if let Err(error) = written {
        let _ = fs::remove_file(&half);
        return Err(error);
    }
    Ok(bytes.len() as u64)
}

pub fn stamps_to_bytes(stamps: &[Option<Stamp>; ENTRIES]) -> Vec<u8> {
    stamps
        .iter()
        .flat_map(|stamp| stamp.map_or([0, 0], |stamp| [stamp.offset, stamp.written]))
        .flat_map(i32::to_le_bytes)
        .collect()
}

pub fn stamps_from_bytes(bytes: &[u8]) -> Option<[Option<Stamp>; ENTRIES]> {
    let (numbers, _) = bytes.as_chunks();
    let (pairs, _) = numbers.as_chunks::<2>();
    let stamps: Vec<_> = pairs
        .iter()
        .map(|pair| pair.map(i32::from_le_bytes))
        .map(|[offset, written]| (offset != 0).then_some(Stamp { offset, written }))
        .collect();
    stamps.try_into().ok()
}
