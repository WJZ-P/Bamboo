//! `/clone`。放置顺序、失败条件和邻居更新跟官方 `CloneCommands` 一致。方块实体整份复制，
//! 和 `/data block` 走同一套单格读写（[`block_entity_cell`]）。`from <维度>` / `to <维度>`
//! 两头各取那个维度的那一份 `Region`（多维度设计稿第 10 节）。
//!
//! `/clone`. Placement order, failure conditions and neighbour updates follow official
//! `CloneCommands`; block entities are copied whole through the same single-cell access as
//! `/data block` ([`block_entity_cell`]). `from <dimension>` / `to <dimension>` take each side
//! from that dimension's `Region` (dimension design section 10).

use std::collections::{HashSet, VecDeque};

use mc_bamboo_blocks::block_hooks::Cause;
use mc_bamboo_blocks::{BlockState, World};
use mc_bamboo_command::{BlockPredicateInput, ParsedCommand};
use mc_bamboo_core::{BlockPos, ChunkPos, DimId};
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::text::{Component, TranslateArg};

use crate::command::CommandWorld;
use crate::{
    command::{
        blocks::{block_position, loaded_block, required_block_pos, update_neighbours},
        feedback::{self, CommandFail, fail, fail_with},
    },
    global_port::GlobalPort,
    inbound::PlayerId,
    interaction,
    region::{Region, block_entity_cell},
};

/// 官方 `CloneCommands.Mode`。`Force` 和 `Move` 允许源和目标重叠。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CloneMode {
    Force,
    Move,
    Normal,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Filter {
    Replace,
    Masked,
    Filtered,
}

#[derive(Clone, Copy)]
struct Style {
    mode: CloneMode,
    filter: Filter,
    strict: bool,
}

/// 一格要复制的内容：目标位置、要放的状态和目标原来的状态。官方 `CloneBlockInfo` 里除了
/// 方块实体的部分。
///
/// One cell to copy: the destination, the state to place and the state it had. Vanilla's
/// `CloneBlockInfo` without the block entity.
#[derive(Clone, Copy)]
struct BlockInfo {
    pos: BlockPos,
    state: BlockState,
    previous: BlockState,
}

/// 收集好的一次复制。
///
/// One collected clone.
struct Plan {
    area: Area,
    /// 按放置顺序排：实心的、带方块实体的、其它的。
    ///
    /// In placing order: solid, with a block entity, other.
    blocks: Vec<BlockInfo>,
    /// `blocks` 里从第几格开始是带方块实体的。
    ///
    /// Where the cells with a block entity start in `blocks`.
    first_entity: usize,
    /// 那些格子的源位置和读出来的方块实体（[`read_entities`] 之前是空的）。
    ///
    /// The source position and the block entity of those cells, empty before
    /// [`read_entities`].
    entities: Vec<(BlockPos, Option<Tag>)>,
    /// `Mode.MOVE` 要清空的源格（官方的 `Deque`：没有方块实体也不实心的放前面）。
    ///
    /// The source cells `Mode.MOVE` clears (vanilla's `Deque`: cells that are neither block
    /// entities nor solid go first).
    sources: VecDeque<BlockPos>,
}

/// 检查过的范围：源区的两个角，和从源到目标的偏移。
///
/// A checked range: the source's corners and the offset from source to destination.
#[derive(Clone, Copy)]
struct Area {
    min: BlockPos,
    max: BlockPos,
    offset: BlockPos,
}

