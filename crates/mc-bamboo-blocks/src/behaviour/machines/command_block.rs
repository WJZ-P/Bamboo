//! `CommandBlock` 和 `CommandBlockEntity` 里不碰命令的那一半。
//!
//! 放置和破坏看 `canUseGameMasterBlocks`。右键有权限时打开编辑界面。通电（`neighborChanged`）、
//! `markConditionMet`、排计划刻和比较器读数在这里。到期的计划刻（`CommandBlock.tick`）要跑整条
//! 游戏层命令，方块层碰不到命令框架：计划刻驱动跑到命令方块那一条就停下交回游戏层，
//! 见 [`run_due_block_ticks`](crate::interact::run_due_block_ticks)，所以这里的 `tick` 是空的。
//! 实体字段存在游戏层的表里，经 [`Level::command_block`](crate::level::Level::command_block) 读写。
//!
//! The half of `CommandBlock` and `CommandBlockEntity` that does not touch commands.
//! Placement and breaking follow `canUseGameMasterBlocks`; a permitted right-click opens the
//! editor. Power (`neighborChanged`), `markConditionMet`, tick scheduling and the comparator
//! reading live here. A due scheduled tick (`CommandBlock.tick`) runs a whole game-layer command
//! the block layer cannot reach, so the tick driver stops at it and hands it back to the game
//! layer (see [`run_due_block_ticks`](crate::interact::run_due_block_ticks)); `tick` here is
//! empty. The entity fields live in the game layer's table, read and written through
//! [`Level::command_block`](crate::level::Level::command_block).

use mc_bamboo_core::{BlockPos, Direction};
use mc_bamboo_data::{Block, blocks};

use super::facing_the_view;
use crate::{
    behaviour::Behaviour,
    context::{PlaceContext, UseContext},
    interact::InteractionResult,
    level::Effect,
    state::{BlockState, CONDITIONAL, FACING},
    world::World,
};

/// `CommandBlock`。
pub(super) struct Command;

impl Behaviour for Command {
    fn state_for_placement(
        &self,
        block: &'static Block,
        ctx: &PlaceContext,
        _world: &World,
    ) -> Option<BlockState> {
        Some(facing_the_view(block, ctx))
    }

    fn use_without_item(
        &self,
        _state: BlockState,
        world: &mut World,
        ctx: &UseContext,
    ) -> InteractionResult {
        // `CommandBlock.useWithoutItem`：有权限才 `openCommandBlock` 并返回 `SUCCESS`。
        //
        // `CommandBlock.useWithoutItem` calls `openCommandBlock` and returns `SUCCESS` only
        // when the player may use game-master blocks.
        if ctx.actor.can_use_game_master_blocks {
            world.push_effect(Effect::OpenCommandBlock {
                pos: ctx.clicked_pos(),
            });
            return InteractionResult::Success;
        }
        InteractionResult::Pass
    }

    /// `CommandBlock.neighborChanged`：有方块实体才看这一格有没有信号。
    ///
    /// `CommandBlock.neighborChanged`: only with a block entity, check whether the cell is powered.
    fn neighbor_changed(
        &self,
        _state: BlockState,
        world: &mut World,
        pos: BlockPos,
        _source: &'static Block,
    ) {
        if world.command_block(pos).is_none() {
            return;
        }
        let signal = world.has_neighbor_signal(pos);
        set_powered_and_update(world, pos, signal);
    }

    /// `CommandBlock.getAnalogOutputSignal`：方块实体的 `successCount`，没有时是 0。
    ///
    /// `CommandBlock.getAnalogOutputSignal`: the block entity's `successCount`, 0 without one.
    fn analog_output_signal(
        &self,
        _state: BlockState,
        world: &World,
        pos: BlockPos,
        _direction: Direction,
    ) -> i32 {
        world
            .command_block(pos)
            .map_or(0, |flags| flags.success_count)
    }
}

