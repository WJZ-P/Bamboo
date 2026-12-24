//! 结构模板。方块按 16³ 一段存调色板加打包数据，和区块里的格式一样，抓和放都是整段抄；
//! 方块实体和实体存编好的 NBT。只有 [`Template::encode`] 才展开成官方格式。
//!
//! Structures. Blocks are kept as 16-cube sections with a palette and packed data, the format of
//! chunks, so capturing and placing copy whole sections; block entities and entities stay encoded.
//! Only [`Template::encode`] expands to the vanilla format.
use std::{
    collections::HashMap,
    io::Write,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicU32, Ordering},
    },
};

use mc_bamboo_blocks::{
    archive::entity::write_entity_tree_with_data,
    entity::{Entity, EntityPublic, KindPublic},
};
use mc_bamboo_data::{blocks, version::DATA_VERSION};
use mc_bamboo_nbt::{Accounter, Reader, Tag, UNCOMPRESSED_QUOTA};
use mc_bamboo_world::{
    chunk::bulk::cell_pos,
    palette::{BLOCKS_PER_SECTION, PalettedContainer},
};
use mc_bamboo_worldgen::structure::template_place::state_of;

use super::{
    super::{queries::columns, *},
    edit::{overlap, sections_of},
};

/// 「这一格不动」，同官方结构方块的 `structure_void`。
/// "Leave this cell alone", like `structure_void` in vanilla structures.
pub(super) const VOID: u32 = blocks::STRUCTURE_VOID;
/// 每个插件最多几份模板。 / Templates per plugin.
const PER_PLUGIN: usize = 256;
/// 每个插件的模板总共占多少内存。 / Memory of one plugin's templates together.
const MEMORY: usize = 64 * 1024 * 1024;
/// 结构文件解压以后最多多大。 / Largest structure file after decompression.
const UNPACKED: usize = 256 * 1024 * 1024;

/// 一个带数据的格子，位置从模板的最低角算。 / A block with data; positions count from the lowest corner.
pub(super) struct CellData {
    pub at: [i32; 3],
    /// 无名复合标签，没有 `x`、`y`、`z`。 / Unnamed compound without `x`, `y` and `z`.
    pub nbt: Box<[u8]>,
}

/// 一个实体（连同骑着它的），位置从模板的最低角算。
/// An entity with its riders; positions count from the lowest corner.
pub(super) struct EntityData {
    pub at: [f64; 3],
    pub cell: [i32; 3],
    pub nbt: Box<[u8]>,
}

pub(crate) struct Template {
    /// 长、高、宽。 / Extent along x, y and z.
    pub size: [i32; 3],
    /// 最低角在第一段里的位置，和抓它时一样，放回原处时段正好对齐。
    /// Where the lowest corner sits in the first section, as when captured, so that putting it back
    /// lines the sections up.
    pub offset: [i32; 3],
    grid: [usize; 3],
    sections: Vec<PalettedContainer>,
    pub cells: Vec<CellData>,
    pub entities: Vec<EntityData>,
    blocks: u64,
    version: i32,
    memory: usize,
}

fn corner(at: [i32; 3]) -> BlockPos {
    BlockPos::new(at[0], at[1], at[2])
}

/// 一个实体算在哪一格：画按它挂的那格，别的按站的位置。
/// The cell an entity counts as being in: where a painting hangs, where anything else stands.
pub(super) fn cell_of(entity: &EntityPublic) -> BlockPos {
    match &entity.kind {
        KindPublic::Painting(painting) => painting.pos,
        _ => BlockPos::containing(entity.position),
    }
}

pub(super) fn within(lo: BlockPos, hi: BlockPos, at: BlockPos) -> bool {
    (lo.x..hi.x).contains(&at.x) && (lo.y..hi.y).contains(&at.y) && (lo.z..hi.z).contains(&at.z)
}

/// 方块实体的存档形式，去掉坐标，编成字节。 / A block entity as saved, without its position, encoded.
pub(super) fn cell_nbt(r: &Region, pos: BlockPos) -> Option<Box<[u8]>> {
    let Ok(Tag::Compound(entries)) = crate::region::block_entity_cell::read(r, pos) else {
        return None;
    };
    Some(packed(entries))
}

