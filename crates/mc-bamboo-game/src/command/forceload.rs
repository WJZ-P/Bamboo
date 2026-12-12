//! `/forceload`：官方 `ForceLoadCommand`。
//!
//! `add|remove <from> [to]` 给方块坐标框住的每个区块加 / 撤 `forced` 票（官方
//! `ServerLevel.setChunkForced` → `TicketStorage.updateChunkForced`，等级 31），一次最多
//! 256 个区块；`remove all` 撤掉全部；`query` 列出全部，`query <pos>` 查一个。强制区块的
//! 权威副本在 `Global::forced_chunks`，票操作经 `Global::ticket_requests` 交给世界线程的
//! Director，存档写 `chunk_tickets.dat`（[`crate::save_data::chunk_tickets_tag`]）。按来源所在的
//! 维度（官方 `source.getLevel()`）：每个维度一份强制集合（`Global::forced_in`），主世界的票
//! 走 `ticket_requests`，下界、末地的走 `dim_ticket_requests` 交给那个维度的宿主。
//!
//! `/forceload`: official `ForceLoadCommand`. `add|remove <from> [to]` adds / removes the
//! `forced` ticket (official `ServerLevel.setChunkForced` → `TicketStorage.updateChunkForced`,
//! level 31) on every chunk the block coordinates cover, at most 256 chunks at a time;
//! `remove all` removes them all; `query` lists them and `query <pos>` checks one. The
//! authoritative set is `Global::forced_chunks`, ticket operations reach the world
//! thread's Director through `Global::ticket_requests`, and the save is
//! `chunk_tickets.dat` ([`crate::save_data::chunk_tickets_tag`]). Per the source's
//! dimension (official `source.getLevel()`): one forced set per dimension
//! (`Global::forced_in`); the overworld's tickets go through `ticket_requests`, the
//! nether's and end's through `dim_ticket_requests` to that dimension's host.

use mc_bamboo_command::{ParsedCommand, Value};
use mc_bamboo_core::{ChunkPos, DimId};
use mc_bamboo_protocol::text::{Component, TranslateArg};
use mc_bamboo_world::director::TicketOp;

use crate::command::CommandWorld;
use crate::{
    command::{
        feedback::{self, CommandFail, fail, fail_with},
        response::Tracker,
        source,
    },
    global::Global,
    inbound::PlayerId,
    region::Region,
};

/// 官方 `ForceLoadCommand.MAX_CHUNK_LIMIT`。
///
/// Official `ForceLoadCommand.MAX_CHUNK_LIMIT`.
const MAX_CHUNK_LIMIT: i64 = 256;

/// 水平世界边界：`BlockPosArgument.ERROR_OUT_OF_WORLD` 的判定。
///
/// The horizontal world limit behind `BlockPosArgument.ERROR_OUT_OF_WORLD`.
const WORLD_LIMIT: i32 = 30_000_000;

/// 来源所在的维度（官方 `source.getLevel()`）。
///
/// The source's dimension (official `source.getLevel()`).
fn dim_of_source(region: &CommandWorld<'_>) -> DimId {
    if super::command_world::broken(super::command_world::DimBreak::ForceloadOverworld) {
        return DimId::Overworld;
    }
    region.current()
}

/// 给维度 `dim` 的宿主挂 / 撤一张强制票。
///
/// Add or remove one forced ticket on dimension `dim`'s host.
pub(crate) fn request(global: &mut Global, dim: DimId, pos: ChunkPos, forced: bool) {
    let op = TicketOp::Forced { pos, forced };
    match dim {
        DimId::Overworld => global.ticket_requests.push(op),
        other => global.dim_ticket_requests.push((other, op)),
    }
}

/// 官方 `ChunkPos.toString()`：`[x, z]`。
///
/// Official `ChunkPos.toString()`: `[x, z]`.
fn chunk_text(pos: ChunkPos) -> String {
    format!("[{}, {}]", pos.x, pos.z)
}

