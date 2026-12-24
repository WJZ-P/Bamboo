//! 1.4 的实体数据、射线、传送、骑乘，和战斗事件里能改的。
//! 1.4 entity data, rays, teleports and riding, and what combat events let you change.
use super::ok;
use crate::{DataTarget, ItemCopy, Location, Status, Tag, Velocity, bindings};

/// 和 `/summon` 一样按 NBT 生成，`Passengers` 也行；照发 `EntitySpawn`。
/// Spawn from NBT the way `/summon` does, `Passengers` included, asking `EntitySpawn`.
pub fn spawn_entity_data(
    kind: i32,
    at: Location,
    yaw: f32,
    pitch: f32,
    data: &Tag,
) -> Result<u64, Status> {
    let data = data.encode()?;
    ok(bindings::spawn_entity_data(kind, at, yaw, pitch, &data))
}
/// 实体的完整 NBT，和 `/data get entity` 一样；玩家是 `INVALID`。
/// An entity's full NBT as in `/data get entity`; `INVALID` for players.
pub fn entity_data(entity: u64) -> Result<Tag, Status> {
    Tag::decode(&ok(bindings::entity_data(entity))?)
}
/// 把这几个字段合并进去，和 `/data merge entity` 一样；UUID、位置和乘客改不了。
/// Merge fields as `/data merge entity` does; UUID, position and passengers stay.
pub fn merge_entity_data(entity: u64, data: &Tag) -> Result<(), Status> {
    ok(bindings::merge_entity_data(entity, &data.encode()?))
}
/// 非玩家实体的朝向，`None` 不改。 / Rotation of a non-player entity; `None` keeps a value.
pub fn set_entity_rotation(
    entity: u64,
    yaw: Option<f32>,
    pitch: Option<f32>,
    head_yaw: Option<f32>,
) -> Result<(), Status> {
    let [yaw, pitch, head_yaw] = [yaw, pitch, head_yaw].map(|v| v.unwrap_or(f32::NAN));
    ok(bindings::set_entity_rotation(entity, yaw, pitch, head_yaw))
}
/// 线段上第一个方块，没打中是 `None`；`flags` 是 `RAY_*`。
/// The first block on a segment, `None` on a miss; `flags` holds `RAY_*`.
pub fn raycast_block(
    from: Location,
    to: Location,
    flags: u32,
) -> Result<Option<bindings::BlockHit>, Status> {
    let hit = ok(bindings::raycast_block(from, to, flags))?;
    Ok((hit.face >= 0).then_some(hit))
}
/// 传送玩家或实体，跨岛跨维度都行；`TELEPORT_*` 可以连坐骑、牵着的一起带走。落地后在那座岛上
/// `on_task`，搬不了时整件取消并 `on_retired`。
///
/// Teleport a player or entity across islands and dimensions; `TELEPORT_*` can bring mounts and
/// leashed mobs. `on_task` runs on the arrival island; when it cannot be done nothing moves and
/// `on_retired` runs.
pub fn teleport(
    who: DataTarget,
    to: Location,
    yaw: f32,
    pitch: f32,
    flags: u32,
    user: u64,
) -> Result<(), Status> {
    ok(bindings::teleport(who, to, yaw, pitch, flags, user))
}
/// 骑上去，`None` 下来；玩家和实体都行。 / Mount a vehicle, `None` to dismount; players too.
pub fn mount(rider: DataTarget, vehicle: Option<u64>) -> Result<(), Status> {
    ok(bindings::mount(rider, vehicle.unwrap_or(0)))
}
/// 19、29、30、44、206 里攻击用的那件物品；弹射物是发射时那件。没有是 `NOT_FOUND`。
/// The weapon in events 19, 29, 30, 44 and 206, as fired for projectiles; `NOT_FOUND` if none.
pub fn event_weapon() -> Result<ItemCopy, Status> {
    ok(bindings::event_weapon()).map(ItemCopy)
}
/// 换掉 `EntityKnockback` 的击退或 `PlayerVelocity` 的速度，每轴不超过 ±10。
/// Replace the vector of `EntityKnockback` or `PlayerVelocity`, within 10 on each axis.
pub fn set_event_vector(by: Velocity) -> Result<(), Status> {
    ok(bindings::set_event_vector(by.x, by.y, by.z))
}
