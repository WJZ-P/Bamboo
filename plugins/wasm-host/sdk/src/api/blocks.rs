//! 1.4 的批量写方块、结构模板、地图画，和按坐标给人看的反馈。
//! 1.4 bulk block writes, structures, map pictures and feedback at a position.
use super::ok;
use crate::{Area, Location, Status, abi, bindings};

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

/// 名单里一个人都没有时谁也不给看；宿主把空名单当成附近的人。
/// An empty audience means nobody, while the host reads an empty list as everyone near.
fn audience(viewers: Option<&[u64]>) -> Option<&[u64]> {
    match viewers {
        Some([]) => None,
        Some(viewers) => Some(viewers),
        None => Some(&[]),
    }
}
/// 在一组点上放粒子，`options` 写法同 `/particle`，`viewers` 是 `None` 时给附近的人；`force` 时远处和
/// 关了粒子的人也看得见。
///
/// Particles at a set of points, `options` as in `/particle`, `None` viewers for everyone near;
/// `force` reaches distant viewers and those with particles turned down.
pub fn particles_at(
    dim: u64,
    options: &str,
    points: &[bindings::ParticlePoint],
    viewers: Option<&[u64]>,
    force: bool,
) -> Result<(), Status> {
    let Some(viewers) = audience(viewers) else {
        return Ok(());
    };
    let flags = if force { abi::PARTICLE_FORCE } else { 0 };
    ok(bindings::particles_at(dim, options, points, viewers, flags))
}
/// 在一个位置放声音，资源包里的名字也行；`source` 是 `SOURCE_*`，音调 0–2，`viewers` 同上。
/// Play a sound at a position, resource pack names included; `source` is `SOURCE_*`, pitch 0-2,
/// `viewers` as above.
pub fn sound_at(
    at: Location,
    sound: &str,
    source: u8,
    volume: f32,
    pitch: f32,
    viewers: Option<&[u64]>,
) -> Result<(), Status> {
    let Some(viewers) = audience(viewers) else {
        return Ok(());
    };
    ok(bindings::sound_at(
        at, sound, source, volume, pitch, viewers,
    ))
}

/// 写一整片，顺序和 [`snapshot_blocks`](super::snapshot_blocks) 一样（x 最快，再 z，再 y）；`None`
/// 的格不动。返回变了的格数。
///
/// Write a box in the order of [`snapshot_blocks`](super::snapshot_blocks) (x fastest, then z, then
/// y), skipping `None` cells. Returns how many changed.
pub fn write_area(area: Area, states: &[Option<u64>], edit: u32) -> Result<u32, Status> {
    ok(bindings::write_area(area, states, edit))
}
/// 写零散的格，一次最多 4096；不在本岛、没加载的跳过，返回真写了的格数。
/// Write scattered cells, at most 4096; foreign and unloaded ones are skipped. Returns how many were
/// written.
pub fn write_blocks(dim: u64, cells: &[bindings::BlockWrite], edit: u32) -> Result<u32, Status> {
    ok(bindings::write_blocks(dim, cells, edit))
}

/// 抓一片，整片都要在本岛；`entities` 时带上实体。模板所有实例共用，用完
/// [`free_structure`](super::free_structure)。
///
/// Capture a box that lies entirely on this island, with its entities when `entities`. Every
/// instance can use the structure; finish with [`free_structure`](super::free_structure).
pub fn capture_structure(area: Area, entities: bool) -> Result<u64, Status> {
    let flags = if entities { abi::CAPTURE_ENTITIES } else { 0 };
    ok(bindings::capture_structure(area, flags))
}
/// 放下模板。缺省分几刻写、区块自己加载，写完 `on_task`；带 `PLACE_NOW` 时当场写完再返回，没有回调。
/// Place a structure. By default it is spread over ticks, loads its own chunks and ends with
/// `on_task`; with `PLACE_NOW` it is done on return, without a callback.
pub fn place_structure(structure: u64, spec: bindings::PlaceSpec, user: u64) -> Result<(), Status> {
    ok(bindings::place_structure(structure, spec, user))
}

/// 画给所有人看，存盘。颜色是官方调色板 0–247，一格一个字节，先横后竖。
/// Paint a map for everyone and keep it in the save. Colors are the vanilla palette 0-247, one byte
/// per pixel, row by row.
pub fn paint_map(id: i32, at: MapRect, colors: &[u8]) -> Result<(), Status> {
    ok(bindings::paint_map(
        id, at.x, at.y, at.width, at.height, colors,
    ))
}
/// 只画给一个人看，不存盘。 / Paint it for one player only, without saving.
pub fn send_map(player: u64, id: i32, at: MapRect, colors: &[u8]) -> Result<(), Status> {
    let MapRect {
        x,
        y,
        width,
        height,
    } = at;
    ok(bindings::send_map(player, id, x, y, width, height, colors))
}

/// 在后台读一块，从 [`Plugin::on_chunk`](crate::Plugin::on_chunk) 拿到一份副本。`flags` 是 `READ_*`；同时
/// 最多等 256 块，要得多会分几刻到。这一块在手里时抄的是调用那一刻的，岛上只花抄的时间，每个方块实体
/// 约 0.15 µs。
///
/// Read a chunk in the background and receive a copy in
/// [`Plugin::on_chunk`](crate::Plugin::on_chunk). `flags` holds `READ_*`; at most 256 at once, and
/// many may arrive over several ticks. When the chunk is at hand the copy is of the moment of the
/// call and only taking it uses island time, about 0.15 µs per block entity.
pub fn read_chunk(dim: u64, x: i32, z: i32, flags: u32, user: u64) -> Result<(), Status> {
    ok(bindings::read_chunk(dim, x, z, flags, user))
}
/// 没人看着时丢掉这一块，下次加载重新生成，箱子里的东西和实体一起没了。做完 `on_task`；有人看着、有票
/// 时进 `on_retired`，原样不动。
///
/// Discard a chunk while nobody watches it, so it generates anew; items in containers and entities go
/// with it. Ends with `on_task`, or with `on_retired` and nothing changed when it is watched or
/// ticketed.
pub fn regenerate_chunk(dim: u64, x: i32, z: i32, user: u64) -> Result<(), Status> {
    ok(bindings::regenerate_chunk(dim, x, z, user))
}
