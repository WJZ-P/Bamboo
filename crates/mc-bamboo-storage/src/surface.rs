//! 从存档里的区块字节直接看出地表：每一列最上面的颜色、多高、水多深，给世界俯视图用。
//!
//! 取色和游戏里的「地图」物品一样（官方 `MapItem.update`），明暗等拼图时再算。整块解码要读光照、
//! 群系、方块实体，这里全跳过，方块段也从上往下用到哪读到哪。
//!
//! The surface straight from the saved bytes of a chunk: the topmost colour of every column, its
//! height and the depth of its water, for the view of the world from above.
//!
//! Colours follow the map item (vanilla `MapItem.update`); shading is left to whoever puts the
//! columns together. A full decode reads light, biomes and block entities. All of that is skipped
//! here, and sections are only read from the top down to where they are needed.

use std::collections::HashMap;

use mc_bamboo_core::ChunkPos;
use mc_bamboo_data::{blocks, facts, state_facts, state_fluid, state_map_color, version};
use mc_bamboo_nbt::{Accounter, Reader, Tag};
use mc_bamboo_protocol::block_state_nbt;
use mc_bamboo_world::{
    palette::{disk_bits, disk_data_len},
    ticket::ChunkStatus,
};

/// 一个区块的 256 列，下标是 `z * 16 + x`。 / The 256 columns of a chunk, at `z * 16 + x`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Surface {
    /// 官方 `MapColor` 的编号。 / The id of the vanilla `MapColor`.
    pub color: [u8; COLUMNS],
    /// 取色的那一格的高度。 / The height of the block that gave the colour.
    pub height: [i16; COLUMNS],
    /// 从那一格往下连着几格是液体。 / How many blocks of fluid from there down.
    pub depth: [u16; COLUMNS],
}

pub const COLUMNS: usize = 256;

/// 头顶有没有一层基岩，有的话地面要到它下面去找。
/// Whether bedrock covers the world, so that the ground is to be found below it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Roof {
    None,
    /// 从这个高度往下找，更高的不看。 / Look from this height down and ignore what is above.
    Below(i32),
    /// 不知道：整个区块最上面都是基岩就算有。
    /// Unknown: there is one if every column of the chunk is topped by bedrock.
    Guess,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("chunk is damaged or not the expected one: {0}")]
