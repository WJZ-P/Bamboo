//! 宿主函数。每个函数对应 C ABI 函数表里的同名入口，访问权限由调用时所在的线程决定：
//! 不归当前线程的目标返回 [`Status::NOT_OWNED`]。
//!
//! Host functions, each matching the C ABI table entry of the same name. The calling
//! thread decides access: targets it does not own return [`Status::NOT_OWNED`].
use crate::{
    BlockPos, DataTarget, Item, ItemCopy, Location, PlayerDetails, Status, Uuid, WorldCounts,
    bindings,
};

fn ok<T>(result: Result<T, i32>) -> Result<T, Status> {
    result.map_err(Status)
}

/// 写一行日志，前面带插件 id。每行最多 4096 字节，写得太快的会被丢弃。
/// Write one log line prefixed with the plugin id. Lines are cut at 4096 bytes and
/// dropped when written too fast.
pub fn log(level: u8, text: &str) {
    let _ = bindings::log(level, text);
}
/// 玩家资料。 / Player information.
pub fn player(player: u64) -> Result<PlayerDetails, Status> {
    ok(bindings::player_info(player))
}
/// 玩家名字。 / Player name.
pub fn player_name(player: u64) -> Result<String, Status> {
    ok(bindings::player_name(player))
}
/// 发纯文本，零句柄广播。 / Send plain text; a zero handle broadcasts.
pub fn message(player: u64, text: &str) -> Result<(), Status> {
    ok(bindings::message(player, text, false))
}
/// 发 JSON 文本组件，零句柄广播。 / Send a JSON text component; a zero handle broadcasts.
pub fn message_json(player: u64, json: &str) -> Result<(), Status> {
    ok(bindings::message(player, json, true))
}
/// 显示标题和副标题。 / Show a title and subtitle.
pub fn title(player: u64, title: &str, subtitle: &str) -> Result<(), Status> {
    ok(bindings::title(player, title, subtitle))
}
/// 在物品栏上方显示一行字。 / Show a line above the hotbar.
pub fn action_bar(player: u64, text: &str) -> Result<(), Status> {
    ok(bindings::action_bar(player, text))
}
/// 玩家生命值。 / Player health.
pub fn health(player: u64) -> Result<f32, Status> {
    ok(bindings::health(player))
}
/// 读背包格，空格的数量为零。 / Read an inventory slot; empty slots have a zero count.
pub fn inventory_slot(player: u64, slot: i32) -> Result<Item, Status> {
    ok(bindings::inventory_slot(player, slot))
}
/// 写背包格。 / Write an inventory slot.
pub fn set_inventory_slot(player: u64, slot: i32, value: Item) -> Result<(), Status> {
    ok(bindings::set_inventory_slot(player, slot, value))
}
/// 读本岛的方块状态。 / Read a block state owned by this island.
pub fn read_block(dimension: u64, pos: BlockPos) -> Result<u64, Status> {
    ok(bindings::read_block(dimension, pos))
}
/// 写本岛的方块状态。 / Write a block state owned by this island.
pub fn write_block(dimension: u64, pos: BlockPos, state: u64) -> Result<(), Status> {
    ok(bindings::write_block(dimension, pos, state))
}
/// 按注册名查方块的默认状态，`stone` 就是 `minecraft:stone`。这个和 [`block_name`]、
/// [`parse_state`]、[`format_state`]、[`registry_id`]、[`registry_key`] 查的是编在程序里的表，
/// `load` 和每种回调里都能用。
///
/// Find a block's default state; `stone` means `minecraft:stone`. This, [`block_name`],
/// [`parse_state`], [`format_state`], [`registry_id`] and [`registry_key`] look into compiled-in
/// tables, so they work in `load` and in every callback.
pub fn find_block(name: &str) -> Result<u64, Status> {
    ok(bindings::find_block(name))
}
/// 方块状态的注册名。 / Registry name of a block state.
pub fn block_name(state: u64) -> Result<String, Status> {
    ok(bindings::block_name(state))
}
/// 当前游戏刻。 / The current game tick.
pub fn game_tick() -> Result<i64, Status> {
    ok(bindings::game_tick())
}
/// 在主控线程延时执行。 / Run on the coordinator after a delay.
pub fn run_global(delay: u32, user: u64) -> Result<(), Status> {
    ok(bindings::run_global(delay, user))
}
/// 在持有该区块的岛上延时执行。 / Run on the island owning a chunk after a delay.
pub fn run_at(
    dimension: u64,
    chunk_x: i32,
    chunk_z: i32,
    delay: u32,
    user: u64,
) -> Result<(), Status> {
    ok(bindings::run_at(dimension, chunk_x, chunk_z, delay, user))
}
/// 跟随玩家延时执行；玩家下线时改调 `on_retired`。
/// Run with a player after a delay; `on_retired` runs instead once they leave.
pub fn run_on_player(uuid: Uuid, delay: u32, user: u64) -> Result<(), Status> {
    ok(bindings::run_on_player(uuid, delay, user))
}
/// 跟随实体延时执行。 / Run with an entity after a delay.
pub fn run_on_entity(uuid: Uuid, delay: u32, user: u64) -> Result<(), Status> {
    ok(bindings::run_on_entity(uuid, delay, user))
}
/// 在全部岛停放时延时执行。 / Run after a delay while every island is parked.
pub fn run_exclusive(delay: u32, user: u64) -> Result<(), Status> {
    ok(bindings::run_exclusive(delay, user))
}
/// 请求传送；到达后带玩家句柄调 `on_task`，作废时调 `on_retired`。
/// Request a teleport; `on_task` runs on arrival and `on_retired` if it is dropped.
pub fn request_teleport(
    player: u64,
    location: Location,
    yaw: f32,
    pitch: f32,
    user: u64,
) -> Result<(), Status> {
    ok(bindings::request_teleport(
        player, location, yaw, pitch, user,
    ))
}
/// 全服玩家、实体和已加载区块数。 / Server-wide player, entity and loaded chunk counts.
pub fn world_stats() -> Result<WorldCounts, Status> {
    ok(bindings::world_stats())
}
/// 取得一张区块加载票。 / Acquire a chunk loading ticket.
pub fn acquire_chunk_ticket(dimension: u64, chunk_x: i32, chunk_z: i32) -> Result<u64, Status> {
    ok(bindings::acquire_chunk_ticket(dimension, chunk_x, chunk_z))
}
/// 交回本插件取得的加载票。 / Release a ticket this plugin acquired.
pub fn release_chunk_ticket(ticket: u64) -> Result<(), Status> {
    ok(bindings::release_chunk_ticket(ticket))
}
/// 读本岛的插件槽，没写过时为 `None`。
/// Read this island's plugin slot, `None` when unset.
pub fn island_value(slot: u64) -> Result<Option<String>, Status> {
    match bindings::island_value(slot) {
        Ok(value) => Ok(Some(value)),
        Err(status) if status == Status::NOT_FOUND.0 => Ok(None),
        Err(status) => Err(Status(status)),
    }
}
/// 写本岛的插件槽。 / Write this island's plugin slot.
pub fn set_island_value(slot: u64, value: &str) -> Result<(), Status> {
    ok(bindings::set_island_value(slot, value))
}
/// 从玩家背包或方块容器取一份独立的物品副本，只在本次回调内有效。
/// Take a detached stack copy from a player or block container, valid for this callback.
pub fn copy_slot(target: DataTarget, slot: i32) -> Result<ItemCopy, Status> {
    ok(bindings::item_from_slot(target, slot)).map(ItemCopy)
}
/// 用完整副本覆盖一格。 / Overwrite a slot with a complete copy.
pub fn write_slot(target: DataTarget, slot: i32, item: ItemCopy) -> Result<(), Status> {
    ok(bindings::item_to_slot(target, slot, item.0))
}
/// 按种类和数量创建物品副本。 / Create a stack copy with default components.
pub fn new_item(id: i32, count: i32) -> Result<ItemCopy, Status> {
    ok(bindings::item_new(Item { id, count })).map(ItemCopy)
}
/// 当前事件的格列表，含本监听器尚未提交的修改；没有格列表的事件返回 `UNAVAILABLE`。
/// The current event's cells including this listener's pending edit; `UNAVAILABLE` for
/// events without a list.
pub fn event_blocks() -> Result<Vec<BlockPos>, Status> {
    ok(bindings::event_blocks())
}
/// 收窄格列表：只能保留现有的格，不能重复。回调成功返回后生效。
/// Narrow the cell list to a duplicate-free subset; applied when the callback succeeds.
pub fn set_event_blocks(blocks: &[BlockPos]) -> Result<(), Status> {
    ok(bindings::set_event_blocks(blocks))
}
/// 只保留让 `keep` 返回真的格；没有格被去掉时不写。
/// Keep the cells `keep` accepts, writing only when one is dropped.
pub fn retain_event_blocks(mut keep: impl FnMut(&BlockPos) -> bool) -> Result<(), Status> {
    let mut cells = event_blocks()?;
    let before = cells.len();
    cells.retain(|cell| keep(cell));
    if cells.len() == before {
        return Ok(());
    }
    set_event_blocks(&cells)
}
/// 当前事件的可改数值。 / The current event's editable amount.
pub fn event_amount() -> Result<i32, Status> {
    ok(bindings::event_amount())
}
/// 改当前事件的可改数值，超出事件允许的范围返回 `INVALID`。
/// Replace the editable amount; values outside the event's range are `INVALID`.
pub fn set_event_amount(value: i32) -> Result<(), Status> {
    ok(bindings::set_event_amount(value))
}
/// 当前事件的物品列表。 / The current event's item list.
pub fn event_items() -> Result<Vec<Item>, Status> {
    ok(bindings::event_items())
}
/// 换掉当前事件的物品列表；同一位置物品编号不变时保留原来的组件。
/// Replace the item list; a position keeping its item id keeps its components.
pub fn set_event_items(items: &[Item]) -> Result<(), Status> {
    ok(bindings::set_event_items(items))
}

