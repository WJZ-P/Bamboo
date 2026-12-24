//! 1.4 的批量写方块、方块资料、结构模板、群系、地图、区块副本，和按坐标给人看的反馈。
//! 1.4 bulk block writes, block facts, structures, biomes, maps, chunk copies and positional feedback.
use crate::{
    Api, Registrar, Status, Tag,
    abi::{self, Handle},
    context::{bytes, list, read, result, rows, sized},
    persistent::unpack,
};

/// 地图上的一个矩形，整张是 128×128。 / A rectangle on a map, which is 128x128.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MapRect {
    /// 左。 / Left.
    pub x: u8,
    /// 上。 / Top.
    pub y: u8,
    /// 宽。 / Width.
    pub width: u8,
    /// 高。 / Height.
    pub height: u8,
}
impl MapRect {
    /// 整张地图。 / The whole map.
    pub const ALL: Self = Self {
        x: 0,
        y: 0,
        width: 128,
        height: 128,
    };
}

/// 一块区块的只读副本，只在 `on_chunk` 里有效。
/// A read-only chunk copy, valid inside `on_chunk` only.
#[derive(Clone, Copy)]
pub struct ChunkCopy<'a> {
    view: abi::ChunkView,
    sections: &'a [abi::SectionView],
    heightmaps: &'a [i32],
    block_entities: &'a [abi::BlockEntityView],
}

/// 宿主借出的数组，个数为零时指针可以为空。 / An array lent by the host; null is fine when empty.
pub(crate) unsafe fn lent<'a, T>(ptr: *const T, count: usize) -> Result<&'a [T], Status> {
    if count == 0 {
        return Ok(&[]);
    }
    if ptr.is_null() || !ptr.is_aligned() {
        return Err(Status::INVALID);
    }
    Ok(unsafe { std::slice::from_raw_parts(ptr, count) })
}

impl<'a> ChunkCopy<'a> {
    #[doc(hidden)]
    pub unsafe fn from_abi(view: *const abi::ChunkView) -> Result<Option<Self>, Status> {
        if view.is_null() {
            return Ok(None);
        }
        if (unsafe { view.cast::<u32>().read() } as usize) < size_of::<abi::ChunkView>() {
            return Err(Status::TOO_OLD);
        }
        let view = unsafe { view.read() };
        let maps = if view.heightmaps.is_null() { 0 } else { 1024 };
        Ok(Some(unsafe {
            Self {
                view,
                sections: lent(view.sections, view.section_count as usize)?,
                heightmaps: lent(view.heightmaps, maps)?,
                block_entities: lent(view.block_entities, view.block_entity_count as usize)?,
            }
        }))
    }
    /// 区块坐标。 / Chunk coordinates.
    pub fn position(self) -> (i32, i32) {
        (self.view.x, self.view.z)
    }
    /// 有方块数据的 Y 范围。 / The range of Y with block data.
    pub fn heights(self) -> std::ops::Range<i32> {
        let bottom = self.view.min_section * 16;
        bottom..bottom + self.sections.len() as i32 * 16
    }
    /// 一格的状态，`x`、`z` 是世界坐标或 0–15 都行；高度在外面是 `None`。
    /// The state of a cell. `x` and `z` may be world coordinates or 0-15; `None` outside the height.
    pub fn block(self, x: i32, y: i32, z: i32) -> Option<Handle> {
        let section = (y >> 4).checked_sub(self.view.min_section)?;
        let section = self.sections.get(usize::try_from(section).ok()?)?;
        let palette = unsafe { lent(section.palette, section.palette_count as usize) }.ok()?;
        if section.bits == 0 {
            return palette.first().copied();
        }
        let cell = ((y & 15) << 8 | (z & 15) << 4 | x & 15) as usize;
        let bits = section.bits as usize;
        let each = 64usize.checked_div(bits)?;
        let data = unsafe { lent(section.data, section.data_count as usize) }.ok()?;
        let word = data.get(cell.checked_div(each)?)?;
        let mask = u64::MAX >> (64 - bits);
        let entry = word >> (cell % each * bits) & mask;
        palette.get(entry as usize).copied()
    }
    /// 一列第一个空着的 Y，`kind` 是 `HEIGHT_*`。 / First free Y of a column, by `HEIGHT_*`.
    pub fn height(self, kind: u8, x: i32, z: i32) -> Option<i32> {
        let index = usize::from(kind) * 256 + ((z & 15) << 4 | x & 15) as usize;
        self.heightmaps.get(index).copied()
    }
    /// 方块实体：位置、种类编号和 NBT。 / Block entities with position, type ID and NBT.
    pub fn block_entities(
        self,
    ) -> impl ExactSizeIterator<Item = (abi::BlockPos, i32, Result<Tag, Status>)> + 'a {
        self.block_entities.iter().map(|entity| {
            let data = unsafe { entity.nbt.as_slice() }.ok_or(Status::INVALID);
            (entity.pos, entity.kind, data.and_then(unpack))
        })
    }
    /// 这一块里有几个实体。 / Number of entities in the chunk.
    pub fn entity_count(self) -> u32 {
        self.view.entity_count
    }
}

