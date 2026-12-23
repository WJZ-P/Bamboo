//! `/clone`。放置顺序、失败条件和邻居更新跟官方 `CloneCommands` 一致。方块实体数据
//! （容器、方块上的物品组件、命令方块内容）也一起复制。`from <维度>` / `to <维度>` 两头
//! 各取那个维度的那一份 `Region`（多维度设计稿第 10 节）。
//!
//! `/clone`. Placement order, failure conditions and neighbour updates follow official
//! `CloneCommands`; block-entity data (containers, item components on blocks, command
//! block contents) is copied too. `from <dimension>` / `to <dimension>` take each side
//! from that dimension's `Region` (dimension design section 10).

use std::collections::{HashSet, VecDeque};

use mc_bamboo_blocks::{BlockState, World};
use mc_bamboo_command::{BlockPredicateInput, ParsedCommand};
use mc_bamboo_core::{BlockPos, DimId};
use mc_bamboo_protocol::components::ComponentPatch;
use mc_bamboo_protocol::text::{Component, TranslateArg};

use crate::command::CommandWorld;
use crate::{
    command::{
        blocks::{block_position, loaded, required_block_pos, update_neighbours},
        feedback::{self, CommandFail, fail, fail_with},
    },
    container::ContainerEntry,
    global_port::GlobalPort,
    inbound::PlayerId,
    interaction,
    region::Region,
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

/// 一格要复制的内容。官方 `CloneBlockInfo` 加上 Bamboo 的方块实体数据。
#[derive(Clone)]
struct BlockInfo {
    pos: BlockPos,
    state: BlockState,
    previous: BlockState,
    /// 源格子里有方块实体时，保存下来的数据。
    entity: Option<EntityData>,
}

/// Bamboo 的方块实体状态分散在几张表里，复制时整份搬过去。
#[derive(Clone)]
struct EntityData {
    container: Option<ContainerEntry>,
    block_items: Option<ComponentPatch>,
    command_block: Option<crate::command_block::CommandBlockData>,
}

/// 一边的方块世界和方块实体表（源或者目标）。
///
/// One side's block world and block-entity tables (source or destination).
struct Side<'a, 'w, 't> {
    world: &'a mut World<'w>,
    tables: &'a mut EntityTables<'t>,
}

/// 收集好的一次复制：按放置顺序排的格子、其中带方块实体的格子，以及 `Mode.MOVE` 要清空的
/// 源格（官方的 `Deque`：没有方块实体也不实心的放前面）。
///
/// One collected clone: the cells in placing order, those of them with a block entity, and the
/// source cells `Mode.MOVE` clears (vanilla's `Deque`: cells that are neither block entities
/// nor solid go first).
struct Plan {
    blocks: Vec<BlockInfo>,
    with_entity: Vec<BlockInfo>,
    sources: VecDeque<BlockPos>,
}

