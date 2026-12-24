//! `/item`：官方 `ItemCommands`。
//!
//! 目标和来源都是一个 `ItemAccessor`：方块（`BlockItemAccessor`，方块实体得是容器）或者一组
//! 实体（`EntityItemAccessor`）。槽位来源展开成槽号，按 `SlotProvider.getSlot` 留下存在的槽
//! （顺序和重复都保留），读写都走 [`super::slots`]。
//!
//! - `replace` / `fill` / `override` 按 `ItemProvider` 把物品一格一格放进去：`replace` 放完
//!   就停，`fill` 循环放满，`override` 放完以后剩下的格放空。每个目标从头开始。
//! - `modify` 只改非空的格，逐格 `get → 复制 → 修饰器 → set`。
//! - 用到 `contents` 的来源（物品里的容器当槽位）走来源树：`replace` 一类直接写真实的槽，
//!   `modify` 先在这一组槽位的快照上改完再写回（修饰器要读世界）。
//! - 一个槽都没选中（槽不存在，或者 `modify` 选中的格全空）报「没有这个槽」；选中了但一格
//!   都没放进去报「目标没变」。成功消息和返回值照 `CommandResponseTracker`：返回值是成功
//!   放进去的格数之和。
//!
//! `/item`: vanilla `ItemCommands`. Target and source are an `ItemAccessor`: a block
//! (`BlockItemAccessor`, whose block entity must be a container) or a set of entities
//! (`EntityItemAccessor`). A slot source expands to slot ids; the slots `SlotProvider.getSlot`
//! knows are kept (order and duplicates included); reads and writes go through
//! [`super::slots`]. `replace` / `fill` / `override` hand items out through an `ItemProvider`
//! (stop when out, cycle, or pad with empty); `modify` edits non-empty slots only. No selected
//! slot fails with "no such slot", no successful write with "target failed"; the result is the
//! number of slots written.

use std::{cell::Cell, collections::BTreeMap, rc::Rc, sync::Arc};

use mc_bamboo_command::{
    ItemSupply, ParsedCommand, SlotBackend, SlotHolder, SlotSourceInput, Value,
};
use mc_bamboo_core::BlockPos;
use mc_bamboo_loot::{LootContext, LootFunction, LootParams, Position};
use mc_bamboo_protocol::{
    components::{ComponentValue, defaults},
    item::ItemStack,
    text::{Color, Component, TranslateArg},
};

use crate::{
    command::{
        CommandWorld,
        blocks::{block_position, loaded_block},
        command_world::Dims,
        feedback::{self, CommandFail, fail, fail_with},
        players, predicate_view,
        response::Tracker,
        select::{self, Target},
        slots::{self, BlockRole},
        source,
    },
    global_port::GlobalPort,
    inbound::PlayerId,
    region::Region,
};

/// 官方 `ItemCommands` 注册的三种 `ItemDistributor`。
///
/// The three `ItemDistributor`s vanilla `ItemCommands` registers.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Distributor {
    /// `ItemProvider.of`：放完就停。
    Replace,
    /// `ItemProvider.cycle`：循环放。
    Fill,
    /// `ItemProvider.of(...).orElseProvide(EMPTY)`：放完以后放空。
    Override,
}

pub(crate) fn replace(
    port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let _ = port;
    set_command(region, id, parsed, Distributor::Replace)
}

pub(crate) fn fill(
    port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let _ = port;
    set_command(region, id, parsed, Distributor::Fill)
}

pub(crate) fn override_items(
    port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let _ = port;
    set_command(region, id, parsed, Distributor::Override)
}

/// `item modify <目标> <槽位> <修饰器>`。
///
/// `item modify <target> <slots> <modifier>`.
pub(crate) fn modify(
    port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let _ = port;
    let target = accessor(region, id, parsed, "target")?;
    let slots = slot_source(parsed, "slots")?;
    let modifier =
        modifier(&region.global.data.loot, parsed)?.ok_or_else(|| fail("command.failed"))?;
    let mut selected = 0;
    let mut tracker = Tracker::new();
    if slots.uses_tree() {
        selected = modify_tree(region, id, &target, slots, &modifier, &mut tracker)?;
    } else {
        modify_flat(
            region,
            id,
            &target,
            slots,
            &modifier,
            &mut tracker,
            &mut selected,
        )?;
    }
    if selected == 0 {
        return Err(no_such_slot(slots, Side::Target));
    }
    let (only, count) = tracker.non_zero();
    let total = tracker.total();
    if count == 0 {
        return Err(fail("commands.item.target.failed"));
    }
    let message = match only {
        Some(Owner::Block(pos)) => Component::translate(
            "commands.item.block.modify.success",
            [total.into(), pos.x.into(), pos.y.into(), pos.z.into()],
        ),
        Some(Owner::Entity(target)) => Component::translate(
            "commands.item.entity.modify.success.single",
            [total.into(), entity_display(region, *target).into()],
        ),
        None => Component::translate(
            "commands.item.entity.modify.success.multiple",
            [TranslateArg::from(count)],
        ),
    };
    feedback::success(region, id, message, true);
    feedback::set_result(total);
    Ok(())
}

/// `modify` 的平铺来源：逐格当场读、改、写。
///
/// `modify` over a flat source: each slot is read, modified and written in turn.
fn modify_flat(
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    target: &Accessor,
    slots: &SlotSourceInput,
    modifier: &LootFunction,
    tracker: &mut Tracker<Owner>,
    selected: &mut i32,
) -> Result<(), CommandFail> {
    match target {
        Accessor::Block(pos) => {
            let pos = *pos;
            let existing = block_slots(region.ground_mut(pos), pos, slots)?;
            let mut updated = 0;
            for (index, slot) in existing {
                // `SlotSelector.NON_EMPTY_SLOTS` 套在计数器里：空格不选，也不算选中；
                // `filtered` / `limit_slots` 照目标一侧的选法。
                // `SlotSelector.NON_EMPTY_SLOTS` inside the counter: empty slots are neither
                // selected nor counted; `filtered` / `limit_slots` select as on the target side.
                let now = current(region.ground_mut(pos), pos, slot);
                if now.is_empty() || !slots.selects(index, &now, *selected) {
                    continue;
                }
                *selected += 1;
                let modified = apply_modifier(region, id, modifier, &now)?;
                slots::set_block_slot(region.ground_mut(pos), pos, slot, modified, false);
                updated += 1;
            }
            tracker.track(Owner::Block(pos), updated);
        }
        Accessor::Entities(targets) => {
            for &target in targets {
                let existing = entity_slots(region, target, slots);
                let mut updated = 0;
                for (index, slot, stack) in existing {
                    // `CountingModifier.accept`：每格当场读、改、写，后面的格看得到前面的改动。
                    // `CountingModifier.accept`: each slot is read, modified and written in
                    // turn, so later slots see earlier changes.
                    let now = entity_item(region, target, slot).unwrap_or(stack);
                    if now.is_empty() || !slots.selects(index, &now, *selected) {
                        continue;
                    }
                    *selected += 1;
                    let modified = apply_modifier(region, id, modifier, &now)?;
                    if slots::set_entity_slot(region.region_of(target), target, slot, modified) {
                        updated += 1;
                    }
                }
                tracker.track(Owner::Entity(target), updated);
            }
        }
    }
    Ok(())
}

