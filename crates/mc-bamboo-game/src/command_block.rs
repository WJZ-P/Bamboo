//! 命令方块：放置、打开、编辑，以及计划刻到期时执行命令（`CommandBlock.tick`）。
//!
//! 实体字段（`CommandBlockEntity` + `BaseCommandBlock`）存在 `Region::command_blocks` 里，随区块
//! 存盘。通电、`markConditionMet`、比较器读数在方块层（`mc_bamboo_blocks::command_block`），
//! 经 `Level::command_block` 读写这张表。计划刻由游戏层逐条驱动
//! （`interaction::run_block_ticks`），跑到命令方块那一条就停下来调 [`tick`]，命令当场执行，
//! 同一刻排在后面的计划刻看得到它的改动。
//!
//! Command blocks: placing, opening, editing, and running the command when the scheduled
//! tick comes due (`CommandBlock.tick`). The entity fields (`CommandBlockEntity` plus
//! `BaseCommandBlock`) live in `Region::command_blocks` and are saved with the chunk. Power,
//! `markConditionMet` and the comparator reading live in the block layer
//! (`mc_bamboo_blocks::command_block`), reaching this table through `Level::command_block`. The
//! game layer drives scheduled ticks one by one (`interaction::run_block_ticks`) and calls
//! [`tick`] when it reaches a command block, so the command runs on the spot and later
//! scheduled ticks of the same game tick see its changes.

use mc_bamboo_blocks::{
    BlockState, World,
    command_block::{
        CommandMode, command_mode, is_conditional, mark_condition_met, schedule_command_tick,
        set_powered_and_update,
    },
    state::FACING,
    world::UPDATE_CLIENTS,
};
use mc_bamboo_core::{BlockPos, Direction, Vec3};
use mc_bamboo_data::{blocks, registries::block_entity_type};
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::{
    packet::play::{BlockEntityData, CommandBlockMode},
    text::Component,
};
use tracing::warn;

#[cfg(feature = "oracle-samples")]
mod oracle;
#[cfg(test)]
mod tests;

#[cfg(feature = "oracle-samples")]
pub use oracle::{CommandBlockFields, CommandBlockSample, replay_command_blocks};

use crate::{
    base_command_block::{self, BLOCK_SOURCE, Owner},
    command::{self, source},
    global_port::GlobalPort,
    inbound::PlayerId,
    region::Region,
};

/// `BaseCommandBlock.lastExecution` 的「没有记录」。
///
/// `BaseCommandBlock.lastExecution`'s "no record".
const NO_LAST_EXECUTION: i64 = -1;

/// `BaseCommandBlock` 加上 `CommandBlockEntity` 的字段。
///
/// The `BaseCommandBlock` fields plus the `CommandBlockEntity` fields.
#[derive(Debug, Clone, PartialEq)]
pub struct CommandBlockData {
    pub(crate) command: String,
    pub(crate) track_output: bool,
    pub(crate) automatic: bool,
    success_count: i32,
    powered: bool,
    condition_met: bool,
    update_last_execution: bool,
    last_output: Option<Component>,
    last_execution: i64,
    // 同一格重跑、换方块或改命令后，旧的异步结果不能覆盖新记录。
    // Invalidate late results on another run, replacement or edit.
    pending_run: u64,
}

impl CommandBlockData {
    /// 存档解码用：按官方 `load` 的规则新建一条命令方块记录。`LastOutput` 只在 `TrackOutput`
    /// 为真时读，`LastExecution` 只在 `UpdateLastExecution` 为真时读。
    ///
    /// For archive decoding: build a record following official `load`. `LastOutput` is read
    /// only with `TrackOutput`, `LastExecution` only with `UpdateLastExecution`.
    pub fn from_archive(data: ArchiveCommandBlock) -> Self {
        Self {
            command: data.command,
            track_output: data.track_output,
            automatic: data.automatic,
            success_count: data.success_count,
            powered: data.powered,
            condition_met: data.condition_met,
            update_last_execution: data.update_last_execution,
            last_output: data.last_output.filter(|_| data.track_output),
            pending_run: 0,
            last_execution: if data.update_last_execution {
                data.last_execution
            } else {
                NO_LAST_EXECUTION
            },
        }
    }

    /// 存档编码用：全部字段的只读快照。
    pub fn archive(&self) -> ArchiveCommandBlock {
        ArchiveCommandBlock {
            command: self.command.clone(),
            track_output: self.track_output,
            automatic: self.automatic,
            success_count: self.success_count,
            powered: self.powered,
            condition_met: self.condition_met,
            update_last_execution: self.update_last_execution,
            last_output: self.last_output.clone(),
            last_execution: self.last_execution,
        }
    }