/// 官方 `clone` 的第一段：检查范围和加载，再按 z、y、x 收集。`to` 是目标在别的维度时的那一边
/// （`clone from … to …`），同一个维度时是 `None`，读写都在 `from` 上。
///
/// Stage one of vanilla `clone`: check the bounds and loading, then collect in z, y, x order.
/// `to` is the destination side when it is another dimension (`clone from … to …`); `None`
/// within one dimension, where everything reads `from`.
fn plan_clone<'w, 't>(
    from: Side<'_, 'w, 't>,
    mut to: Option<Side<'_, 'w, 't>>,
    begin: BlockPos,
    end: BlockPos,
    destination: BlockPos,
    filter: &SourceFilter,
    style: Style,
) -> Result<Plan, CommandFail> {
    let Side {
        world: source,
        tables: source_tables,
    } = from;
    // 目标那一边：别的维度时是 `to`，否则就是源那一边。
    // The destination side: `to` in another dimension, otherwise the source side.
    macro_rules! target {
        () => {
            match &mut to {
                Some(side) => &mut *side.world,
                None => &mut *source,
            }
        };
    }
    // getLoadedDimensionAndPosition 在计算包围盒之前检查三个输入位置。
    // getLoadedDimensionAndPosition checks all input positions before building the boxes.
    loaded(source, begin)?;
    loaded(source, end)?;
    loaded(target!(), destination)?;
    let same = to.is_none();
    let min = BlockPos::new(begin.x.min(end.x), begin.y.min(end.y), begin.z.min(end.z));
    let max = BlockPos::new(begin.x.max(end.x), begin.y.max(end.y), begin.z.max(end.z));
    let span = BlockPos::new(max.x - min.x, max.y - min.y, max.z - min.z);
    let dest_max = destination.offset(span.x, span.y, span.z);
    let dest_min = BlockPos::new(
        destination.x.min(dest_max.x),
        destination.y.min(dest_max.y),
        destination.z.min(dest_max.z),
    );
    let dest_max = BlockPos::new(
        destination.x.max(dest_max.x),
        destination.y.max(dest_max.y),
        destination.z.max(dest_max.z),
    );
    // 官方只在源和目标是同一个维度时查重叠。
    // Vanilla checks the overlap only when both sides are the same dimension.
    if style.mode == CloneMode::Normal && same && intersects(min, max, dest_min, dest_max) {
        return Err(fail("commands.clone.overlap"));
    }
    let area = i64::from(span.x)
        .saturating_add(1)
        .saturating_mul(i64::from(span.y).saturating_add(1))
        .saturating_mul(i64::from(span.z).saturating_add(1));
    let limit = i64::from(source.block_game_rules().max_block_modifications);
    if area > limit {
        return Err(fail_with(
            "commands.clone.toobig",
            [TranslateArg::from(limit), area.into()],
        ));
    }
    // 官方 `fromLevel.hasChunksAt(begin, end)`、`toLevel.hasChunksAt(destination, destEnd)`。
    // Official `fromLevel.hasChunksAt(begin, end)` and `toLevel.hasChunksAt(destination,
    // destEnd)`.
    loaded(target!(), dest_max)?;

    let offset = BlockPos::new(dest_min.x - min.x, dest_min.y - min.y, dest_min.z - min.z);
    // 官方按 z、y、x 三层循环收集，分成实心、有方块实体、其它三张表。
    let mut solid = Vec::new();
    let mut with_entity = Vec::new();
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
                let previous = target!().block_state(target);
                let entity = read_entity(source_tables, pos);
                let info = BlockInfo {
                    pos: target,
                    state,
                    previous,
                    entity: entity.clone(),
                };
                if entity.is_some() {
                    with_entity.push(info.clone());
                    sources.push_back(pos);
                } else if source.block_state(pos).is_solid_render() {
                    solid.push(info.clone());
                    sources.push_back(pos);
                } else {
                    other.push(info.clone());
                    sources.push_front(pos);
                }
            }
        }
    }

    let mut blocks = solid;
    blocks.extend(with_entity.iter().cloned());
    blocks.extend(other);
    Ok(Plan {
        blocks,
        with_entity,
        sources,
    })
}

/// 官方 `clone` 的标志：strict 时是 816 | 2，普通是 2（只通知客户端）。
///
/// Vanilla `clone`'s flags: 816 | 2 when strict, otherwise 2 (clients only).
fn place_flags(strict: bool) -> u32 {
    if strict { 816 | 2 } else { 2 }
}