/// `modify` 的来源树（用到 `contents` 或 `source:"this"`）：每组顶层槽位（连同执行者的）先做
/// 快照，按官方 `modifySlots` 在快照上改完（修饰器要读世界，不能同时改世界），再把改过的格
/// 写回。返回整条命令选中了几格。
///
/// `modify` over a source tree (with `contents` or `source:"this"`): each set of top-level
/// slots (with the executor's) is snapshotted, modified there like vanilla `modifySlots` (the
/// modifier reads the world, which cannot be written at the same time), then the changed
/// slots are written back. Returns how many slots the whole command selected.
fn modify_tree(
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    target: &Accessor,
    slots: &SlotSourceInput,
    modifier: &LootFunction,
    tracker: &mut Tracker<Owner>,
) -> Result<i32, CommandFail> {
    let selected = Rc::new(Cell::new(0));
    let executor = executor_of(region, id, slots);
    match target {
        Accessor::Block(pos) => {
            let pos = *pos;
            let ground = region.ground_mut(pos);
            let items = slots::block_items(ground, pos, &slots.ids, true, BlockRole::Target)?;
            let mut snapshot = Snapshot::new(items, executor_snapshot(region, executor, None));
            let result = slots.modify_slots(
                &mut snapshot,
                &mut |stack| apply_modifier(region, id, modifier, &stack),
                &selected,
            );
            let (own, executor_changes) = snapshot.changed();
            for (slot, stack) in own {
                slots::set_block_slot(region.ground_mut(pos), pos, slot, stack, false);
            }
            write_executor(region, executor, executor_changes);
            tracker.track(Owner::Block(pos), result?);
        }
        Accessor::Entities(targets) => {
            for &target in targets {
                slots::unpack_vehicle(region.region_of(target), target, &slots.ids);
                let items = slots::entity_items(region.region_of(target), target);
                let mut snapshot =
                    Snapshot::new(items, executor_snapshot(region, executor, Some(target)));
                let result = slots.modify_slots(
                    &mut snapshot,
                    &mut |stack| apply_modifier(region, id, modifier, &stack),
                    &selected,
                );
                let (own, executor_changes) = snapshot.changed();
                for (slot, stack) in own {
                    slots::set_entity_slot(region.region_of(target), target, slot, stack);
                }
                write_executor(region, executor, executor_changes);
                tracker.track(Owner::Entity(target), result?);
            }
        }
    }
    Ok(selected.get())
}

/// 来源里有 `source:"this"` 时的执行者（`COMMAND_SLOT_SOURCE` 的 `THIS_ENTITY`，
/// `CommandSourceStack.getEntity()`）；用不到或者没有执行者时是 `None`。
///
/// The executor when the source has `source:"this"` (`THIS_ENTITY` of
/// `COMMAND_SLOT_SOURCE`, `CommandSourceStack.getEntity()`); `None` when unused or absent.
fn executor_of(region: &CommandWorld<'_>, id: PlayerId, slots: &SlotSourceInput) -> Option<Target> {
    if slots.reads_executor() {
        source::of(region, id).entity
    } else {
        None
    }
}

/// 执行者各格的物品。 / The executor's slots.
fn executor_items(
    region: &mut CommandWorld<'_>,
    executor: Option<Target>,
) -> Option<BTreeMap<i32, ItemStack>> {
    executor.map(|executor| slots::entity_items(region.region_of(executor), executor))
}

/// 快照里执行者那一份：执行者就是这个目标时和目标共用一份（`Shared`）。
///
/// The executor's part of a snapshot: when the executor is this very target it shares the
/// target's slots (`Shared`).
fn executor_snapshot(
    region: &mut CommandWorld<'_>,
    executor: Option<Target>,
    target: Option<Target>,
) -> ExecutorSlots {
    match executor {
        None => ExecutorSlots::None,
        Some(executor) if Some(executor) == target => ExecutorSlots::Shared,
        Some(executor) => ExecutorSlots::Own(
            slots::entity_items(region.region_of(executor), executor),
            std::collections::BTreeSet::new(),
        ),
    }
}

fn write_executor(region: &mut CommandWorld<'_>, executor: Option<Target>, changes: SlotWrites) {
    let Some(executor) = executor else {
        return;
    };
    for (slot, stack) in changes {
        slots::set_entity_slot(region.region_of(executor), executor, slot, stack);
    }
}

/// 要写回的格。 / Slots to write back.
type SlotWrites = Vec<(i32, ItemStack)>;

/// 快照里执行者的槽。 / The executor's slots in a snapshot.
enum ExecutorSlots {
    None,
    Shared,
    Own(BTreeMap<i32, ItemStack>, std::collections::BTreeSet<i32>),
}

/// 一组顶层槽位（和执行者的槽）的快照：读写都在本地，记下改过哪些格。
///
/// A snapshot of one set of top-level slots (and the executor's): reads and writes stay
/// local, noting which slots changed.
struct Snapshot {
    items: BTreeMap<i32, ItemStack>,
    changed: std::collections::BTreeSet<i32>,
    executor: ExecutorSlots,
}

impl Snapshot {
    fn new(items: BTreeMap<i32, ItemStack>, executor: ExecutorSlots) -> Self {
        Self {
            items,
            changed: std::collections::BTreeSet::new(),
            executor,
        }
    }

    /// 改过的格：目标自己的，和执行者另有一份时执行者的。
    ///
    /// The changed slots: the target's own, and the executor's when it has its own copy.
    fn changed(mut self) -> (SlotWrites, SlotWrites) {
        let own = self
            .changed
            .iter()
            .filter_map(|slot| Some((*slot, self.items.remove(slot)?)))
            .collect();
        let executor = match &mut self.executor {
            ExecutorSlots::Own(items, changed) => changed
                .iter()
                .filter_map(|slot| Some((*slot, items.remove(slot)?)))
                .collect(),
            ExecutorSlots::None | ExecutorSlots::Shared => Vec::new(),
        };
        (own, executor)
    }

    fn side(
        &mut self,
        holder: SlotHolder,
    ) -> Option<(
        &mut BTreeMap<i32, ItemStack>,
        &mut std::collections::BTreeSet<i32>,
    )> {
        match (holder, &mut self.executor) {
            (SlotHolder::Container, _) | (SlotHolder::This, ExecutorSlots::Shared) => {
                Some((&mut self.items, &mut self.changed))
            }
            (SlotHolder::This, ExecutorSlots::Own(items, changed)) => Some((items, changed)),
            (SlotHolder::This, ExecutorSlots::None) | (SlotHolder::Absent, _) => None,
        }
    }
}

impl SlotBackend for Snapshot {
    fn get(&mut self, holder: SlotHolder, slot: i32) -> Option<ItemStack> {
        self.side(holder)?.0.get(&slot).cloned()
    }

    fn set(&mut self, holder: SlotHolder, slot: i32, stack: ItemStack) -> bool {
        let Some((items, changed)) = self.side(holder) else {
            return false;
        };
        let Some(entry) = items.get_mut(&slot) else {
            return false;
        };
        *entry = stack;
        changed.insert(slot);
        true
    }
}

/// 执行者的槽，直接读写执行者（`THIS_ENTITY`）。
///
/// The executor's slots, read and written in place (`THIS_ENTITY`).
fn executor_get(
    world: &mut CommandWorld<'_>,
    executor: Option<Target>,
    slot: i32,
) -> Option<ItemStack> {
    entity_item(world, executor?, slot)
}

fn executor_set(
    world: &mut CommandWorld<'_>,
    executor: Option<Target>,
    slot: i32,
    stack: ItemStack,
) -> bool {
    executor.is_some_and(|executor| {
        slots::set_entity_slot(world.region_of(executor), executor, slot, stack)
    })
}

/// 方块容器的顶层槽位，直接读写容器；`source:"this"` 的格读写执行者。
///
/// A block container's top-level slots, read and written in place; `source:"this"` slots go
/// to the executor.
struct BlockSlots<'a, 'w> {
    world: &'a mut CommandWorld<'w>,
    pos: BlockPos,
    present: BTreeMap<i32, ItemStack>,
    executor: Option<Target>,
}

impl SlotBackend for BlockSlots<'_, '_> {
    fn get(&mut self, holder: SlotHolder, slot: i32) -> Option<ItemStack> {
        match holder {
            SlotHolder::Container => self
                .present
                .contains_key(&slot)
                .then(|| current(self.world.ground_mut(self.pos), self.pos, slot)),
            SlotHolder::This => executor_get(self.world, self.executor, slot),
            SlotHolder::Absent => None,
        }
    }

