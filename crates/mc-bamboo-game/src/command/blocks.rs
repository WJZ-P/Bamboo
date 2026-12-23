//! `/setblock` 和 `/fill`。放置标志、失败条件和邻居更新跟官方一样。
//!
//! `/setblock` and `/fill`. Placement flags, failure conditions, and neighbour updates match
//! the official commands.

use mc_bamboo_blocks::block_hooks::Cause;
use mc_bamboo_blocks::{
    BlockState, World,
    world::{
        UPDATE_CLIENTS, UPDATE_KNOWN_SHAPE, UPDATE_LIMIT, UPDATE_SKIP_ALL_SIDEEFFECTS,
        UPDATE_SKIP_BLOCK_ENTITY_SIDEEFFECTS,
    },
};
use mc_bamboo_command::{BlockPredicateInput, BlockStateInput, Coordinates, ParsedCommand};
use mc_bamboo_core::BlockPos;
use mc_bamboo_protocol::text::TranslateArg;

use crate::command::CommandWorld;
use crate::{
    command::{
        feedback::{self, CommandFail, fail, fail_with},
        source,
    },
    global_port::GlobalPort,
    inbound::PlayerId,
    interaction,
    region::Region,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum FillMode {
    Replace,
    Outline,
    Hollow,
    Destroy,
}

#[derive(Clone, Copy)]
struct FillStyle {
    mode: FillMode,
    strict: bool,
    keep: bool,
}

pub(crate) fn setblock_replace(
    port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let _ = port;
    set_block(region, id, parsed, false, false, false)
}

pub(crate) fn setblock_destroy(
    port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let _ = port;
    set_block(region, id, parsed, true, false, false)
}

pub(crate) fn setblock_keep(
    port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let _ = port;
    set_block(region, id, parsed, false, true, false)
}

pub(crate) fn setblock_strict(
    port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let _ = port;
    set_block(region, id, parsed, false, false, true)
}

pub(crate) fn fill_replace(
    port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let _ = port;
    fill(region, id, parsed, FillMode::Replace, false, false)
}

pub(crate) fn fill_keep(
    port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let _ = port;
    fill(region, id, parsed, FillMode::Replace, false, true)
}

pub(crate) fn fill_outline(
    port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let _ = port;
    fill(region, id, parsed, FillMode::Outline, false, false)
}

pub(crate) fn fill_hollow(
    port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let _ = port;
    fill(region, id, parsed, FillMode::Hollow, false, false)
}

pub(crate) fn fill_destroy(
    port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let _ = port;
    fill(region, id, parsed, FillMode::Destroy, false, false)
}

pub(crate) fn fill_strict(
    port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let _ = port;
    fill(region, id, parsed, FillMode::Replace, true, false)
}

fn set_block(
    region: &mut Region,
    id: PlayerId,
    parsed: &ParsedCommand,
    destroy: bool,
    keep: bool,
    strict: bool,
) -> Result<(), CommandFail> {
    let (pos, input) = {
        let source = source::of(region, id);
        let pos = block_position(required_block_pos(parsed, "pos")?, source);
        chunk_loaded(region, pos)?;
        let input = required_state(parsed, "block")?;
        (pos, input)
    };
    if input.nbt.is_some() {
        set_block_in(
            &mut RegionBlocks { region, id },
            pos,
            input,
            destroy,
            keep,
            strict,
        )?;
    } else {
        RegionBlocks { region, id }
            .with_world(|world| set_block_in(world, pos, input, destroy, keep, strict))?;
    }
    feedback::success(
        region,
        id,
        mc_bamboo_protocol::text::Component::translate(
            "commands.setblock.success",
            [TranslateArg::from(pos.x), pos.y.into(), pos.z.into()],
        ),
        true,
    );
    Ok(())
}

fn set_block_in(
    access: &mut impl BlockAccess,
    pos: BlockPos,
    input: &BlockStateInput,
    destroy: bool,
    keep: bool,
    strict: bool,
) -> Result<(), CommandFail> {
    access.with_world(|world| loaded(world, pos))?;
    if keep && !access.with_world(|world| world.is_empty_block(pos)) {
        return Err(fail("commands.setblock.failed"));
    }
    let place_needed = if destroy {
        access.with_world(|world| world.destroy_block(pos, true, UPDATE_LIMIT));
        // 官方在破坏之后才看还要不要放：目标不是空气，或者格子里还剩东西。
        //
        // Official decides after the destroy: place unless the target is air and the cell is air.
        !input.state.is_air() || !access.with_world(|world| world.block_state(pos)).is_air()
    } else {
        true
    };
    let old = access.with_world(|world| world.block_state(pos));
    if place_needed && !place(access, pos, input, place_flags(strict)) {
        return Err(fail("commands.setblock.failed"));
    }
    if !strict {
        access.with_world(|world| update_neighbours(world, pos, old));
    }
    Ok(())
}

fn fill(
    region: &mut Region,
    id: PlayerId,
    parsed: &ParsedCommand,
    mode: FillMode,
    strict: bool,
    keep: bool,
) -> Result<(), CommandFail> {
    let (from, to, input, filter) = {
        let source = source::of(region, id);
        let from = block_position(required_block_pos(parsed, "from")?, source);
        let to = block_position(required_block_pos(parsed, "to")?, source);
        chunk_loaded(region, from)?;
        chunk_loaded(region, to)?;
        let input = required_state(parsed, "block")?;
        let filter = parsed
            .get("filter")
            .and_then(|value| value.as_block_predicate());
        (from, to, input, filter)
    };
    let style = FillStyle { mode, strict, keep };
    let mut access = RegionBlocks { region, id };
    let count = if input.nbt.is_some() || filter.is_some_and(|filter| filter.nbt().is_some()) {
        fill_in(&mut access, from, to, input, filter, style)?
    } else {
        access.with_world(|world| fill_in(world, from, to, input, filter, style))?
    };
    feedback::success(
        region,
        id,
        mc_bamboo_protocol::text::Component::translate("commands.fill.success", [count.into()]),
        true,
    );
    // 官方 `fillBlocks` 返回改动的方块数。
    // Official `fillBlocks` returns the number of blocks changed.
    feedback::set_result(count);
    Ok(())
}

fn fill_in(
    access: &mut impl BlockAccess,
    from: BlockPos,
    to: BlockPos,
    input: &BlockStateInput,
    filter: Option<&BlockPredicateInput>,
    style: FillStyle,
) -> Result<i32, CommandFail> {
    let FillStyle { mode, strict, keep } = style;
    access.with_world(|world| {
        loaded(world, from)?;
        loaded(world, to)
    })?;
    let min_x = from.x.min(to.x);
    let min_y = from.y.min(to.y);
    let min_z = from.z.min(to.z);
    let max_x = from.x.max(to.x);
    let max_y = from.y.max(to.y);
    let max_z = from.z.max(to.z);
    let area = (i64::from(max_x - min_x) + 1)
        .saturating_mul(i64::from(max_y - min_y) + 1)
        .saturating_mul(i64::from(max_z - min_z) + 1);
    // `FillCommand` 用 `GameRules.MAX_BLOCK_MODIFICATIONS` 限制体积。
    //
    // `FillCommand` limits the volume with `GameRules.MAX_BLOCK_MODIFICATIONS`.
    let limit =
        i64::from(access.with_world(|world| world.block_game_rules().max_block_modifications));
    if area > limit {
        return Err(fail_with(
            "commands.fill.toobig",
            [TranslateArg::from(limit), area.into()],
        ));
    }

    let air = BlockStateInput {
        state: BlockState::AIR,
        properties: Vec::new(),
        nbt: None,
    };
    let flags = place_flags(strict);
    let mut updates = Vec::new();
    let mut count = 0i32;
    // 官方 `BlockPos.betweenClosed`：x 最快，然后 y，然后 z。
    //
    // Official `BlockPos.betweenClosed`: x changes fastest, then y, then z.
    for z in min_z..=max_z {
        for y in min_y..=max_y {
            for x in min_x..=max_x {
                let pos = BlockPos::new(x, y, z);
                let current = access.with_world(|world| world.block_state(pos));
                if keep && !current.is_air() {
                    continue;
                }
                if filter.is_some_and(|filter| !filter.matches(current, || access.read_entity(pos)))
                {
                    continue;
                }
                let old = current;
                let affected = mode == FillMode::Destroy
                    && access.with_world(|world| world.destroy_block(pos, true, UPDATE_LIMIT));
                let interior = x != min_x
                    && x != max_x
                    && y != min_y
                    && y != max_y
                    && z != min_z
                    && z != max_z;
                let placed = match mode {
                    FillMode::Outline if interior => None,
                    FillMode::Hollow if interior => Some(&air),
                    _ => Some(input),
                };
                let did_place = placed.is_some_and(|state| place(access, pos, state, flags));
                if did_place {
                    if !strict {
                        updates.push((pos, old));
                    }
                    count += 1;
                } else if affected {
                    count += 1;
                }
            }
        }
    }
    if !strict {
        access.with_world(|world| {
            for (pos, old) in updates {
                update_neighbours(world, pos, old);
            }
        });
    }
    if count == 0 {
        return Err(fail("commands.fill.failed"));
    }
    Ok(count)
}

// 无后缀时整条命令共用一个 World；读写方块实体时要在操作之间交还区域借用。
// Plain commands share one World. Entity loads need the region between block operations.
trait BlockAccess {
    fn with_world<R>(&mut self, action: impl FnOnce(&mut World) -> R) -> R;
    fn read_entity(&self, _pos: BlockPos) -> Option<mc_bamboo_nbt::Tag> {
        None
    }
    fn load_entity(&mut self, _pos: BlockPos, _tag: &mc_bamboo_nbt::Tag) -> bool {
        false
    }
}

impl BlockAccess for World<'_> {
    fn with_world<R>(&mut self, action: impl FnOnce(&mut World) -> R) -> R {
        action(self)
    }
}