/// Scope of this callback. See the CONTEXT_* constants in the native header.
pub fn context_kind() -> Result<u8, Status> {
    ok(bindings::context_kind())
}
/// Check local ownership without loading any chunks.
pub fn owns_chunk(dim: u64, x: i32, z: i32) -> Result<bool, Status> {
    ok(bindings::owns_chunk(dim, x, z))
}
/// Owned players in a fully loaded and owned half-open box, ordered by handle.
pub fn players_in(bounds: crate::Area) -> Result<Vec<u64>, Status> {
    ok(bindings::players_in(bounds))
}
/// A copy in y,z,x order (x fastest) of at most 32768 cells in 16 chunks. Missing cells are None.
pub fn snapshot_blocks(bounds: crate::Area) -> Result<Vec<Option<u64>>, Status> {
    ok(bindings::snapshot_blocks(bounds))
}
/// 名字在 [`crate::registry`] 表里的编号，`diamond` 就是 `minecraft:diamond`。群系和伤害类型
/// 随数据包，`load` 里返回 [`Status::UNAVAILABLE`]，留到 `enable` 查。
///
/// The id of a key in a [`crate::registry`] table; `diamond` means `minecraft:diamond`. Biomes
/// and damage types come from data packs: [`Status::UNAVAILABLE`] in `load`, so look those up in
/// `enable`.
pub fn registry_id(kind: u8, key: &str) -> Result<i32, Status> {
    ok(bindings::registry_id(kind, key))
}
/// 反过来由编号查名字，带命名空间。能用的地方同 [`registry_id`]。
/// The reverse: the key of an id, with its namespace. Works where [`registry_id`] does.
pub fn registry_key(kind: u8, id: i32) -> Result<String, Status> {
    ok(bindings::registry_key(kind, id))
}
/// 编号在不在标签里，标签名不带 `#`，`planks` 就是 `minecraft:planks`。标签随数据包，`load`、后台
/// 任务这些没有世界的地方返回 [`Status::UNAVAILABLE`]。
///
/// Whether an id is in a tag, named without `#`; `planks` means `minecraft:planks`. Tags come from
/// data packs: [`Status::UNAVAILABLE`] where there is no world, as in `load` or a background task.
pub fn in_tag(kind: u8, id: i32, tag: &str) -> Result<bool, Status> {
    ok(bindings::in_tag(kind, id, tag))
}
/// 读方块状态，如 `oak_log[axis=x]`，没写的属性是默认值。
/// Parse a block state such as `oak_log[axis=x]`; properties left out keep their default.
pub fn parse_state(input: &str) -> Result<u64, Status> {
    ok(bindings::parse_state(input))
}
/// 方块名和全部属性，[`parse_state`] 读得回来。
/// The block with all of its properties, readable by [`parse_state`].
pub fn format_state(state: u64) -> Result<String, Status> {
    ok(bindings::format_state(state))
}
/// Compare complete items including components, optionally ignoring counts.
pub fn item_matches(a: ItemCopy, b: ItemCopy, ignore_count: bool) -> Result<bool, Status> {
    ok(bindings::item_matches(a.0, b.0, ignore_count))
}
/// Compare and set a slot. None represents an empty stack.
#[derive(Clone, Copy)]
pub struct SlotEdit {
    /// Player inventory or chest/barrel index.
    pub slot: i32,
    /// Complete expected stack.
    pub expected: Option<ItemCopy>,
    /// Complete replacement stack.
    pub replacement: Option<ItemCopy>,
}
/// Commit all edits together, returning Some(conflicting_slot) on conflict and None on success.
pub fn commit_slots(target: DataTarget, edits: &[SlotEdit]) -> Result<Option<i32>, Status> {
    if !(1..=41).contains(&edits.len()) {
        return Err(Status::INVALID);
    }
    let edits: Vec<_> = edits
        .iter()
        .map(|e| bindings::SlotEdit {
            slot: e.slot,
            expected: e.expected.map_or(0, |i| i.0),
            replacement: e.replacement.map_or(0, |i| i.0),
        })
        .collect();
    ok(bindings::commit_slots(target, &edits))
}
/// Hunger and saturation of an owned player.
pub fn food(player: u64) -> Result<crate::FoodView, Status> {
    ok(bindings::food(player))
}
/// Level, total experience and progress to next level.
pub fn experience(player: u64) -> Result<crate::XpView, Status> {
    ok(bindings::experience(player))
}
/// Look up a locally visible entity by UUID.
pub fn entity_by_uuid(id: Uuid) -> Result<u64, Status> {
    ok(bindings::entity_by_uuid(id))
}
/// Entity identity, location and type.
pub fn entity_subject_of(entity: u64) -> Result<crate::EntitySubject, Status> {
    ok(bindings::entity_subject_of(entity))
}
/// Biome at an owned block position.
pub fn biome(dim: u64, pos: BlockPos) -> Result<u32, Status> {
    ok(bindings::biome(dim, pos))
}
/// Height at an owned column.
pub fn heightmap(dim: u64, x: i32, z: i32, kind: u8) -> Result<i32, Status> {
    ok(bindings::heightmap(dim, x, z, kind))
}
/// Only keys owned by this guest, without the namespace.
pub fn persistent_keys(target: DataTarget) -> Result<Vec<String>, Status> {
    ok(bindings::persistent_keys(target))
}
/// Ask the active permission provider.
pub fn has_permission(player: u64, node: &str) -> Result<bool, Status> {
    ok(bindings::has_permission(player, node))
}

