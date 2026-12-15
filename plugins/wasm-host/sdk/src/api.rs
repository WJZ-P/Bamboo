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
/// 按注册名查方块的默认状态。 / Find a block's default state by registry name.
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
/// 读本岛的插件槽，没写过时为 `None`。槽号必须小于 2 的 48 次方。
/// Read this island's plugin slot, `None` when unset. Slots must be below 2^48.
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