/// 按坐标给人看的，`viewers` 是 `None` 时给附近的人。实体回调里也能调。
/// Feedback at a position; `None` viewers means everyone near. Works in entity callbacks too.
impl Api {
    /// 只让他看见这些方块，`BLOCK_UNCHANGED` 恢复真的；一次最多 1024 格，重发区块时会补上。
    /// Show blocks only to this player, `BLOCK_UNCHANGED` to restore; at most 1024 per call, kept
    /// when the chunk is sent again.
    pub fn show_blocks(
        self,
        player: Handle,
        dim: Handle,
        cells: &[abi::BlockWrite],
    ) -> Result<(), Status> {
        let f = self.0.show_blocks.ok_or(Status::TOO_OLD)?;
        let (ptr, count) = list(cells)?;
        result(unsafe { f(player, dim, ptr, count) })
    }
    /// 在一组点上放粒子，`options` 写法同 `/particle`；`force` 时远处和关了粒子的人也看得见。
    /// Particles at a set of points, `options` as in `/particle`; `force` reaches distant viewers
    /// and those with particles turned down.
    pub fn particles_at(
        self,
        dim: Handle,
        options: &str,
        points: &[abi::ParticlePoint],
        viewers: Option<&[Handle]>,
        force: bool,
    ) -> Result<(), Status> {
        let f = self.0.particles_at.ok_or(Status::TOO_OLD)?;
        let (ptr, count) = list(points)?;
        let (to, to_count) = audience(viewers)?;
        let options = abi::Str::borrowed(options);
        let flags = if force { abi::PARTICLE_FORCE } else { 0 };
        result(unsafe { f(dim, options, ptr, count, to, to_count, flags) })
    }
    /// 在一个位置放声音，资源包里的名字也行；`source` 是 `SOURCE_*`，音调 0–2。
    /// Play a sound at a position, resource pack names included; `source` is `SOURCE_*`, pitch 0-2.
    pub fn sound_at(
        self,
        at: abi::Location,
        sound: &str,
        source: u8,
        volume: f32,
        pitch: f32,
        viewers: Option<&[Handle]>,
    ) -> Result<(), Status> {
        let f = self.0.sound_at.ok_or(Status::TOO_OLD)?;
        let (to, count) = audience(viewers)?;
        let sound = abi::Str::borrowed(sound);
        result(unsafe { f(at, sound, source, volume, pitch, to, count) })
    }
}
fn audience(viewers: Option<&[Handle]>) -> Result<(*const Handle, u32), Status> {
    viewers.map_or(Ok((std::ptr::null(), 0)), list)
}