    fn set(&mut self, holder: SlotHolder, slot: i32, stack: ItemStack) -> bool {
        match holder {
            SlotHolder::Container => {
                let ground = self.world.ground_mut(self.pos);
                slots::set_block_slot(ground, self.pos, slot, stack, false);
                true
            }
            SlotHolder::This => executor_set(self.world, self.executor, slot, stack),
            SlotHolder::Absent => false,
        }
    }
}

/// 一个实体的顶层槽位，直接读写实体；`source:"this"` 的格读写执行者。
///
/// One entity's top-level slots, read and written in place; `source:"this"` slots go to the
/// executor.
struct EntitySlots<'a, 'w> {
    world: &'a mut CommandWorld<'w>,
    target: Target,
    executor: Option<Target>,
}

impl SlotBackend for EntitySlots<'_, '_> {
    fn get(&mut self, holder: SlotHolder, slot: i32) -> Option<ItemStack> {
        match holder {
            SlotHolder::Container => entity_item(self.world, self.target, slot),
            SlotHolder::This => executor_get(self.world, self.executor, slot),
            SlotHolder::Absent => None,
        }
    }

    fn set(&mut self, holder: SlotHolder, slot: i32, stack: ItemStack) -> bool {
        match holder {
            SlotHolder::Container => {
                slots::set_entity_slot(self.world.region_of(self.target), self.target, slot, stack)
            }
            SlotHolder::This => executor_set(self.world, self.executor, slot, stack),
            SlotHolder::Absent => false,
        }
    }
}

/// `replace` / `fill` / `override` 的执行节点：`with <物品> [数量]` 或 `from <来源> <槽位> [修饰器]`。
///
/// The executable nodes of `replace` / `fill` / `override`: `with <item> [count]` or
/// `from <source> <slots> [modifier]`.
fn set_command(
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
    distributor: Distributor,
) -> Result<(), CommandFail> {
    let target = accessor(region, id, parsed, "target")?;
    let slots = slot_source(parsed, "slots")?;
    if let Some(item) = parsed.get("item").and_then(Value::as_item) {
        let count = parsed.get("count").and_then(Value::as_integer).unwrap_or(1);
        let (stack, _) = create_item_stack(item, count)?;
        return set_items(
            region,
            id,
            &target,
            slots,
            distributor,
            std::slice::from_ref(&stack),
            Some(&stack),
        );
    }
    let source = accessor(region, id, parsed, "source")?;
    let source_slots = slot_source(parsed, "sourceSlots")?;
    let modifier = modifier(&region.global.data.loot, parsed)?;
    let items = get_items(region, id, &source, source_slots, modifier.as_deref())?;
    set_items(region, id, &target, slots, distributor, &items, None)
}

/// 先检查打好补丁后的堆叠上限，再检查组件能否一起使用。
///
/// Check the patched limit before validating the component combination.
pub(super) fn create_item_stack(
    item: &mc_bamboo_command::ItemInput,
    count: i32,
) -> Result<(ItemStack, i32), CommandFail> {
    let stack = item.stack(count);
    let patched = !stack.added.is_empty() || !stack.removed.is_empty();
    let limit = if patched || stack.is_empty() {
        stack.max_stack_size()
    } else {
        item.item.max_stack_size
    };
    if count > limit {
        return Err(fail_with(
            "arguments.item.overstacked",
            [TranslateArg::from(item.item.name), limit.into()],
        ));
    }
    if patched {
        mc_bamboo_protocol::components::validate::validate_stack(&stack).map_err(|error| {
            use mc_bamboo_protocol::codec::DecodeError;
            let reason = match error {
                DecodeError::InvalidComponentValue(reason) => reason.to_owned(),
                _ => error.to_string(),
            };
            fail_with("arguments.item.malformed", [reason.into()])
        })?;
    }
    Ok((stack, limit))
}

/// 一个 `ItemAccessor`。
///
/// One `ItemAccessor`.
enum Accessor {
    Block(BlockPos),
    Entities(Vec<Target>),
}

/// `CommandResponseTracker` 记的元素：方块位置或者实体。
///
/// The element a `CommandResponseTracker` records: a block position or an entity.
#[derive(Clone, Copy)]
enum Owner {
    Block(BlockPos),
    Entity(Target),
}

/// 是目标那一侧还是来源那一侧报错。
///
/// Whether the error is about the target side or the source side.
#[derive(Clone, Copy)]
enum Side {
    Target,
    Source,
}

/// `ArgProvider.access`：方块是 `BlockPosArgument.getLoadedBlockPos`，实体是
/// `EntityArgument.getEntities`（一个都没有时报错）。
///
/// `ArgProvider.access`: a block is `BlockPosArgument.getLoadedBlockPos`, entities are
/// `EntityArgument.getEntities` (failing when there are none).
fn accessor(
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
    name: &str,
) -> Result<Accessor, CommandFail> {
    let value = parsed.get(name).ok_or_else(|| fail("command.failed"))?;
    if let Some(selector) = value.as_entity() {
        let targets = select::targets(region, id, players::level_of(region, id), selector)?;
        return Ok(Accessor::Entities(targets));
    }
    let coords = value.as_block_pos().ok_or_else(|| fail("command.failed"))?;
    let pos = block_position(coords, source::of(region, id));
    let ground = region.ground(region.current(), pos);
    Ok(Accessor::Block(loaded_block(ground, pos)?))
}

fn slot_source<'a>(
    parsed: &'a ParsedCommand,
    name: &str,
) -> Result<&'a SlotSourceInput, CommandFail> {
    match parsed.get(name) {
        Some(Value::SlotSource(slots)) => Ok(slots),
        _ => Err(fail("command.failed")),
    }
}

/// 修饰器参数：名字取 `data` 那一代注册的修饰器，内联值解码成战利品函数
/// （`LootItemFunctions.DIRECT_CODEC`），里面按名字的引用和标签也看这一代。
///
/// The modifier argument: a name is the modifier registered in the generation of `data`;
/// an inline value decodes into a loot function (`LootItemFunctions.DIRECT_CODEC`), with
/// its references by name and tags resolved in the same generation.
fn modifier(
    data: &mc_bamboo_loot::LootData,
    parsed: &ParsedCommand,
) -> Result<Option<Arc<LootFunction>>, CommandFail> {
    match parsed.get("modifier") {
        Some(Value::String(name)) => data.item_modifier(name).map(Some).ok_or_else(|| {
            fail_with(
                "argument.resource_or_id.no_such_element",
                [name.as_str().into(), "minecraft:item_modifier".into()],
            )
        }),
        Some(Value::Nbt(tag)) => data
            .scope(|| LootFunction::parse(&predicate_view::tag_to_json(tag, None)))
            .map(|modifier| Some(Arc::new(modifier)))
            .map_err(|_| fail("argument.resource_or_id.failed_to_parse")),
        _ => Ok(None),
    }
}

/// 目标一侧：槽位来源里这个方块容器有的槽，带上在 `ids` 里的序号，顺序和重复照旧。选不选
/// 由 [`SlotSourceInput::selects`] 逐格当场判（官方 `SlotSelector`）。
///
/// The target side: the slots of the source this block container has, with their index in
/// `ids`, in order with duplicates. [`SlotSourceInput::selects`] decides each slot as it comes
/// (vanilla `SlotSelector`).
fn block_slots(
    region: &mut Region,
    pos: BlockPos,
    slots: &SlotSourceInput,
) -> Result<Vec<(usize, i32)>, CommandFail> {
    let items = slots::block_items(region, pos, &slots.ids, true, BlockRole::Target)?;
    Ok(slots
        .ids
        .iter()
        .enumerate()
        .filter(|(_, id)| items.contains_key(id))
        .map(|(index, id)| (index, *id))
        .collect())
}

/// 同 [`block_slots`]，一个实体，带上读的时候的物品。
///
/// Like [`block_slots`], for one entity, with the items as read.
fn entity_slots(
    region: &mut CommandWorld<'_>,
    target: Target,
    slots: &SlotSourceInput,
) -> Vec<(usize, i32, ItemStack)> {
    slots::unpack_vehicle(region.region_of(target), target, &slots.ids);
    let items = slots::entity_items(region.region_of(target), target);
    slots
        .ids
        .iter()
        .enumerate()
        .filter_map(|(index, id)| items.get(id).map(|stack| (index, *id, stack.clone())))
        .collect()
}