/// Schedule once (period 0) or repeatedly, resolving the target on each run.
pub fn schedule(plan: crate::TaskPlan, user: u64) -> Result<u64, Status> {
    ok(bindings::schedule(plan, user))
}
/// Stop future calls for a task belonging to this guest.
pub fn cancel_task(id: u64) -> Result<bool, Status> {
    ok(bindings::cancel_task(id))
}

include!("extended.rs");

/// Decode an independent item copy from NBT for the current callback.
pub fn decode_item(bytes: &[u8]) -> Result<ItemCopy, Status> {
    ok(bindings::item_decode(bytes)).map(ItemCopy)
}
/// Open a read-only chest menu, with zero handles for empty slots.
pub fn open_chest(
    player: u64,
    title: &str,
    slots: &[Option<ItemCopy>],
    user: u64,
) -> Result<i32, Status> {
    if slots.len() > 54 {
        return Err(Status::INVALID);
    }
    let ids: Vec<_> = slots.iter().map(|item| item.map_or(0, |v| v.0)).collect();
    ok(bindings::open_chest(player, title, &ids, user))
}
/// Owned snapshot of non-player entities in the area.
pub fn entities_in(
    area: crate::Area,
    entity_type: Option<i32>,
) -> Result<Vec<crate::EntitySubject>, Status> {
    if entity_type.is_some_and(|v| v < 0) {
        return Err(Status::INVALID);
    }
    ok(bindings::entities_in(area, entity_type.unwrap_or(-1)))
}
/// Query the first unobstructed entity on a ray.
pub fn raycast_entity(
    from: Location,
    to: Location,
    exclude: u64,
) -> Result<Option<bindings::EntityHit>, Status> {
    let hit = ok(bindings::raycast_entity(from, to, exclude))?;
    Ok((hit.subject.entity != 0).then_some(hit))
}
/// The mob's current attack target, if any.
pub fn entity_target(entity: u64) -> Result<Option<bindings::AttackTarget>, Status> {
    let t = ok(bindings::entity_target(entity))?;
    Ok((t.kind != 0).then_some(t))
}
/// Run an off-thread task. Only the native async-safe subset is available in on_task.
pub fn run_async(user: u64) -> Result<(), Status> {
    ok(bindings::run_async(user))
}
/// Install a periodic AI goal. Its on_task callback receives the mob handle and user ID.
pub fn add_goal(entity: u64, priority: u8, interval: u32, user: u64) -> Result<(), Status> {
    ok(bindings::add_goal(entity, priority, interval, user))
}

mod blocks;
mod display;
mod entities;
mod players;
mod regions;
mod server;
mod stacks;
pub use blocks::*;
pub use display::*;
pub use entities::*;
pub use players::*;
pub use regions::*;
pub use server::*;
pub use stacks::*;