fn packed(mut entries: Vec<(String, Tag)>) -> Box<[u8]> {
    entries.retain(|(key, _)| !matches!(key.as_str(), "x" | "y" | "z"));
    let mut bytes = Vec::new();
    Tag::Compound(entries).write_network(&mut bytes);
    bytes.into()
}

pub(super) fn unpacked(bytes: &[u8]) -> Option<Vec<(String, Tag)>> {
    Reader::new(bytes, Accounter::unlimited()).compound().ok()
}

/// 键按名字排好，比较时不看先后。 / Keys sorted by name, so that order does not matter in comparisons.
pub(super) fn sorted(tag: Tag) -> Tag {
    match tag {
        Tag::Compound(fields) => {
            let mut fields: Vec<_> = fields
                .into_iter()
                .map(|(key, value)| (key, sorted(value)))
                .collect();
            fields.sort_by(|a, b| a.0.cmp(&b.0));
            Tag::Compound(fields)
        }
        Tag::List(list) => Tag::List(list.into_iter().map(sorted).collect()),
        tag => tag,
    }
}

/// 两份方块实体数据是不是一样，不看键的先后。
/// Whether two block entities hold the same data, whatever the order of their keys.
pub(super) fn same_data(a: &[u8], b: &[u8]) -> bool {
    let open = |bytes: &[u8]| unpacked(bytes).map(|fields| sorted(Tag::Compound(fields)));
    a == b || a.len() == b.len() && open(a) == open(b)
}

impl Template {
    fn new(size: [i32; 3], offset: [i32; 3], sections: Vec<PalettedContainer>) -> Self {
        let grid = std::array::from_fn(|i| ((offset[i] + size[i] + 15) >> 4) as usize);
        debug_assert_eq!(sections.len(), grid.iter().product::<usize>());
        Self {
            size,
            offset,
            grid,
            sections,
            cells: Vec::new(),
            entities: Vec::new(),
            blocks: 0,
            version: DATA_VERSION,
            memory: 0,
        }
    }

    fn finish(mut self) -> Self {
        let count = |section: &PalettedContainer| BLOCKS_PER_SECTION - section.count_of(VOID);
        self.blocks = self.sections.iter().map(|s| count(s) as u64).sum();
        let sections: usize = self.sections.iter().map(PalettedContainer::memory).sum();
        let cells: usize = self.cells.iter().map(|c| c.nbt.len()).sum();
        let entities: usize = self.entities.iter().map(|e| e.nbt.len()).sum();
        self.memory = size_of::<Self>()
            + sections
            + cells
            + entities
            + self.cells.len() * size_of::<CellData>()
            + self.entities.len() * size_of::<EntityData>();
        self
    }