pub struct SurfaceError(&'static str);

type Result<T> = std::result::Result<T, SurfaceError>;

const CUT_SHORT: SurfaceError = SurfaceError("the data ends early");
/// 官方 NBT 的层数上限。 / The nesting limit of vanilla NBT.
const MAX_DEPTH: u32 = 512;
/// 记住这么多种调色板项就清一次；正常的世界用不到这么多。
/// Forget the palette entries at this many; real worlds stay far below.
const MAX_ENTRIES: usize = 1 << 15;

const BYTE: u8 = 1;
const INT: u8 = 3;
const STRING: u8 = 8;
const LIST: u8 = 9;
const COMPOUND: u8 = 10;
const LONGS: u8 = 12;

/// 取色要用到的一种方块的全部。 / All that matters about one block state.
#[derive(Debug, Clone, Copy)]
struct Cell {
    color: u8,
    /// 作为水面时的颜色，官方 `getCorrectStateForFluidBlock`。
    /// Its colour as the surface of a fluid, vanilla `getCorrectStateForFluidBlock`.
    wet_color: u8,
    fluid: bool,
    air: bool,
    bedrock: bool,
}

impl Cell {
    fn of(state: u32) -> Self {
        let facts = state_facts(state);
        let fluid = state_fluid(state);
        // 位的下标是 `Direction` 的编号，1 是上。 / The bit index is the direction id; up is 1.
        let sturdy_top = facts & (1 << (facts::STURDY_FULL + 1)) != 0;
        let color = state_map_color(state);
        Self {
            color,
            wet_color: if fluid.fluid != 0 && !sturdy_top {
                state_map_color(fluid.legacy_block)
            } else {
                color
            },
            fluid: fluid.fluid != 0,
            air: facts & facts::AIR != 0,
            bedrock: state == blocks::BEDROCK,
        }
    }
}

/// 读地表。同一种方块的调色板项只认一次，读很多区块时留着用同一个。
/// Reads surfaces. Each palette entry is only resolved once, so keep one for many chunks.
#[derive(Default)]
pub struct SurfaceReader {
    known: HashMap<Box<[u8]>, Cell>,
}

impl SurfaceReader {
    /// 未压缩的区块字节里的地表；还没生成完的区块返回 `None`。坐标对不上算坏的：区域文件正被写时，
    /// 旧表头指着的地方可能已经是别的区块了。
    ///
    /// The surface in the uncompressed bytes of a chunk, or `None` while it is not fully
    /// generated. Another position than asked for is an error: with the region file being written,
    /// what a stale header points at may already be some other chunk.
    pub fn read(&mut self, bytes: &[u8], pos: ChunkPos, roof: Roof) -> Result<Option<Surface>> {
        let Some((min_y, mut sections)) = parse(bytes, pos)? else {
            return Ok(None);
        };
        if self.known.len() > MAX_ENTRIES {
            self.known.clear();
        }
        let mut world = Columns {
            min_y,
            sections: &mut sections,
            known: &mut self.known,
        };
        let mut surface = Surface {
            color: [0; COLUMNS],
            height: [0; COLUMNS],
            depth: [0; COLUMNS],
        };
        let top = world.top();
        let mut roofed = true;
        for column in 0..COLUMNS {
            let found = match roof {
                Roof::Below(y) => world.under_roof(column, y.min(top))?,
                Roof::None | Roof::Guess => {
                    let y = world.first_colored(column, top)?;
                    roofed &= match y {
                        Some(y) => world.cell(column, y)?.bedrock,
                        None => false,
                    };
                    world.sample(column, y)?
                }
            };
            surface.put(column, found);
        }
        if roof == Roof::Guess && roofed {
            for column in 0..COLUMNS {
                let y = i32::from(surface.height[column]);
                let found = world.under_roof(column, y)?;
                surface.put(column, found);
            }
        }
        Ok(Some(surface))
    }
}

impl Surface {
    fn put(&mut self, column: usize, (color, y, depth): (u8, i32, u16)) {
        self.color[column] = color;
        self.height[column] = y as i16;
        self.depth[column] = depth;
    }
}

/// 一段 16×16×16 的方块。调色板要用到才读。 / 16×16×16 blocks, the palette read when needed.
struct Section<'a> {
    y: i32,
    palette: List<'a>,
    data: &'a [u8],
    bits: usize,
    cells: Vec<Cell>,
}

impl<'a> Section<'a> {
    fn new(y: i32, palette: List<'a>, data: &'a [u8]) -> Result<Self> {
        if palette.count == 0 || palette.count > 4096 {
            return Err(SurfaceError("a palette has an impossible length"));
        }
        let bits = disk_bits(palette.count, false);
        if data.len() != disk_data_len(4096, bits) * 8 {
            return Err(SurfaceError(
                "the blocks of a section have the wrong length",
            ));
        }
        Ok(Self {
            y,
            palette,
            data,
            bits: usize::from(bits),
            cells: Vec::new(),
        })
    }

    fn resolve(&mut self, known: &mut HashMap<Box<[u8]>, Cell>) -> Result<()> {
        if !self.cells.is_empty() {
            return Ok(());
        }
        let mut input = Cursor(self.palette.items);
        for _ in 0..self.palette.count {
            let before = input.0;
            input.skip(self.palette.kind, 0)?;
            let raw = &before[..before.len() - input.0.len()];
            let cell = match known.get(raw) {
                Some(&cell) => cell,
                None => {
                    let cell = Cell::of(block_state(self.palette.kind, raw)?);
                    known.insert(raw.into(), cell);
                    cell
                }
            };
            self.cells.push(cell);
        }
        Ok(())
    }