/// 写方块。`edit` 是 `EDIT_*`：`EDIT_QUIET` 最快，只改方块；`EDIT_ALL` 和 [`Self::write_block`] 一样。
/// 有一列不归本岛就整个 `NOT_OWNED`，一格都不写。
///
/// Writing blocks. `edit` holds `EDIT_*`: `EDIT_QUIET` is fastest and only changes blocks,
/// `EDIT_ALL` equals [`Self::write_block`]. One foreign column makes the whole call `NOT_OWNED` with
/// nothing written.
///
/// ```no_run
/// # use bamboo_plugin::{Api, Status, abi};
/// # fn floor(api: Api, area: abi::Area) -> Result<u32, Status> {
/// let stone = api.find_block("minecraft:stone")?;
/// let air = api.find_block("minecraft:air")?;
/// api.fill_blocks(area, stone, &[air], abi::EDIT_QUIET)
/// # }
/// ```
impl Api {
    /// 用一种状态填满，返回变了的格数。`only` 不空时只换这几种；一次最多 65,536 格。
    /// Fill with one state and return how many cells changed. A non-empty `only` limits what is
    /// replaced; at most 65,536 cells per call.
    pub fn fill_blocks(
        self,
        area: abi::Area,
        state: Handle,
        only: &[Handle],
        edit: u32,
    ) -> Result<u32, Status> {
        let f = self.0.fill_blocks.ok_or(Status::TOO_OLD)?;
        let (ptr, count) = list(only)?;
        read(|out| unsafe { f(area, state, ptr, count, edit, out) })
    }
    /// 写一整片，顺序和 [`Self::snapshot_blocks`] 一样（x 最快，再 z，再 y）；`BLOCK_UNCHANGED` 不动。
    /// Write a box in the order of [`Self::snapshot_blocks`] (x fastest, then z, then y);
    /// `BLOCK_UNCHANGED` skips a cell.
    pub fn write_area(self, area: abi::Area, states: &[Handle], edit: u32) -> Result<u32, Status> {
        let f = self.0.write_area.ok_or(Status::TOO_OLD)?;
        let (ptr, count) = list(states)?;
        read(|out| unsafe { f(area, ptr, count, edit, out) })
    }
    /// 写零散的格，一次最多 4096；不在本岛、没加载的跳过，返回真写了的格数。
    /// Write scattered cells, at most 4096; foreign and unloaded ones are skipped. Returns how many
    /// were written.
    pub fn write_blocks(
        self,
        dim: Handle,
        cells: &[abi::BlockWrite],
        edit: u32,
    ) -> Result<u32, Status> {
        let f = self.0.write_blocks.ok_or(Status::TOO_OLD)?;
        let (ptr, count) = list(cells)?;
        read(|out| unsafe { f(dim, ptr, count, edit, out) })
    }
    /// 一片里的方块实体。 / Block entities in a box.
    pub fn block_entities_in(self, area: abi::Area) -> Result<Vec<abi::BlockPos>, Status> {
        let f = self.0.block_entities_in.ok_or(Status::TOO_OLD)?;
        rows(|out, n, count| unsafe { f(area, out, n, count) })
    }
    /// 改群系，按 4×4×4 对齐，返回变了的格数。 / Set the biome in 4x4x4 cells, returning how many changed.
    pub fn set_biome(self, area: abi::Area, biome: u32) -> Result<u32, Status> {
        let f = self.0.set_biome.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(area, biome, out) })
    }
}

/// 方块资料，任何线程。 / Block facts, on any thread.
impl Api {
    /// 一种状态的固定资料：`BLOCK_*` 位、方块编号、全部状态的范围、地图颜色、硬度、亮度。
    /// Fixed facts of a state: `BLOCK_*` bits, block ID, its range of states, map color, hardness
    /// and light.
    pub fn block_info(self, state: Handle) -> Result<abi::BlockInfo, Status> {
        let f = self.0.block_info.ok_or(Status::TOO_OLD)?;
        sized(|out, size| unsafe { f(state, out, size) })
    }
    /// 先按 `mirror` 镜像（0 不、1 左右、2 前后），再顺时针转 `rotation` 个 90°，和放模板同序。
    /// Mirror a state (0 none, 1 left-right, 2 front-back), then turn it clockwise by `rotation`
    /// quarters, in the order structures use.
    pub fn turn_state(self, state: Handle, rotation: u8, mirror: u8) -> Result<Handle, Status> {
        let f = self.0.turn_state.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(state, rotation, mirror, out) })
    }
}