impl Area {
    /// 官方 `clone` 收集之前的检查，先后一样。`target` 是别的维度时的目标那一边。
    ///
    /// The checks vanilla `clone` makes before collecting, in the same order. `target` is the
    /// destination side in another dimension.
    fn check(
        source: &Region,
        target: Option<&Region>,
        (begin, end, destination): (BlockPos, BlockPos, BlockPos),
        mode: CloneMode,
    ) -> Result<Self, CommandFail> {
        let destination_side = target.unwrap_or(source);
        // `getLoadedDimensionAndPosition` 在计算包围盒之前检查三个输入位置。
        // `getLoadedDimensionAndPosition` checks all input positions before building the boxes.
        loaded_block(source, begin)?;
        loaded_block(source, end)?;
        loaded_block(destination_side, destination)?;
        let min = BlockPos::new(begin.x.min(end.x), begin.y.min(end.y), begin.z.min(end.z));
        let max = BlockPos::new(begin.x.max(end.x), begin.y.max(end.y), begin.z.max(end.z));
        let span = BlockPos::new(max.x - min.x, max.y - min.y, max.z - min.z);
        let dest_max = destination.offset(span.x, span.y, span.z);
        // 官方只在源和目标是同一个维度时查重叠。
        // Vanilla checks the overlap only when both sides are the same dimension.
        if mode == CloneMode::Normal
            && target.is_none()
            && intersects(min, max, destination, dest_max)
        {
            return Err(fail("commands.clone.overlap"));
        }
        let area = i64::from(span.x)
            .saturating_add(1)
            .saturating_mul(i64::from(span.y).saturating_add(1))
            .saturating_mul(i64::from(span.z).saturating_add(1));
        let limit = i64::from(source.global.block_rules.max_block_modifications);
        if area > limit {
            return Err(fail_with(
                "commands.clone.toobig",
                [TranslateArg::from(limit), area.into()],
            ));
        }
        // 官方 `fromLevel.hasChunksAt(begin, end)`、`toLevel.hasChunksAt(destination, destEnd)`：
        // 范围里的每个区块都要加载着。目标伸出建筑高度不算没加载，那几格放不下而已。两个角
        // 反着写时官方那个循环一圈不走，之后读方块时当场加载；这里不能当场加载，一样报没加载。
        // Vanilla `fromLevel.hasChunksAt(begin, end)` and `toLevel.hasChunksAt(destination,
        // destEnd)`: every chunk of the range must be loaded. A destination past the build height
        // is not unloaded; those cells just do not get placed. With reversed corners vanilla's
        // loop never runs and reading the blocks loads the chunks on the spot, which cannot
        // happen here, so that reports unloaded as well.
        if !chunks_loaded(source, min, max)
            || !chunks_loaded(destination_side, destination, dest_max)
        {
            return Err(fail("argument.pos.unloaded"));
        }
        let offset = BlockPos::new(
            destination.x - min.x,
            destination.y - min.y,
            destination.z - min.z,
        );
        Ok(Self { min, max, offset })
    }
}

/// 官方 `LevelReader.hasChunksAt`：从 `min` 到 `max` 经过的区块都加载着。
///
/// Vanilla `LevelReader.hasChunksAt`: every chunk from `min` to `max` is loaded.
fn chunks_loaded(region: &Region, min: BlockPos, max: BlockPos) -> bool {
    let (first, last) = (min.chunk(), max.chunk());
    (first.x..=last.x)
        .all(|x| (first.z..=last.z).all(|z| region.chunks.is_loaded(ChunkPos::new(x, z))))
}

/// 官方 `clone` 的第一段：按 z、y、x 收集。`to` 是目标在别的维度时的那一边
/// （`clone from … to …`），同一个维度时是 `None`，读写都在 `from` 上。
///
/// Stage one of vanilla `clone`: collect in z, y, x order. `to` is the destination side when it
/// is another dimension (`clone from … to …`); `None` within one dimension, where everything
/// reads `from`.
fn plan_clone<'w>(
    source: &mut World<'w>,
    mut to: Option<&mut World<'w>>,
    area: Area,
    filter: &SourceFilter,
    style: Style,
) -> Plan {
    let Area { min, max, offset } = area;
    // 官方按 z、y、x 三层循环收集，分成实心、有方块实体、其它三张表。
    // Vanilla collects in z, y, x order into three lists: solid, block entities and other.
    let mut solid = Vec::new();
    let mut with_entity = Vec::new();
    let mut entities = Vec::new();
    let mut other = Vec::new();
    let mut sources = VecDeque::new();
    for z in min.z..=max.z {
        for y in min.y..=max.y {
            for x in min.x..=max.x {
                let pos = BlockPos::new(x, y, z);
                let state = source.block_state(pos);
                if !filter.passes(style.filter, state, pos) {
                    continue;
                }
                let target = pos.offset(offset.x, offset.y, offset.z);
                let info = BlockInfo {
                    pos: target,
                    state,
                    previous: to.as_deref_mut().unwrap_or(source).block_state(target),
                };
                if state.has_block_entity() {
                    with_entity.push(info);
                    entities.push((pos, None));
                    sources.push_back(pos);
                } else if state.is_solid_render() || state.is_collision_shape_full_block() {
                    solid.push(info);
                    sources.push_back(pos);
                } else {
                    other.push(info);
                    sources.push_front(pos);
                }
            }
        }
    }

    let first_entity = solid.len();
    let mut blocks = solid;
    blocks.append(&mut with_entity);
    blocks.append(&mut other);
    Plan {
        area,
        blocks,
        first_entity,
        entities,
        sources,
    }
}

