//! 1.4 的方块、模板、群系、地图，和按坐标给人看的反馈。
//! 1.4 blocks, structures, biomes, maps and feedback shown at a position.
#![allow(clippy::too_many_arguments)]
use super::{
    CHUNK_VIEW, HookTable,
    anywhere::anywhere,
    args::{self, Receipt, Result, act, bits, check, counted, one, rows, run, sized},
    fault::traced,
};
use crate::abi::{self, Handle, Status};

const PLACE_SPEC_1_4: usize = std::mem::offset_of!(abi::PlaceSpec, clip_max) + 12;
/// 一次最多填、写这么多格。 / Cells in one fill or area write.
const FILL: u64 = 65_536;
/// 一次最多写这么多零散的格。 / Scattered cells in one write.
const SCATTERED: u32 = 4096;
/// 一份结构文件最多这么大，和每个插件的模板总额一样。
/// Size of one structure file, equal to a plugin's total structure quota.
const STRUCTURE: usize = 64 * 1024 * 1024;
/// 地图的边长。 / Map side.
const MAP: u16 = 128;
/// 地图调色板最后一个编号。 / Last map palette index.
const MAP_COLOR: u8 = 247;

/// `read_chunk` 的回调。拿着它读完以后交给 [`HookTable::chunk_view`]，停用或关服时交给
/// [`HookTable::forget_reader`]，恰好一次。等着的时候占插件的一个名额，和回执一样。
///
/// The callback of `read_chunk`; hand it to [`HookTable::chunk_view`] when done, or to
/// [`HookTable::forget_reader`] when its plugin is disabled or the server stops, exactly once. It
/// takes one of the plugin's places while waiting, like a receipt.
#[derive(Clone, Copy, Debug)]
pub struct ChunkReader {
    plugin: usize,
    call: abi::ChunkViewFn,
    user: u64,
}

impl ChunkReader {
    /// 要读的插件，装载序。 / Load index of the reading plugin.
    pub fn plugin(self) -> usize {
        self.plugin
    }
}

/// 地图上的一个矩形，已经在 128×128 以内。 / A rectangle on a map, within 128x128.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MapRect {
    /// 左。 / Left.
    pub x: u8,
    /// 上。 / Top.
    pub y: u8,
    /// 宽，至少 1。 / Width, at least 1.
    pub width: u8,
    /// 高，至少 1。 / Height, at least 1.
    pub height: u8,
}

defaults! {
    /// 契约七里写方块、模板、群系、地图，和二里的 `show_blocks`、`particles_at`、`sound_at`。
    /// 选区、状态编号、标志都已经查过；归属没查，有一列不归本岛就整个 `NOT_OWNED`、一格不写。
    ///
    /// Block writes, structures, biomes and maps of section 7 and the positional feedback of
    /// section 2. Boxes, states and flags are already validated, ownership is not: one foreign
    /// column makes the whole call `NOT_OWNED` with nothing written.
    pub trait BlocksContext(&mut self) {
        /// 转交。`BLOCK_UNCHANGED` 恢复真的。 / Forwarded. `BLOCK_UNCHANGED` restores the real block.
        fn show_blocks(plugin: usize, player: Handle, dim: Handle, cells: &[abi::BlockWrite]) -> ();
        /// `viewers` 是 `None` 时按官方距离找附近的人。 / `None` viewers means whoever is near by the vanilla distance.
        fn particles_at(dim: Handle, options: &str, points: &[abi::ParticlePoint], viewers: Option<&[Handle]>, force: bool) -> ();
        /// 同上。 / Same.
        fn sound_at(at: abi::Location, sound: &str, source: u8, volume: f32, pitch: f32, viewers: Option<&[Handle]>) -> ();
        /// 区域里的方块实体。 / Block entities in the box.
        fn block_entities_in(area: abi::Area) -> Vec<abi::BlockPos>;
        /// `only` 空着是不过滤。返回变了的格数。 / An empty `only` does not filter. Returns changed cells.
        fn fill_blocks(area: abi::Area, state: Handle, only: &[Handle], edit: u32) -> u32;
        /// 顺序同 `snapshot_blocks`，个数和选区一致。 / Ordered as `snapshot_blocks`, one per cell.
        fn write_area(area: abi::Area, states: &[Handle], edit: u32) -> u32;
        /// 不在手里、没加载的跳过，返回真写了的。 / Skips foreign and unloaded cells, returning those written.
        fn write_blocks(dim: Handle, cells: &[abi::BlockWrite], edit: u32) -> u32;
        /// 整片都要在本岛。 / The whole box must be on this island.
        fn capture_structure(plugin: usize, area: abi::Area, entities: bool) -> Handle;
        /// `receipt` 是 `None` 时就地写完（`PLACE_NOW`）。 / Without a receipt it finishes here (`PLACE_NOW`).
        fn place_structure(plugin: usize, structure: Handle, spec: abi::PlaceSpec, receipt: Option<Receipt>) -> ();
        /// 按 4×4×4 对齐。 / Aligned to 4x4x4 cells.
        fn set_biome(area: abi::Area, biome: u32) -> u32;
        /// 返回地图编号。 / Returns the map number.
        fn create_map() -> i32;
        /// 颜色已经查过，长度等于宽乘高。 / Colors are validated and fill the rectangle.
        fn paint_map(id: i32, at: MapRect, colors: &[u8]) -> ();
        /// 转交。 / Forwarded.
        fn send_map(player: Handle, id: i32, at: MapRect, colors: &[u8]) -> ();
        /// `flags` 是 `READ_*`。 / `flags` holds `READ_*`.
        fn read_chunk(dim: Handle, x: i32, z: i32, flags: u32, reader: ChunkReader) -> ();
        /// 没人看着时丢掉。 / Discards it while nobody watches.
        fn regenerate_chunk(dim: Handle, x: i32, z: i32, receipt: Receipt) -> ();
    }
}