/// 结构模板：抓下来的一片，跨回调、跨线程都能用，用完放掉。每个插件最多 256 份、共 64 MB。
/// Structures: a captured box usable across callbacks and threads until freed. At most 256 per
/// plugin and 64 MB together.
impl Api {
    /// 抓一片，整片都要在本岛；`entities` 时带上实体。
    /// Capture a box that lies entirely on this island, with its entities when `entities`.
    pub fn capture_structure(self, area: abi::Area, entities: bool) -> Result<Handle, Status> {
        let f = self.0.capture_structure.ok_or(Status::TOO_OLD)?;
        let flags = if entities { abi::CAPTURE_ENTITIES } else { 0 };
        read(|out| unsafe { f(area, flags, out) })
    }
    /// 读官方结构文件（`.nbt`，压没压都行）。任何线程；比服务端新的文件是 `TOO_OLD`。
    /// Read a vanilla structure file (`.nbt`, gzipped or not). Any thread; `TOO_OLD` for a file from
    /// a newer version.
    pub fn decode_structure(self, file: &[u8]) -> Result<Handle, Status> {
        let f = self.0.decode_structure.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(abi::Bytes::borrowed(file), out) })
    }
    /// 写成官方结构文件，能存进 `structures/` 给 `/place template` 用。任何线程。
    /// Write a vanilla structure file that `/place template` can use. Any thread.
    pub fn encode_structure(self, structure: Handle) -> Result<Vec<u8>, Status> {
        let f = self.0.encode_structure.ok_or(Status::TOO_OLD)?;
        bytes(|out| unsafe { f(structure, out) })
    }
    /// 尺寸、格数、实体数和数据版本。任何线程。 / Its size, counts and data version. Any thread.
    pub fn structure_info(self, structure: Handle) -> Result<abi::StructureInfo, Status> {
        let f = self.0.structure_info.ok_or(Status::TOO_OLD)?;
        sized(|out, size| unsafe { f(structure, out, size) })
    }
    /// 放掉。任何线程。 / Release it. Any thread.
    pub fn free_structure(self, structure: Handle) -> Result<(), Status> {
        let f = self.0.free_structure.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(structure) })
    }
    /// 放下模板，`size` 不用填。缺省分几刻写、区块自己加载，写完 `on_task`；带 `PLACE_NOW` 时当场
    /// 写完再返回，没有回调。
    ///
    /// Place a structure; `size` is filled in for you. By default it is spread over ticks, loads
    /// its own chunks and ends with `on_task`; with `PLACE_NOW` it is done on return, without a
    /// callback.
    pub fn place_structure(
        self,
        structure: Handle,
        spec: abi::PlaceSpec,
        user: u64,
    ) -> Result<(), Status> {
        self.place_with(structure, spec, self.task(user))
    }
    pub(crate) fn place_with(
        self,
        structure: Handle,
        spec: abi::PlaceSpec,
        task: abi::Task,
    ) -> Result<(), Status> {
        let f = self.0.place_structure.ok_or(Status::TOO_OLD)?;
        let spec = abi::PlaceSpec {
            size: size_of::<abi::PlaceSpec>() as u32,
            ..spec
        };
        result(unsafe { f(structure, &spec, task.user, task.call, task.retired) })
    }
}

/// 地图画。颜色是官方调色板 0–247，一格一个字节，先横后竖。
/// Map pictures. Colors are the vanilla palette 0-247, one byte per pixel, row by row.
impl Api {
    /// 新建一张地图，返回编号，给地图物品的 `map_id` 组件用。
    /// Create a map and return its number for a map item's `map_id` component.
    pub fn create_map(self) -> Result<i32, Status> {
        let f = self.0.create_map.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(out) })
    }
    /// 画给所有人看，存盘。 / Paint it for everyone and keep it in the save.
    pub fn paint_map(self, id: i32, at: MapRect, colors: &[u8]) -> Result<(), Status> {
        let f = self.0.paint_map.ok_or(Status::TOO_OLD)?;
        let colors = abi::Bytes::borrowed(colors);
        result(unsafe { f(id, at.x, at.y, at.width, at.height, colors) })
    }
    /// 只画给一个人看，不存盘。 / Paint it for one player only, without saving.
    pub fn send_map(
        self,
        player: Handle,
        id: i32,
        at: MapRect,
        colors: &[u8],
    ) -> Result<(), Status> {
        let f = self.0.send_map.ok_or(Status::TOO_OLD)?;
        let colors = abi::Bytes::borrowed(colors);
        result(unsafe { f(player, id, at.x, at.y, at.width, at.height, colors) })
    }
}