/// 读出源格的方块实体，官方收集时的 `saveCustomOnly` 加 `components()`。要在清空源区和放目标
/// 区之前读：两边可能重叠。
///
/// Read the source block entities, vanilla's `saveCustomOnly` plus `components()` while
/// collecting. This comes before the source is cleared and the destination placed, since the two
/// may overlap.
fn read_entities(source: &Region, plan: &mut Plan) {
    for (pos, tag) in &mut plan.entities {
        *tag = block_entity_cell::read(source, *pos)
            .inspect_err(|error| tracing::warn!(?pos, ?error, "could not read a block entity"))
            .ok();
    }
}

/// 官方 `clone` 的标志：strict 时是 816 | 2，普通是 2（只通知客户端）。
///
/// Vanilla `clone`'s flags: 816 | 2 when strict, otherwise 2 (clients only).
fn place_flags(strict: bool) -> u32 {
    if strict { 816 | 2 } else { 2 }
}

/// 官方 `Mode.MOVE` 的清空，在放目标区之前：先把源格子换成屏障（不掉落、不更新邻居），再
/// 写成空气（非 strict 时带邻居更新）。源区和目标区重叠时，重叠格子之后会被新方块盖掉。
///
/// Vanilla `Mode.MOVE` clearing, before the destination: first swap the source cells for
/// barriers (no drops, no neighbour updates), then write air (with neighbour updates when not
/// strict). Where source and destination overlap, the new blocks later cover the overlapping
/// cells.
fn clear_sources(source: &mut Region, id: PlayerId, plan: &Plan, strict: bool) {
    in_world(source, id, |world| {
        let flags = place_flags(strict);
        let barrier = BlockState(mc_bamboo_data::blocks::BARRIER);
        let air = BlockState(mc_bamboo_data::blocks::AIR);
        for pos in &plan.sources {
            world.set_block(*pos, barrier, flags | 816);
        }
        let clear_flags = if strict { flags } else { 3 };
        for pos in &plan.sources {
            world.set_block(*pos, air, clear_flags);
        }
    });
}

/// 官方 `clone` 的后两段，都在目标那一边：清空目标区，放方块，再放方块实体；非 strict 时按放的
/// 顺序反过来更新邻居。返回放成功的格数。
///
/// The last two stages of vanilla `clone`, both on the destination side: clear it, place the
/// blocks, then the block entities; when not strict, update the neighbours in reverse placing
/// order. Returns the number of placed cells.
fn place_clone(target: &mut Region, id: PlayerId, plan: &Plan, style: Style) -> i32 {
    let flags = place_flags(style.strict);
    let barrier = BlockState(mc_bamboo_data::blocks::BARRIER);
    // 官方先用屏障清掉目标区（反序），再正序放新方块。
    // Vanilla clears the destination with barriers (in reverse), then places in order.
    let count = in_world(target, id, |world| {
        for info in plan.blocks.iter().rev() {
            world.set_block(info.pos, barrier, flags | 816);
        }
        let mut count = 0;
        for info in &plan.blocks {
            if world.set_block(info.pos, info.state, flags) {
                count += 1;
            }
        }
        count
    });
    // 官方逐格 `loadCustomOnly` + `setComponents` + `setChanged`，再放一次状态。状态没变时
    // 那次 `setBlock` 什么也不做；放旁边的方块时变过的（箱子的左右半边）这里改回来。
    // Vanilla runs `loadCustomOnly`, `setComponents` and `setChanged` cell by cell, then sets the
    // state again. That does nothing for an unchanged state; one that changed as its neighbours
    // were placed (a chest half) is put back here.
    for (info, (_, tag)) in plan.blocks[plan.first_entity..].iter().zip(&plan.entities) {
        if let Some(tag) = tag
            && let Err(error) = block_entity_cell::set_data(target, info.pos, tag)
        {
            tracing::warn!(pos = ?info.pos, ?error, "could not install a cloned block entity");
        }
        if target.chunks.block(info.pos) != Some(info.state.0) {
            in_world(target, id, |world| {
                world.set_block(info.pos, info.state, flags);
            });
        }
    }
    if !style.strict {
        in_world(target, id, |world| {
            for info in plan.blocks.iter().rev() {
                update_neighbours(world, info.pos, info.previous);
            }
        });
    }
    count
}