fn entity_item(region: &mut CommandWorld<'_>, target: Target, slot: i32) -> Option<ItemStack> {
    slots::unpack_vehicle(region.region_of(target), target, &[slot]);
    slots::entity_items(region.region_of(target), target).remove(&slot)
}

fn current(region: &Region, pos: BlockPos, slot: i32) -> ItemStack {
    slots::BlockContainer::at(region, pos).map_or_else(ItemStack::empty, |container| {
        container.item(region, pos, slot)
    })
}

/// `ItemCommands.getItems`：来源各格物品的副本（空格也算一件），有修饰器时逐件修饰；一件都没有
/// 时报来源「没有这个槽」。
///
/// `ItemCommands.getItems`: copies of the source slots' items (an empty slot counts too),
/// each passed through the modifier when there is one; none at all fails with the source's
/// "no such slot".
fn get_items(
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    source: &Accessor,
    slots: &SlotSourceInput,
    modifier: Option<&LootFunction>,
) -> Result<Vec<ItemStack>, CommandFail> {
    let executor = executor_of(region, id, slots);
    let copies: Vec<ItemStack> = match source {
        Accessor::Block(pos) => {
            let ground = region.ground_mut(*pos);
            let own = slots::block_items(ground, *pos, &slots.ids, true, BlockRole::Source)?;
            let executor = executor_items(region, executor);
            slots.item_copies(&own, executor.as_ref())
        }
        Accessor::Entities(targets) => {
            let executor = executor_items(region, executor);
            targets
                .iter()
                .flat_map(|&target| {
                    slots::unpack_vehicle(region.region_of(target), target, &slots.ids);
                    slots.item_copies(
                        &slots::entity_items(region.region_of(target), target),
                        executor.as_ref(),
                    )
                })
                .collect()
        }
    };
    let items = match modifier {
        Some(modifier) => copies
            .iter()
            .map(|stack| apply_modifier(region, id, modifier, stack))
            .collect::<Result<Vec<_>, _>>()?,
        None => copies,
    };
    if items.is_empty() {
        return Err(no_such_slot(slots, Side::Source));
    }
    Ok(items)
}

/// 官方 `ItemProvider` 的三种实现（`ArrayItemProvider`、`Cycled`、`FallbackItemProvider`）。
///
/// The three vanilla `ItemProvider` implementations (`ArrayItemProvider`, `Cycled`,
/// `FallbackItemProvider`).
struct Provider<'a> {
    items: &'a [ItemStack],
    distributor: Distributor,
    position: usize,
}

impl Provider<'_> {
    fn restart(&mut self) {
        self.position = 0;
    }

    /// 第 `at` 件：`Cycled` 绕回开头，另两种过了末尾是空物品（`Fallback` 的空，`Array`
    /// 不会走到这里）。
    ///
    /// Item `at`: `Cycled` wraps around, the other two give empty past the end (`Fallback`'s
    /// empty; `Array` never gets there).
    fn at(&self, at: usize) -> ItemStack {
        match self.distributor {
            Distributor::Fill if !self.items.is_empty() => {
                self.items[at % self.items.len()].clone()
            }
            _ => self.items.get(at).cloned().unwrap_or_else(ItemStack::empty),
        }
    }
}

impl ItemSupply for Provider<'_> {
    fn has_next(&self) -> bool {
        match self.distributor {
            Distributor::Replace => self.position < self.items.len(),
            Distributor::Fill => !self.items.is_empty(),
            Distributor::Override => true,
        }
    }

    fn next(&mut self) -> ItemStack {
        let stack = self.at(self.position);
        self.position = self.position.saturating_add(1);
        stack
    }

    fn peek(&mut self) -> ItemStack {
        self.at(self.position)
    }

    /// `ArrayItemProvider.findNext` 从当前位置往后找；`Cycled` 绕一圈；`Fallback` 找不到时看
    /// 空物品，非空条件下也找不到。
    ///
    /// `ArrayItemProvider.findNext` searches onwards; `Cycled` goes round once; `Fallback`
    /// then tests its empty item, which never passes a non-empty test.
    fn find_next_non_empty(&mut self) -> bool {
        let len = self.items.len();
        let found = match self.distributor {
            Distributor::Fill => (0..len)
                .find(|offset| !self.items[(self.position + offset) % len].is_empty())
                .map(|offset| self.position + offset),
            Distributor::Replace | Distributor::Override => {
                (self.position..len).find(|&index| !self.items[index].is_empty())
            }
        };
        match found {
            Some(position) => {
                self.position = position;
                true
            }
            None => false,
        }
    }
}

/// `ItemCommands.setItems`：每个目标从头取物品，逐格 `replaceSlotItems`，再按
/// `getReplaceSuccess` 反馈。`known` 是 `with` 给的物品（消息里带上它的名字）。
///
/// `ItemCommands.setItems`: each target restarts the provider and runs
/// `replaceSlotItems` slot by slot, then reports through `getReplaceSuccess`. `known` is
/// the `with` item (named in the messages).
fn set_items(
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    target: &Accessor,
    slots: &SlotSourceInput,
    distributor: Distributor,
    items: &[ItemStack],
    known: Option<&ItemStack>,
) -> Result<(), CommandFail> {
    let mut provider = Provider {
        items,
        distributor,
        position: 0,
    };
    let mut selected = 0;
    let mut tracker = Tracker::new();
    if slots.uses_tree() {
        let executor = executor_of(region, id, slots);
        selected = set_tree(region, target, slots, executor, &mut provider, &mut tracker)?;
    } else {
        set_flat(
            region,
            target,
            slots,
            &mut provider,
            &mut tracker,
            &mut selected,
        )?;
    }
    if selected == 0 {
        return Err(no_such_slot(slots, Side::Target));
    }
    let (only, count) = tracker.non_zero();
    let total = tracker.total();
    if count == 0 {
        return Err(match known {
            Some(item) => fail_with(
                "commands.item.target.failed.known_item",
                [Component::text(format!(
                    "{} {}",
                    item.count,
                    mc_bamboo_data::items::ITEMS[item.item as usize].name
                ))
                .into()],
            ),
            None => fail("commands.item.target.failed"),
        });
    }
    let message = match (only, known) {
        (Some(Owner::Block(pos)), None) => Component::translate(
            "commands.item.block.replace.success",
            [total.into(), pos.x.into(), pos.y.into(), pos.z.into()],
        ),
        (Some(Owner::Block(pos)), Some(item)) => Component::translate(
            "commands.item.block.replace.success.known_item",
            [
                total.into(),
                pos.x.into(),
                pos.y.into(),
                pos.z.into(),
                stack_display_name(item).into(),
            ],
        ),
        (Some(Owner::Entity(target)), None) => Component::translate(
            "commands.item.entity.replace.success.single",
            [total.into(), entity_display(region, *target).into()],
        ),
        (Some(Owner::Entity(target)), Some(item)) => Component::translate(
            "commands.item.entity.replace.success.single.known_item",
            [
                total.into(),
                entity_display(region, *target).into(),
                stack_display_name(item).into(),
            ],
        ),
        (None, None) => Component::translate(
            "commands.item.entity.replace.success.multiple",
            [TranslateArg::from(count)],
        ),
        (None, Some(item)) => Component::translate(
            "commands.item.entity.replace.success.multiple.known_item",
            [TranslateArg::from(count), stack_display_name(item).into()],
        ),
    };
    feedback::success(region, id, message, true);
    feedback::set_result(total);
    Ok(())
}