/// `CommandBlockEntity.Mode`。
///
/// `CommandBlockEntity.Mode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandMode {
    /// 连锁型（`chain_command_block`）。
    Sequence,
    /// 循环型（`repeating_command_block`）。
    Auto,
    /// 脉冲型（`command_block`），也是别的方块的缺省。
    Redstone,
}

/// 三种命令方块之一（官方 `getBlock() instanceof CommandBlock`）。
///
/// One of the three command blocks (official `getBlock() instanceof CommandBlock`).
pub fn is_command_block(state: BlockState) -> bool {
    state.is(blocks::COMMAND_BLOCK)
        || state.is(blocks::REPEATING_COMMAND_BLOCK)
        || state.is(blocks::CHAIN_COMMAND_BLOCK)
}

/// `CommandBlockEntity.getMode`：按方块认模式，不是命令方块时按 `REDSTONE`。
///
/// `CommandBlockEntity.getMode`: the mode by block, `REDSTONE` for anything else.
pub fn command_mode(state: BlockState) -> CommandMode {
    if state.is(blocks::REPEATING_COMMAND_BLOCK) {
        CommandMode::Auto
    } else if state.is(blocks::CHAIN_COMMAND_BLOCK) {
        CommandMode::Sequence
    } else {
        CommandMode::Redstone
    }
}

/// `CommandBlockEntity.isConditional`：这一格是命令方块且 `conditional` 为真。
///
/// `CommandBlockEntity.isConditional`: the cell is a command block with `conditional` set.
pub fn is_conditional(state: BlockState) -> bool {
    is_command_block(state) && state.try_get(CONDITIONAL).unwrap_or(false)
}

/// `CommandBlockEntity.markConditionMet`：不是条件型时为真；条件型看朝向反面那一格，
/// 是命令方块且它的 `successCount > 0` 才为真。结果写回 `conditionMet` 并返回。
///
/// `CommandBlockEntity.markConditionMet`: true unless conditional; a conditional block looks
/// at the cell behind its facing and is met only when that is a command block whose
/// `successCount > 0`. The result is stored in `conditionMet` and returned.
pub fn mark_condition_met(world: &mut World, pos: BlockPos) -> bool {
    let state = world.block_state(pos);
    let met = if is_conditional(state) {
        let facing = state.try_get(FACING).unwrap_or(Direction::North);
        let behind = pos.relative(facing.opposite());
        if is_command_block(world.block_state(behind)) {
            world
                .command_block(behind)
                .is_some_and(|flags| flags.success_count > 0)
        } else {
            false
        }
    } else {
        true
    };
    world.set_command_block_condition_met(pos, met);
    met
}

/// `CommandBlockEntity.scheduleTick`：方块是命令方块时先 `markConditionMet`，再排 1 刻。
///
/// `CommandBlockEntity.scheduleTick`: when the block is a command block, `markConditionMet`
/// and then schedule one tick.
pub fn schedule_command_tick(world: &mut World, pos: BlockPos) {
    let state = world.block_state(pos);
    if !is_command_block(state) {
        return;
    }
    mark_condition_met(world, pos);
    world.schedule_tick(pos, state.block(), 1);
}

/// `CommandBlock.setPoweredAndUpdate`：信号变了才改 `powered`；变成有信号、不是自动、也不是
/// 连锁型时 `markConditionMet` 并排 1 刻。
///
/// `CommandBlock.setPoweredAndUpdate`: `powered` only changes with the signal; on a rising
/// signal, unless automatic or a chain block, `markConditionMet` and schedule one tick.
pub fn set_powered_and_update(world: &mut World, pos: BlockPos, signal: bool) {
    let Some(flags) = world.command_block(pos) else {
        return;
    };
    if signal == flags.powered {
        return;
    }
    world.set_command_block_powered(pos, signal);
    if !signal {
        return;
    }
    let state = world.block_state(pos);
    if flags.automatic || command_mode(state) == CommandMode::Sequence {
        return;
    }
    mark_condition_met(world, pos);
    world.schedule_tick(pos, state.block(), 1);
}