/// 官方 `ChunkPos.pack()`：低 32 位是 x，高 32 位是 z。
///
/// Official `ChunkPos.pack()`: x in the low 32 bits, z in the high 32 bits.
pub(crate) fn pack(pos: ChunkPos) -> i64 {
    (i64::from(pos.x) & 0xffff_ffff) | ((i64::from(pos.z) & 0xffff_ffff) << 32)
}

/// 官方 `ColumnPosArgument.getColumnPos`：两个坐标按来源位置解开、向下取整成方块列。
///
/// Official `ColumnPosArgument.getColumnPos`: both coordinates resolve against the source
/// position and floor to a block column.
fn column(region: &Region, id: PlayerId, parsed: &ParsedCommand, name: &str) -> Option<(i32, i32)> {
    let [x, z] = parsed.get(name).and_then(Value::as_vec2)?;
    let from = source::of(region, id).position;
    Some((x.get(from.x).floor() as i32, z.get(from.z).floor() as i32))
}

/// 官方 `changeForceLoad`。
///
/// Official `changeForceLoad`.
fn change(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
    add: bool,
) -> Result<(), CommandFail> {
    let from = column(region, id, parsed, "from").ok_or_else(|| fail("command.failed"))?;
    let to = column(region, id, parsed, "to").unwrap_or(from);
    let (min_x, min_z) = (from.0.min(to.0), from.1.min(to.1));
    let (max_x, max_z) = (from.0.max(to.0), from.1.max(to.1));
    if min_x < -WORLD_LIMIT || min_z < -WORLD_LIMIT || max_x >= WORLD_LIMIT || max_z >= WORLD_LIMIT
    {
        return Err(fail("argument.pos.outofworld"));
    }
    let (chunk_min_x, chunk_min_z) = (min_x >> 4, min_z >> 4);
    let (chunk_max_x, chunk_max_z) = (max_x >> 4, max_z >> 4);
    let count =
        (i64::from(chunk_max_x - chunk_min_x) + 1) * (i64::from(chunk_max_z - chunk_min_z) + 1);
    if count > MAX_CHUNK_LIMIT {
        return Err(fail_with(
            "commands.forceload.toobig",
            [
                TranslateArg::from(MAX_CHUNK_LIMIT as i32),
                TranslateArg::from(count),
            ],
        ));
    }
    let dim = dim_of_source(region);
    let dimension = dim.key();
    let mut tracker = Tracker::new();
    for x in chunk_min_x..=chunk_max_x {
        for z in chunk_min_z..=chunk_max_z {
            let pos = ChunkPos::new(x, z);
            // `TicketStorage.updateChunkForced`：同一张票已经在时只续超时，返回假。
            // `TicketStorage.updateChunkForced`: an existing identical ticket only resets
            // its timeout and returns false.
            let changed = if add {
                global.forced_in_mut(dim).insert(pos)
            } else {
                global.forced_in_mut(dim).remove(&pos)
            };
            if changed {
                request(global, dim, pos, add);
            }
            tracker.track_bool(pos, changed);
        }
    }
    let (failed, single, multiple) = if add {
        (
            "commands.forceload.added.failure",
            "commands.forceload.added.single",
            "commands.forceload.added.multiple",
        )
    } else {
        (
            "commands.forceload.removed.failure",
            "commands.forceload.removed.single",
            "commands.forceload.removed.multiple",
        )
    };
    let message = match tracker.non_zero() {
        (_, 0) => return Err(fail(failed)),
        (Some(&only), _) => Component::translate(
            single,
            [
                Component::text(chunk_text(only)).into(),
                Component::text(dimension).into(),
            ],
        ),
        (None, changed) => Component::translate(
            multiple,
            [
                TranslateArg::from(changed),
                Component::text(dimension).into(),
                Component::text(chunk_text(ChunkPos::new(chunk_min_x, chunk_min_z))).into(),
                Component::text(chunk_text(ChunkPos::new(chunk_max_x, chunk_max_z))).into(),
            ],
        ),
    };
    feedback::success(region, id, message, true);
    feedback::set_result(tracker.total());
    Ok(())
}

