//! 一个区域 512×512 列的地表，和把它变成图的明暗、比例、PNG。
//! The surface of the 512×512 columns of a region, and the shading, scaling and PNG that make a
//! picture of it.

use std::io::{self, Read, Write};

use flate2::{Compression, Crc, read::ZlibDecoder, write::ZlibEncoder};
use mc_bamboo_storage::surface::{COLUMNS, Surface};

/// 一个区域一边多少格。 / Blocks along the side of a region.
pub const SIDE: usize = 512;
/// 每一级一个像素边长几格。 / Blocks along the side of a pixel, at each level.
pub const STEPS: [usize; 3] = [1, 4, 16];
/// 一个区域一边多少区块。 / Chunks along the side of a region.
const CHUNKS: usize = 32;
/// 还没生成的列。官方的颜色编号不到 64。 / An ungenerated column; vanilla ids stay below 64.
const UNSEEN: u8 = u8::MAX;
const UNSEEN_SUM: i32 = i32::MIN;
const WATER: u8 = 12;

/// 三样都按 `z * 512 + x` 排。 / All three are laid out as `z * 512 + x`.
pub struct Plane {
    color: Vec<u8>,
    height: Vec<i16>,
    depth: Vec<u16>,
}

impl Plane {
    pub fn empty() -> Self {
        Self::rows(SIDE)
    }

    fn rows(rows: usize) -> Self {
        Self {
            color: vec![UNSEEN; SIDE * rows],
            height: vec![0; SIDE * rows],
            depth: vec![0; SIDE * rows],
        }
    }

    pub fn is_empty(&self) -> bool {
        self.color.iter().all(|&color| color == UNSEEN)
    }

    /// 放进第 `index` 个区块（`z * 32 + x`），没有就擦掉。
    /// Put in chunk number `index`, `z * 32 + x`, or wipe it without one.
    pub fn put(&mut self, index: usize, surface: Option<&Surface>) {
        let corner = index / CHUNKS * 16 * SIDE + index % CHUNKS * 16;
        for row in 0..16 {
            let to = corner + row * SIDE;
            let to = to..to + 16;
            let from = row * 16..row * 16 + 16;
            match surface {
                Some(surface) => {
                    self.color[to.clone()].copy_from_slice(&surface.color[from.clone()]);
                    self.height[to.clone()].copy_from_slice(&surface.height[from.clone()]);
                    self.depth[to].copy_from_slice(&surface.depth[from]);
                }
                None => self.color[to].fill(UNSEEN),
            }
        }
    }

    /// 最南边一排区块，给南边那个区域算明暗用。
    /// The southernmost row of chunks, which the region to the south needs for its shading.
    pub fn south(&self) -> Edge {
        let start = self.color.len() - 16 * SIDE;
        let (color, height) = (&self.color[start..], &self.height[start..]);
        let mut sums = Vec::new();
        for step in STEPS {
            for x in (0..SIDE).step_by(step) {
                if color[(16 - step) * SIDE + x] == UNSEEN {
                    sums.push(UNSEEN_SUM);
                    continue;
                }
                let rows = 16 - step..16;
                sums.push(
                    rows.flat_map(|z| &height[z * SIDE + x..z * SIDE + x + step])
                        .map(|&y| i32::from(y))
                        .sum(),
                );
            }
        }
        Edge(sums)
    }

    pub fn pack(&self) -> io::Result<Vec<u8>> {
        let mut bytes = Vec::with_capacity(self.color.len() * 5);
        bytes.extend_from_slice(&self.color);
        // 高低字节分开放，压得小得多。 / High and low bytes apart compress far better.
        bytes.extend(self.height.iter().map(|y| y.to_le_bytes()[0]));
        bytes.extend(self.height.iter().map(|y| y.to_le_bytes()[1]));
        bytes.extend(self.depth.iter().map(|y| y.to_le_bytes()[0]));
        bytes.extend(self.depth.iter().map(|y| y.to_le_bytes()[1]));
        deflate(&bytes, Compression::new(3))
    }