/// `replaceSlotItems` 的来源树（用到 `contents` 或 `source:"this"`）：直接读写真实的槽。返回
/// 整条命令选中了几格。
///
/// `replaceSlotItems` over a source tree (with `contents` or `source:"this"`): reads and
/// writes the real slots. Returns how many slots the whole command selected.
fn set_tree(
    region: &mut CommandWorld<'_>,
    target: &Accessor,
    slots: &SlotSourceInput,
    executor: Option<Target>,
    provider: &mut Provider<'_>,
    tracker: &mut Tracker<Owner>,
) -> Result<i32, CommandFail> {
    let selected = Rc::new(Cell::new(0));
    match target {
        Accessor::Block(pos) => {
            let pos = *pos;
            let ground = region.ground_mut(pos);
            let present = slots::block_items(ground, pos, &slots.ids, true, BlockRole::Target)?;
            provider.restart();
            let mut backend = BlockSlots {
                world: region,
                pos,
                present,
                executor,
            };
            let written = slots.replace_slots(&mut backend, provider, &selected);
            tracker.track(Owner::Block(pos), written);
        }
        Accessor::Entities(targets) => {
            for &target in targets {
                provider.restart();
                let mut backend = EntitySlots {
                    world: &mut *region,
                    target,
                    executor,
                };
                let written = slots.replace_slots(&mut backend, provider, &selected);
                tracker.track(Owner::Entity(target), written);
            }
        }
    }
    Ok(selected.get())
}

/// `replaceSlotItems` 的平铺来源。
///
/// `replaceSlotItems` over a flat source.
fn set_flat(
    region: &mut CommandWorld<'_>,
    target: &Accessor,
    slots: &SlotSourceInput,
    provider: &mut Provider<'_>,
    tracker: &mut Tracker<Owner>,
    selected: &mut i32,
) -> Result<(), CommandFail> {
    match target {
        Accessor::Block(pos) => {
            let pos = *pos;
            let existing = block_slots(region.ground_mut(pos), pos, slots)?;
            provider.restart();
            let mut written = 0;
            for (index, slot) in existing {
                if !provider.has_next() {
                    break;
                }
                let ground = region.ground_mut(pos);
                if !slots.selects(index, &current(ground, pos, slot), *selected) {
                    continue;
                }
                *selected += 1;
                slots::set_block_slot(ground, pos, slot, provider.next(), false);
                written += 1;
            }
            tracker.track(Owner::Block(pos), written);
        }
        Accessor::Entities(targets) => {
            for &target in targets {
                let existing = entity_slots(region, target, slots);
                provider.restart();
                let mut written = 0;
                for (index, slot, stack) in existing {
                    if !provider.has_next() {
                        break;
                    }
                    // `filtered` 看这一格现在的物品（前面重复的格可能刚写过）。
                    // `filtered` looks at the slot's current item (a duplicate earlier on may
                    // have just been written).
                    let now = if slots.is_filtered() {
                        entity_item(region, target, slot).unwrap_or(stack)
                    } else {
                        stack
                    };
                    if !slots.selects(index, &now, *selected) {
                        continue;
                    }
                    *selected += 1;
                    let stack = provider.next();
                    if slots::set_entity_slot(region.region_of(target), target, slot, stack) {
                        written += 1;
                    }
                }
                tracker.track(Owner::Entity(target), written);
            }
        }
    }
    Ok(())
}

/// 「没有这个槽」：字面量范围带名字，内联来源用 `.unnamed`。
///
/// "No such slot": a literal range is named, an inline source uses `.unnamed`.
fn no_such_slot(slots: &SlotSourceInput, side: Side) -> CommandFail {
    let (named, unnamed) = match side {
        Side::Target => (
            "commands.item.target.no_such_slot",
            "commands.item.target.no_such_slot.unnamed",
        ),
        Side::Source => (
            "commands.item.source.no_such_slot",
            "commands.item.source.no_such_slot.unnamed",
        ),
    };
    match &slots.name {
        Some(name) => fail_with(named, [Component::text(name.clone()).into()]),
        None => fail(unnamed),
    }
}

/// `ItemCommands.applyModifier`：`LootContextParamSets.COMMAND`（来源位置、来源实体），随机源是
/// 世界的；修饰完 `limitSize(getMaxStackSize())`。
///
/// `ItemCommands.applyModifier`: `LootContextParamSets.COMMAND` (source position and
/// entity) with the level's random; the result is `limitSize(getMaxStackSize())`d.
fn apply_modifier(
    region: &CommandWorld<'_>,
    id: PlayerId,
    modifier: &LootFunction,
    stack: &ItemStack,
) -> Result<ItemStack, CommandFail> {
    let command_source = source::of(region, id);
    let sight = region.sight(region.current());
    let this_entity = command_source
        .entity
        .and_then(|entity| predicate_view::entity_view(sight, entity, 0));
    let level = predicate_view::CommandLevel::over(sight);
    let origin = command_source.position;
    let mut params = LootParams::new(0.0).with_origin(Position::new(origin.x, origin.y, origin.z));
    params.level = Some(&level);
    params.this_entity = this_entity;
    let random = sight.hat.random.source();
    let context = LootContext::new(&params, random);
    let modified = modifier
        .apply(crate::loot_stacks::from_item(stack), &context)
        .map_err(|_| fail("command.failed"))?;
    let mut out = crate::loot_stacks::loot_stack(&modified);
    let limit = out.max_stack_size();
    if out.count > limit {
        out.count = limit;
    }
    Ok(out)
}

fn entity_display(region: &CommandWorld<'_>, target: Target) -> Component {
    source::display_name(region, target).unwrap_or_else(|| Component::text(""))
}

/// 官方 `ItemStack.getDisplayName()`：`[名字]`，有自定义名字时斜体；非空物品按稀有度上色、
/// 悬停显示物品。
///
/// Vanilla `ItemStack.getDisplayName()`: `[name]`, italic with a custom name; a non-empty
/// stack is coloured by rarity and shows the item on hover.
pub(crate) fn stack_display_name(stack: &ItemStack) -> Component {
    use mc_bamboo_data::registries::data_component_type as kinds;
    let patch = stack.patch();
    let resolve = |kind| defaults::resolve(stack.item, &patch, kind);
    // `getHoverName` 之外，只有 `custom_name` 才让名字变斜体（成书标题不算）。
    // Besides `getHoverName`, only `custom_name` makes the name italic (a book title
    // does not).
    let mut inner = Component::text("").extra(crate::item_names::hover_name(stack));
    if resolve(kinds::CUSTOM_NAME).is_some() {
        inner = inner.italic();
    }
    let wrapped = Component::translate("chat.square_brackets", [inner.into()]);
    if stack.is_empty() {
        return wrapped;
    }
    let enchanted = matches!(
        resolve(kinds::ENCHANTMENTS),
        Some(ComponentValue::Enchantments(levels)) if !levels.is_empty()
    );
    let rarity = match resolve(kinds::RARITY) {
        Some(ComponentValue::Rarity(rarity)) => *rarity,
        _ => 0,
    };
    // `ItemStack.getRarity`：附魔过的普通 / 少见变稀有，稀有变史诗。
    // `ItemStack.getRarity`: enchanted common / uncommon become rare, rare becomes epic.
    let rarity = match (enchanted, rarity) {
        (true, 0 | 1) => 2,
        (true, 2) => 3,
        (_, rarity) => rarity,
    };
    let color = match rarity {
        1 => Color::Yellow,
        2 => Color::Aqua,
        3 => Color::LightPurple,
        _ => Color::White,
    };
    let mut out = wrapped.color(color);
    if let Ok(mc_bamboo_nbt::Tag::Compound(mut fields)) =
        mc_bamboo_protocol::components::archive::slots::encode_item(stack)
    {
        fields.insert(
            0,
            (
                "action".to_owned(),
                mc_bamboo_nbt::Tag::String("show_item".to_owned()),
            ),
        );
        out = out.with_entry("hover_event", mc_bamboo_nbt::Tag::Compound(fields));
    }
    out
}

#[cfg(test)]
mod tests {
    use mc_bamboo_blocks::entity::{EntityKind, mob::MobType};
    use mc_bamboo_core::BlockPos;
    use mc_bamboo_data::items;
    use mc_bamboo_protocol::{item::ItemStack, packet::play::EquipmentSlot};