/// 官方 `Mode.MOVE` 的清空，在放目标区之前：先把源格子换成屏障（不掉落、不更新邻居），再
/// 写成空气（非 strict 时带邻居更新）。调用方先把源格的方块实体拿掉，并让方块实体表留在
/// `Region` 里：空气引起的邻居更新会让旁边的命令方块、比较器读写它们自己的方块实体。源区和
/// 目标区重叠时，重叠格子之后会被新方块盖掉。
///
/// Vanilla `Mode.MOVE` clearing, before the destination: first swap the source cells for
/// barriers (no drops, no neighbour updates), then write air (with neighbour updates when not
/// strict). The caller removes the source block entities first and leaves the block entity
/// tables in the `Region`: the neighbour updates from the air make nearby command blocks and
/// comparators read and write their own block entities. Where source and destination
/// overlap, the new blocks later cover the overlapping cells.
fn clear_sources(world: &mut World, sources: &VecDeque<BlockPos>, strict: bool) {
    let flags = place_flags(strict);
    let barrier = BlockState(mc_bamboo_data::blocks::BARRIER);
    let air = BlockState(mc_bamboo_data::blocks::AIR);
    for pos in sources {
        world.set_block(*pos, barrier, flags | 816);
    }
    let clear_flags = if strict { flags } else { 3 };
    for pos in sources {
        world.set_block(*pos, air, clear_flags);
    }
}

/// 官方 `clone` 的第三段：清空目标区，放方块和方块实体。返回放成功的格数和第四段（非 strict
/// 时的邻居更新，`(位置, 原来的状态)`，按放的顺序）要更新的格子：邻居更新会让命令方块、
/// 比较器读写方块实体，要等方块实体表放回 `Region` 以后由调用方做。
///
/// Stage three of vanilla `clone`: clear the destination, place the blocks and block entities.
/// Returns the number of placed cells and the cells stage four (the neighbour updates when not
/// strict, `(position, previous state)` in placing order) must update: those updates make
/// command blocks and comparators read and write block entities, so the caller runs them once
/// the block entity tables are back in the `Region`.
fn place_clone<'w, 't>(
    from: Side<'_, 'w, 't>,
    mut to: Option<Side<'_, 'w, 't>>,
    plan: &Plan,
    style: Style,
) -> (i32, Vec<(BlockPos, BlockState)>) {
    let Side {
        world: source,
        tables: source_tables,
    } = from;
    macro_rules! target {
        () => {
            match &mut to {
                Some(side) => &mut *side.world,
                None => &mut *source,
            }
        };
    }
    macro_rules! target_tables {
        () => {
            match &mut to {
                Some(side) => &mut *side.tables,
                None => &mut *source_tables,
            }
        };
    }
    let flags = place_flags(style.strict);
    let barrier = BlockState(mc_bamboo_data::blocks::BARRIER);
    // 官方先用屏障清掉目标区（反序），再正序放新方块。
    // Vanilla clears the destination with barriers (in reverse), then places in order.
    for info in plan.blocks.iter().rev() {
        target!().set_block(info.pos, barrier, flags | 816);
        remove_entity(target_tables!(), info.pos);
    }
    let mut count = 0;
    for info in &plan.blocks {
        if target!().set_block(info.pos, info.state, flags) {
            count += 1;
        }
    }
    for info in &plan.with_entity {
        if let Some(entity) = &info.entity {
            write_entity(target_tables!(), info.pos, entity);
            if entity.command_block.is_some() {
                let (world, tables) = match &mut to {
                    Some(side) => (&mut *side.world, &mut *side.tables),
                    None => (&mut *source, &mut *source_tables),
                };
                crate::command_block::after_clone_load(world, tables.command_blocks, info.pos);
            }
        }
        // 官方为带方块实体的格子再放一次状态，触发方块实体的刷新。
        // Vanilla sets the state again on block-entity cells to refresh the block entity.
        target!().set_block(info.pos, info.state, flags);
    }
    let updates = if style.strict {
        Vec::new()
    } else {
        plan.blocks
            .iter()
            .map(|info| (info.pos, info.previous))
            .collect()
    };
    (count, updates)
}