struct RegionBlocks<'a> {
    region: &'a mut Region,
    id: PlayerId,
}

impl BlockAccess for RegionBlocks<'_> {
    fn with_world<R>(&mut self, action: impl FnOnce(&mut World) -> R) -> R {
        let (mut level, ticks) = self.region.block_level();
        let mut world = World::new(&mut level, ticks);
        let result = world.causing(Cause::Command, action);
        let effects = world.into_effects();
        interaction::send_effects(self.region, Some(self.id), &effects);
        result
    }

    fn read_entity(&self, pos: BlockPos) -> Option<mc_bamboo_nbt::Tag> {
        crate::region::block_entity_cell::read(self.region, pos).ok()
    }

    fn load_entity(&mut self, pos: BlockPos, tag: &mc_bamboo_nbt::Tag) -> bool {
        use crate::region::block_entity_cell;
        let Some(before) = self.read_entity(pos) else {
            return false;
        };
        if block_entity_cell::write(self.region, pos, tag).is_err() {
            return false;
        }
        let changed = self.read_entity(pos).is_some_and(|after| {
            !mc_bamboo_protocol::components::archive::stack::tags_equal(&before, &after)
        });
        if changed {
            block_entity_cell::set_changed(self.region, pos);
        }
        changed
    }
}

fn place(
    access: &mut impl BlockAccess,
    pos: BlockPos,
    input: &BlockStateInput,
    flags: u32,
) -> bool {
    let placed = access.with_world(|world| place_state(world, pos, input, flags));
    input
        .nbt
        .as_ref()
        .is_some_and(|tag| access.load_entity(pos, tag))
        || placed
}