impl Api {
    /// 在后台线程上读一块，从 `on_chunk` 拿到副本，不占岛的时间。`flags` 是 `READ_*`；每个插件同时
    /// 最多 256 块。这一块在手里时抄的是调用那一刻的。
    ///
    /// Read a chunk on a background thread and receive a copy in `on_chunk` without using island
    /// time. `flags` holds `READ_*`; at most 256 per plugin at once. When the chunk is at hand the
    /// copy is of the moment of the call.
    pub fn read_chunk(
        self,
        dim: Handle,
        x: i32,
        z: i32,
        flags: u32,
        user: u64,
    ) -> Result<(), Status> {
        let f = self.0.read_chunk.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(dim, x, z, flags, Some(self.1.chunk), user) })
    }
    /// 没人看着时丢掉这一块，下次加载重新生成，箱子里的东西和实体一起没了。做完 `on_task`；有人看着、
    /// 有票时进 `on_retired`，原样不动。
    ///
    /// Discard a chunk while nobody watches it, so it generates anew; items in containers and
    /// entities go with it. Ends with `on_task`, or with `on_retired` and nothing changed when it
    /// is watched or ticketed.
    pub fn regenerate_chunk(self, dim: Handle, x: i32, z: i32, user: u64) -> Result<(), Status> {
        let f = self.0.regenerate_chunk.ok_or(Status::TOO_OLD)?;
        let task = self.task(user);
        result(unsafe { f(dim, x, z, user, task.call, task.retired) })
    }
}

impl Registrar {
    /// 说好 `BlockChanges` 要哪些原因的变化，`causes` 是几个 `1 << CAUSE_*` 合起来。没说就一条都不来。
    /// 事件本身照常登记。不会因此停掉红石缓存。
    /// Choose which causes `BlockChanges` reports, as `1 << CAUSE_*` bits. Without this none arrive.
    /// The event itself is registered as usual. The redstone cache keeps working.
    pub fn watch_blocks(&self, causes: u32) -> Result<(), Status> {
        let f = self.api.0.watch_blocks.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(causes) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chunk_copy_reads_packed_and_uniform_sections() {
        // 5 位一格，一个字放 12 格，剩 4 位空着。 / Five bits, twelve cells per word, four bits spare.
        let palette: Vec<u64> = (0..32).map(|state| 100 + state).collect();
        let entry = |cell: usize| (cell * 7 % 32) as u64;
        let mut data = vec![0u64; 4096usize.div_ceil(12)];
        for cell in 0..4096 {
            data[cell / 12] |= entry(cell) << (cell % 12 * 5);
        }
        let only = [9u64];
        let sections = [
            abi::SectionView {
                palette: only.as_ptr(),
                palette_count: 1,
                ..Default::default()
            },
            abi::SectionView {
                palette: palette.as_ptr(),
                palette_count: 32,
                bits: 5,
                data: data.as_ptr(),
                data_count: data.len() as u32,
                ..Default::default()
            },
        ];
        let heightmaps: Vec<i32> = (0..1024).collect();
        let nbt = [10, 0];
        let entities = [abi::BlockEntityView {
            pos: abi::BlockPos {
                x: -30,
                y: -40,
                z: 5,
            },
            kind: 3,
            nbt: abi::Bytes::borrowed(&nbt),
        }];
        let view = abi::ChunkView {
            size: size_of::<abi::ChunkView>() as u32,
            x: -2,
            z: 0,
            min_section: -4,
            sections: sections.as_ptr(),
            section_count: 2,
            heightmaps: heightmaps.as_ptr(),
            block_entities: entities.as_ptr(),
            block_entity_count: 1,
            entity_count: 6,
            ..Default::default()
        };
        let chunk = unsafe { ChunkCopy::from_abi(&view) }.unwrap().unwrap();
        assert_eq!((chunk.position(), chunk.heights()), ((-2, 0), -64..-32));
        for (x, y, z) in [(-32, -48, 0), (-17, -33, 15), (-20, -41, 9)] {
            let cell = ((y & 15) * 256 + (z & 15) * 16 + (x & 15)) as usize;
            assert_eq!(chunk.block(x, y, z), Some(100 + entry(cell)), "{x} {y} {z}");
        }
        assert_eq!(chunk.block(3, -64, 3), Some(9));
        assert_eq!(
            (chunk.block(0, -65, 0), chunk.block(0, -32, 0)),
            (None, None)
        );
        assert_eq!(chunk.height(1, -31, 2), Some(256 + 33));
        assert_eq!(chunk.height(4, 0, 0), None);
        let found: Vec<_> = chunk.block_entities().collect();
        assert_eq!(found[0].1, 3);
        assert_eq!(found[0].2, Ok(Tag::Compound(Vec::new())));
        assert_eq!(chunk.entity_count(), 6);
        assert!(
            unsafe { ChunkCopy::from_abi(std::ptr::null()) }
                .unwrap()
                .is_none()
        );
    }
}