    /// `CommandBlock.newBlockEntity` 新建的实体：构造函数里 `trackOutput` 和
    /// `updateLastExecution` 为真，其余是假、空或 -1；随后 `setAutomatic(this.automatic)`，
    /// 连锁型是真（这时还没有世界，不排刻）。
    ///
    /// The entity `CommandBlock.newBlockEntity` creates: the constructor sets `trackOutput` and
    /// `updateLastExecution`, the rest is false, empty or -1; then `setAutomatic(this.automatic)`,
    /// true for the chain block (no world yet, so nothing is scheduled).
    pub(crate) fn fresh(state: BlockState) -> Self {
        Self {
            command: String::new(),
            track_output: true,
            automatic: state.is(blocks::CHAIN_COMMAND_BLOCK),
            success_count: 0,
            powered: false,
            condition_met: false,
            update_last_execution: true,
            last_output: None,
            pending_run: 0,
            last_execution: NO_LAST_EXECUTION,
        }
    }

    /// 方块层要的那几项。
    ///
    /// The fields the block layer reads.
    pub(crate) fn flags(&self) -> mc_bamboo_blocks::CommandBlockFlags {
        mc_bamboo_blocks::CommandBlockFlags {
            powered: self.powered,
            automatic: self.automatic,
            condition_met: self.condition_met,
            success_count: self.success_count,
        }
    }

    pub(crate) fn set_powered(&mut self, powered: bool) {
        self.powered = powered;
    }

    pub(crate) fn set_condition_met(&mut self, met: bool) {
        self.condition_met = met;
    }

    /// `saveCustomOnly`：`BaseCommandBlock.save` 再加三个布尔。自定义名（放下时从物品的
    /// `custom_name` 来，存在 `block_items` 里）有才写。
    ///
    /// `saveCustomOnly`: `BaseCommandBlock.save` plus the three booleans. The custom name (from
    /// the placed item's `custom_name`, kept in `block_items`) is written only when present.
    fn network_tag(&self, custom_name: Option<&Component>) -> Vec<u8> {
        let mut fields = vec![
            ("Command".to_owned(), Tag::String(self.command.clone())),
            ("SuccessCount".to_owned(), Tag::Int(self.success_count)),
        ];
        if let Some(name) = custom_name {
            fields.push(("CustomName".to_owned(), name.tag().clone()));
        }
        fields.push(("TrackOutput".to_owned(), Tag::Byte(byte(self.track_output))));
        if self.track_output
            && let Some(output) = &self.last_output
        {
            fields.push(("LastOutput".to_owned(), output.tag().clone()));
        }
        fields.push((
            "UpdateLastExecution".to_owned(),
            Tag::Byte(byte(self.update_last_execution)),
        ));
        if self.update_last_execution && self.last_execution != NO_LAST_EXECUTION {
            fields.push(("LastExecution".to_owned(), Tag::Long(self.last_execution)));
        }
        fields.extend([
            ("powered".to_owned(), Tag::Byte(byte(self.powered))),
            (
                "conditionMet".to_owned(),
                Tag::Byte(byte(self.condition_met)),
            ),
            ("auto".to_owned(), Tag::Byte(byte(self.automatic))),
        ]);
        let mut bytes = Vec::new();
        Tag::Compound(fields).write_network(&mut bytes);
        bytes
    }
}

/// `CommandBlockData` 的存档快照。`last_output` 和 `last_execution` 是读盘时的原值，
/// 存盘按 `TrackOutput` / `UpdateLastExecution` 决定写不写。
///
/// The archive snapshot of `CommandBlockData`. `last_output` and `last_execution` are the
/// values as read; whether they are written depends on `TrackOutput` /
/// `UpdateLastExecution`.
#[derive(Debug, Clone, PartialEq)]
pub struct ArchiveCommandBlock {
    pub command: String,
    pub track_output: bool,
    pub automatic: bool,
    pub success_count: i32,
    pub powered: bool,
    pub condition_met: bool,
    pub update_last_execution: bool,
    pub last_output: Option<Component>,
    pub last_execution: i64,
}

impl ArchiveCommandBlock {
    /// `BaseCommandBlock.save` 写不写 `LastOutput`：`TrackOutput` 为真且有输出。
    ///
    /// Whether `BaseCommandBlock.save` writes `LastOutput`: `TrackOutput` set and an output.
    pub fn saved_last_output(&self) -> Option<&Component> {
        self.last_output.as_ref().filter(|_| self.track_output)
    }

    /// `BaseCommandBlock.save` 写不写 `LastExecution`：`UpdateLastExecution` 为真且不是 -1。
    ///
    /// Whether `BaseCommandBlock.save` writes `LastExecution`: `UpdateLastExecution` set and
    /// not -1.
    pub fn saved_last_execution(&self) -> Option<i64> {
        (self.update_last_execution && self.last_execution != NO_LAST_EXECUTION)
            .then_some(self.last_execution)
    }
}

fn byte(value: bool) -> i8 {
    i8::from(value)
}