    /// 抓一片，区块都要已经加载。放不下时是 `REFUSED`。
    /// Capture a box of loaded chunks; `REFUSED` when it cannot fit.
    pub(super) fn capture(r: &Region, area: abi::Area, entities: bool) -> Result<Self, Status> {
        let lo = BlockPos::new(area.min.x, area.min.y, area.min.z);
        let hi = BlockPos::new(area.max.x, area.max.y, area.max.z);
        let size = [hi.x - lo.x, hi.y - lo.y, hi.z - lo.z];
        let offset = [lo.x & 15, lo.y & 15, lo.z & 15];
        let grid = [0, 1, 2].map(|i| ((offset[i] + size[i] + 15) >> 4) as usize);
        room(grid)?;
        let mut sections = Vec::with_capacity(grid.iter().product());
        let mut buffer = Box::new([VOID; BLOCKS_PER_SECTION]);
        let inside = sections_of(r, lo, hi);
        for sy in 0..grid[1] as i32 {
            for sz in 0..grid[2] as i32 {
                for sx in 0..grid[0] as i32 {
                    let y = (lo.y >> 4) + sy;
                    if !inside.contains(&y) {
                        // 世界外面，记成不动。 / Outside the world: left alone when placed.
                        sections.push(PalettedContainer::blocks(VOID));
                        continue;
                    }
                    let chunk = mc_bamboo_core::ChunkPos::new((lo.x >> 4) + sx, (lo.z >> 4) + sz);
                    let column = r.chunks.chunk(chunk);
                    let index = r.chunks.height().section_index(y).unwrap_or(0);
                    let blocks = column.sections()[index].blocks();
                    let [xs, ys, zs] = overlap(lo, hi, chunk, y);
                    if xs.len() * ys.len() * zs.len() == BLOCKS_PER_SECTION {
                        sections.push(blocks.clone());
                        continue;
                    }
                    blocks.unpack(&mut buffer);
                    for (cell, state) in buffer.iter_mut().enumerate() {
                        let kept = xs.contains(&(cell & 15))
                            && ys.contains(&(cell >> 8))
                            && zs.contains(&(cell >> 4 & 15));
                        if !kept {
                            *state = VOID;
                        }
                    }
                    sections.push(PalettedContainer::from_cells(&buffer));
                }
            }
        }
        let mut template = Self::new(size, offset, sections);
        for chunk in columns(area) {
            let column = r.chunks.chunk(chunk);
            for entity in column.block_entities_between(lo.y, hi.y - 1) {
                let at = cell_pos(
                    BlockPos::new(chunk.x << 4, entity.y, chunk.z << 4),
                    (entity.z << 4 | entity.x) as u16,
                );
                if within(lo, hi, at)
                    && let Some(nbt) = cell_nbt(r, at)
                {
                    let at = [at.x - lo.x, at.y - lo.y, at.z - lo.z];
                    template.cells.push(CellData { at, nbt });
                }
            }
        }
        if entities {
            template.capture_entities(r, area, lo, hi);
        }
        Ok(template.finish())
    }

    fn capture_entities(&mut self, r: &Region, area: abi::Area, lo: BlockPos, hi: BlockPos) {
        let lookup = |uid| r.entities.get(uid).map(Entity::split);
        for uid in roots_in(r, area, lo, hi) {
            let Some(public) = r.entities.public_at(uid) else {
                continue;
            };
            let tree = lookup(uid).and_then(|row| {
                write_entity_tree_with_data(&row, &lookup, r.entities.persistent_data()).ok()
            });
            let Some(Tag::Compound(entries)) = tree else {
                continue;
            };
            let (at, cell) = (public.position, cell_of(public));
            let mut nbt = Vec::new();
            Tag::Compound(entries).write_network(&mut nbt);
            self.entities.push(EntityData {
                at: [
                    at.x - f64::from(lo.x),
                    at.y - f64::from(lo.y),
                    at.z - f64::from(lo.z),
                ],
                cell: [cell.x - lo.x, cell.y - lo.y, cell.z - lo.z],
                nbt: nbt.into(),
            });
        }
    }

    /// 某一段，坐标从含最低角的那一段算；外面的没有。
    /// A section, counted from the one holding the lowest corner; `None` outside.
    pub(super) fn section(&self, [x, y, z]: [i32; 3]) -> Option<&PalettedContainer> {
        let [gx, gy, gz] = self.grid;
        let at = |value: i32, limit: usize| usize::try_from(value).ok().filter(|&v| v < limit);
        let (x, y, z) = (at(x, gx)?, at(y, gy)?, at(z, gz)?);
        self.sections.get((y * gz + z) * gx + x)
    }

    pub(super) fn info(&self) -> abi::StructureInfo {
        abi::StructureInfo {
            extent: position(corner(self.size)),
            blocks: self.blocks,
            block_entities: self.cells.len() as u32,
            entities: self.entities.len() as u32,
            data_version: self.version,
            ..Default::default()
        }
    }