fn place_state(world: &mut World, pos: BlockPos, input: &BlockStateInput, flags: u32) -> bool {
    let mut state = if flags & UPDATE_KNOWN_SHAPE != 0 {
        input.state
    } else {
        world.update_from_neighbour_shapes(input.state, pos)
    };
    if state.is_air() {
        state = input.state;
    }
    if state != input.state {
        for (name, value) in &input.properties {
            if let Some(next) = state.try_with_text(name, value) {
                state = next;
            }
        }
    }
    world.set_block(pos, state, flags)
}

/// 官方 `ServerLevel.updateNeighboursOnBlockSet`。`setBlock` 的标志里没有 `UPDATE_NEIGHBORS`。
///
/// Official `ServerLevel.updateNeighboursOnBlockSet`. The `setBlock` flags omit `UPDATE_NEIGHBORS`.
pub(crate) fn update_neighbours(world: &mut World, pos: BlockPos, old: BlockState) {
    let state = world.block_state(pos);
    if !old.is_same_block(state) {
        old.affect_neighbors_after_removal(world, pos);
    }
    world.update_neighbors_at(pos, state.block());
    if state.has_analog_output_signal() {
        world.update_neighbour_for_output_signal(pos, state.block());
    }
}

fn place_flags(strict: bool) -> u32 {
    UPDATE_CLIENTS
        | if strict {
            UPDATE_SKIP_ALL_SIDEEFFECTS
        } else {
            UPDATE_SKIP_BLOCK_ENTITY_SIDEEFFECTS
        }
}