/// 三种命令方块。
///
/// The three command blocks.
pub(crate) fn is_command_block(state: BlockState) -> bool {
    mc_bamboo_blocks::command_block::is_command_block(state)
}

/// 给方块层的 `Level::command_block`：这一格是命令方块时给出字段，没有记录时按刚建好的实体。
///
/// For the block layer's `Level::command_block`: the fields when the cell is a command block,
/// a freshly constructed entity's when there is no record.
pub(crate) fn flags_at(
    command_blocks: &crate::pos_map::PosMap<CommandBlockData>,
    state: BlockState,
    pos: BlockPos,
) -> Option<mc_bamboo_blocks::CommandBlockFlags> {
    if !is_command_block(state) {
        return None;
    }
    Some(command_blocks.get(&pos).map_or_else(
        || CommandBlockData::fresh(state).flags(),
        CommandBlockData::flags,
    ))
}

/// 给方块层写字段：没有记录时先按刚建好的实体建一条。
///
/// For block-layer writes: create a freshly constructed record first when there is none.
pub(crate) fn record_mut(
    command_blocks: &mut crate::pos_map::PosMap<CommandBlockData>,
    pos: BlockPos,
    state: BlockState,
) -> &mut CommandBlockData {
    command_blocks.get_or_insert_with(pos, || CommandBlockData::fresh(state))
}

/// 这一格的记录，没有时按这个方块新建（`state` 是这一格现在的状态）。
///
/// This cell's record, created for this block when missing (`state` is the cell's state).
fn record_at(region: &mut Region, pos: BlockPos, state: BlockState) -> &mut CommandBlockData {
    record_mut(&mut region.command_blocks, pos, state)
}

/// `ItemStack.has(BLOCK_ENTITY_DATA)`：物品（含原型）带不带方块实体数据，`setPlacedBy` 看它。
///
/// `ItemStack.has(BLOCK_ENTITY_DATA)`: whether the stack (prototype included) carries block
/// entity data, which `setPlacedBy` checks.
pub(crate) fn has_block_entity_data(stack: &mc_bamboo_protocol::item::ItemStack) -> bool {
    mc_bamboo_protocol::components::defaults::resolve(
        stack.item,
        &stack.patch(),
        mc_bamboo_data::registries::data_component_type::BLOCK_ENTITY_DATA,
    )
    .is_some()
}

/// `CommandBlock.setPlacedBy`：物品没有 `block_entity_data` 时，`trackOutput` 取
/// `send_command_feedback`，再 `setAutomatic`（连锁型是真，另外两种是假）；然后不管有没有，
/// 都按这一格有没有信号 `setPoweredAndUpdate`。`/setblock` 不走这里。
///
/// `CommandBlock.setPlacedBy`: without `block_entity_data`, `trackOutput` comes from
/// `send_command_feedback`, then `setAutomatic` (true for the chain block, false for the other
/// two); either way it then runs `setPoweredAndUpdate` with the cell's signal. `/setblock` does
/// not come through here.
pub(crate) fn on_placed(region: &mut Region, pos: BlockPos, has_block_entity_data: bool) {
    let Some(state) = state_at(region, pos) else {
        return;
    };
    if !is_command_block(state) {
        return;
    }
    let track_output = region.global.send_command_feedback;
    record_at(region, pos, state);
    region.dirty.mark(pos.chunk());
    if !has_block_entity_data {
        if let Some(record) = region.command_blocks.get_mut(&pos) {
            record.track_output = track_output;
        }
        set_automatic(region, pos, state.is(blocks::CHAIN_COMMAND_BLOCK));
    }
    with_packet_world(region, |world| {
        let signal = world.has_neighbor_signal(pos);
        set_powered_and_update(world, pos, signal);
    });
}

/// `ServerPlayer.openCommandBlock`：发 `block_entity_data`。界面由客户端自己打开。
///
/// `ServerPlayer.openCommandBlock` sends `block_entity_data`. The client opens the screen.
pub(crate) fn open(region: &mut Region, id: PlayerId, pos: BlockPos) {
    let Some(state) = state_at(region, pos) else {
        return;
    };
    if !is_command_block(state) {
        return;
    }
    let name = crate::block_items::custom_name(region, pos).cloned();
    let bytes = record_at(region, pos, state).network_tag(name.as_ref());
    region.links.send(
        id,
        &BlockEntityData {
            pos,
            kind: block_entity_type::COMMAND_BLOCK,
            data: &bytes,
        },
    );
}

/// `set_command_block` 里要写回去的字段。
///
/// The fields `set_command_block` writes back.
pub(crate) struct CommandBlockEdit {
    pub(crate) pos: BlockPos,
    pub(crate) command: String,
    pub(crate) mode: CommandBlockMode,
    pub(crate) track_output: bool,
    pub(crate) conditional: bool,
    pub(crate) automatic: bool,
}