/// 官方 `clone` 最后的 `toLevel.getBlockTicks().copyAreaFrom(fromLevel.getBlockTicks(), …)`：
/// 源区排着的方块计划刻照抄到目标区，供电的循环命令方块、正在数时间的中继器和按钮因此接着走。
/// 每种模式都做，不看过滤，搬走时源区的刻也留着；流体的计划刻官方不抄。
///
/// The `toLevel.getBlockTicks().copyAreaFrom(fromLevel.getBlockTicks(), …)` at the end of
/// vanilla `clone`: the block ticks scheduled in the source are copied to the destination, so a
/// powered repeating command block, a repeater or a button counting down carries on. Every mode
/// does it regardless of the filter, and moving leaves the source's ticks in place. Vanilla does
/// not copy fluid ticks.
fn copy_block_ticks(source: &mut Region, target: Option<&mut Region>, area: Area) {
    let ticks = source.block_ticks.copy_area(area.min, area.max);
    // 官方全世界一个 `gameTime`；这里每个岛有自己的时钟，到期时刻换算成目标那边的。
    // Vanilla has one `gameTime`; here each island has its own clock, so the trigger times are
    // converted to the target's.
    let from = source.tick.game_time();
    let target = target.unwrap_or(source);
    let shift = target.tick.game_time() - from;
    target.block_ticks.paste_area(ticks, area.offset, shift);
}

/// 建一个方块世界跑 `work`，再发出它的效果。
///
/// Run `work` in a block world, then send its effects.
fn in_world<R>(region: &mut Region, id: PlayerId, work: impl FnOnce(&mut World) -> R) -> R {
    let (result, effects) = {
        let (mut level, ticks) = region.block_level();
        let mut world = World::new(&mut level, ticks);
        let result = world.causing(Cause::Command, work);
        (result, world.into_effects())
    };
    interaction::send_effects(region, Some(id), &effects);
    result
}

/// 两边各建一个方块世界，收集这次复制，再读出源格的方块实体。`target` 是别的维度时的目标那
/// 一边。
///
/// Build a block world for each side, collect the clone and read the source block entities.
/// `target` is the destination side in another dimension.
fn collect(
    source: &mut Region,
    target: Option<&mut Region>,
    area: (BlockPos, BlockPos, BlockPos),
    filter: &SourceFilter,
    style: Style,
) -> Result<Plan, CommandFail> {
    let area = Area::check(source, target.as_deref(), area, style.mode)?;
    let mut plan = {
        let (mut level, ticks) = source.block_level();
        let mut world = World::new(&mut level, ticks);
        let mut parts = target.map(Region::block_level);
        let mut other = parts
            .as_mut()
            .map(|(level, ticks)| World::new(level, ticks));
        plan_clone(&mut world, other.as_mut(), area, filter, style)
    };
    read_entities(source, &mut plan);
    Ok(plan)
}

fn intersects(a: BlockPos, b: BlockPos, c: BlockPos, d: BlockPos) -> bool {
    a.x <= d.x && c.x <= b.x && a.y <= d.y && c.y <= b.y && a.z <= d.z && c.z <= b.z
}

struct SourceFilter<'a> {
    predicate: Option<&'a BlockPredicateInput>,
    matched: Option<HashSet<BlockPos>>,
}