    pub fn unpack(packed: &[u8]) -> Option<Self> {
        const CELLS: usize = SIDE * SIDE;
        let mut bytes = Vec::with_capacity(CELLS * 5);
        let limit = CELLS as u64 * 5 + 1;
        ZlibDecoder::new(packed)
            .take(limit)
            .read_to_end(&mut bytes)
            .ok()?;
        if bytes.len() != CELLS * 5 {
            return None;
        }
        let pairs = |at: usize| {
            let low = &bytes[at * CELLS..(at + 1) * CELLS];
            let high = &bytes[(at + 1) * CELLS..(at + 2) * CELLS];
            low.iter().zip(high).map(|(&low, &high)| [low, high])
        };
        Some(Self {
            height: pairs(1).map(i16::from_le_bytes).collect(),
            depth: pairs(3).map(u16::from_le_bytes).collect(),
            color: {
                bytes.truncate(CELLS);
                bytes
            },
        })
    }

    /// 照官方 `MapItem.update` 上色，一字节一个像素，就是地图物品里存的那种；0 到 3 是没有颜色。
    /// `north` 是北边那个区域的最后一排，不知道的地方当成一样高。
    ///
    /// Shade like vanilla `MapItem.update`, one byte a pixel as the map item stores them; 0 to 3
    /// have no colour. `north` is the last row of the region to the north; where it is unknown the
    /// ground is taken to go on level.
    pub fn shade(&self, level: usize, north: Option<&Edge>) -> Vec<u8> {
        let step = STEPS[level];
        let side = SIDE / step;
        let area = (step * step) as f64;
        let mut before = match north {
            Some(edge) => edge.level(level).to_vec(),
            None => vec![UNSEEN_SUM; side],
        };
        let mut pixels = vec![0; side * side];
        for (at, pixel) in pixels.iter_mut().enumerate() {
            let (x, z) = (at % side, at / side);
            let corner = (z * SIDE + x) * step;
            if self.color[corner] == UNSEEN {
                before[x] = UNSEEN_SUM;
                continue;
            }
            let (color, height, depth) = self.block(corner, step);
            let checker = ((x + z) & 1) as f64;
            let (light, dark) = if color == WATER {
                let murk = f64::from(depth / area as u32) * 0.1 + checker * 0.2;
                (murk < 0.5, murk > 0.9)
            } else {
                let north = match before[x] {
                    UNSEEN_SUM => height,
                    north => north,
                };
                let rise = f64::from(height) / area - f64::from(north) / area;
                let slope = rise * 4.0 / (step as f64 + 4.0) + (checker - 0.5) * 0.4;
                (slope > 0.6, slope < -0.6)
            };
            before[x] = height;
            *pixel = (color << 2) | if light { 2 } else { u8::from(!dark) };
        }
        pixels
    }

    /// 一个像素里最多的颜色（一样多时先碰到的算），高度和水深各自的总和。
    /// The most common colour of a pixel, the first met of equals, and the sums of height and depth.
    fn block(&self, corner: usize, step: usize) -> (u8, i32, u32) {
        if step == 1 {
            let depth = u32::from(self.depth[corner]);
            return (self.color[corner], self.height[corner].into(), depth);
        }
        let mut counts = [0u16; 64];
        let (mut met, mut kinds) = ([0u8; 64], 0);
        let (mut height, mut depth) = (0, 0);
        for x in 0..step {
            for z in 0..step {
                let at = corner + z * SIDE + x;
                height += i32::from(self.height[at]);
                depth += u32::from(self.depth[at]);
                let color = self.color[at] & 63;
                let count = &mut counts[usize::from(color)];
                if *count == 0 {
                    met[kinds] = color;
                    kinds += 1;
                }
                *count += 1;
            }
        }
        let mut best = met[0];
        for &color in &met[..kinds] {
            if counts[usize::from(color)] > counts[usize::from(best)] {
                best = color;
            }
        }
        (best, height, depth)
    }
}

/// 一个区域最南边一排像素的高度，每级比例各一排，是像素里各列之和。
/// The heights of the southernmost row of pixels of a region at each level, as sums over the
/// columns of a pixel.
#[derive(Debug, PartialEq, Eq)]
pub struct Edge(Vec<i32>);

const EDGE_LEN: usize = SIDE + SIDE / 4 + SIDE / 16;

impl Edge {
    /// 只有最南边一排区块时直接算，和画完整个区域再取是一样的。
    /// From only the southernmost chunks, the same as after drawing the whole region.
    pub fn of(chunks: impl Iterator<Item = Option<Surface>>) -> Self {
        let mut strip = Plane::rows(16);
        for (index, surface) in chunks.take(CHUNKS).enumerate() {
            strip.put(index, surface.as_ref());
        }
        strip.south()
    }