    use crate::command::{select::Target, slots, test_support::Scene};

    fn scene() -> Scene {
        Scene::new(&[("Kitten", 2)])
    }

    fn slot(scene: &Scene, id: i32) -> ItemStack {
        slots::entity_items(&scene.region, Target::Player(scene.id(0)))
            .remove(&id)
            .unwrap_or_else(ItemStack::empty)
    }

    fn container(scene: &Scene, pos: BlockPos, index: usize) -> ItemStack {
        scene
            .region
            .containers
            .get(&pos)
            .and_then(|entry| entry.slots.get(index).cloned())
            .unwrap_or_else(ItemStack::empty)
    }

    fn surface() -> i32 {
        mc_bamboo_world::flat::surface_y()
    }

    /// `contents` 槽位来源（官方 `ContentsSlotSource`）：往潜影盒的 `container` 里放东西会加格，
    /// 读的时候展开里面的格，`modify` 改里面的非空格，`execute if items` 数里面的件数；
    /// 收纳袋按重量收，装不下的不放。
    ///
    /// The `contents` slot source (vanilla `ContentsSlotSource`): putting items into a shulker
    /// box's `container` appends slots, reading expands the inner slots, `modify` edits the
    /// non-empty inner slots and `execute if items` counts inside; a bundle goes by weight
    /// and refuses what does not fit.
    #[test]
    fn contents_slot_sources_reach_into_item_containers() {
        use mc_bamboo_protocol::components::contents::{ContentsKind, item_copies};
        let mut scene = scene();
        let inside = |component: &str, slots: &str| {
            format!(
                "{{type:contents,component:{component},slot_source:{{type:slot_range,slots:'{slots}'}}}}"
            )
        };
        scene.run("item replace entity @s hotbar.0 with shulker_box");
        let (messages, result) = scene.run(&format!(
            "item replace entity @s {} with diamond 3",
            inside("container", "hotbar.0")
        ));
        assert_eq!(result, Some(1), "{messages:?}");
        let held = item_copies(&slot(&scene, 0), ContentsKind::Container);
        assert_eq!(held, [ItemStack::new(items::DIAMOND, 3)]);

        let (messages, _) = scene.run(&format!(
            "execute if items entity @s {} diamond",
            inside("container", "hotbar.0")
        ));
        assert_eq!(messages, ["commands.execute.conditional.pass_count(3)"]);

        let (messages, result) = scene.run(&format!(
            "item modify entity @s {} {{type:\"set_count\",count:5}}",
            inside("container", "hotbar.0")
        ));
        assert_eq!(result, Some(1), "{messages:?}");
        let held = item_copies(&slot(&scene, 0), ContentsKind::Container);
        assert_eq!(held, [ItemStack::new(items::DIAMOND, 5)]);

        let (messages, result) = scene.run(&format!(
            "item replace entity @s hotbar.1 from entity @s {}",
            inside("container", "hotbar.0")
        ));
        assert_eq!(result, Some(1), "{messages:?}");
        assert_eq!(slot(&scene, 1), ItemStack::new(items::DIAMOND, 5));

        // 收纳袋：`replace` 先换已有的格（`SimpleMutableContainer.setItem` 先减掉旧的份额），
        // 换不进去的（潜影盒不能进袋）这一件就用掉了，不再加新格。
        // A bundle: `replace` swaps existing slots first (`SimpleMutableContainer.setItem` takes
        // the old share off); an item that cannot go in (a shulker box) is used up and no new
        // slot is added.
        scene.run("item replace entity @s hotbar.2 with bundle");
        let bundle = inside("bundle_contents", "hotbar.2");
        let (messages, result) =
            scene.run(&format!("item replace entity @s {bundle} with dirt 64"));
        assert_eq!(result, Some(1), "{messages:?}");
        let (_, result) = scene.run(&format!("item replace entity @s {bundle} with stone"));
        assert_eq!(result, Some(1));
        let (messages, result) =
            scene.run(&format!("item replace entity @s {bundle} with shulker_box"));
        assert_eq!(result, None, "{messages:?}");
        let held = item_copies(&slot(&scene, 2), ContentsKind::BundleContents);
        assert_eq!(held, [ItemStack::new(items::STONE, 1)]);
    }

    /// `slot_range` 的 `source:"this"`（官方 `COMMAND_SLOT_SOURCE` 的 `THIS_ENTITY`）：不管目标
    /// 是方块还是实体，这一段范围都读写执行者自己的槽；`attacker` 一类在命令里没有，一格都
    /// 没有。
    ///
    /// `slot_range`'s `source:"this"` (`THIS_ENTITY` of vanilla `COMMAND_SLOT_SOURCE`): whether
    /// the target is a block or an entity, the range reads and writes the executor's own slots;
    /// names like `attacker` are absent in commands and give no slots.
    #[test]
    fn this_slot_ranges_reach_the_executor() {
        let mut scene = scene();
        let y = surface() + 1;
        let pos = BlockPos::new(3, y, 3);
        scene.run(&format!("setblock 3 {y} 3 chest"));
        let this = |slots: &str| format!("{{type:slot_range,source:this,slots:'{slots}'}}");
        scene.run("item replace entity @s hotbar.0 with diamond 3");

        let (messages, result) = scene.run(&format!(
            "item replace block 3 {y} 3 container.0 from block 3 {y} 3 {}",
            this("hotbar.0")
        ));
        assert_eq!(result, Some(1), "{messages:?}");
        assert_eq!(container(&scene, pos, 0), ItemStack::new(items::DIAMOND, 3));

        let (messages, result) = scene.run(&format!(
            "item replace block 3 {y} 3 {} with stone 2",
            this("hotbar.1")
        ));
        assert_eq!(result, Some(1), "{messages:?}");
        assert_eq!(slot(&scene, 1), ItemStack::new(items::STONE, 2));
        assert!(container(&scene, pos, 1).is_empty());

        let (messages, result) = scene.run(&format!(
            "item modify block 3 {y} 3 {} {{type:\"set_count\",count:5}}",
            this("hotbar.1")
        ));
        assert_eq!(result, Some(1), "{messages:?}");
        assert_eq!(slot(&scene, 1), ItemStack::new(items::STONE, 5));

        // 执行者就是目标时，`this` 和目标自己的槽是同一份。
        // When the executor is the target, `this` and the target's own slots are the same.
        let (messages, result) = scene.run(&format!(
            "item modify entity @s [{},{{type:slot_range,slots:'hotbar.1'}}] {{type:\"set_count\",count:7}}",
            this("hotbar.1")
        ));
        assert_eq!(result, Some(2), "{messages:?}");
        assert_eq!(slot(&scene, 1), ItemStack::new(items::STONE, 7));

        let (messages, _) = scene.run(&format!(
            "execute if items block 3 {y} 3 {} stone",
            this("hotbar.*")
        ));
        assert_eq!(messages, ["commands.execute.conditional.pass_count(7)"]);

        let (_, result) = scene.run(&format!(
            "item replace block 3 {y} 3 {{type:slot_range,source:attacker,slots:'container.*'}} with stone"
        ));
        assert_eq!(result, None);
        assert!(container(&scene, pos, 1).is_empty());
    }