defaults! {
    /// 任何线程都能查的方块资料和模板。模板按插件记，别人的编号返回 `NOT_FOUND`。
    /// Block facts and structures, readable on any thread. Structures belong to one plugin;
    /// another plugin's number is `NOT_FOUND`.
    pub trait BlocksAnywhere(&self): Send + Sync {
        /// 静态表。 / From the static tables.
        fn block_info(state: Handle) -> abi::BlockInfo;
        /// 顺时针几个 90°；镜像 0 不、1 左右、2 前后。 / Clockwise quarter turns; mirror 0 none, 1 left-right, 2 front-back.
        fn turn_state(state: Handle, rotation: u8, mirror: u8) -> Handle;
        /// 官方结构文件，压没压都认；数据版本比服务端新的 `TOO_OLD`。
        /// A vanilla structure file, gzipped or not; `TOO_OLD` for a newer data version.
        fn decode_structure(plugin: usize, file: &[u8]) -> Handle;
        /// 官方结构文件。 / A vanilla structure file.
        fn encode_structure(plugin: usize, structure: Handle) -> Vec<u8>;
        /// 概要。 / Its summary.
        fn structure_info(plugin: usize, structure: Handle) -> abi::StructureInfo;
        /// 放掉。 / Releases it.
        fn free_structure(plugin: usize, structure: Handle) -> ();
    }
}

impl HookTable {
    /// 在后台线程上把读到的区块交给插件，`None` 是没有这一块。
    /// Deliver a chunk on a background thread; `None` means there is none.
    ///
    /// # Safety
    /// 视图里的指针在调用期间有效。 / The view's pointers must stay valid for the call.
    pub unsafe fn chunk_view(&self, reader: ChunkReader, view: Option<&abi::ChunkView>) {
        self.frozen.plugins[reader.plugin].settled();
        self.callback(reader.plugin, CHUNK_VIEW, &mut (), None, || unsafe {
            (reader.call)(
                view.map_or(std::ptr::null(), std::ptr::from_ref),
                reader.user,
            )
        });
    }
}

impl HookTable {
    /// 不回调了，只还名额。 / Give the place back without a callback.
    pub fn forget_reader(&self, reader: ChunkReader) {
        self.frozen.plugins[reader.plugin].settled();
    }
}

/// 空指针是不指定，长度为零的列表是一个都没有。 / Null leaves it open; an empty list means nobody.
unsafe fn viewers<'a>(ptr: *const Handle, count: u32) -> Result<Option<&'a [Handle]>> {
    if ptr.is_null() {
        return check(count == 0, None, "the viewers are null with a count");
    }
    unsafe { args::list(ptr, count, args::ROWS) }.map(Some)
}