    fn level(&self, level: usize) -> &[i32] {
        let start = STEPS[..level].iter().map(|step| SIDE / step).sum();
        &self.0[start..start + SIDE / STEPS[level]]
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        self.0.iter().flat_map(|sum| sum.to_le_bytes()).collect()
    }

    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let (sums, rest) = bytes.as_chunks();
        let whole = sums.len() == EDGE_LEN && rest.is_empty();
        whole.then(|| Self(sums.iter().map(|&sum| i32::from_le_bytes(sum)).collect()))
    }
}

/// 官方 `MapColor` 各个编号的颜色。 / The colour of every vanilla `MapColor` id.
const COLORS: [u32; 62] = [
    0x000000, 0x7fb238, 0xf7e9a3, 0xc7c7c7, 0xff0000, 0xa0a0ff, 0xa7a7a7, 0x007c00, 0xffffff,
    0xa4a8b8, 0x976d4d, 0x707070, 0x4040ff, 0x8f7748, 0xfffcf5, 0xd87f33, 0xb24cd8, 0x6699d8,
    0xe5e533, 0x7fcc19, 0xf27fa5, 0x4c4c4c, 0x999999, 0x4c7f99, 0x7f3fb2, 0x334cb2, 0x664c33,
    0x667f33, 0x993333, 0x191919, 0xfaee4d, 0x5cdbd5, 0x4a80ff, 0x00d93a, 0x815631, 0x700200,
    0xd1b1a1, 0x9f5224, 0x95576c, 0x706c8a, 0xba8524, 0x677535, 0xa04d4e, 0x392923, 0x876b62,
    0x575c5c, 0x7a4958, 0x4c3e5c, 0x4c3223, 0x4c522a, 0x8e3c2e, 0x251610, 0xbd3031, 0x943f61,
    0x5c191d, 0x167e86, 0x3a8e8c, 0x562c3e, 0x14b485, 0x646464, 0xd8af93, 0x7fa796,
];
/// 官方 `MapColor.Brightness` 四档各乘多少，除以 255。
/// The factors of the four vanilla `MapColor.Brightness` steps, over 255.
const BRIGHTNESS: [u32; 4] = [180, 220, 255, 135];

/// 正方形的调色板 PNG，像素值就是调色板下标，0 到 3 透明。
/// A square palette PNG. Pixels are palette indices, of which 0 to 3 are transparent.
pub fn png(pixels: &[u8], side: usize) -> io::Result<Vec<u8>> {
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut header = [0; 13];
    header[..4].copy_from_slice(&(side as u32).to_be_bytes());
    header[4..8].copy_from_slice(&(side as u32).to_be_bytes());
    // 每像素 8 位，调色板。 / 8 bits a pixel, indexed.
    header[8..10].copy_from_slice(&[8, 3]);
    chunk(&mut out, b"IHDR", &header);
    let palette: Vec<u8> = COLORS
        .iter()
        .flat_map(|color| BRIGHTNESS.map(|light| (color, light)))
        .flat_map(|(color, light)| {
            [16, 8, 0].map(|shift| ((color >> shift & 255) * light / 255) as u8)
        })
        .collect();
    chunk(&mut out, b"PLTE", &palette);
    chunk(&mut out, b"tRNS", &[0; 4]);
    let mut rows = Vec::with_capacity((side + 1) * side);
    for row in pixels.chunks_exact(side) {
        // 不预测：调色板下标相减没有意义。 / No filter: differences of palette indices mean nothing.
        rows.push(0);
        rows.extend_from_slice(row);
    }
    chunk(&mut out, b"IDAT", &deflate(&rows, Compression::new(6))?);
    chunk(&mut out, b"IEND", &[]);
    Ok(out)
}

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let start = out.len();
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut crc = Crc::new();
    crc.update(&out[start..]);
    out.extend_from_slice(&crc.sum().to_be_bytes());
}

fn deflate(bytes: &[u8], level: Compression) -> io::Result<Vec<u8>> {
    let mut encoder = ZlibEncoder::new(Vec::new(), level);
    encoder.write_all(bytes)?;
    encoder.finish()
}

const _: () = assert!(COLUMNS == 16 * 16);