impl<'a> SourceFilter<'a> {
    fn new(
        region: &Region,
        begin: BlockPos,
        end: BlockPos,
        predicate: Option<&'a BlockPredicateInput>,
    ) -> Self {
        // 建方块世界前记录匹配位置，且只遍历合法体积。
        // Snapshot matching cells before building the block worlds, within the volume limit.
        let matched = predicate.filter(|p| p.nbt().is_some()).map(|filter| {
            let mut cells = HashSet::new();
            let side = |a: i32, b: i32| i64::from(a.abs_diff(b)) + 1;
            let volume = side(begin.x, end.x)
                .saturating_mul(side(begin.y, end.y))
                .saturating_mul(side(begin.z, end.z));
            if volume <= i64::from(region.global.block_rules.max_block_modifications)
                && loaded_block(region, begin).is_ok()
                && loaded_block(region, end).is_ok()
            {
                for z in begin.z.min(end.z)..=begin.z.max(end.z) {
                    for y in begin.y.min(end.y)..=begin.y.max(end.y) {
                        for x in begin.x.min(end.x)..=begin.x.max(end.x) {
                            let pos = BlockPos::new(x, y, z);
                            let state = BlockState(region.chunks.block(pos).unwrap_or(0));
                            if filter.matches(state, || block_entity_cell::read(region, pos).ok()) {
                                cells.insert(pos);
                            }
                        }
                    }
                }
            }
            cells
        });
        Self { predicate, matched }
    }

    fn passes(&self, kind: Filter, state: BlockState, pos: BlockPos) -> bool {
        match kind {
            Filter::Replace => true,
            Filter::Masked => !state.is_air(),
            Filter::Filtered => match &self.matched {
                Some(cells) => cells.contains(&pos),
                None => self
                    .predicate
                    .is_some_and(|filter| filter.matches_state(state)),
            },
        }
    }
}

/// 命令树里每个可执行节点的样式由 `Builder` 绑成单独的闭包；这里导出一组入口。
macro_rules! variants {
    ($($name:ident : $filter:ident, $mode:ident, $strict:expr;)*) => {
        $(pub(crate) fn $name(
            port: &mut GlobalPort<'_>,
            region: &mut CommandWorld<'_>,
            id: PlayerId,
            parsed: &ParsedCommand,
        ) -> Result<(), CommandFail> {
            clone_command(port, region, id, parsed, Style {
                filter: Filter::$filter,
                mode: CloneMode::$mode,
                strict: $strict,
            })
        })*
    };
}

variants! {
    replace_normal: Replace, Normal, false;
    replace_force: Replace, Force, false;
    replace_move: Replace, Move, false;
    masked_normal: Masked, Normal, false;
    masked_force: Masked, Force, false;
    masked_move: Masked, Move, false;
    filtered_normal: Filtered, Normal, false;
    filtered_force: Filtered, Force, false;
    filtered_move: Filtered, Move, false;
    strict_replace_normal: Replace, Normal, true;
    strict_replace_force: Replace, Force, true;
    strict_replace_move: Replace, Move, true;
    strict_masked_normal: Masked, Normal, true;
    strict_masked_force: Masked, Force, true;
    strict_masked_move: Masked, Move, true;
    strict_filtered_normal: Filtered, Normal, true;
    strict_filtered_force: Filtered, Force, true;
    strict_filtered_move: Filtered, Move, true;
}