    /// 官方结构文件。元素的先后照 `fillFromWorld`：完整方块、别的、带数据的，各自按 y、x、z。
    /// A vanilla structure file, gzipped, with elements in the order of `fillFromWorld`: full blocks,
    /// the rest, then those with data, each by y, x and z.
    pub(super) fn encode(&self) -> Result<Vec<u8>, Status> {
        let mut out = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        self.write_file(&mut out)
            .and_then(|()| out.finish())
            .map_err(|_| fail!(REFUSED, "a name in the structure is too long for a file"))
    }

    fn write_file(&self, out: &mut impl Write) -> std::io::Result<()> {
        let key = |out: &mut dyn Write, kind: u8, name: &str| {
            out.write_all(&[kind])?;
            out.write_all(&(name.len() as u16).to_be_bytes())?;
            out.write_all(name.as_bytes())
        };
        let list = |out: &mut dyn Write, kind: u8, length: usize| {
            out.write_all(&[if length == 0 { 0 } else { kind }])?;
            out.write_all(&(length as i32).to_be_bytes())
        };
        let ints = |out: &mut dyn Write, name: &str, values: [i32; 3]| {
            key(out, 9, name)?;
            list(out, 3, 3)?;
            values
                .iter()
                .try_for_each(|value| out.write_all(&value.to_be_bytes()))
        };
        let data: HashMap<[i32; 3], &[u8]> = self
            .cells
            .iter()
            .map(|cell| (cell.at, &*cell.nbt))
            .collect();

        key(out, 10, "")?;
        ints(out, "size", self.size)?;
        key(out, 9, "blocks")?;
        list(out, 10, self.blocks as usize)?;
        let mut palette: Vec<u32> = Vec::new();
        let mut known: HashMap<u32, i32> = HashMap::new();
        for group in 0..3 {
            for y in 0..self.size[1] {
                for x in 0..self.size[0] {
                    for z in 0..self.size[2] {
                        let state = self.block([x, y, z]);
                        if state == VOID {
                            continue;
                        }
                        let nbt = BlockState(state)
                            .has_block_entity()
                            .then(|| data.get(&[x, y, z]))
                            .flatten();
                        let kind = match nbt {
                            Some(_) => 2,
                            None if full(state) => 0,
                            None => 1,
                        };
                        if kind != group {
                            continue;
                        }
                        let index = *known.entry(state).or_insert_with(|| {
                            palette.push(state);
                            palette.len() as i32 - 1
                        });
                        ints(out, "pos", [x, y, z])?;
                        key(out, 3, "state")?;
                        out.write_all(&index.to_be_bytes())?;
                        if let Some(nbt) = nbt {
                            key(out, 10, "nbt")?;
                            out.write_all(&nbt[1..])?;
                        }
                        out.write_all(&[0])?;
                    }
                }
            }
        }
        key(out, 9, "palette")?;
        list(out, 10, palette.len())?;
        for state in palette {
            let mut bytes = Vec::new();
            state_tag(state).write_network(&mut bytes);
            out.write_all(&bytes[1..])?;
        }
        key(out, 9, "entities")?;
        list(out, 10, self.entities.len())?;
        for entity in &self.entities {
            key(out, 9, "pos")?;
            list(out, 6, 3)?;
            for value in entity.at {
                out.write_all(&value.to_be_bytes())?;
            }
            ints(out, "blockPos", entity.cell)?;
            key(out, 10, "nbt")?;
            out.write_all(&entity.nbt[1..])?;
            out.write_all(&[0])?;
        }
        key(out, 3, "DataVersion")?;
        out.write_all(&DATA_VERSION.to_be_bytes())?;
        out.write_all(&[0])
    }

    /// 一格的状态，位置从最低角算，要在模板里。 / State of a cell inside, from the lowest corner.
    pub(super) fn block(&self, at: [i32; 3]) -> u32 {
        let at: [i32; 3] = std::array::from_fn(|i| at[i] + self.offset[i]);
        self.section(at.map(|v| v >> 4)).map_or(VOID, |section| {
            section.get(((at[1] & 15) << 8 | (at[2] & 15) << 4 | (at[0] & 15)) as usize)
        })
    }