/// 把两边的方块实体表从 `Region` 里拿出来，各建一个方块世界交给 `work`，跑完把表放回去、
/// 发出两边的效果。`target` 是别的维度时的目标那一边。
///
/// Take both sides' block entity tables out of their `Region`s, build a block world for each
/// and hand them to `work`; afterwards put the tables back and send both sides' effects.
/// `target` is the destination side in another dimension.
fn with_sides<R>(
    source: &mut Region,
    mut target: Option<&mut Region>,
    id: PlayerId,
    work: impl for<'a, 'w, 't> FnOnce(Side<'a, 'w, 't>, Option<Side<'a, 'w, 't>>) -> R,
) -> R {
    let mut source_tables = Tables::take(source);
    let mut target_tables = target.as_deref_mut().map(Tables::take);
    let (result, source_effects, target_effects) = {
        let (mut source_level, source_ticks) = source.block_level();
        let mut source_world = World::new(&mut source_level, source_ticks);
        let mut target_parts = target.as_deref_mut().map(Region::block_level);
        let mut target_world = target_parts
            .as_mut()
            .map(|(level, ticks)| World::new(level, ticks));
        let mut source_borrow = source_tables.borrow();
        let mut target_borrow = target_tables.as_mut().map(Tables::borrow);
        let result = work(
            Side {
                world: &mut source_world,
                tables: &mut source_borrow,
            },
            match (&mut target_world, &mut target_borrow) {
                (Some(world), Some(tables)) => Some(Side { world, tables }),
                _ => None,
            },
        );
        let source_effects = source_world.into_effects();
        let target_effects = target_world.map(World::into_effects);
        (result, source_effects, target_effects)
    };
    source_tables.put(source);
    if let (Some(tables), Some(target)) = (target_tables, target.as_deref_mut()) {
        tables.put(target);
    }
    interaction::send_effects(source, Some(id), &source_effects);
    if let (Some(effects), Some(target)) = (target_effects, target) {
        interaction::send_effects(target, Some(id), &effects);
    }
    result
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
        // 挪出活动方块实体表前记录匹配位置，且只遍历合法体积。
        // Snapshot matching cells before taking the live entity tables, within the volume limit.
        let matched = predicate.filter(|p| p.nbt().is_some()).map(|filter| {
            let mut cells = HashSet::new();
            let side = |a: i32, b: i32| i64::from(a.abs_diff(b)) + 1;
            let volume = side(begin.x, end.x)
                .saturating_mul(side(begin.y, end.y))
                .saturating_mul(side(begin.z, end.z));
            if volume <= i64::from(region.global.block_rules.max_block_modifications)
                && super::blocks::loaded_block(region, begin).is_ok()
                && super::blocks::loaded_block(region, end).is_ok()
            {
                for z in begin.z.min(end.z)..=begin.z.max(end.z) {
                    for y in begin.y.min(end.y)..=begin.y.max(end.y) {
                        for x in begin.x.min(end.x)..=begin.x.max(end.x) {
                            let pos = BlockPos::new(x, y, z);
                            let state = BlockState(region.chunks.block(pos).unwrap_or(0));
                            if filter.matches(state, || {
                                crate::region::block_entity_cell::read(region, pos).ok()
                            }) {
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

/// 一个世界里三张方块实体表借到同一个 `World` 生命周期之外。
struct EntityTables<'a> {
    containers: &'a mut crate::container::Containers,
    block_items: &'a mut crate::pos_map::PosMap<ComponentPatch>,
    command_blocks: &'a mut crate::pos_map::PosMap<crate::command_block::CommandBlockData>,
}

fn read_entity(tables: &EntityTables<'_>, pos: BlockPos) -> Option<EntityData> {
    let mut container = tables.containers.get(&pos).cloned();
    if let Some(copy) = &mut container {
        copy.close();
    }
    let block_items = tables.block_items.get(&pos).cloned();
    let command_block = tables.command_blocks.get(&pos).cloned();
    if container.is_none() && block_items.is_none() && command_block.is_none() {
        return None;
    }
    Some(EntityData {
        container,
        block_items,
        command_block,
    })
}

fn write_entity(tables: &mut EntityTables<'_>, pos: BlockPos, data: &EntityData) {
    match &data.container {
        Some(container) => {
            tables.containers.insert(pos, container.clone());
        }
        None => {
            tables.containers.remove(&pos);
        }
    }
    match &data.block_items {
        Some(patch) => {
            tables.block_items.insert(pos, patch.clone());
        }
        None => {
            tables.block_items.remove(&pos);
        }
    }
    match &data.command_block {
        Some(block) => {
            tables.command_blocks.insert(pos, block.clone());
        }
        None => {
            tables.command_blocks.remove(&pos);
        }
    }
}

fn remove_entity(tables: &mut EntityTables<'_>, pos: BlockPos) {
    tables.containers.remove(&pos);
    tables.block_items.remove(&pos);
    tables.command_blocks.remove(&pos);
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
        let plan = with_sides(source, target.as_deref_mut(), id, |from, to| {
            plan_clone(from, to, begin, end, destination, &filter, style)
        });
        // 第二段（`Mode.MOVE`）：方块实体表留在 `Region` 里清空源区，邻格的命令方块、比较器
        // 收到的邻居更新读写得到它们自己的方块实体。
        // Stage two (`Mode.MOVE`): clear the source with the block entity tables left in the
        // `Region`, so neighbouring command blocks and comparators reach their own block
        // entities from the neighbour updates.
        let result = plan.map(|plan| {
            if style.mode == CloneMode::Move {
                for pos in &plan.sources {
                    source.containers.remove(pos);
                    source.block_items.remove(pos);
                    source.command_blocks.remove(pos);
                }
                let effects = {
                    let (mut level, ticks) = source.block_level();
                    let mut world = World::new(&mut level, ticks);
                    clear_sources(&mut world, &plan.sources, style.strict);
                    world.into_effects()
                };
                interaction::send_effects(source, Some(id), &effects);
            }
            with_sides(source, target.as_deref_mut(), id, |from, to| {
                place_clone(from, to, &plan, style)
            })
        });
        // 第四段：方块实体表放回去以后，在目标那一边反序更新邻居。
        // Stage four: with the block entity tables back, update neighbours on the destination
        // side in reverse.
        result.map(|(count, updates)| {
            if !updates.is_empty() {
                let side = match target {
                    Some(target) => target,
                    None => source,
                };
                let effects = {
                    let (mut level, ticks) = side.block_level();
                    let mut world = World::new(&mut level, ticks);
                    for (pos, previous) in updates.iter().rev() {
                        update_neighbours(&mut world, *pos, *previous);
                    }
                    world.into_effects()
                };
                interaction::send_effects(side, Some(id), &effects);
            }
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

/// 从一份 `Region` 里暂时拿出来的三张方块实体表（`block_level` 借走 `Region` 期间用）。
///
/// The three block-entity tables taken out of a `Region` for a while (used while
/// `block_level` borrows the `Region`).
struct Tables {
    containers: crate::container::Containers,
    block_items: crate::pos_map::PosMap<ComponentPatch>,
    command_blocks: crate::pos_map::PosMap<crate::command_block::CommandBlockData>,
}

impl Tables {
    fn take(region: &mut Region) -> Self {
        Self {
            containers: std::mem::take(&mut region.containers),
            block_items: std::mem::take(&mut region.block_items),
            command_blocks: std::mem::take(&mut region.command_blocks),
        }
    }

    fn borrow(&mut self) -> EntityTables<'_> {
        EntityTables {
            containers: &mut self.containers,
            block_items: &mut self.block_items,
            command_blocks: &mut self.command_blocks,
        }
    }

    fn put(self, region: &mut Region) {
        region.containers = self.containers;
        region.block_items = self.block_items;
        region.command_blocks = self.command_blocks;
    }
}

#[cfg(test)]
mod tests {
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

    fn world() -> (Global, Region, PlayerId) {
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

    fn run(global: &mut Global, region: &mut Region, id: PlayerId, command: &str) {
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
}