fn clone_command(
    port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
    style: Style,
) -> Result<(), CommandFail> {
    let _ = port;
    let (begin, end, destination, filter) = {
        let command_source = crate::command::source::of(region, id);
        let begin = block_position(required_block_pos(parsed, "begin")?, command_source);
        let end = block_position(required_block_pos(parsed, "end")?, command_source);
        let destination =
            block_position(required_block_pos(parsed, "destination")?, command_source);
        let filter = parsed
            .get("filter")
            .and_then(|value| value.as_block_predicate())
            .cloned();
        (begin, end, destination, filter)
    };
    // 官方 `clone [from <sourceDimension>] … [to <targetDimension>] …`：没写的一边都是来源
    // 所在的维度（`source.getLevel()`）。
    // Official `clone [from <sourceDimension>] … [to <targetDimension>] …`: an omitted side
    // is the source's level (`source.getLevel()`).
    let dimension = |name: &str| -> Result<DimId, CommandFail> {
        match parsed.get(name).and_then(|value| value.as_str()) {
            Some(key) => DimId::from_key(key)
                .ok_or_else(|| fail_with("argument.dimension.invalid", [key.to_owned().into()])),
            None => Ok(region.current()),
        }
        .map(|dim| {
            if super::command_world::broken(super::command_world::DimBreak::CloneSameDim) {
                region.current()
            } else {
                dim
            }
        })
    };
    let from = dimension("sourceDimension")?;
    let to = dimension("targetDimension")?;
    region.region_or_blank(from);
    region.region_or_blank(to);
    let source_box = (begin, end);
    let far = |corner: i32, a: i32, b: i32| {
        corner.saturating_add(i32::try_from(a.abs_diff(b)).unwrap_or(i32::MAX))
    };
    let target_box = (
        destination,
        BlockPos::new(
            far(destination.x, begin.x, end.x),
            destination.y,
            far(destination.z, begin.z, end.z),
        ),
    );
    if from == to {
        region.stand_among(from, &[], &[source_box, target_box]);
    } else {
        region.stand_among(from, &[], &[source_box]);
        region.stand_among(to, &[], &[target_box]);
    }
    let result = {
        let (source, mut target) = region.pair_mut(from, to);
        let filter = SourceFilter::new(source, begin, end, filter.as_ref());
        collect(
            source,
            target.as_deref_mut(),
            (begin, end, destination),
            &filter,
            style,
        )
        .map(|plan| {
            if style.mode == CloneMode::Move {
                clear_sources(source, id, &plan, style.strict);
            }
            let count = place_clone(target.as_deref_mut().unwrap_or(source), id, &plan, style);
            copy_block_ticks(source, target, plan.area);
            count
        })
    };
    let count = result?;
    if count == 0 {
        return Err(fail("commands.clone.failed"));
    }
    feedback::success(
        region,
        id,
        Component::translate("commands.clone.success", [count.into()]),
        true,
    );
    // 官方 `CloneCommands.clone` 返回复制的方块数。
    // Official `CloneCommands.clone` returns the number of blocks cloned.
    feedback::set_result(count);
    Ok(())
}

#[cfg(test)]
pub(crate) mod entity_tests;

#[cfg(test)]
mod tick_tests;

#[cfg(test)]
pub(crate) mod tests {
    use mc_bamboo_core::BlockPos;
    use mc_bamboo_data::blocks;
    use mc_bamboo_protocol::packet::play::{ClientInformation, GameMode};
    use uuid::Uuid;

    use crate::{
        command::{self, commands},
        global::Global,
        inbound::PlayerId,
        player::Player,
        region::Region,
    };

    pub(crate) fn world() -> (Global, Region, PlayerId) {
        let mut region = Region::new(2, 20, false);
        let id = PlayerId(1);
        let mut player = Player::new(
            id,
            Uuid::from_u128(1),
            "Kitten".to_owned(),
            GameMode::Creative,
            ClientInformation::default(),
            mc_bamboo_core::Vec3::new(8.5, -59.0, 8.5),
        );
        player.permission_level = 2;
        player.is_op = true;
        region.insert_player(player);
        (Global::default(), region, id)
    }

    pub(crate) fn run(global: &mut Global, region: &mut Region, id: PlayerId, command: &str) {
        command::on_command(global, region, id, command, None);
    }

    fn at(region: &Region, pos: BlockPos) -> u32 {
        region.chunks.block(pos).unwrap_or(0)
    }