/// `/forceload add <from> [to]`。
pub(crate) fn add(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    change(global, region, id, parsed, true)
}

/// `/forceload remove <from> [to]`。
pub(crate) fn remove(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    change(global, region, id, parsed, false)
}

/// 撤掉该维度的全部强制票，命令和测试批次收尾共用。
/// Clear all forced tickets in this dimension for commands and completed test batches.
pub(crate) fn clear(global: &mut Global, dim: DimId) {
    for pos in std::mem::take(global.forced_in_mut(dim)) {
        request(global, dim, pos, false);
    }
}

/// `/forceload remove all`：撤掉全部强制票，广播 `removed.all`，返回 0。
///
/// `/forceload remove all`: remove every forced ticket, broadcast `removed.all`, return 0.
pub(crate) fn remove_all(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    _parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let dim = dim_of_source(region);
    let dimension = dim.key();
    clear(global, dim);
    feedback::success(
        region,
        id,
        Component::translate(
            "commands.forceload.removed.all",
            [Component::text(dimension).into()],
        ),
        true,
    );
    feedback::set_result(0);
    Ok(())
}

/// `/forceload query`：官方 `listForceLoad`。按 `ChunkPos.pack()` 排序列出，一个都没有时
/// 发红色的 `added.none`（不是报错），返回强制区块数。
///
/// `/forceload query`: official `listForceLoad`. Lists in `ChunkPos.pack()` order; with
/// none it sends the red `added.none` (not an error); returns the forced chunk count.
pub(crate) fn list(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    _parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let dimension = dim_of_source(region).key();
    let mut chunks: Vec<ChunkPos> = global
        .forced_in(dim_of_source(region))
        .iter()
        .copied()
        .collect();
    chunks.sort_by_key(|&pos| pack(pos));
    let count = i32::try_from(chunks.len()).unwrap_or(i32::MAX);
    let joined = chunks
        .iter()
        .map(|&pos| chunk_text(pos))
        .collect::<Vec<_>>()
        .join(", ");
    match chunks.len() {
        0 => {
            let message = Component::translate(
                "commands.forceload.added.none",
                [Component::text(dimension).into()],
            );
            feedback::report(
                region,
                id,
                "",
                &CommandFail {
                    message,
                    cursor: None,
                },
            );
        }
        1 => feedback::success(
            region,
            id,
            Component::translate(
                "commands.forceload.list.single",
                [Component::text(dimension).into(), joined.into()],
            ),
            false,
        ),
        _ => feedback::success(
            region,
            id,
            Component::translate(
                "commands.forceload.list.multiple",
                [
                    TranslateArg::from(count),
                    Component::text(dimension).into(),
                    joined.into(),
                ],
            ),
            false,
        ),
    }
    feedback::set_result(count);
    Ok(())
}

/// `/forceload query <pos>`：官方 `queryForceLoad`。
///
/// `/forceload query <pos>`: official `queryForceLoad`.
pub(crate) fn query(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let (x, z) = column(region, id, parsed, "pos").ok_or_else(|| fail("command.failed"))?;
    let pos = ChunkPos::new(x >> 4, z >> 4);
    let dimension = dim_of_source(region).key();
    if !global.forced_in(dim_of_source(region)).contains(&pos) {
        return Err(fail_with(
            "commands.forceload.query.failure",
            [
                TranslateArg::from(chunk_text(pos)),
                TranslateArg::from(dimension),
            ],
        ));
    }
    feedback::success(
        region,
        id,
        Component::translate(
            "commands.forceload.query.success",
            [
                Component::text(chunk_text(pos)).into(),
                Component::text(dimension).into(),
            ],
        ),
        false,
    );
    feedback::set_result(1);
    Ok(())
}

#[cfg(test)]
mod tests;