fn turn(rotation: u8, mirror: u8) -> Result<()> {
    check(
        rotation <= 3 && mirror <= 2,
        (),
        "rotations are 0 to 3, mirrors 0 to 2",
    )
}

fn edits(flags: u32) -> Result<u32> {
    bits(flags, abi::EDIT_ALL)
}

unsafe fn cells<'a>(
    ptr: *const abi::BlockWrite,
    count: u32,
    limit: u32,
) -> Result<&'a [abi::BlockWrite]> {
    let cells = unsafe { args::list(ptr, count, limit) }?;
    check(
        cells
            .iter()
            .all(|cell| args::state_or_unchanged(cell.state)),
        cells,
        "a cell has no such block state",
    )
}

/// 查过、不超过一次能写的格数。 / A valid box within the per-call limit.
fn small_area(area: abi::Area) -> Result<(abi::Area, u64)> {
    let (area, count) = args::area(area)?;
    if count > FILL {
        return Err(crate::fail!(REFUSED, "{count} cells, over {FILL} at once"));
    }
    Ok((area, count))
}

pub(crate) unsafe extern "C" fn show_blocks(
    player: Handle,
    dim: Handle,
    list: *const abi::BlockWrite,
    count: u32,
) -> Status {
    act(|ctx, plugin| {
        let cells = unsafe { cells(list, count, args::ROWS) }?;
        ctx.show_blocks(plugin, player, dim, cells)
    })
}
pub(crate) unsafe extern "C" fn particles_at(
    dim: Handle,
    options: abi::Str,
    points: *const abi::ParticlePoint,
    count: u32,
    to: *const Handle,
    to_count: u32,
    flags: u32,
) -> Status {
    act(|ctx, _| {
        let options = unsafe { args::text(options, 4096) }?;
        check(!options.is_empty(), (), "the particle is empty")?;
        let points = unsafe { args::list(points, count, args::ROWS) }?;
        for point in points {
            args::finite(&[point.x, point.y, point.z])?;
            args::finite(&[point.dx, point.dy, point.dz, point.speed].map(f64::from))?;
            check(point.count >= 0, (), "a particle count is negative")?;
        }
        let to = unsafe { viewers(to, to_count) }?;
        let force = bits(flags, abi::PARTICLE_FORCE)? != 0;
        ctx.particles_at(dim, options, points, to, force)
    })
}
pub(crate) unsafe extern "C" fn sound_at(
    at: abi::Location,
    sound: abi::Str,
    source: u8,
    volume: f32,
    pitch: f32,
    to: *const Handle,
    to_count: u32,
) -> Status {
    act(|ctx, _| {
        let at = args::place(at)?;
        let sound = unsafe { args::name(sound) }?;
        check(
            source <= abi::SOURCE_UI
                && volume.is_finite()
                && volume >= 0.
                && (0. ..=2.).contains(&pitch),
            (),
            "no such source, a negative volume, or a pitch outside 0 to 2",
        )?;
        let to = unsafe { viewers(to, to_count) }?;
        ctx.sound_at(at, sound, source, volume, pitch, to)
    })
}