    /// `at` 是 `y * 256 + z * 16 + x`，都在段内。 / `at` is `y * 256 + z * 16 + x` in the section.
    fn cell(&self, at: usize) -> Result<Cell> {
        if self.bits == 0 {
            return Ok(self.cells[0]);
        }
        let per_word = 64 / self.bits;
        let start = at / per_word * 8;
        let word: [u8; 8] = self.data[start..start + 8].try_into().expect("八个字节");
        let index = u64::from_be_bytes(word) >> (at % per_word * self.bits);
        self.cells
            .get((index & ((1 << self.bits) - 1)) as usize)
            .copied()
            .ok_or(SurfaceError("a block is outside its palette"))
    }
}

fn block_state(kind: u8, raw: &[u8]) -> Result<u32> {
    let mut tag = Reader::new(raw, Accounter::uncompressed_quota())
        .named_root_payload(kind)
        .map_err(|_| SurfaceError("a palette entry cannot be read"))?;
    // 一个列表里混着字符串和复合标签时，字符串外面包了一层空名字。
    // Strings are wrapped under an empty name when a list mixes them with compounds.
    if let Tag::Compound(fields) = &mut tag
        && let [(name, _)] = &fields[..]
        && name.is_empty()
    {
        tag = fields.remove(0).1;
    }
    block_state_nbt::decode_checked(&tag).map_err(|_| SurfaceError("an unknown block"))
}

struct Columns<'a, 'b> {
    min_y: i32,
    /// 从上往下。 / From the top down.
    sections: &'b mut [Section<'a>],
    known: &'b mut HashMap<Box<[u8]>, Cell>,
}

impl Columns<'_, '_> {
    /// 最上面一格的高度。 / The height of the topmost block.
    fn top(&self) -> i32 {
        self.sections
            .first()
            .map_or(self.min_y, |section| section.y * 16 + 15)
    }

    /// 从 `from` 往下第一格 `wanted` 的高度。 / The height of the first wanted cell from there down.
    fn first(
        &mut self,
        column: usize,
        from: i32,
        wanted: impl Fn(&Cell) -> bool,
    ) -> Result<Option<i32>> {
        const AIR: Cell = Cell {
            color: 0,
            wet_color: 0,
            fluid: false,
            air: true,
            bedrock: false,
        };
        let mut next = from;
        for section in self.sections.iter_mut() {
            let (low, high) = (section.y * 16, section.y * 16 + 15);
            if next < low {
                continue;
            }
            // 没存的段是空气。 / Sections that are not stored are air.
            if next > high && wanted(&AIR) {
                return Ok(Some(next));
            }
            section.resolve(self.known)?;
            if section.cells.iter().any(&wanted) {
                for y in (low..=next.min(high)).rev() {
                    if wanted(&section.cell((y - low) as usize * COLUMNS + column)?) {
                        return Ok(Some(y));
                    }
                }
            }
            next = low - 1;
        }
        Ok((next >= self.min_y && wanted(&AIR)).then_some(next))
    }

    fn first_colored(&mut self, column: usize, from: i32) -> Result<Option<i32>> {
        self.first(column, from, |cell| cell.color != 0)
    }

    /// `y` 是 [`Self::first`] 找到过的，那一段已经读好了。 / `y` came from [`Self::first`].
    fn cell(&self, column: usize, y: i32) -> Result<Cell> {
        let section = self.sections.iter().find(|section| section.y == y >> 4);
        let section = section.ok_or(SurfaceError("a section is missing"))?;
        section.cell((y & 15) as usize * COLUMNS + column)
    }

    /// 照官方 `MapItem.update` 看这一列：颜色、高度、水深。
    /// One column as vanilla `MapItem.update` sees it: colour, height, depth of fluid.
    fn sample(&mut self, column: usize, found: Option<i32>) -> Result<(u8, i32, u16)> {
        let Some(y) = found else {
            // 整列是空气时官方当成基岩；只有玻璃这类没有颜色的，就没有颜色。
            // Vanilla takes a column of air for bedrock; one of only glass and the like has no
            // colour at all.
            let anything = self.first(column, i32::MAX, |cell| !cell.air)?.is_some();
            let bedrock = state_map_color(blocks::BEDROCK);
            return Ok((if anything { 0 } else { bedrock }, self.min_y, 0));
        };
        let cell = self.cell(column, y)?;
        if y == self.min_y || !cell.fluid {
            return Ok((cell.color, y, 0));
        }
        // 官方从下一格数起，至少一格，数到最底下一层之前为止。
        // Vanilla counts from the block below: at least one, stopping short of the lowest layer.
        let bed = self.first(column, y - 1, |cell| !cell.fluid)?;
        let bed = bed.unwrap_or(self.min_y).max(self.min_y + 1);
        Ok((cell.wet_color, y, (y - bed).max(1) as u16))
    }