/// `handleSetCommandBlock`。没有权限时发 `advMode.notAllowed`。
///
/// `handleSetCommandBlock`. Without permission this sends `advMode.notAllowed`.
pub(crate) fn on_set(region: &mut Region, id: PlayerId, edit: CommandBlockEdit) {
    let CommandBlockEdit {
        pos,
        command,
        mode,
        track_output,
        conditional,
        automatic,
    } = edit;
    let Some(allowed) = region.players.get(&id).map(|player| player_can_use(player)) else {
        return;
    };
    // `canUseGameMasterBlocks`，不是单独的权限等级。
    //
    // `canUseGameMasterBlocks`, not the permission level on its own.
    if !allowed {
        let content = Component::translate("advMode.notAllowed", []);
        // 官方 `handleSetCommandBlock` 走 `player.sendSystemMessage`。
        //
        // Official `handleSetCommandBlock` goes through `player.sendSystemMessage`.
        crate::chat::send_system_message(region, id, &content, false);
        return;
    }
    let Some(current) = state_at(region, pos) else {
        return;
    };
    if !is_command_block(current) {
        return;
    }
    let old_mode = command_mode(current);
    let facing = current.property_text("facing").unwrap_or("north");
    let next = state_for(mode, facing, conditional);
    let kept = record_at(region, pos, current).clone();
    if next != current {
        // 官方 `setBlock(..., 2)`，也就是 `UPDATE_CLIENTS`；换了种类时区块里新建的方块实体
        // 再被 `setBlockEntity` 换回旧的那个。
        //
        // Official `setBlock(..., 2)`, which is `UPDATE_CLIENTS`; when the kind changed, the
        // entity the chunk created is replaced by the old one through `setBlockEntity`.
        with_packet_world(region, |world| {
            world.set_block(pos, next, UPDATE_CLIENTS);
        });
        region.command_blocks.insert(pos, kept);
    }
    if let Some(record) = region.command_blocks.get_mut(&pos) {
        // `setCommand` 把 `successCount` 清零。
        // `setCommand` resets `successCount`.
        record.pending_run = 0;
        record.command.clone_from(&command);
        record.success_count = 0;
    }
    // `setCommand` 里的 `setChanged`：标脏，比较器重读（`successCount` 刚清零）。
    // The `setChanged` inside `setCommand`: mark the chunk dirty and let comparators re-read
    // (`successCount` was just reset).
    region.dirty.mark(pos.chunk());
    let block = state_at(region, pos).unwrap_or(next).block();
    with_packet_world(region, |world| {
        world.update_neighbour_for_output_signal(pos, block);
    });
    if let Some(record) = region.command_blocks.get_mut(&pos) {
        record.track_output = track_output;
        if !track_output {
            record.last_output = None;
        }
    }
    set_automatic(region, pos, automatic);
    let new_mode = command_mode(state_at(region, pos).unwrap_or(next));
    if old_mode != new_mode {
        on_mode_switch(region, pos);
    }
    // `ServerLevel.isCommandBlockEnabled` 在 26.3 只看 `command_blocks_work`。
    //
    // `ServerLevel.isCommandBlockEnabled` in 26.3 only reads `command_blocks_work`.
    let enabled = region.global.command_blocks_work;
    if enabled {
        // `onUpdated` = `sendBlockUpdated`：方块没变也重发这一格。
        // `onUpdated` = `sendBlockUpdated`: resend the cell even though it did not change.
        region.block_changes.changed.push(pos);
    }
    if command.is_empty() {
        return;
    }
    let key = if enabled {
        "advMode.setCommand.success"
    } else {
        "advMode.setCommand.disabled"
    };
    let content = Component::translate(key, [command.into()]);
    // 官方 `handleSetCommandBlock` 走 `player.sendSystemMessage`。
    //
    // Official `handleSetCommandBlock` goes through `player.sendSystemMessage`.
    crate::chat::send_system_message(region, id, &content, false);
}

/// `CommandBlockEntity.setAutomatic`：从假变成真、没通电、也不是连锁型时 `scheduleTick()`。
///
/// `CommandBlockEntity.setAutomatic`: going from false to true, unpowered and not a chain
/// block, `scheduleTick()`.
fn set_automatic(region: &mut Region, pos: BlockPos, automatic: bool) {
    let Some(record) = region.command_blocks.get_mut(&pos) else {
        return;
    };
    let was = record.automatic;
    record.automatic = automatic;
    let powered = record.powered;
    let sequence = state_at(region, pos).is_some_and(|state| {
        is_command_block(state) && command_mode(state) == CommandMode::Sequence
    });
    if !was && automatic && !powered && !sequence {
        with_packet_world(region, |world| schedule_command_tick(world, pos));
    }
}