pub(crate) unsafe extern "C" fn block_info(
    state: Handle,
    out: *mut abi::BlockInfo,
    size: u32,
) -> Status {
    unsafe {
        sized(out, size, || {
            let state = args::state(state)?;
            anywhere(|hooks, _| hooks.blocks().block_info(state))
        })
    }
}
pub(crate) unsafe extern "C" fn turn_state(
    state: Handle,
    rotation: u8,
    mirror: u8,
    out: *mut Handle,
) -> Status {
    unsafe {
        one(out, || {
            let state = args::state(state)?;
            turn(rotation, mirror)?;
            anywhere(|hooks, _| hooks.blocks().turn_state(state, rotation, mirror))
        })
    }
}
pub(crate) unsafe extern "C" fn block_entities_in(
    area: abi::Area,
    out: *mut abi::BlockPos,
    capacity: u32,
    count: *mut u32,
) -> Status {
    unsafe {
        rows(out, capacity, count, || {
            let (area, _) = args::area(area)?;
            run(|ctx, _| ctx.block_entities_in(area))
        })
    }
}
pub(crate) unsafe extern "C" fn fill_blocks(
    area: abi::Area,
    state: Handle,
    only: *const Handle,
    only_count: u32,
    edit: u32,
    changed: *mut u32,
) -> Status {
    unsafe {
        one(changed, || {
            let (area, _) = small_area(area)?;
            let state = args::state(state)?;
            let only = args::list(only, only_count, args::ROWS)?;
            only.iter()
                .try_for_each(|&state| args::state(state).map(drop))?;
            let edit = edits(edit)?;
            run(|ctx, _| ctx.fill_blocks(area, state, only, edit))
        })
    }
}
pub(crate) unsafe extern "C" fn write_area(
    area: abi::Area,
    states: *const Handle,
    count: u32,
    edit: u32,
    changed: *mut u32,
) -> Status {
    unsafe {
        one(changed, || {
            let (area, cells) = small_area(area)?;
            if u64::from(count) != cells {
                return Err(crate::fail!(
                    INVALID,
                    "{count} states for a box of {cells} cells"
                ));
            }
            let states = args::list(states, count, FILL as u32)?;
            check(
                states.iter().all(|&s| args::state_or_unchanged(s)),
                (),
                "a cell has no such block state",
            )?;
            let edit = edits(edit)?;
            run(|ctx, _| ctx.write_area(area, states, edit))
        })
    }
}
pub(crate) unsafe extern "C" fn write_blocks(
    dim: Handle,
    list: *const abi::BlockWrite,
    count: u32,
    edit: u32,
    written: *mut u32,
) -> Status {
    unsafe {
        one(written, || {
            let cells = cells(list, count, SCATTERED)?;
            let edit = edits(edit)?;
            run(|ctx, _| ctx.write_blocks(dim, cells, edit))
        })
    }
}

pub(crate) unsafe extern "C" fn capture_structure(
    area: abi::Area,
    flags: u32,
    out: *mut Handle,
) -> Status {
    unsafe {
        one(out, || {
            let (area, _) = args::area(area)?;
            let entities = bits(flags, abi::CAPTURE_ENTITIES)? != 0;
            run(|ctx, plugin| ctx.capture_structure(plugin, area, entities))
        })
    }
}
pub(crate) unsafe extern "C" fn decode_structure(file: abi::Bytes, out: *mut Handle) -> Status {
    unsafe {
        one(out, || {
            let file = args::bytes(file, STRUCTURE)?;
            check(!file.is_empty(), (), "the file is empty")?;
            anywhere(|hooks, plugin| hooks.blocks().decode_structure(plugin, file))
        })
    }
}
pub(crate) unsafe extern "C" fn encode_structure(
    structure: Handle,
    out: *mut abi::TextBuffer,
) -> Status {
    unsafe {
        args::blob(out, || {
            anywhere(|hooks, plugin| hooks.blocks().encode_structure(plugin, structure))
        })
    }
}
pub(crate) unsafe extern "C" fn structure_info(
    structure: Handle,
    out: *mut abi::StructureInfo,
    size: u32,
) -> Status {
    unsafe {
        sized(out, size, || {
            anywhere(|hooks, plugin| hooks.blocks().structure_info(plugin, structure))
        })
    }
}
pub(crate) extern "C" fn free_structure(structure: Handle) -> Status {
    traced!(args::status(anywhere(|hooks, plugin| {
        hooks.blocks().free_structure(plugin, structure)
    })))
}
pub(crate) unsafe extern "C" fn place_structure(
    structure: Handle,
    spec: *const abi::PlaceSpec,
    user: u64,
    done: Option<abi::TaskFn>,
    retired: Option<abi::TaskFn>,
) -> Status {
    act(|ctx, plugin| {
        let spec = unsafe { args::sized_input(spec, PLACE_SPEC_1_4) }?;
        edits(spec.edit)?;
        bits(
            spec.flags,
            abi::PLACE_CLEAR_ENTITIES
                | abi::PLACE_ENTITIES
                | abi::PLACE_SKIP_AIR
                | abi::PLACE_NOW
                | abi::PLACE_CLIP,
        )?;
        turn(spec.rotation, spec.mirror)?;
        if spec.flags & abi::PLACE_CLIP != 0 {
            args::area(abi::Area {
                dimension: spec.dimension,
                min: spec.clip_min,
                max: spec.clip_max,
            })?;
        }
        // 就地写完的没有回执，给了也不调。 / Placing now has no receipt; one given is never called.
        if spec.flags & abi::PLACE_NOW != 0 {
            return ctx.place_structure(plugin, structure, spec, None);
        }
        Receipt::give(plugin, user, done, retired, |receipt| {
            ctx.place_structure(plugin, structure, spec, Some(receipt))
        })
    })
}
pub(crate) unsafe extern "C" fn set_biome(
    area: abi::Area,
    biome: u32,
    changed: *mut u32,
) -> Status {
    unsafe {
        one(changed, || {
            let (area, _) = args::area(area)?;
            run(|ctx, _| ctx.set_biome(area, biome))
        })
    }
}