    /// 读官方结构文件，压没压都认。有几套调色板时取第一套。
    /// Read a vanilla structure file, compressed or not. Of several palettes the first is used.
    pub(super) fn decode(file: &[u8]) -> Result<Self, Status> {
        let raw;
        let file = match file {
            [0x1f, 0x8b, ..] => {
                raw = inflate(flate2::read::MultiGzDecoder::new(file))?;
                &raw[..]
            }
            [0x78, ..] => {
                raw = inflate(flate2::read::ZlibDecoder::new(file))?;
                &raw[..]
            }
            _ => file,
        };
        let parts = Parts::read(file)?;
        if parts.version > DATA_VERSION {
            return Err(fail!(
                TOO_OLD,
                "the file has data version {}, this server reads up to {DATA_VERSION}",
                parts.version
            ));
        }
        let size = parts
            .size
            .ok_or_else(|| fail!(INVALID, "the structure file has no size"))?;
        if size.iter().any(|&axis| axis < 1) {
            return Err(fail!(
                INVALID,
                "the structure size {size:?} is not positive"
            ));
        }
        let grid = size.map(|axis| ((i64::from(axis) + 15) >> 4) as usize);
        room(grid)?;
        let palette = parts
            .palette
            .ok_or_else(|| fail!(INVALID, "the structure file has no palette"))?;
        let slot = |at: [i32; 3]| {
            let section = [0, 1, 2].map(|i| (at[i] >> 4) as usize);
            let cell = (at[1] & 15) << 8 | (at[2] & 15) << 4 | (at[0] & 15);
            (
                (section[1] * grid[2] + section[2]) * grid[0] + section[0],
                cell as usize,
            )
        };
        let inside = |at: [i32; 3]| (0..3).all(|i| (0..size[i]).contains(&at[i]));
        let mut order: Vec<(u32, u16, u32)> = Vec::with_capacity(parts.blocks.len());
        for &(at, index) in &parts.blocks {
            let state = *usize::try_from(index)
                .ok()
                .and_then(|index| palette.get(index))
                .ok_or_else(|| fail!(INVALID, "block state {index} is not in the palette"))?;
            if inside(at) {
                let (section, cell) = slot(at);
                order.push((section as u32, cell as u16, state));
            }
        }
        order.sort_by_key(|&(section, ..)| section);
        let mut sections = Vec::with_capacity(grid.iter().product());
        let mut buffer = Box::new([VOID; BLOCKS_PER_SECTION]);
        for run in order.chunk_by(|a, b| a.0 == b.0) {
            sections.resize_with(run[0].0 as usize, || PalettedContainer::blocks(VOID));
            buffer.fill(VOID);
            for &(_, cell, state) in run {
                buffer[usize::from(cell)] = state;
            }
            sections.push(PalettedContainer::from_cells(&buffer));
        }
        sections.resize_with(grid.iter().product(), || PalettedContainer::blocks(VOID));
        let mut template = Self::new(size, [0; 3], sections);
        template.version = parts.version;
        for cell in parts.cells {
            if inside(cell.at) && BlockState(template.block(cell.at)).has_block_entity() {
                template.cells.push(cell);
            }
        }
        template.entities = parts.entities;
        Ok(template.finish())
    }
}

/// 官方 `addToLists` 的「完整方块」。 / A "full block" by vanilla `addToLists`.
fn full(state: u32) -> bool {
    !mc_bamboo_data::block_of_state(state).is_some_and(|block| block.dynamic_shape)
        && BlockState(state).is_collision_shape_full_block()
}

fn state_tag(state: u32) -> Tag {
    let block = BlockState(state).block();
    let mut fields = vec![("id".to_owned(), Tag::String(block.name.into()))];
    let properties: Vec<_> = mc_bamboo_protocol::block_state_nbt::property_values(block, state)
        .map(|(key, value)| (key.to_owned(), Tag::String(value.to_owned())))
        .collect();
    if !properties.is_empty() {
        fields.push(("properties".to_owned(), Tag::Compound(properties)));
    }
    Tag::Compound(fields)
}