    /// 穿过顶上的实心，到第一段空的下面找地面。一路实心到底的，用基岩下面第一格。
    ///
    /// Go through the solid part on top and find the ground under the first gap. A column solid all
    /// the way shows its first block under the bedrock.
    fn under_roof(&mut self, column: usize, from: i32) -> Result<(u8, i32, u16)> {
        if let Some(gap) = self.first(column, from, |cell| cell.color == 0)?
            && let Some(ground) = self.first_colored(column, gap)?
        {
            return self.sample(column, Some(ground));
        }
        let rock = self.first(column, from, |cell| cell.color != 0 && !cell.bedrock)?;
        let rock = match rock {
            None => self.first_colored(column, from)?,
            found => found,
        };
        self.sample(column, rock)
    }
}

/// 一个还没读的列表。 / A list not read yet.
#[derive(Clone, Copy)]
struct List<'a> {
    kind: u8,
    count: usize,
    items: &'a [u8],
}

/// 世界最低的一层，和从上往下的方块段；没生成完的返回 `None`。
/// The lowest layer and the sections from the top down, or `None` if not fully generated.
fn parse(bytes: &[u8], pos: ChunkPos) -> Result<Option<(i32, Vec<Section<'_>>)>> {
    let mut input = Cursor(bytes);
    if input.u8()? != COMPOUND || !input.string()?.is_empty() {
        return Err(SurfaceError("the root is not a compound"));
    }
    let (mut data_version, mut x, mut z, mut min_section) = (None, None, None, None);
    let (mut status, mut sections) = (None, None);
    while let Some((kind, name)) = input.field()? {
        match (name, kind) {
            (b"DataVersion", INT) => data_version = Some(input.i32()?),
            (b"xPos", INT) => x = Some(input.i32()?),
            (b"zPos", INT) => z = Some(input.i32()?),
            (b"yPos", INT) => min_section = Some(input.i32()?),
            (b"Status", STRING) => status = Some(input.string()?),
            (b"sections", LIST) => sections = Some(input.list()?),
            _ => input.skip(kind, 1)?,
        }
    }
    if data_version != Some(version::DATA_VERSION) {
        return Err(SurfaceError("another version of the game"));
    }
    if (x, z) != (Some(pos.x), Some(pos.z)) {
        return Err(SurfaceError("another chunk"));
    }
    let status = status.and_then(|status| std::str::from_utf8(status).ok());
    let status = status.ok_or(SurfaceError("no status"))?;
    if ChunkStatus::from_disk_name(status) != ChunkStatus::Full {
        return Ok(None);
    }
    let list = sections.ok_or(SurfaceError("no sections"))?;
    if list.count != 0 && list.kind != COMPOUND {
        return Err(SurfaceError("the sections are not compounds"));
    }
    let mut found: Vec<Section> = Vec::with_capacity(list.count.min(64));
    let mut input = Cursor(list.items);
    for _ in 0..list.count {
        if let Some(section) = section(&mut input)? {
            // 同一层写了两段时后面的算数。 / The later of two sections at one height counts.
            found.retain(|earlier| earlier.y != section.y);
            found.push(section);
        }
    }
    found.sort_unstable_by_key(|section| -section.y);
    let lowest = found.last().map_or(0, |section| section.y);
    let min_section = min_section
        .filter(|y| i8::try_from(*y).is_ok())
        .unwrap_or(lowest);
    found.retain(|section| section.y >= min_section);
    Ok(Some((min_section * 16, found)))
}