/// 世界里的 `CommandBlockEntity.loadAdditional`（`/data merge block`、`/place` 的结构这些，
/// 读盘时没有世界，不走这里）：最后的 `setAutomatic(auto)` 从假变成真、没通电、不是连锁型时
/// 排刻。`/data` 随后的 `setChanged` 由 `block_entity_cell::set_data` 统一做。`was_automatic`
/// 是读之前的 `auto`。
///
/// `CommandBlockEntity.loadAdditional` inside a world (`/data merge block`, `/place`
/// templates; a disk load has no world and does not come here): its final
/// `setAutomatic(auto)` schedules a tick when going from false to true, unpowered and not a
/// chain block. The `setChanged` that follows for `/data` is done by
/// `block_entity_cell::set_data` for every block entity. `was_automatic` is `auto` before the
/// load.
pub(crate) fn after_load(region: &mut Region, pos: BlockPos, was_automatic: bool) {
    let Some(state) = state_at(region, pos) else {
        return;
    };
    if !is_command_block(state) {
        return;
    }
    let Some(record) = region.command_blocks.get(&pos) else {
        return;
    };
    if !was_automatic
        && record.automatic
        && !record.powered
        && command_mode(state) != CommandMode::Sequence
    {
        with_packet_world(region, |world| schedule_command_tick(world, pos));
    }
}

/// `/clone` 放完方块后给新建的命令方块实体 `loadCustomOnly`（`CloneCommands.clone` 第三段）：
/// 里面的 `setAutomatic(auto)` 从新实体的假变成真、没通电、不是连锁型时 `scheduleTick()`，
/// 即先 `markConditionMet` 再排 1 刻。复制期间命令方块表从 `Region` 里拿出来了，条件和记录都
/// 读写 `records`。
///
/// After `/clone` places the blocks, each new command block entity runs `loadCustomOnly`
/// (stage three of `CloneCommands.clone`): its `setAutomatic(auto)` goes from the fresh
/// entity's false to true and, unpowered and not a chain block, calls `scheduleTick()`, that is
/// `markConditionMet` and then a one-tick schedule. The command block table is out of the
/// `Region` during the copy, so the condition and the record go through `records`.
pub(crate) fn after_clone_load(
    world: &mut World,
    records: &mut crate::pos_map::PosMap<CommandBlockData>,
    pos: BlockPos,
) {
    let state = world.block_state(pos);
    if !is_command_block(state) || command_mode(state) == CommandMode::Sequence {
        return;
    }
    if !records
        .get(&pos)
        .is_some_and(|record| record.automatic && !record.powered)
    {
        return;
    }
    let met = if is_conditional(state) {
        let behind = pos.relative(facing(state).opposite());
        is_command_block(world.block_state(behind))
            && records
                .get(&behind)
                .is_some_and(|record| record.success_count > 0)
    } else {
        true
    };
    if let Some(record) = records.get_mut(&pos) {
        record.set_condition_met(met);
    }
    world.schedule_tick(pos, state.block(), 1);
}

/// 读之前的 `auto`，给 [`after_load`]。没有记录时按刚建好的实体（连锁型是真）。
///
/// `auto` before a load, for [`after_load`]; a missing record is a fresh entity (true for the
/// chain block).
pub(crate) fn automatic_at(region: &Region, pos: BlockPos) -> bool {
    match region.command_blocks.get(&pos) {
        Some(record) => record.automatic,
        None => state_at(region, pos).is_some_and(|state| state.is(blocks::CHAIN_COMMAND_BLOCK)),
    }
}

/// `CommandBlockEntity.onModeSwitch`：变成循环型且通电或自动时 `scheduleTick()`。
///
/// `CommandBlockEntity.onModeSwitch`: once repeating, powered or automatic, `scheduleTick()`.
fn on_mode_switch(region: &mut Region, pos: BlockPos) {
    let Some(state) = state_at(region, pos) else {
        return;
    };
    let Some(record) = region.command_blocks.get(&pos) else {
        return;
    };
    if command_mode(state) == CommandMode::Auto && (record.powered || record.automatic) {
        with_packet_world(region, |world| schedule_command_tick(world, pos));
    }
}