    /// 熔炉一类和酿造台也是 `Container`（`BlockItemAccessor.getContainer`）：`/item` 和
    /// `execute if items|slots` 读写它们自己存的物品。
    ///
    /// The furnace family and brewing stands are `Container`s too
    /// (`BlockItemAccessor.getContainer`): `/item` and `execute if items|slots` read and write
    /// the items they keep.
    #[test]
    fn furnaces_and_brewing_stands_are_containers() {
        let mut scene = scene();
        let y = surface() + 1;
        scene.run(&format!("setblock 3 {y} 3 furnace strict"));
        let (messages, result) = scene.run(&format!(
            "item replace block 3 {y} 3 container.1 with coal 5"
        ));
        assert_eq!(result, Some(1), "{messages:?}");
        let (messages, _) = scene.run(&format!("execute if items block 3 {y} 3 container.* coal"));
        assert_eq!(messages, ["commands.execute.conditional.pass_count(5)"]);
        let (messages, result) = scene.run(&format!(
            "item replace entity @s hotbar.0 from block 3 {y} 3 container.1"
        ));
        assert_eq!(result, Some(1), "{messages:?}");
        assert_eq!(slot(&scene, 0), ItemStack::new(items::COAL, 5));

        scene.run(&format!("setblock 4 {y} 3 brewing_stand"));
        let (messages, _) = scene.run(&format!("execute if slots block 4 {y} 3 container.*"));
        assert_eq!(messages, ["commands.execute.conditional.pass_count(5)"]);
        let (_, result) = scene.run(&format!(
            "item replace block 4 {y} 3 container.5 with stone"
        ));
        assert_eq!(result, None);
    }

    #[test]
    fn replace_with_an_item_writes_the_slot_and_names_it() {
        let mut scene = scene();
        let (messages, result) = scene.run("item replace entity @s weapon.mainhand with diamond 3");
        assert_eq!(result, Some(1));
        assert_eq!(
            messages,
            [
                "commands.item.entity.replace.success.single.known_item(1, Kitten, \
                 chat.square_brackets(item.minecraft.diamond))"
            ]
        );
        assert_eq!(slot(&scene, 98), ItemStack::new(items::DIAMOND, 3));
        // 超过堆叠上限照官方 `createItemStack` 报错。
        // Above the stack limit fails like vanilla `createItemStack`.
        let (messages, result) =
            scene.run("item replace entity @s weapon.offhand with diamond_sword 2");
        assert_eq!(result, None);
        assert_eq!(
            messages,
            ["arguments.item.overstacked(minecraft:diamond_sword, 1)"]
        );
    }

    #[test]
    fn armour_slots_only_take_matching_items() {
        let mut scene = scene();
        let (messages, _) = scene.run("item replace entity @s armor.chest with diamond");
        assert_eq!(
            messages,
            ["commands.item.target.failed.known_item(1 minecraft:diamond)"]
        );
        let (_, result) = scene.run("item replace entity @s armor.chest with diamond_chestplate");
        assert_eq!(result, Some(1));
        assert_eq!(slot(&scene, 102).item, items::DIAMOND_CHESTPLATE);
        // 头盔槽什么都收。
        // The head slot takes anything.
        let (_, result) = scene.run("item replace entity @s armor.head with stone");
        assert_eq!(result, Some(1));
        assert_eq!(slot(&scene, 103).item, items::STONE);
    }

    #[test]
    fn writing_a_personal_crafting_input_refreshes_the_result() {
        let mut scene = scene();
        scene.run("item replace entity @s player.crafting.0 with oak_log");
        assert_eq!(
            scene.region.players[&scene.id(0)].inventory.slots[0],
            ItemStack::new(items::OAK_PLANKS, 4)
        );
        scene.run("item replace entity @s player.crafting.0 with air");
        assert!(scene.region.players[&scene.id(0)].inventory.slots[0].is_empty());
    }

    #[test]
    fn missing_slots_and_non_containers_fail_like_vanilla() {
        let mut scene = scene();
        let y = surface();
        let (messages, _) = scene.run(&format!(
            "item replace block 2 {y} 2 container.0 with stone"
        ));
        assert_eq!(
            messages,
            [format!("commands.item.target.not_a_container(2, {y}, 2)")]
        );
        scene.run(&format!("setblock 2 {} 2 hopper", y + 1));
        let (messages, _) = scene.run(&format!(
            "item replace block 2 {} 2 container.20 with stone",
            y + 1
        ));
        assert_eq!(
            messages,
            ["commands.item.target.no_such_slot(container.20)"]
        );
        let (messages, _) = scene.run(&format!("item replace block 2 {} 2 [] with stone", y + 1));
        assert_eq!(messages, ["commands.item.target.no_such_slot.unnamed"]);
        // `modify` 只选非空格：空格报没有这个槽。
        // `modify` selects non-empty slots only: an empty one is "no such slot".
        let (messages, _) =
            scene.run("item modify entity @s weapon.mainhand {type:\"set_count\",count:5}");
        assert_eq!(
            messages,
            ["commands.item.target.no_such_slot(weapon.mainhand)"]
        );
    }

    #[test]
    fn containers_fill_override_and_copy_between_owners() {
        let mut scene = scene();
        let y = surface() + 1;
        let pos = BlockPos::new(3, y, 3);
        scene.run(&format!("setblock 3 {y} 3 chest"));
        let (messages, result) =
            scene.run(&format!("item fill block 3 {y} 3 container.* with stone 2"));
        assert_eq!(result, Some(27));
        assert_eq!(
            messages,
            [format!(
                "commands.item.block.replace.success.known_item(27, 3, {y}, 3, \
                 chat.square_brackets(block.minecraft.stone))"
            )]
        );
        assert_eq!(container(&scene, pos, 26), ItemStack::new(items::STONE, 2));
        scene.run("item replace entity @s hotbar.0 with diamond 4");
        let (messages, result) = scene.run(&format!(
            "item override block 3 {y} 3 container.* from entity @s hotbar.0"
        ));
        assert_eq!(result, Some(27));
        assert_eq!(
            messages,
            [format!(
                "commands.item.block.replace.success(27, 3, {y}, 3)"
            )]
        );
        assert_eq!(container(&scene, pos, 0), ItemStack::new(items::DIAMOND, 4));
        assert!(container(&scene, pos, 1).is_empty());
        // 来源格不存在：玩家没有 `container.40`。
        // A missing source slot: players have no `container.40`.
        let (messages, _) = scene.run(&format!(
            "item replace block 3 {y} 3 container.5 from entity @s container.40"
        ));
        assert_eq!(
            messages,
            ["commands.item.source.no_such_slot(container.40)"]
        );
        let (_, result) = scene.run(&format!(
            "item replace entity @s hotbar.* from block 3 {y} 3 container.0 {{type:\"set_count\",count:1}}"
        ));
        assert_eq!(result, Some(1));
        assert_eq!(slot(&scene, 0), ItemStack::new(items::DIAMOND, 1));
    }