/// 一段；只存了光照的返回 `None`。 / One section, or `None` for one that only stores light.
fn section<'a>(input: &mut Cursor<'a>) -> Result<Option<Section<'a>>> {
    let (mut y, mut blocks) = (None, None);
    while let Some((kind, name)) = input.field()? {
        match (name, kind) {
            (b"Y", BYTE) => y = Some(i32::from(input.u8()? as i8)),
            (b"block_states", COMPOUND) => {
                let (mut palette, mut data) = (None, &[][..]);
                while let Some((kind, name)) = input.field()? {
                    match (name, kind) {
                        (b"palette", LIST) => palette = Some(input.list()?),
                        (b"data", LONGS) => data = input.array(8)?,
                        _ => input.skip(kind, 3)?,
                    }
                }
                blocks = Some((palette, data));
            }
            _ => input.skip(kind, 2)?,
        }
    }
    let y = y.ok_or(SurfaceError("a section without a height"))?;
    let Some((palette, data)) = blocks else {
        return Ok(None);
    };
    let palette = palette.ok_or(SurfaceError("a section without a palette"))?;
    Section::new(y, palette, data).map(Some)
}

/// 在 NBT 字节上往前走，只读要的，别的跳过。 / Walks NBT bytes, reading some and skipping the rest.
struct Cursor<'a>(&'a [u8]);

impl<'a> Cursor<'a> {
    fn take(&mut self, count: usize) -> Result<&'a [u8]> {
        let (taken, rest) = self.0.split_at_checked(count).ok_or(CUT_SHORT)?;
        self.0 = rest;
        Ok(taken)
    }

    fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }

    fn i32(&mut self) -> Result<i32> {
        let bytes = self.take(4)?.try_into().expect("四个字节");
        Ok(i32::from_be_bytes(bytes))
    }

    fn count(&mut self) -> Result<usize> {
        usize::try_from(self.i32()?).map_err(|_| SurfaceError("a negative length"))
    }

    fn array(&mut self, each: usize) -> Result<&'a [u8]> {
        let count = self.count()?;
        self.take(count.checked_mul(each).ok_or(CUT_SHORT)?)
    }

    fn string(&mut self) -> Result<&'a [u8]> {
        let length = self.take(2)?.try_into().expect("两个字节");
        self.take(usize::from(u16::from_be_bytes(length)))
    }

    /// 复合标签的下一个字段，到头了是 `None`。 / The next field of a compound, `None` at its end.
    fn field(&mut self) -> Result<Option<(u8, &'a [u8])>> {
        match self.u8()? {
            0 => Ok(None),
            kind => Ok(Some((kind, self.string()?))),
        }
    }

    fn list(&mut self) -> Result<List<'a>> {
        let (kind, count) = (self.u8()?, self.count()?);
        let before = self.0;
        self.skip_items(kind, count, 1)?;
        let items = &before[..before.len() - self.0.len()];
        Ok(List { kind, count, items })
    }

    fn skip_items(&mut self, kind: u8, count: usize, depth: u32) -> Result<()> {
        if let Some(size) = fixed_size(kind) {
            return self
                .take(count.checked_mul(size).ok_or(CUT_SHORT)?)
                .map(drop);
        }
        for _ in 0..count {
            self.skip(kind, depth)?;
        }
        Ok(())
    }

    fn skip(&mut self, kind: u8, depth: u32) -> Result<()> {
        if depth > MAX_DEPTH {
            return Err(SurfaceError("nested too deeply"));
        }
        if let Some(size) = fixed_size(kind) {
            return self.take(size).map(drop);
        }
        match kind {
            7 => self.array(1).map(drop),
            STRING => self.string().map(drop),
            LIST => {
                let (kind, count) = (self.u8()?, self.count()?);
                self.skip_items(kind, count, depth + 1)
            }
            COMPOUND => {
                while let Some((kind, _)) = self.field()? {
                    self.skip(kind, depth + 1)?;
                }
                Ok(())
            }
            11 => self.array(4).map(drop),
            LONGS => self.array(8).map(drop),
            // 空列表的元素类型是 0，走不到这里。 / Empty lists have type 0 and never get here.
            _ => Err(SurfaceError("an unknown tag")),
        }
    }
}

fn fixed_size(kind: u8) -> Option<usize> {
    match kind {
        1 => Some(1),
        2 => Some(2),
        INT | 5 => Some(4),
        4 | 6 => Some(8),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