/// `CommandBlock.tick`：计划刻到期时由 `interaction::run_block_ticks` 当场调用，`state` 是
/// 刻开头这一格的状态（`ServerLevel.tickBlock` 已经确认它还是那个方块）。
///
/// `CommandBlock.tick`: called on the spot by `interaction::run_block_ticks` when the scheduled
/// tick comes due; `state` is the cell's state at the start (`ServerLevel.tickBlock` already
/// checked it is still that block).
pub(crate) fn tick(
    port: &mut GlobalPort<'_>,
    region: &mut Region,
    pos: BlockPos,
    state: BlockState,
) {
    let record = record_at(region, pos, state);
    let has_command = !record.command.is_empty();
    let was_condition_met = record.condition_met;
    let before = record.flags();
    match command_mode(state) {
        CommandMode::Auto => {
            with_world(region, |world| mark_condition_met(world, pos));
            if was_condition_met {
                execute(port, region, pos, state, has_command);
            } else if conditional_at(region, pos) {
                set_success_count(region, pos, 0);
            }
            // 读的是这个方块实体现在的值；命令把方块拆了时官方读的是拆下来的那个对象，
            // 这里退回执行前的值。
            // Read the entity as it is now; if the command removed the block, vanilla reads
            // the detached object, approximated here by the values from before the run.
            let flags = region
                .command_blocks
                .get(&pos)
                .map_or(before, CommandBlockData::flags);
            if flags.powered || flags.automatic {
                with_world(region, |world| world.schedule_tick(pos, state.block(), 1));
            }
        }
        CommandMode::Redstone => {
            if was_condition_met {
                execute(port, region, pos, state, has_command);
            } else if conditional_at(region, pos) {
                set_success_count(region, pos, 0);
            }
        }
        CommandMode::Sequence => {}
    }
    with_world(region, |world| {
        world.update_neighbour_for_output_signal(pos, state.block());
    });
}

/// `CommandBlock.execute`：有命令就 `performCommand`，没有就 `successCount = 0`；然后沿
/// 刻开头那个状态的朝向跑连锁。
///
/// `CommandBlock.execute`: `performCommand` when there is a command, else `successCount = 0`;
/// then run the chain along the facing of the state from the start of the tick.
fn execute(
    port: &mut GlobalPort<'_>,
    region: &mut Region,
    pos: BlockPos,
    state: BlockState,
    has_command: bool,
) {
    if has_command {
        perform_command(port, region, pos);
    } else {
        set_success_count(region, pos, 0);
    }
    execute_chain(port, region, pos, facing(state));
}

/// `CommandBlock.executeChain`：沿朝向一格格走连锁型命令方块，最多 `max_command_sequence_length`
/// 格。通电或自动的才跑；条件不满足时条件型的 `successCount = 0`；`performCommand` 返回假
/// （这一刻已经跑过）时整条停下。
///
/// `CommandBlock.executeChain`: walk chain command blocks along the facing, at most
/// `max_command_sequence_length` cells. Only powered or automatic ones run; when the condition
/// fails a conditional one gets `successCount = 0`; the chain stops when `performCommand`
/// returns false (it already ran this tick).
fn execute_chain(
    port: &mut GlobalPort<'_>,
    region: &mut Region,
    pos: BlockPos,
    mut direction: Direction,
) {
    let limit = region
        .global
        .rules
        .int(mc_bamboo_data::gamerules::MAX_COMMAND_SEQUENCE_LENGTH);
    let mut remaining = limit;
    let mut at = pos;
    loop {
        // `while (maxChain-- > 0)`。
        let left = remaining;
        remaining = remaining.saturating_sub(1);
        if left <= 0 {
            break;
        }
        at = at.relative(direction);
        let Some(next) = state_at(region, at) else {
            break;
        };
        if !next.is(blocks::CHAIN_COMMAND_BLOCK) {
            break;
        }
        let flags = record_at(region, at, next).flags();
        if flags.powered || flags.automatic {
            let met = with_world(region, |world| mark_condition_met(world, at));
            if met {
                if !perform_command(port, region, at) {
                    break;
                }
                with_world(region, |world| {
                    world.update_neighbour_for_output_signal(at, next.block());
                });
            } else if conditional_at(region, at) {
                set_success_count(region, at, 0);
            }
        }
        direction = facing(next);
    }
    if remaining <= 0 {
        // 官方只打这一条日志。 / Vanilla only logs this.
        warn!(
            "Command Block chain tried to execute more than {} steps!",
            limit.max(0)
        );
    }
}