    /// `limit_slots` 在两侧的意思不一样（官方 `SlotCollection.Limited`）：来源一侧是里面那串
    /// 物品的前几件（空格也算），`filtered` 套在里外顺序不同结果不同；目标一侧是
    /// `SlotSelector.limit`，和这条命令已经选中的格数比，`modify` 的空格不选也不算。
    ///
    /// `limit_slots` means different things on the two sides (vanilla
    /// `SlotCollection.Limited`): on the source side it keeps the first items of the inner
    /// stream (empty slots count), so nesting it inside or outside `filtered` matters; on the
    /// target side it is `SlotSelector.limit`, compared with the slots the command has selected
    /// so far, and `modify` neither selects nor counts empty slots.
    #[test]
    fn limit_slots_limits_sources_and_targets_like_vanilla() {
        let mut scene = scene();
        let y = surface() + 1;
        let pos = BlockPos::new(3, y, 3);
        scene.run(&format!("setblock 3 {y} 3 chest"));
        let container_all = r#"{type:"slot_range",slots:"container.*"}"#;
        let limited = |limit: i32, inner: &str| {
            format!(r#"{{type:"limit_slots",limit:{limit},slot_source:{inner}}}"#)
        };
        let dirt_only = |inner: &str| {
            format!(r#"{{type:"filtered",item_filter:{{items:"dirt"}},slot_source:{inner}}}"#)
        };

        // 目标：只放前两格。
        // Target: only the first two slots are written.
        let (_, result) = scene.run(&format!(
            "item fill block 3 {y} 3 {} with stone",
            limited(2, container_all)
        ));
        assert_eq!(result, Some(2));
        assert_eq!(container(&scene, pos, 1), ItemStack::new(items::STONE, 1));
        assert!(container(&scene, pos, 2).is_empty());

        scene.run(&format!("item replace block 3 {y} 3 container.1 with dirt"));
        scene.run(&format!(
            "item replace block 3 {y} 3 container.2 with dirt 2"
        ));
        // 来源：先筛泥土再取两件 → 两格泥土。
        // Source: filter to dirt, then take two → both dirt slots.
        let (_, result) = scene.run(&format!(
            "item replace entity @s hotbar.* from block 3 {y} 3 {}",
            limited(2, &dirt_only(container_all))
        ));
        assert_eq!(result, Some(2));
        assert_eq!(slot(&scene, 0), ItemStack::new(items::DIRT, 1));
        assert_eq!(slot(&scene, 1), ItemStack::new(items::DIRT, 2));
        // 先取前两格（石头、泥土）再筛 → 只剩一格泥土。
        // Take the first two (stone, dirt), then filter → one dirt slot.
        scene.run("item replace entity @s hotbar.0 with air");
        scene.run("item replace entity @s hotbar.1 with air");
        let (_, result) = scene.run(&format!(
            "item replace entity @s hotbar.* from block 3 {y} 3 {}",
            dirt_only(&limited(2, container_all))
        ));
        assert_eq!(result, Some(1));
        assert_eq!(slot(&scene, 0), ItemStack::new(items::DIRT, 1));
        assert!(slot(&scene, 1).is_empty());

        // `modify`：第 0 格清空后，上限 1 选中的是第一个非空格。
        // `modify`: with slot 0 cleared, a limit of 1 selects the first non-empty slot.
        scene.run(&format!("item replace block 3 {y} 3 container.0 with air"));
        let (messages, result) = scene.run(&format!(
            "item modify block 3 {y} 3 {} {{type:\"set_count\",count:5}}",
            limited(1, container_all)
        ));
        assert_eq!(result, Some(1), "{messages:?}");
        assert!(container(&scene, pos, 0).is_empty());
        assert_eq!(container(&scene, pos, 1), ItemStack::new(items::DIRT, 5));
        assert_eq!(container(&scene, pos, 2), ItemStack::new(items::DIRT, 2));

        // `limit` 得是正整数。
        // `limit` must be a positive int.
        let (messages, _) = scene.run(&format!(
            "item fill block 3 {y} 3 {} with stone",
            limited(0, container_all)
        ));
        assert!(
            messages[0].starts_with("argument.resource_or_id.failed_to_parse"),
            "{messages:?}"
        );
    }

    /// 目标一侧的计数器整条命令只有一个（官方 `setItems` 只建一个 `SlotSelector.tracking`），
    /// 所以 `limit_slots` 对多个实体是合起来算的：第一名玩家选满了，第二名一格都不选。
    ///
    /// The target-side counter is one per command (vanilla `setItems` builds a single
    /// `SlotSelector.tracking`), so `limit_slots` counts across entities: once the first
    /// player fills the limit, the second gets nothing.
    #[test]
    fn the_target_limit_is_shared_by_every_entity() {
        let mut scene = Scene::new(&[("Kitten", 2), ("Puppy", 0)]);
        let (messages, result) = scene.run(
            r#"item replace entity @a {type:"limit_slots",limit:1,slot_source:{type:"slot_range",slots:"weapon.mainhand"}} with diamond"#,
        );
        assert_eq!(result, Some(1));
        assert_eq!(
            messages,
            [
                "commands.item.entity.replace.success.single.known_item(1, Kitten, \
                 chat.square_brackets(item.minecraft.diamond))"
            ]
        );
        let held = |scene: &Scene, index: usize| {
            slots::entity_items(&scene.region, Target::Player(scene.id(index)))
                .remove(&98)
                .unwrap_or_else(ItemStack::empty)
        };
        assert_eq!(held(&scene, 0).item, items::DIAMOND);
        assert!(held(&scene, 1).is_empty());
    }

    #[test]
    fn modify_applies_the_inline_modifier() {
        let mut scene = scene();
        scene.run("item replace entity @s weapon.mainhand with stone 3");
        let (messages, result) =
            scene.run("item modify entity @s weapon.mainhand {type:\"set_count\",count:70}");
        assert_eq!(result, Some(1));
        assert_eq!(
            messages,
            ["commands.item.entity.modify.success.single(1, Kitten)"]
        );
        // 修饰完照官方 `limitSize` 截到堆叠上限。
        // The result is limited to the stack size like vanilla `limitSize`.
        assert_eq!(slot(&scene, 98), ItemStack::new(items::STONE, 64));
        let (messages, _) = scene.run("item modify entity @s weapon.mainhand minecraft:nope");
        assert_eq!(messages.len(), 2, "{messages:?}");
        assert!(
            messages[0].starts_with("argument.resource_or_id.no_such_element"),
            "{messages:?}"
        );
    }

    #[test]
    fn replacing_a_skeletons_bow_with_the_same_bow_stops_its_draw_immediately() {
        use mc_bamboo_blocks::{
            World,
            entity::{Entity, mob::goals::Goal},
        };
        use mc_bamboo_core::Vec3;
        use mc_bamboo_protocol::packet::play::GameMode;

        let mut scene = scene();
        let player = scene.id(0);
        scene.region.players.get_mut(&player).unwrap().game_mode = GameMode::Survival;
        let position = Vec3::new(4.5, f64::from(surface() + 1), 8.5);
        let bow = ItemStack::new(items::BOW, 1);
        let mut skeleton = Entity::by_mob_type(MobType::Skeleton, position);
        let mob = skeleton.kind.mob_mut().unwrap();
        mob.equipment.set(EquipmentSlot::MainHand, bow.clone());
        mob.target = Some(player.0);
        let id = scene.region.entities.spawn_row(skeleton.split());
        let state = |scene: &Scene| {
            let entity = scene.region.entities.get(id).unwrap();
            let mob = entity.kind.mob().unwrap();
            assert_eq!(mob.equipment.get(EquipmentSlot::MainHand), &bow);
            let goal = mob
                .goals
                .goals
                .iter()
                .find(|goal| matches!(goal.goal, Goal::Bow(_)))
                .unwrap();
            (goal.running, mob.aggressive, mob.using_item_flags)
        };
        {
            let (mut level, ticks) = scene.region.entity_level();
            let mut world = World::new(&mut level, ticks);
            world.tick_entities();
            world.tick_entities();
        }
        assert_eq!(state(&scene), (true, true, 1));
        let (_, rejected) = scene.run("item replace entity @e[type=skeleton] armor.chest with bow");
        assert_eq!(rejected, None);
        assert_eq!(state(&scene), (true, true, 1));
        let (_, result) =
            scene.run("item replace entity @e[type=skeleton] weapon.mainhand with bow");
        assert_eq!(result, Some(1));
        assert_eq!(state(&scene), (false, false, 0));
    }

    #[test]
    fn mobs_and_armour_stands_take_equipment() {
        let mut scene = scene();
        let y = surface() + 1;
        scene.run(&format!("summon zombie 4 {y} 8"));
        scene.run(&format!("summon armor_stand 6 {y} 8"));
        let (messages, result) =
            scene.run("item replace entity @e[type=!player] armor.head with diamond_helmet");
        assert_eq!(result, Some(2));
        assert_eq!(
            messages,
            [
                "commands.item.entity.replace.success.multiple.known_item(2, \
              chat.square_brackets(item.minecraft.diamond_helmet))"
            ]
        );
        let (_, result) = scene
            .run("item replace entity @e[type=armor_stand] armor.body with diamond_horse_armor");
        assert_eq!(result, None, "盔甲架不能用身体槽");
        let mut heads = Vec::new();
        for entity in scene.region.entities.iter() {
            if let EntityKind::Mob(mob) = &entity.kind {
                heads.push((mob.mob_type, mob.equipment.get(EquipmentSlot::Head).item));
            }
        }
        heads.sort_by_key(|(kind, _)| *kind as i32);
        assert!(heads.contains(&(MobType::Zombie, items::DIAMOND_HELMET)));
        assert!(heads.contains(&(MobType::ArmorStand, items::DIAMOND_HELMET)));
    }
}