/// 方块世界把范围内的区块都当成在内存里，加载没加载要问区块表。
/// The block world treats every in-range chunk as present; ask the chunk table.
fn chunk_loaded(region: &Region, pos: BlockPos) -> Result<(), CommandFail> {
    if region.chunks.is_loaded(pos.chunk()) {
        Ok(())
    } else {
        Err(fail("argument.pos.unloaded"))
    }
}

pub(crate) fn loaded(world: &World, pos: BlockPos) -> Result<(), CommandFail> {
    if !world.has_chunk_at(pos) {
        return Err(fail("argument.pos.unloaded"));
    }
    if !world.is_in_world_bounds(pos) {
        return Err(fail("argument.pos.outofworld"));
    }
    Ok(())
}

/// 官方 `BlockPosArgument.getLoadedBlockPos`：先查 `level.hasChunkAt`（没加载报
/// `argument.pos.unloaded`），再查 `level.isInWorldBounds`（水平 ±3000 万或高度出界报
/// `argument.pos.outofworld`）。
///
/// Official `BlockPosArgument.getLoadedBlockPos`: first `level.hasChunkAt`
/// (`argument.pos.unloaded`), then `level.isInWorldBounds` (horizontal ±30M or build
/// height → `argument.pos.outofworld`).
pub(super) fn loaded_block(region: &Region, pos: BlockPos) -> Result<BlockPos, CommandFail> {
    if !region.chunks.is_loaded(pos.chunk()) {
        return Err(fail("argument.pos.unloaded"));
    }
    if outside_horizontal_bounds(pos) || region.chunks.block(pos).is_none() {
        return Err(fail("argument.pos.outofworld"));
    }
    Ok(pos)
}

pub(super) fn outside_horizontal_bounds(pos: BlockPos) -> bool {
    !(-30_000_000..30_000_000).contains(&pos.x) || !(-30_000_000..30_000_000).contains(&pos.z)
}

pub(crate) fn required_block_pos(
    parsed: &ParsedCommand,
    name: &str,
) -> Result<Coordinates, CommandFail> {
    parsed
        .get(name)
        .and_then(|value| value.as_block_pos())
        .ok_or_else(|| fail("command.failed"))
}

fn required_state<'a>(
    parsed: &'a ParsedCommand,
    name: &str,
) -> Result<&'a BlockStateInput, CommandFail> {
    parsed
        .get(name)
        .and_then(|value| value.as_block_state())
        .ok_or_else(|| fail("command.failed"))
}

pub(crate) fn block_position(coords: Coordinates, source: source::Source) -> BlockPos {
    BlockPos::containing(source::position(coords, source))
}