/// `BaseCommandBlock.performCommand`（命令方块那一份）。这一刻已经跑过时返回假。
///
/// `BaseCommandBlock.performCommand` for a command block. Returns false when it already ran
/// this tick.
fn perform_command(port: &mut GlobalPort<'_>, region: &mut Region, pos: BlockPos) -> bool {
    let now = region.tick.game_time();
    let enabled = region.global.command_blocks_work;
    region.dirty.mark(pos.chunk());
    let Some(state) = state_at(region, pos) else {
        return false;
    };
    let record = record_at(region, pos, state);
    if record.last_execution == now {
        return false;
    }
    record.pending_run = 0;
    if base_command_block::is_searge(&record.command) {
        record.last_output = Some(Component::text("#itzlipofutzli"));
        record.success_count = 1;
        return true;
    }
    record.success_count = 0;
    if enabled && !record.command.is_empty() {
        record.last_output = None;
        let line = record.command.clone();
        let track_output = record.track_output;
        let state = state_at(region, pos).unwrap_or(BlockState::AIR);
        let name = crate::block_items::custom_name(region, pos)
            .cloned()
            .unwrap_or_else(|| Component::text("@"));
        let source = source::Source {
            position: Vec3::new(
                f64::from(pos.x) + 0.5,
                f64::from(pos.y) + 0.5,
                f64::from(pos.z) + 0.5,
            ),
            yaw: y_rot(facing(state)),
            pitch: 0.0,
            anchor: mc_bamboo_command::EntityAnchor::Feet,
            eye_height: 0.0,
            entity: None,
            // 命令方块只在一个岛上：它的全局写由这个岛留下。
            // A command block lives on one island: that island keeps its global writes.
            island_bound: true,
            dim: None,
        };
        let captured = base_command_block::capture(
            BLOCK_SOURCE,
            Owner::Block(name),
            track_output,
            source,
            || {
                command::run_block_command(
                    port,
                    &mut command::CommandWorld::single(region),
                    BLOCK_SOURCE,
                    &line,
                );
            },
        );
        // 命令把自己拆了时官方写进拆下来的对象，这里没有可写的。
        // If the command removed this block, vanilla writes to the detached object; nothing to
        // write here.
        finish_output(region, pos, captured);
    }
    if let Some(record) = region.command_blocks.get_mut(&pos) {
        record.last_execution = if record.update_last_execution {
            now
        } else {
            NO_LAST_EXECUTION
        };
    }
    true
}

/// 岛交回后恢复这次命令的输出接收者。只在确实排队时分配执行编号。
/// Restore the output receiver at hand-back. Assign a run number only when queueing.
#[derive(Clone, Copy)]
pub(crate) struct QueuedOutput {
    target: OutputTarget,
    run: u64,
    pub(crate) forked: bool,
    counted: bool,
}

#[derive(Clone, Copy)]
enum OutputTarget {
    Block(BlockPos),
    Minecart(PlayerId),
}

impl QueuedOutput {
    pub(crate) fn bind(region: &mut Region, id: PlayerId, counted: bool) -> Option<Self> {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        if command::feedback::is_silent() {
            return None;
        }
        let assign = |pending: &mut u64| {
            if *pending == 0 {
                *pending = NEXT.fetch_add(1, Ordering::Relaxed);
            }
            *pending
        };
        let (target, run) = if id == BLOCK_SOURCE {
            let pos = base_command_block::block_origin()?;
            let record = region.command_blocks.get_mut(&pos)?;
            (OutputTarget::Block(pos), assign(&mut record.pending_run))
        } else {
            if !matches!(
                base_command_block::output_receiver(id),
                Some((Owner::Minecart, _))
            ) {
                return None;
            }
            let run = region.entities.with_mut(id.0, |entity| {
                let mc_bamboo_blocks::entity::EntityKind::Minecart(cart) = &mut entity.kind else {
                    return None;
                };
                Some(assign(&mut cart.command_block.as_mut()?.pending_run))
            })??;
            (OutputTarget::Minecart(id), run)
        };
        Some(Self {
            target,
            run,
            forked: crate::datapack::exec::tail_mode().forked,
            counted,
        })
    }