/// 连一段都不写也放不下的，先挡住，不去占内存。
/// Turn away what cannot fit even when empty, before taking any memory.
fn room(grid: [usize; 3]) -> Result<(), Status> {
    let least = size_of::<PalettedContainer>();
    let sections = grid
        .iter()
        .try_fold(1usize, |all, &axis| all.checked_mul(axis));
    match sections.and_then(|sections| sections.checked_mul(least)) {
        Some(memory) if memory <= MEMORY => Ok(()),
        _ => Err(fail!(REFUSED, "the structure is too large")),
    }
}

fn inflate(input: impl std::io::Read) -> Result<Vec<u8>, Status> {
    use std::io::Read;
    let mut out = Vec::new();
    input
        .take(UNPACKED as u64 + 1)
        .read_to_end(&mut out)
        .map_err(|_| fail!(INVALID, "the structure file does not decompress"))?;
    if out.len() > UNPACKED {
        return Err(fail!(
            REFUSED,
            "the structure file unpacks to more than {UNPACKED} bytes"
        ));
    }
    Ok(out)
}

/// 站在这一片里的实体，骑着别人的不算（它跟着坐骑走），玩家不算；按编号升序。
/// Entities standing in a box in ascending id order, leaving out players and riders, which follow
/// their vehicle.
pub(super) fn roots_in(r: &Region, area: abi::Area, lo: BlockPos, hi: BlockPos) -> Vec<i32> {
    // 画的中心可以在隔壁区块，所以往外多看一圈。
    // A painting's centre may be next door, so look one chunk further out.
    let wide = abi::Area {
        min: abi::BlockPos {
            x: lo.x - 16,
            y: lo.y,
            z: lo.z - 16,
        },
        max: abi::BlockPos {
            x: hi.x + 16,
            y: hi.y,
            z: hi.z + 16,
        },
        ..area
    };
    let mut found: Vec<i32> = columns(wide)
        .flat_map(|chunk| r.entities.chunk_members(chunk))
        .filter(|&uid| {
            r.entities.public_at(uid).is_some_and(|public| {
                !public.removed && public.vehicle.is_none() && within(lo, hi, cell_of(public))
            })
        })
        .collect();
    found.sort_unstable();
    found
}

/// 结构文件里读出来的东西，还没拼成段。边读边扔，不留整棵 NBT。
/// What a structure file holds, before it becomes sections; read piecewise without the whole tree.
#[derive(Default)]
struct Parts {
    size: Option<[i32; 3]>,
    version: i32,
    palette: Option<Vec<u32>>,
    blocks: Vec<([i32; 3], i32)>,
    cells: Vec<CellData>,
    entities: Vec<EntityData>,
}

impl Parts {
    fn read(file: &[u8]) -> Result<Self, Status> {
        let bad = || fail!(INVALID, "the structure file is not valid NBT");
        let accounter = || Accounter::new(UNCOMPRESSED_QUOTA);
        let mut parts = Self::default();
        if file.first() != Some(&10) {
            return Err(bad());
        }
        let mut root = Reader::new(file, Accounter::unlimited());
        root.read_root_name().map_err(|_| bad())?;
        let mut rest = &file[root.read()..];
        loop {
            let kind = *rest.first().ok_or_else(bad)?;
            if kind == 0 {
                return Ok(parts);
            }
            let mut reader = Reader::new(rest, Accounter::unlimited());
            let name = reader.read_root_name().map_err(|_| bad())?;
            rest = &rest[reader.read()..];
            let listed = kind == 9 && matches!(name.as_str(), "blocks" | "entities");
            if !listed {
                let mut reader = Reader::new(rest, accounter());
                let tag = reader.named_root_payload(kind).map_err(|_| bad())?;
                parts.field(&name, tag)?;
                rest = &rest[reader.read()..];
                continue;
            }
            let (&[element, a, b, c, d], after) = rest.split_first_chunk().ok_or_else(bad)?;
            let count = i32::from_be_bytes([a, b, c, d]);
            rest = after;
            if count > 0 && element != 10 {
                return Err(bad());
            }
            for _ in 0..count {
                let mut reader = Reader::new(rest, accounter());
                let Ok(Tag::Compound(entry)) = reader.named_root_payload(10) else {
                    return Err(bad());
                };
                if name == "blocks" {
                    parts.block(entry)?;
                } else {
                    parts.entity(entry)?;
                }
                rest = &rest[reader.read()..];
            }
        }
    }