/// 矩形和颜色一起查。 / Check a rectangle with its colors.
unsafe fn picture<'a>(
    [x, y, width, height]: [u8; 4],
    colors: abi::Bytes,
) -> Result<(MapRect, &'a [u8])> {
    let size = usize::from(width) * usize::from(height);
    let fits = |start: u8, length: u8| u16::from(start) + u16::from(length) <= MAP;
    check(
        size != 0 && fits(x, width) && fits(y, height),
        (),
        "the rectangle is empty or leaves the 128x128 map",
    )?;
    let colors = unsafe { args::bytes(colors, size) }?;
    check(
        colors.len() == size && colors.iter().all(|&color| color <= MAP_COLOR),
        (),
        "the colors do not fill the rectangle, or one is over 247",
    )?;
    let rect = MapRect {
        x,
        y,
        width,
        height,
    };
    Ok((rect, colors))
}
pub(crate) unsafe extern "C" fn create_map(id: *mut i32) -> Status {
    unsafe { one(id, || run(|ctx, _| ctx.create_map())) }
}
pub(crate) unsafe extern "C" fn paint_map(
    id: i32,
    x: u8,
    y: u8,
    w: u8,
    h: u8,
    colors: abi::Bytes,
) -> Status {
    act(|ctx, _| {
        check(id >= 0, (), "the map number is negative")?;
        let (at, colors) = unsafe { picture([x, y, w, h], colors) }?;
        ctx.paint_map(id, at, colors)
    })
}
pub(crate) unsafe extern "C" fn send_map(
    player: Handle,
    id: i32,
    x: u8,
    y: u8,
    w: u8,
    h: u8,
    colors: abi::Bytes,
) -> Status {
    act(|ctx, _| {
        check(id >= 0, (), "the map number is negative")?;
        let (at, colors) = unsafe { picture([x, y, w, h], colors) }?;
        ctx.send_map(player, id, at, colors)
    })
}

pub(crate) unsafe extern "C" fn watch_blocks(causes: u32) -> Status {
    traced!(args::status(args::loading(|frame| {
        // 每个 CAUSE_* 一位，第 0 位没有意思。 / One bit per CAUSE_*; bit 0 means nothing.
        let known = (2u32 << abi::CAUSE_COMMAND) - 2;
        check(causes != 0, (), "no cause is asked for")?;
        // 分几次说的都算。 / Asking several times adds up.
        frame.causes |= bits(causes, known)?;
        Ok(())
    })))
}
pub(crate) unsafe extern "C" fn read_chunk(
    dim: Handle,
    x: i32,
    z: i32,
    flags: u32,
    call: Option<abi::ChunkViewFn>,
    user: u64,
) -> Status {
    act(|ctx, plugin| {
        args::chunk(x, z)?;
        let flags = bits(flags, abi::READ_FROM_DISK | abi::READ_GENERATE)?;
        let call =
            call.ok_or_else(|| crate::fail!(INVALID, "there is no function to hand the chunk to"))?;
        counted(|| ctx.read_chunk(dim, x, z, flags, ChunkReader { plugin, call, user }))
    })
}
pub(crate) extern "C" fn regenerate_chunk(
    dim: Handle,
    x: i32,
    z: i32,
    user: u64,
    done: Option<abi::TaskFn>,
    retired: Option<abi::TaskFn>,
) -> Status {
    act(|ctx, plugin| {
        args::chunk(x, z)?;
        Receipt::give(plugin, user, done, retired, |receipt| {
            ctx.regenerate_chunk(dim, x, z, receipt)
        })
    })
}