    #[test]
    fn replace_copies_a_rectangle_and_force_allows_overlap() {
        let (mut global, mut region, id) = world();
        let y = mc_bamboo_world::flat::surface_y() + 1;
        run(
            &mut global,
            &mut region,
            id,
            &format!("fill 2 {y} 2 3 {y} 2 stone"),
        );
        run(
            &mut global,
            &mut region,
            id,
            &format!("clone 2 {y} 2 3 {y} 2 5 {y} 2"),
        );
        assert_eq!(at(&region, BlockPos::new(5, y, 2)), blocks::STONE);
        assert_eq!(at(&region, BlockPos::new(6, y, 2)), blocks::STONE);
        // normal 模式不允许重叠，force 可以复制到原地。
        run(
            &mut global,
            &mut region,
            id,
            &format!("clone 2 {y} 2 3 {y} 2 2 {y} 2"),
        );
        assert_eq!(at(&region, BlockPos::new(5, y, 2)), blocks::STONE);
        run(
            &mut global,
            &mut region,
            id,
            &format!("clone 2 {y} 2 3 {y} 2 2 {y} 2 force"),
        );
        assert_eq!(at(&region, BlockPos::new(2, y, 2)), blocks::STONE);
    }

    #[test]
    fn masked_skips_air_and_filtered_uses_a_predicate() {
        let (mut global, mut region, id) = world();
        let y = mc_bamboo_world::flat::surface_y() + 1;
        run(
            &mut global,
            &mut region,
            id,
            &format!("setblock 2 {y} 2 stone"),
        );
        run(
            &mut global,
            &mut region,
            id,
            &format!("clone 2 {y} 2 3 {y} 2 6 {y} 2 masked"),
        );
        assert_eq!(at(&region, BlockPos::new(6, y, 2)), blocks::STONE);
        assert_eq!(at(&region, BlockPos::new(7, y, 2)), blocks::AIR);
        run(
            &mut global,
            &mut region,
            id,
            &format!("clone 2 {y} 2 3 {y} 2 8 {y} 2 filtered air"),
        );
        assert_eq!(at(&region, BlockPos::new(8, y, 2)), blocks::AIR);
        assert_eq!(at(&region, BlockPos::new(9, y, 2)), blocks::AIR);
    }

    #[test]
    fn move_clears_the_source() {
        let (mut global, mut region, id) = world();
        let y = mc_bamboo_world::flat::surface_y() + 1;
        run(
            &mut global,
            &mut region,
            id,
            &format!("setblock 2 {y} 2 stone"),
        );
        run(
            &mut global,
            &mut region,
            id,
            &format!("clone 2 {y} 2 2 {y} 2 4 {y} 2 replace move"),
        );
        let source_state = at(&region, BlockPos::new(2, y, 2));
        let target_state = at(&region, BlockPos::new(4, y, 2));
        assert_eq!(
            source_state,
            blocks::AIR,
            "source={source_state} target={target_state}"
        );
        assert_eq!(target_state, blocks::STONE);
    }

    /// 官方 `CloneCommands.clone` 的 `Mode.MOVE` 允许源区和目标区重叠。
    ///
    /// 手算：源区 x=2,3,4（z=2 固定），方块依次是 stone、dirt、stone；
    /// 目标起点 x=3，所以三格的映射是 2→3、3→4、4→5。
    /// 官方顺序是「先收集三格的旧状态（此时 x=3 仍是 dirt），再把源区
    /// 2,3,4 全部屏障→空气，最后把收集到的状态写到 3,4,5」。
    /// 因此结果应为 x=2 空气、x=3 stone、x=4 dirt、x=5 stone。
    /// 如果清空源区放在放完目标区之后，x=3、x=4 会被错误地抹成空气。
    #[test]
    fn overlapping_move_keeps_the_blocks_placed_after_clearing() {
        let (mut global, mut region, id) = world();
        let y = mc_bamboo_world::flat::surface_y() + 1;
        run(
            &mut global,
            &mut region,
            id,
            &format!("setblock 2 {y} 2 stone"),
        );
        run(
            &mut global,
            &mut region,
            id,
            &format!("setblock 3 {y} 2 dirt"),
        );
        run(
            &mut global,
            &mut region,
            id,
            &format!("setblock 4 {y} 2 stone"),
        );
        run(
            &mut global,
            &mut region,
            id,
            &format!("clone 2 {y} 2 4 {y} 2 3 {y} 2 replace move"),
        );
        let states: Vec<u32> = (2..=5)
            .map(|x| at(&region, BlockPos::new(x, y, 2)))
            .collect();
        assert_eq!(
            states,
            vec![blocks::AIR, blocks::STONE, blocks::DIRT, blocks::STONE]
        );
    }