    fn field(&mut self, name: &str, tag: Tag) -> Result<(), Status> {
        match (name, tag) {
            ("size", tag) => {
                let size = ints(&tag);
                self.size = Some(size.ok_or_else(|| fail!(INVALID, "size is not three integers"))?);
            }
            ("DataVersion", Tag::Int(version)) => self.version = version,
            ("palette", Tag::List(entries)) => {
                self.palette = Some(entries.iter().map(palette_state).collect());
            }
            ("palettes", Tag::List(all)) => {
                if let Some(Tag::List(entries)) = all.first() {
                    self.palette = Some(entries.iter().map(palette_state).collect());
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn block(&mut self, entry: Vec<(String, Tag)>) -> Result<(), Status> {
        let (mut at, mut state, mut nbt) = (None, 0, None);
        for (key, value) in entry {
            match (key.as_str(), value) {
                ("pos", value) => at = ints(&value),
                ("state", Tag::Int(value)) => state = value,
                ("nbt", Tag::Compound(entries)) => nbt = Some(entries),
                _ => {}
            }
        }
        let at = at.ok_or_else(|| fail!(INVALID, "a block has no position"))?;
        self.blocks.push((at, state));
        if let Some(entries) = nbt {
            let nbt = packed(entries);
            self.cells.push(CellData { at, nbt });
        }
        Ok(())
    }

    fn entity(&mut self, entry: Vec<(String, Tag)>) -> Result<(), Status> {
        let (mut at, mut cell, mut nbt) = (None, None, None);
        for (key, value) in entry {
            match (key.as_str(), value) {
                ("pos", Tag::List(list)) => {
                    if let [Tag::Double(x), Tag::Double(y), Tag::Double(z)] = list[..] {
                        at = Some([x, y, z]);
                    }
                }
                ("blockPos", value) => cell = ints(&value),
                ("nbt", Tag::Compound(entries)) => nbt = Some(entries),
                _ => {}
            }
        }
        // 没有内容的（骑着别人的乘客）官方也跳过。 / Vanilla skips empty ones too, which are riders.
        let Some(entries) = nbt.filter(|entries| !entries.is_empty()) else {
            return Ok(());
        };
        let (Some(at), Some(cell)) = (at, cell) else {
            return Err(fail!(INVALID, "an entity has no position"));
        };
        if at.iter().any(|value| !value.is_finite()) {
            return Err(fail!(INVALID, "an entity position is not finite"));
        }
        let mut nbt = Vec::new();
        Tag::Compound(entries).write_network(&mut nbt);
        self.entities.push(EntityData {
            at,
            cell,
            nbt: nbt.into(),
        });
        Ok(())
    }
}

fn ints(tag: &Tag) -> Option<[i32; 3]> {
    match tag {
        Tag::List(list) => match list[..] {
            [Tag::Int(x), Tag::Int(y), Tag::Int(z)] => Some([x, y, z]),
            _ => None,
        },
        Tag::IntArray(list) => list[..].try_into().ok(),
        _ => None,
    }
}

/// 不认识的方块读成空气，和官方 `NbtUtils.readBlockState` 一样。
/// Unknown blocks read as air, as in vanilla `NbtUtils.readBlockState`.
fn palette_state(tag: &Tag) -> u32 {
    let Tag::Compound(fields) = tag else {
        return blocks::AIR;
    };
    let field = |keys: [&str; 2]| {
        fields
            .iter()
            .find(|(key, _)| keys.contains(&key.as_str()))
            .map(|(_, value)| value)
    };
    let Some(Tag::String(name)) = field(["id", "Name"]) else {
        return blocks::AIR;
    };
    let properties = match field(["properties", "Properties"]) {
        Some(Tag::Compound(list)) => list
            .iter()
            .filter_map(|(key, value)| match value {
                Tag::String(value) => Some((key.clone(), value.clone())),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    };
    let mut entry = mc_bamboo_worldgen::structure::template::PaletteEntry {
        name: name.clone(),
        properties,
    };
    state_of(&entry).unwrap_or_else(|| {
        entry.properties.clear();
        state_of(&entry).unwrap_or(blocks::AIR)
    })
}

/// 一个插件手里的模板。 / One plugin's templates.
#[derive(Default)]
struct Shelf {
    held: HashMap<Handle, Arc<Template>>,
    /// 刚编好、调用方的缓冲装不下的那一份，它马上会再来要一次。
    /// A file just encoded that did not fit the caller's buffer; it asks again right away.
    encoded: Option<(Handle, Vec<u8>)>,
}

/// 全部插件的模板，任何线程都能用。 / Every plugin's templates, usable from any thread.
#[derive(Default)]
pub(crate) struct Structures {
    /// 停用的插件留一个 `None`，它还没跑完的后台任务不能再放东西上去。
    /// A disabled plugin leaves `None` behind, so background work still running adds nothing.
    shelves: Mutex<HashMap<usize, Option<Shelf>>>,
    serial: AtomicU32,
}

impl Structures {
    fn with<T>(&self, plugin: usize, work: impl FnOnce(&mut Shelf) -> T) -> Option<T> {
        let mut shelves = self.shelves.lock().unwrap_or_else(PoisonError::into_inner);
        let shelf = shelves
            .entry(plugin)
            .or_insert_with(|| Some(Shelf::default()));
        shelf.as_mut().map(work)
    }

    pub(super) fn get(&self, plugin: usize, structure: Handle) -> Result<Arc<Template>, Status> {
        self.with(plugin, |shelf| shelf.held.get(&structure).cloned())
            .flatten()
            .ok_or_else(|| fail!(NOT_FOUND, "this plugin has no structure {structure}"))
    }

    pub(super) fn insert(&self, plugin: usize, template: Template) -> Result<Handle, Status> {
        self.with(plugin, |shelf| {
            let used: usize = shelf.held.values().map(|held| held.memory).sum();
            if shelf.held.len() >= PER_PLUGIN || used + template.memory > MEMORY {
                return Err(fail!(
                    REFUSED,
                    "this plugin holds too many structures, free some first"
                ));
            }
            let handle = u64::from(self.serial.fetch_add(1, Ordering::Relaxed)) + 1;
            shelf.held.insert(handle, Arc::new(template));
            Ok(handle)
        })
        .unwrap_or_else(|| Err(fail!(UNAVAILABLE, "this plugin was disabled")))
    }

    pub(super) fn remove(&self, plugin: usize, structure: Handle) -> Result<(), Status> {
        self.with(plugin, |shelf| {
            shelf.encoded = None;
            shelf.held.remove(&structure)
        })
        .flatten()
        .map(drop)
        .ok_or_else(|| fail!(NOT_FOUND, "this plugin has no structure {structure}"))
    }

    pub(super) fn encode(&self, plugin: usize, structure: Handle) -> Result<Vec<u8>, Status> {
        let ready = self.with(plugin, |shelf| {
            shelf.encoded.take_if(|(held, _)| *held == structure)
        });
        let ready = ready.flatten();
        if let Some((_, file)) = ready {
            return Ok(file);
        }
        // 编码在锁外做，别的线程照样能用模板。 / Encode outside the lock so others can carry on.
        let file = self.get(plugin, structure)?.encode()?;
        self.with(plugin, |shelf| {
            if shelf.held.contains_key(&structure) {
                shelf.encoded = Some((structure, file.clone()));
            }
        });
        Ok(file)
    }

    /// 插件停用以后收回它的模板。 / Reclaim the templates of plugins that were disabled.
    pub(super) fn reclaim(&self, gone: &[usize]) {
        let mut shelves = self.shelves.lock().unwrap_or_else(PoisonError::into_inner);
        shelves.extend(gone.iter().map(|&plugin| (plugin, None)));
    }
}