#[cfg(test)]
#[allow(unused_unsafe)]
mod tests {
    use super::{
        super::{
            TASK,
            probe::{done, judge, str, table},
        },
        *,
    };
    use mc_bamboo_data::blocks::TOTAL_STATES;
    use std::{
        ptr::{null, null_mut},
        sync::atomic::Ordering::SeqCst,
    };

    unsafe extern "C" fn chunk(view: *const abi::ChunkView, user: u64) -> Status {
        let x = unsafe { view.as_ref() }.map(|view| view.x);
        SEEN.set((x, user));
        assert_eq!(unsafe { create_map(&mut 0) }, Status::NO_CONTEXT);
        Status::OK
    }
    thread_local! { static SEEN: std::cell::Cell<(Option<i32>, u64)> = const { std::cell::Cell::new((None, 0)) }; }

    #[test]
    fn arguments_are_checked_before_the_game_sees_them() {
        let cube = |min: i32, max: i32| abi::Area {
            dimension: 0,
            min: abi::BlockPos {
                x: min,
                y: min,
                z: min,
            },
            max: abi::BlockPos {
                x: max,
                y: max,
                z: max,
            },
        };
        let two = cube(0, 2);
        let states = [0u64, abi::BLOCK_UNCHANGED, 1, 1, 1, 1, 1, 1, 1];
        let unknown = [u64::from(TOTAL_STATES); 8];
        let cell = abi::BlockWrite::default();
        let odd = abi::BlockWrite {
            state: u64::from(TOTAL_STATES),
            ..cell
        };
        let spec = abi::PlaceSpec {
            size: size_of::<abi::PlaceSpec>() as u32,
            ..Default::default()
        };
        let now = abi::PlaceSpec {
            flags: abi::PLACE_NOW,
            ..spec
        };
        let clipped = abi::PlaceSpec {
            flags: abi::PLACE_CLIP,
            ..spec
        };
        let turned = abi::PlaceSpec {
            rotation: 4,
            ..spec
        };
        let point = abi::ParticlePoint::default();
        let dust = abi::ParticlePoint {
            dx: f32::NAN,
            ..point
        };
        let fewer = abi::ParticlePoint { count: -1, ..point };
        let at = abi::Location::default();
        let to = 1u64;
        let (mut handle, mut number, mut count, mut id) = (0u64, 0u32, 0u32, 0i32);
        let handle: *mut Handle = &mut handle;
        let number: *mut u32 = &mut number;
        let count: *mut u32 = &mut count;
        let id: *mut i32 = &mut id;
        let (mut info, mut summary) = (abi::BlockInfo::default(), abi::StructureInfo::default());
        let info: *mut abi::BlockInfo = &mut info;
        let summary: *mut abi::StructureInfo = &mut summary;
        let mut buffer = abi::TextBuffer::default();
        let buffer: *mut abi::TextBuffer = &mut buffer;
        let paint = abi::Bytes::borrowed(&[0, 247]);
        let loud = abi::Bytes::borrowed(&[0, 248]);
        let edge = 1_875_000;
        judge!(Some(TASK), passes {
            show_blocks(1, 0, &cell, 1);
            show_blocks(1, 0, null(), 0);
            particles_at(0, str("minecraft:flame"), &point, 1, null(), 0, 1);
            particles_at(0, str("minecraft:flame"), &point, 1, &to, 1, 0);
            sound_at(at, str("minecraft:block.bell.use"), 10, 1., 2., null(), 0);
            block_info(0, info, 40);
            turn_state(1, 3, 2, handle);
            block_entities_in(two, null_mut(), 0, count);
            fill_blocks(two, 1, null(), 0, 7, number);
            fill_blocks(two, 1, states[2..].as_ptr(), 2, 0, number);
            write_area(two, states.as_ptr(), 8, 0, number);
            write_blocks(0, &cell, 1, 7, number);
            capture_structure(two, 1, handle);
            decode_structure(paint, handle);
            encode_structure(1, buffer);
            structure_info(1, summary, 40);
            free_structure(1);
            place_structure(1, &spec, 0, Some(done), Some(done));
            place_structure(1, &now, 0, None, None);
            set_biome(two, 0, number);
            create_map(id);
            paint_map(0, 126, 127, 2, 1, paint);
            send_map(1, 0, 0, 0, 1, 2, paint);
            read_chunk(0, -edge, edge - 1, 3, Some(chunk), 0);
            regenerate_chunk(0, 0, 0, 0, Some(done), Some(done));
        } fails {
            show_blocks(1, 0, &odd, 1);
            show_blocks(1, 0, null(), 1);
            show_blocks(1, 0, &cell, 1025);
            particles_at(0, str(""), &point, 1, null(), 0, 0);
            particles_at(0, str("a"), &dust, 1, null(), 0, 0);
            particles_at(0, str("a"), &fewer, 1, null(), 0, 0);
            particles_at(0, str("a"), &point, 1, null(), 1, 0);
            particles_at(0, str("a"), &point, 1, null(), 0, 2);
            sound_at(at, str(""), 0, 1., 1., null(), 0);
            sound_at(at, str("a"), 11, 1., 1., null(), 0);
            sound_at(at, str("a"), 0, f32::NAN, 1., null(), 0);
            sound_at(at, str("a"), 0, 1., 2.5, null(), 0);
            block_info(u64::from(TOTAL_STATES), info, 40);
            block_info(0, info, 0);
            turn_state(1, 4, 0, handle);
            turn_state(1, 0, 3, handle);
            block_entities_in(cube(0, 0), null_mut(), 0, count);
            fill_blocks(two, abi::BLOCK_UNCHANGED, null(), 0, 0, number);
            fill_blocks(two, 1, unknown.as_ptr(), 1, 0, number);
            fill_blocks(two, 1, null(), 0, 8, number);
            fill_blocks(two, 1, null(), 0, 0, null_mut());
            write_area(two, states.as_ptr(), 9, 0, number);
            write_area(two, unknown.as_ptr(), 8, 0, number);
            write_blocks(0, &cell, 4097, 0, number);
            capture_structure(two, 2, handle);
            decode_structure(abi::Bytes::default(), handle);
            encode_structure(1, null_mut());
            structure_info(1, null_mut(), 40);
            place_structure(1, &spec, 0, Some(done), None);
            place_structure(1, &clipped, 0, Some(done), Some(done));
            place_structure(1, &turned, 0, Some(done), Some(done));
            place_structure(1, null(), 0, Some(done), Some(done));
            create_map(null_mut());
            paint_map(-1, 0, 0, 2, 1, paint);
            paint_map(0, 127, 0, 2, 1, paint);
            paint_map(0, 0, 0, 1, 1, paint);
            paint_map(0, 0, 0, 0, 1, abi::Bytes::default());
            send_map(1, 0, 0, 0, 2, 1, loud);
            read_chunk(0, edge, 0, 0, Some(chunk), 0);
            read_chunk(0, 0, 0, 4, Some(chunk), 0);
            read_chunk(0, 0, 0, 0, None, 0);
            regenerate_chunk(0, 0, 0, 0, None, None);
        });
        assert_eq!(unsafe { watch_blocks(2) }, Status::NO_CONTEXT);
        super::super::probe::loading(|| {
            for cause in [abi::CAUSE_PLAYER, abi::CAUSE_COMMAND] {
                assert_eq!(unsafe { watch_blocks(1 << cause) }, Status::OK);
            }
        });
        judge!(None, passes {} fails {
            watch_blocks(0);
            watch_blocks(1);
            watch_blocks(2 << abi::CAUSE_COMMAND);
        });
        super::super::probe::inside(TASK, &mut (), || {
            // 太大是「不肯」，不是写错了。 / Too large is a refusal, not a mistake.
            let large = cube(0, 41);
            let status = unsafe { fill_blocks(large, 1, null(), 0, 0, number) };
            assert_eq!(status, Status::REFUSED);
        });
    }

    #[test]
    fn a_chunk_reaches_its_reader_without_a_world() {
        let reader = ChunkReader {
            plugin: 0,
            call: chunk,
            user: 9,
        };
        let table = table();
        let waiting = &table.plugins()[0].pending;
        waiting.store(2, SeqCst);
        let view = abi::ChunkView {
            size: size_of::<abi::ChunkView>() as u32,
            x: -3,
            ..Default::default()
        };
        unsafe { table.chunk_view(reader, Some(&view)) };
        assert_eq!(SEEN.get(), (Some(-3), 9));
        unsafe { table.chunk_view(reader, None) };
        assert_eq!(SEEN.get(), (None, 9));
        assert_eq!(
            waiting.load(SeqCst),
            0,
            "each delivery gives its place back"
        );
    }
}