    pub(crate) fn run(
        self,
        world: &mut command::CommandWorld<'_>,
        source: source::Source,
        run: impl FnOnce(&mut command::CommandWorld<'_>) -> bool,
    ) -> bool {
        let (id, owner, track) = match self.target {
            OutputTarget::Block(pos) => {
                let Some(record) = world
                    .command_blocks
                    .get(&pos)
                    .filter(|r| r.pending_run == self.run)
                else {
                    return run(world);
                };
                let name = crate::block_items::custom_name(world, pos)
                    .cloned()
                    .unwrap_or_else(|| Component::text("@"));
                (BLOCK_SOURCE, Owner::Block(name), record.track_output)
            }
            OutputTarget::Minecart(id) => {
                let track = world
                    .entities
                    .with_mut(id.0, |entity| {
                        let mc_bamboo_blocks::entity::EntityKind::Minecart(cart) = &entity.kind
                        else {
                            return None;
                        };
                        cart.command_block
                            .as_ref()
                            .filter(|base| base.pending_run == self.run)
                            .map(|base| base.track_output)
                    })
                    .flatten();
                let Some(track) = track else {
                    return run(world);
                };
                (id, Owner::Minecart, track)
            }
        };
        let mut success = false;
        let mut output = base_command_block::capture(id, owner, track, source, || {
            success = run(world);
        });
        // 只补本次执行与岛上计数的差额，保留同一命令的其他分支。
        // Apply only this branch's delta so the other branches keep their counts.
        output.successes = i32::from(success) - i32::from(self.counted);
        match self.target {
            OutputTarget::Block(pos) => {
                if world
                    .command_blocks
                    .get(&pos)
                    .is_some_and(|r| r.pending_run == self.run)
                {
                    let changed = output.successes != 0;
                    finish_output(world, pos, output);
                    if changed {
                        crate::region::block_entity_cell::set_changed(world, pos);
                    }
                }
            }
            OutputTarget::Minecart(id) => {
                world.entities.with_mut(id.0, |entity| {
                    if let mc_bamboo_blocks::entity::EntityKind::Minecart(cart) = &mut entity.kind
                        && let Some(base) = &mut cart.command_block
                        && base.pending_run == self.run
                    {
                        crate::minecart_command::finish_output(base, output);
                    }
                });
            }
        }
        success
    }
}

pub(crate) fn finish_output(
    region: &mut Region,
    pos: BlockPos,
    output: base_command_block::Captured,
) {
    if let Some(record) = region.command_blocks.get_mut(&pos) {
        record.success_count = record.success_count.wrapping_add(output.successes);
        if let Some(last) = output.last {
            record.last_output = Some(last);
            region.block_changes.changed.push(pos);
        }
        region.dirty.mark(pos.chunk());
    }
}

fn set_success_count(region: &mut Region, pos: BlockPos, count: i32) {
    if let Some(record) = region.command_blocks.get_mut(&pos) {
        record.pending_run = 0;
        record.success_count = count;
        region.dirty.mark(pos.chunk());
    }
}

fn conditional_at(region: &Region, pos: BlockPos) -> bool {
    state_at(region, pos).is_some_and(is_conditional)
}

fn facing(state: BlockState) -> Direction {
    state.try_get(FACING).unwrap_or(Direction::North)
}

/// `Direction.toYRot`：`(data2d & 3) * 90`，上下两个面是 270。
///
/// `Direction.toYRot`: `(data2d & 3) * 90`; up and down give 270.
fn y_rot(direction: Direction) -> f32 {
    ((direction.data_2d() & 3) * 90) as f32
}

/// 借一个世界刻里（计划刻阶段，`handlingTick` 为真）的 `World` 做一段方块层的事，
/// 产生的效果当场发出去。
///
/// Borrow an in-tick `World` (the scheduled-tick phase, `handlingTick` set) for some
/// block-layer work and send its effects right away.
fn with_world<T>(region: &mut Region, f: impl FnOnce(&mut World) -> T) -> T {
    with_world_as(region, true, f)
}

/// 处理玩家的包时（`handlingTick` 为假）借 `World`。
///
/// Borrow a `World` while handling a player's packet (`handlingTick` clear).
fn with_packet_world<T>(region: &mut Region, f: impl FnOnce(&mut World) -> T) -> T {
    with_world_as(region, false, f)
}

fn with_world_as<T>(region: &mut Region, in_tick: bool, f: impl FnOnce(&mut World) -> T) -> T {
    let (result, effects) = {
        let (mut level, ticks) = region.block_level();
        let mut world = if in_tick {
            World::in_world_tick(&mut level, ticks)
        } else {
            World::new(&mut level, ticks)
        };
        let result = f(&mut world);
        (result, world.into_effects())
    };
    crate::interaction::send_effects(region, None, &effects);
    result
}

fn state_for(mode: CommandBlockMode, facing: &str, conditional: bool) -> BlockState {
    let base = match mode {
        CommandBlockMode::Sequence => blocks::CHAIN_COMMAND_BLOCK,
        CommandBlockMode::Auto => blocks::REPEATING_COMMAND_BLOCK,
        CommandBlockMode::Redstone => blocks::COMMAND_BLOCK,
    };
    let state = BlockState(base);
    let state = state.try_with_text("facing", facing).unwrap_or(state);
    let flag = if conditional { "true" } else { "false" };
    state.try_with_text("conditional", flag).unwrap_or(state)
}

fn state_at(region: &Region, pos: BlockPos) -> Option<BlockState> {
    region.chunks.block(pos).map(BlockState)
}

pub(crate) fn player_can_use(player: &crate::player::Player) -> bool {
    player.game_mode == mc_bamboo_protocol::packet::play::GameMode::Creative
        && player.permission_level >= mc_bamboo_command::permission::GAMEMASTERS
}

/// 官方 `LevelChunk.setBlockState`：换成别的方块时旧的方块实体就没了，三种命令方块之间互换也
/// 一样（新方块按需新建一个空的）。只换状态（朝向、条件）时留着。编辑界面换种类要把旧的放回去，
/// 由 [`on_set`] 自己做。
///
/// Official `LevelChunk.setBlockState`: the old block entity goes when the block changes, even
/// between the three command blocks (the new one gets an empty entity on demand). A state-only
/// change (facing, conditional) keeps it. The editor putting the old entity back on a kind
/// change is [`on_set`]'s own business.
pub(crate) fn forget_if_replaced(
    command_blocks: &mut crate::pos_map::PosMap<CommandBlockData>,
    pos: BlockPos,
    previous: Option<BlockState>,
    state: BlockState,
) {
    if !previous.is_some_and(|previous| previous.is_same_block(state)) {
        command_blocks.remove(&pos);
    }
}