    #[test]
    fn filtered_clone_rejects_out_of_world_extents_before_subtracting() {
        let (mut global, mut region, id) = world();
        run(
            &mut global,
            &mut region,
            id,
            "clone -2147483648 -60 0 2147483647 -60 0 2 -60 2 filtered chest{}",
        );
        assert_eq!(at(&region, BlockPos::new(2, -60, 2)), blocks::AIR);
    }

    #[test]
    fn area_limit_and_overlap_follow_the_official_errors() {
        let (mut global, mut region, id) = world();
        let y = mc_bamboo_world::flat::surface_y() + 1;
        // 正常范围里重叠会失败。
        assert!(
            commands()
                .graph
                .parse(&format!("clone 2 {y} 2 3 {y} 2 2 {y} 2"), 2)
                .is_ok()
        );
        // 把上限降到 1，两个格子就超了。
        run(
            &mut global,
            &mut region,
            id,
            "gamerule max_block_modifications 1",
        );
        run(
            &mut global,
            &mut region,
            id,
            &format!("clone 2 {y} 2 3 {y} 2 6 {y} 2"),
        );
        assert_eq!(at(&region, BlockPos::new(6, y, 2)), blocks::AIR);
    }

    /// 官方 `hasChunksAt`：源区和目标区中间的区块没加载也不行，两端加载着不够。
    ///
    /// Vanilla `hasChunksAt`: an unloaded chunk in the middle of either range fails too, not
    /// only one at the ends.
    #[test]
    fn every_chunk_of_both_ranges_must_be_loaded() {
        // 一格宽的长条，端点在 (0, 0)、(2, 0)；目标在 z 方向隔开。只有 (1, 0) 或 (1, 2) 缺着。
        // A strip one block wide ending in (0, 0) and (2, 0), its copy further along z; only
        // (1, 0) or (1, 2) is missing.
        for (missing, copied) in [(None, true), (Some((1, 0)), false), (Some((1, 2)), false)] {
            for line in [
                "clone 4 -57 4 40 -57 4 4 -57 36",
                "clone 40 -57 4 4 -57 4 4 -57 36",
                "clone 4 -57 4 40 -57 4 4 -57 36 strict masked force",
                "clone 4 -57 4 40 -57 4 4 -57 36 filtered stone move",
            ] {
                let (mut global, mut region, id) = world();
                region.chunks = mc_bamboo_world::store::ChunkStore::loaded();
                for (x, z) in (0..3).flat_map(|x| (0..3).map(move |z| (x, z))) {
                    if missing != Some((x, z)) {
                        region.chunks.load(
                            mc_bamboo_core::ChunkPos::new(x, z),
                            Box::new(mc_bamboo_world::column::ChunkColumn::from_template()),
                        );
                    }
                }
                for x in [4, 40] {
                    assert!(
                        region
                            .chunks
                            .set_block(BlockPos::new(x, -57, 4), blocks::STONE)
                    );
                }
                run(&mut global, &mut region, id, line);
                for x in [4, 40] {
                    let there = at(&region, BlockPos::new(x, -57, 36));
                    assert_eq!(there == blocks::STONE, copied, "{line}, {missing:?}");
                    let moved = copied && line.ends_with("move");
                    let source = at(&region, BlockPos::new(x, -57, 4));
                    assert_eq!(source == blocks::STONE, !moved, "{line}, {missing:?}");
                }
            }
        }
    }

    /// 目标伸出建筑高度：官方只查 `destination` 这一角在不在世界里，放得下的照放。
    ///
    /// A destination past the build height: vanilla checks only the `destination` corner against
    /// the world, and what fits is placed.
    #[test]
    fn a_copy_may_stick_out_of_the_build_height() {
        let (mut global, mut region, id) = world();
        run(&mut global, &mut region, id, "fill 2 -57 2 2 -54 2 stone");
        run(
            &mut global,
            &mut region,
            id,
            "clone 2 -57 2 2 -54 2 6 318 6",
        );
        for y in [318, 319] {
            assert_eq!(at(&region, BlockPos::new(6, y, 6)), blocks::STONE, "{y}");
        }
    }
}
